//! Sans-IO record framers shared by the `std::io`, tokio and futures-io
//! readers.
//!
//! A framer asks for exactly the bytes it needs next ([`Framer::buf`]): one
//! header byte at a time, then the rest of the value. So a reader never
//! consumes bytes past the end of a record, and never buffers more than the
//! bytes it has received. All state lives in the framer, so an I/O error
//! (including `WouldBlock`) or a cancelled async read leaves it ready to
//! resume.
//!
//! Work that needs no input (initialising buffer space, checking the
//! nested objects of a constructed record) is charged to a [`Budget`] and
//! done a bounded amount at a time, so the async readers can yield in the
//! middle of it.

use crate::ber::{self, BerOptions, ChildCheck, Header, MAX_HEADER_LEN, Record, Step};
use crate::error::{Error, ErrorKind, Field};
use crate::fixed::{self, FixedOptions};
use std::vec::Vec;

/// First reservation for a value; doubled as data arrives.
const FIRST_CHUNK: usize = 8 * 1024;

/// Most bytes of buffer space initialised (zeroed) in one step.
pub(crate) const INIT_STEP: usize = 64 * 1024;

/// Inner I/O calls (reads, write attempts, including `Interrupted` ones)
/// allowed per poll.
pub(crate) const CALL_BUDGET: usize = 128;

/// Work units allowed per poll: one per nested object checked, per 8
/// padding bytes inside a constructed value, or per 64 bytes of buffer
/// space initialised. 32 Ki units are well under a millisecond.
pub(crate) const WORK_BUDGET: usize = 32 * 1024;

/// Bytes of buffer space initialised per work unit.
const INIT_PER_UNIT: usize = 64;

/// The work one poll of an async reader or writer may do: created once per
/// poll and charged for every inner I/O call and every piece of
/// element-wise work. When it is spent the caller yields (wakes the task
/// and returns `Pending`) with all progress kept.
#[derive(Debug, Clone)]
pub(crate) struct Budget {
    calls: usize,
    work: usize,
}

impl Budget {
    pub(crate) const fn new() -> Self {
        Budget {
            calls: CALL_BUDGET,
            work: WORK_BUDGET,
        }
    }

    pub(crate) fn is_spent(&self) -> bool {
        self.calls == 0 || self.work == 0
    }

    /// Charges one inner I/O call.
    pub(crate) fn charge_call(&mut self) {
        self.calls = self.calls.saturating_sub(1);
    }

    /// The remaining work units, to be decremented by the worker.
    pub(crate) fn work_mut(&mut self) -> &mut usize {
        &mut self.work
    }

    fn charge_init(&mut self, bytes: usize) {
        self.work = self.work.saturating_sub(bytes.div_ceil(INIT_PER_UNIT));
    }
}

pub(crate) trait Framer {
    type Output;

    /// Whether the framer waits for input; when false, call
    /// [`work`](Self::work) instead of reading.
    fn wants_input(&self) -> bool;

    /// Does pending work that needs no input, charged to `budget`; the
    /// record once it is complete. Returns `Ok(None)` with work left when
    /// the budget is spent.
    fn work(&mut self, budget: &mut Budget) -> Result<Option<Self::Output>, Error>;

    /// Where the next bytes go; never empty while
    /// [`wants_input`](Self::wants_input) (only call it then). Initialising
    /// new buffer space is charged to `budget`.
    fn buf(&mut self, budget: &mut Budget) -> &mut [u8];

    /// `n` bytes (`1..=buf().len()`) were written into `buf()`.
    fn advance(&mut self, n: usize) -> Result<Option<Self::Output>, Error>;

    /// The input ended: `Ok(None)` between records, an error inside one.
    fn eof(&mut self) -> Result<Option<Self::Output>, Error>;

    /// The format error that stopped this framer, if any.
    fn failed(&self) -> Option<&Error>;

    /// Stream offset of the next byte to read.
    fn position(&self) -> u64;
}

/// Value buffer that grows as bytes arrive.
#[derive(Debug, Clone, Default)]
struct ValueBuf {
    data: Vec<u8>,
    filled: usize,
    len: usize,
}

impl ValueBuf {
    fn new(len: usize) -> Self {
        ValueBuf {
            data: Vec::new(),
            filled: 0,
            len,
        }
    }

    fn spare(&mut self, budget: &mut Budget) -> &mut [u8] {
        if self.data.len() == self.filled {
            if self.data.capacity() == self.filled {
                // Doubling from 8 KiB, never past the declared (already
                // limit-checked) length; exact reservations, so the
                // capacity is at most min(len, max(8 KiB, 2 * received)).
                // The reallocation copies only bytes already received.
                let grow = self.filled.max(FIRST_CHUNK).min(self.len - self.filled);
                self.data.reserve_exact(grow);
            }
            // Zeroing is element-wise work: at most `INIT_STEP` bytes per
            // step, charged.
            let init = (self.data.capacity() - self.filled)
                .min(self.len - self.filled)
                .min(INIT_STEP);
            self.data.resize(self.filled + init, 0);
            budget.charge_init(init);
        }
        &mut self.data[self.filled..]
    }

    /// Records `n` new bytes; true when the value is complete.
    fn advance(&mut self, n: usize) -> bool {
        self.filled += n;
        self.filled >= self.len
    }

    fn take(&mut self) -> Vec<u8> {
        let mut v = core::mem::take(&mut self.data);
        v.truncate(self.filled);
        v
    }
}

#[derive(Debug, Clone)]
enum BerState {
    Header {
        head: [u8; MAX_HEADER_LEN],
        have: usize,
        need: usize,
        field: Field,
    },
    Value {
        header: Header,
        value: ValueBuf,
    },
    /// The value is complete; its nested objects are being checked.
    Check {
        header: Header,
        value: Vec<u8>,
        check: ChildCheck,
    },
}

const BER_START: BerState = BerState::Header {
    head: [0; MAX_HEADER_LEN],
    have: 0,
    need: 1,
    field: Field::Tag,
};

/// Frames top-level BER-TLV records, with the checks of [`ber::parse`].
#[derive(Debug, Clone)]
pub(crate) struct BerFramer {
    opts: BerOptions,
    /// Offset of the first byte of the current record.
    start: u64,
    pos: u64,
    state: BerState,
    failed: Option<Error>,
}

impl BerFramer {
    pub(crate) fn new(opts: &BerOptions) -> Self {
        BerFramer {
            opts: *opts,
            start: 0,
            pos: 0,
            state: BER_START,
            failed: opts.validate().err(),
        }
    }

    fn fail(&mut self, e: Error) -> Error {
        self.failed = Some(e.clone());
        e
    }

    fn header_done(&mut self, h: Header) -> Result<Option<Record>, Error> {
        let len = ber::check(&h, 0, &self.opts).map_err(|e| e.shift(self.start))?;
        if len == 0 {
            return self.complete(h, Vec::new());
        }
        self.state = BerState::Value {
            header: h,
            value: ValueBuf::new(len),
        };
        Ok(None)
    }

    /// The value is complete: check its nested objects (see
    /// [`Framer::work`]) or return the record.
    fn complete(&mut self, h: Header, value: Vec<u8>) -> Result<Option<Record>, Error> {
        if h.tag.is_constructed() && self.opts.parse_constructed {
            self.state = BerState::Check {
                header: h,
                value,
                check: ChildCheck::default(),
            };
            return Ok(None);
        }
        Ok(Some(self.finish(h, value)))
    }

    fn work_inner(&mut self, budget: &mut Budget) -> Result<Option<Record>, Error> {
        let BerState::Check {
            header,
            value,
            check,
        } = &mut self.state
        else {
            return Ok(None);
        };
        let done = check
            .run(value, &self.opts, budget.work_mut())
            .map_err(|e| e.shift(self.start + header.header_len as u64))?;
        if !done {
            return Ok(None);
        }
        let h = *header;
        let value = core::mem::take(value);
        Ok(Some(self.finish(h, value)))
    }

    fn finish(&mut self, h: Header, value: Vec<u8>) -> Record {
        let rec = Record {
            tag: h.tag,
            value,
            offset: self.start,
        };
        self.state = BER_START;
        self.start = self.pos;
        rec
    }

    fn advance_inner(&mut self, n: usize) -> Result<Option<Record>, Error> {
        self.pos += n as u64;
        match &mut self.state {
            BerState::Header {
                head,
                have,
                need,
                field,
            } => {
                if *have == 0 && self.opts.skips(head[0], 0) {
                    self.start = self.pos;
                    return Ok(None);
                }
                *have += n;
                match ber::step(&head[..*have], &self.opts).map_err(|e| e.shift(self.start))? {
                    Step::Need { n, field: f } => {
                        *need = n;
                        *field = f;
                        Ok(None)
                    }
                    Step::Done(h) => self.header_done(h),
                }
            }
            BerState::Value { header, value } => {
                if !value.advance(n) {
                    return Ok(None);
                }
                let (h, v) = (*header, value.take());
                self.complete(h, v)
            }
            // Not reached: input is not read while checking.
            BerState::Check { .. } => Ok(None),
        }
    }
}

impl Framer for BerFramer {
    type Output = Record;

    fn wants_input(&self) -> bool {
        !matches!(self.state, BerState::Check { .. })
    }

    fn work(&mut self, budget: &mut Budget) -> Result<Option<Record>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        self.work_inner(budget).map_err(|e| self.fail(e))
    }

    fn buf(&mut self, budget: &mut Budget) -> &mut [u8] {
        match &mut self.state {
            BerState::Header {
                head, have, need, ..
            } => &mut head[*have..*have + *need],
            BerState::Value { value, .. } => value.spare(budget),
            // Not reached (`wants_input` is false).
            BerState::Check { .. } => &mut [],
        }
    }

    fn advance(&mut self, n: usize) -> Result<Option<Record>, Error> {
        self.advance_inner(n).map_err(|e| self.fail(e))
    }

    fn eof(&mut self) -> Result<Option<Record>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let err = match &self.state {
            BerState::Header { have: 0, .. } => return Ok(None),
            BerState::Header { have, field, .. } => Error::at_u64(
                ErrorKind::UnexpectedEnd { field: *field },
                self.start + *have as u64,
            ),
            BerState::Value { header, value } => Error::at_u64(
                ErrorKind::TruncatedValue {
                    length: header.length,
                    available: value.filled as u64,
                },
                self.start,
            ),
            // Not reached: input is not read while checking.
            BerState::Check { .. } => return Ok(None),
        };
        Err(self.fail(err))
    }

    fn failed(&self) -> Option<&Error> {
        self.failed.as_ref()
    }

    fn position(&self) -> u64 {
        self.pos
    }
}

#[derive(Debug, Clone)]
enum FixedState {
    Header {
        head: [u8; fixed::MAX_HEADER_LEN],
        have: usize,
    },
    Value {
        tag: u64,
        value: ValueBuf,
    },
}

/// Frames fixed-size TLV records, with the checks of [`fixed::parse`].
#[derive(Debug, Clone)]
pub(crate) struct FixedFramer {
    opts: FixedOptions,
    start: u64,
    pos: u64,
    state: FixedState,
    failed: Option<Error>,
}

impl FixedFramer {
    pub(crate) fn new(opts: &FixedOptions) -> Self {
        FixedFramer {
            opts: *opts,
            start: 0,
            pos: 0,
            state: FixedState::Header {
                head: [0; fixed::MAX_HEADER_LEN],
                have: 0,
            },
            failed: opts.validate().err(),
        }
    }

    fn finish(&mut self, tag: u64, value: Vec<u8>) -> fixed::Record {
        let rec = fixed::Record {
            tag,
            value,
            offset: self.start,
        };
        self.state = FixedState::Header {
            head: [0; fixed::MAX_HEADER_LEN],
            have: 0,
        };
        self.start = self.pos;
        rec
    }

    fn advance_inner(&mut self, n: usize) -> Result<Option<fixed::Record>, Error> {
        self.pos += n as u64;
        match &mut self.state {
            FixedState::Header { head, have } => {
                *have += n;
                let (tag, len) = match fixed::step(&head[..*have], &self.opts)
                    .map_err(|e| e.shift(self.start))?
                {
                    fixed::Step::Need { .. } => return Ok(None),
                    fixed::Step::Done { tag, value_len, .. } => (tag, value_len),
                };
                if len == 0 {
                    return Ok(Some(self.finish(tag, Vec::new())));
                }
                self.state = FixedState::Value {
                    tag,
                    value: ValueBuf::new(len),
                };
                Ok(None)
            }
            FixedState::Value { tag, value } => {
                if !value.advance(n) {
                    return Ok(None);
                }
                let (tag, v) = (*tag, value.take());
                Ok(Some(self.finish(tag, v)))
            }
        }
    }
}

impl Framer for FixedFramer {
    type Output = fixed::Record;

    fn wants_input(&self) -> bool {
        true
    }

    fn work(&mut self, _: &mut Budget) -> Result<Option<fixed::Record>, Error> {
        Ok(None)
    }

    fn buf(&mut self, budget: &mut Budget) -> &mut [u8] {
        match &mut self.state {
            FixedState::Header { head, have } => {
                // A failed framer never reaches here with a complete header.
                let n = match fixed::step(&head[..*have], &self.opts) {
                    Ok(fixed::Step::Need { n, .. }) => n,
                    _ => 0,
                };
                let end = (*have + n).min(head.len());
                &mut head[*have..end]
            }
            FixedState::Value { value, .. } => value.spare(budget),
        }
    }

    fn advance(&mut self, n: usize) -> Result<Option<fixed::Record>, Error> {
        self.advance_inner(n)
            .inspect_err(|e| self.failed = Some(e.clone()))
    }

    fn eof(&mut self) -> Result<Option<fixed::Record>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let err = match &self.state {
            FixedState::Header { have: 0, .. } => return Ok(None),
            FixedState::Header { head, have } => {
                let field = match fixed::step(&head[..*have], &self.opts) {
                    Ok(fixed::Step::Need { field, .. }) => field,
                    _ => Field::Length,
                };
                Error::at_u64(
                    ErrorKind::UnexpectedEnd { field },
                    self.start + *have as u64,
                )
            }
            FixedState::Value { value, .. } => {
                let mut length = value.len as u64;
                if self.opts.length_includes_header {
                    length += self.opts.header_len() as u64;
                }
                Error::at_u64(
                    ErrorKind::TruncatedValue {
                        length,
                        available: value.filled as u64,
                    },
                    self.start,
                )
            }
        };
        self.failed = Some(err.clone());
        Err(err)
    }

    fn failed(&self) -> Option<&Error> {
        self.failed.as_ref()
    }

    fn position(&self) -> u64 {
        self.pos
    }
}
