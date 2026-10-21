//! AMF 0 decoder: a resumable state machine (nesting never grows the call
//! stack, and input can arrive in pieces).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{EcmaArray, Object, StrictArray, Value};
use crate::amf3::decode::VALUE_SLOT as AMF3_SLOT;
use crate::read::{Cursor, PayloadKind, Piece, Quota, Short, Step, initial_capacity};
use crate::{Date, DecodeOptions, Error, ErrorKind, Result, TableKind, amf3};

/// Decodes one AMF 0 value that spans all of `input`, with
/// [`DecodeOptions::STRICT`].
///
/// ```
/// use utilify_amf::amf0::{decode, Value};
///
/// // number-marker followed by an IEEE-754 double (AMF 0 §2.2).
/// assert_eq!(decode(b"\x00\x3F\xF0\0\0\0\0\0\0")?, Value::Number(1.0));
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn decode(input: &[u8]) -> Result<Value> {
    decode_with(input, &DecodeOptions::STRICT)
}

/// Decodes one AMF 0 value that spans all of `input`.
pub fn decode_with(input: &[u8], options: &DecodeOptions) -> Result<Value> {
    let (value, used) = decode_prefix(input, options)?;
    if used != input.len() {
        return Err(Error::at(ErrorKind::TrailingBytes, used as u64));
    }
    Ok(value)
}

/// Decodes one AMF 0 value from the start of `input`, returning it and the
/// number of bytes it took. Reference tables (AMF 0 and, after an AVM+
/// switch, AMF 3) are local to the call.
pub fn decode_prefix(input: &[u8], options: &DecodeOptions) -> Result<(Value, usize)> {
    let mut machine = Machine::new(options.clone());
    let mut cur = Cursor::new(input, 0);
    let value = machine.run(&mut cur).map_err(Short::into_error)?;
    Ok((value, cur.pos()))
}

/// Bytes charged for each value: the larger of its slot as a value or as
/// a property (at least the AMF 3 slot, for AVM+ values).
const VALUE_SLOT: usize = {
    let own = core::mem::size_of::<(String, Value)>();
    if own > AMF3_SLOT { own } else { AMF3_SLOT }
};

/// Tokens one [`Machine::run_some`] call processes at most.
pub(crate) const WORK_PER_RUN: usize = 1024;

/// A resumable AMF 0 decoder for one value at a time. The reference
/// tables (AMF 0 and the AMF 3 tables of its AVM+ values) last for one
/// top-level value.
pub(crate) struct Machine {
    max_depth: usize,
    lossy: bool,
    objects: u32,
    amf3: amf3::Machine,
    stack: Vec<Frame>,
    phase: Phase,
    /// A long payload partly read.
    piece: Option<Piece>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The next token starts a value.
    Start,
    /// The top frame decides what comes next.
    Advance,
    /// Inside an AMF 3 value after the AVM+ marker.
    Avm,
}

enum Props {
    Object(Object),
    Ecma(EcmaArray),
}

enum Frame {
    Props { props: Props, key: Option<String> },
    Array { array: StrictArray, count: usize },
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl crate::trash::Shed for Frame {
    fn shed(self, trash: &mut crate::trash::Trash) {
        match self {
            Frame::Props {
                props: Props::Object(o),
                ..
            } => trash.value0(Value::Object(o)),
            Frame::Props {
                props: Props::Ecma(a),
                ..
            } => trash.value0(Value::EcmaArray(a)),
            Frame::Array { array, .. } => trash.value0(Value::StrictArray(array)),
        }
    }
}

enum Start {
    Leaf(Value),
    Open(Frame),
    AvmPlus,
}

impl Machine {
    pub(crate) fn new(options: DecodeOptions) -> Self {
        Machine {
            max_depth: options.max_depth,
            lossy: options.lossy_utf8,
            objects: 0,
            stack: Vec::new(),
            phase: Phase::Start,
            piece: None,
            amf3: amf3::Machine::new(options),
        }
    }

    /// Forgets the tables and any partial value.
    pub(crate) fn reset(&mut self) {
        self.objects = 0;
        self.piece = None;
        self.amf3.reset();
        self.stack.clear();
        self.phase = Phase::Start;
    }

    /// Like [`reset`](Self::reset), moving the tables and any partial value
    /// to `trash` to be freed in budgeted pieces.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    pub(crate) fn discard(&mut self, trash: &mut crate::trash::Trash) {
        self.objects = 0;
        self.piece = None;
        self.amf3.discard(trash);
        // Constant work: the frames are taken apart by the trash.
        trash.frames(core::mem::take(&mut self.stack));
        self.phase = Phase::Start;
    }

    /// Records externalizable decisions (for serde framing).
    #[cfg_attr(
        not(any(
            all(feature = "serde", feature = "std"),
            feature = "tokio",
            feature = "futures-io"
        )),
        allow(dead_code)
    )]
    pub(crate) fn record_decisions(&mut self, on: bool) {
        self.amf3.record_decisions(on);
    }

    /// The decisions recorded since the last call.
    #[cfg_attr(
        not(any(
            all(feature = "serde", feature = "std"),
            feature = "tokio",
            feature = "futures-io"
        )),
        allow(dead_code)
    )]
    pub(crate) fn take_decisions(&mut self) -> Vec<Vec<crate::PartKind>> {
        self.amf3.take_decisions()
    }

    /// Whether a value is partly read.
    #[cfg_attr(not(feature = "tokio-util"), allow(dead_code))]
    pub(crate) fn in_value(&self) -> bool {
        !self.stack.is_empty() || self.phase != Phase::Start
    }

    /// Reads tokens until the value is complete or the input runs out
    /// (then call again with more input, starting where the cursor
    /// stopped). After a complete value the tables are reset.
    pub(crate) fn run(&mut self, cur: &mut Cursor<'_>) -> Step<Value> {
        loop {
            match self.run_some(cur) {
                Err(Short::Pause) => {}
                r => return r,
            }
        }
    }

    /// Like [`run`](Self::run), but returns [`Short::Pause`] after a
    /// bounded amount of work (for cooperative async readers).
    pub(crate) fn run_some(&mut self, cur: &mut Cursor<'_>) -> Step<Value> {
        let mut work = 0usize;
        loop {
            work += 1;
            if work > WORK_PER_RUN {
                return Err(Short::Pause);
            }
            match self.phase {
                Phase::Start => {
                    let start = cur.offset();
                    let snapshot = (cur.pos(), self.objects, self.amf3.tables.quota);
                    // The step and the value's slot are charged before any
                    // of it is read.
                    let token = self
                        .amf3
                        .tables
                        .quota
                        .node(start)
                        .and_then(|()| self.amf3.tables.quota.bytes(VALUE_SLOT, start))
                        .and_then(|()| self.read_start(cur));
                    if let Err(Short::More { .. }) = token {
                        cur.set_pos(snapshot.0);
                        self.objects = snapshot.1;
                        self.amf3.tables.quota = snapshot.2;
                    }
                    match token? {
                        Start::Leaf(v) => {
                            if let Some(done) = self.attach(v) {
                                return Ok(done);
                            }
                        }
                        Start::Open(frame) => {
                            if self.stack.len() >= self.max_depth {
                                return Err(Error::at(
                                    ErrorKind::DepthLimitExceeded {
                                        limit: self.max_depth,
                                    },
                                    start,
                                )
                                .into());
                            }
                            self.stack.push(frame);
                            self.phase = Phase::Advance;
                        }
                        Start::AvmPlus => {
                            self.amf3.set_base_depth(self.stack.len());
                            self.phase = Phase::Avm;
                        }
                    }
                }
                Phase::Avm => {
                    let v = self.amf3.run_some(cur)?;
                    if let Some(done) = self.attach(Value::AvmPlus(Box::new(v))) {
                        return Ok(done);
                    }
                }
                Phase::Advance => {
                    let Some(frame) = self.stack.last_mut() else {
                        self.phase = Phase::Start;
                        continue;
                    };
                    let pos = cur.pos();
                    let at = cur.offset();
                    let quota = &mut self.amf3.tables.quota;
                    let saved = *quota;
                    let done = match quota
                        .node(at)
                        .and_then(|()| advance(cur, frame, self.lossy, quota))
                    {
                        Ok(done) => done,
                        Err(e) => {
                            cur.set_pos(pos);
                            *quota = saved;
                            return Err(e);
                        }
                    };
                    if !done {
                        self.phase = Phase::Start;
                        continue;
                    }
                    let Some(frame) = self.stack.pop() else {
                        continue;
                    };
                    let value = match frame {
                        Frame::Props {
                            props: Props::Object(o),
                            ..
                        } => Value::Object(o),
                        Frame::Props {
                            props: Props::Ecma(a),
                            ..
                        } => Value::EcmaArray(a),
                        Frame::Array { array, .. } => Value::StrictArray(array),
                    };
                    if let Some(done) = self.attach(value) {
                        return Ok(done);
                    }
                }
            }
        }
    }

    /// Attaches a complete value to the open container, or returns it when
    /// it is the root. The tables stay until the driver resets (or, in
    /// the async readers, discards) the machine, so freeing them can be
    /// budgeted.
    fn attach(&mut self, value: Value) -> Option<Value> {
        match self.stack.last_mut() {
            None => {
                self.phase = Phase::Start;
                Some(value)
            }
            Some(frame) => {
                match frame {
                    Frame::Props { props, key } => {
                        let k = key.take().unwrap_or_default();
                        match props {
                            Props::Object(o) => o.properties.push((k, value)),
                            Props::Ecma(a) => a.properties.push((k, value)),
                        }
                    }
                    Frame::Array { array, .. } => array.values.push(value),
                }
                self.phase = Phase::Advance;
                None
            }
        }
    }

    fn read_start(&mut self, cur: &mut Cursor<'_>) -> Step<Start> {
        let at = cur.offset();
        let marker = cur.u8()?;
        let lossy = self.lossy;
        let leaf = match marker {
            0x00 => Value::Number(cur.f64()?),
            0x01 => Value::Boolean(cur.u8()? != 0),
            0x02 => {
                let len = cur.u16()?;
                self.amf3.tables.quota.bytes(len.into(), at)?;
                Value::String(cur.utf8_owned(len.into(), lossy)?)
            }
            0x03 | 0x10 => {
                let class_name = if marker == 0x10 {
                    let len = cur.u16()?;
                    self.amf3.tables.quota.bytes(len.into(), at)?;
                    Some(cur.utf8_owned(len.into(), lossy)?)
                } else {
                    None
                };
                self.objects += 1;
                return Ok(Start::Open(Frame::Props {
                    props: Props::Object(Object {
                        class_name,
                        properties: Vec::new(),
                    }),
                    key: None,
                }));
            }
            0x05 => Value::Null,
            0x06 => Value::Undefined,
            0x07 => {
                let index = cur.u16()?;
                if u32::from(index) >= self.objects {
                    return Err(Error::at(
                        ErrorKind::InvalidReference {
                            table: TableKind::Amf0Object,
                            index: index.into(),
                        },
                        at + 1,
                    )
                    .into());
                }
                Value::Reference(index)
            }
            0x08 => {
                let count = cur.u32()?;
                self.objects += 1;
                return Ok(Start::Open(Frame::Props {
                    props: Props::Ecma(EcmaArray {
                        count,
                        properties: Vec::new(),
                    }),
                    key: None,
                }));
            }
            0x0A => {
                let count = cur.u32()? as usize;
                self.objects += 1;
                return Ok(Start::Open(Frame::Array {
                    array: StrictArray {
                        values: Vec::with_capacity(initial_capacity(count)),
                    },
                    count,
                }));
            }
            0x0B => Value::Date(Date {
                millis: cur.f64()?,
                time_zone: cur.i16()?,
            }),
            0x0C | 0x0F => {
                let len = cur.u32()? as usize;
                // The whole text, before any of it is read.
                self.amf3.tables.quota.bytes(len, at)?;
                let kind = if lossy {
                    PayloadKind::LossyText
                } else {
                    PayloadKind::Text
                };
                let s = cur.payload(len, kind, &mut self.piece)?.into_text();
                if marker == 0x0C {
                    Value::LongString(s)
                } else {
                    Value::XmlDocument(s)
                }
            }
            0x0D => Value::Unsupported,
            0x11 => return Ok(Start::AvmPlus),
            0x04 | 0x09 | 0x0E => {
                return Err(Error::at(ErrorKind::UnsupportedMarker { marker }, at).into());
            }
            _ => return Err(Error::at(ErrorKind::UnknownMarker { marker }, at).into()),
        };
        Ok(Start::Leaf(leaf))
    }
}

/// Prepares `frame` for its next child (one token); returns whether the
/// frame is complete.
fn advance(cur: &mut Cursor<'_>, frame: &mut Frame, lossy: bool, quota: &mut Quota) -> Step<bool> {
    match frame {
        Frame::Array { array, count } => Ok(array.values.len() >= *count),
        Frame::Props { key, .. } => {
            // object-property = (UTF-8 value-type) | (UTF-8-empty object-end-marker)
            let at = cur.offset();
            let len = cur.u16()?;
            quota.bytes(len.into(), at)?;
            let k = cur.utf8_owned(len.into(), lossy)?;
            let marker_at = cur.offset();
            match cur.peek()? {
                0x09 if k.is_empty() => {
                    cur.u8()?;
                    Ok(true)
                }
                0x09 => {
                    Err(Error::at(ErrorKind::UnsupportedMarker { marker: 0x09 }, marker_at).into())
                }
                _ => {
                    // The value reads its own marker.
                    *key = Some(k);
                    Ok(false)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::read::MAX_INITIAL_CAPACITY;

    #[test]
    fn nested_strict_arrays_reserve_bounded_capacity() {
        // Strict array of 2^32 - 1 values, ×1024, then an unknown marker.
        let mut input = [0x0A, 0xFF, 0xFF, 0xFF, 0xFF].repeat(1024);
        input.push(0xFF);
        let mut m = Machine::new(DecodeOptions::STRICT);
        let mut cur = Cursor::new(&input, 0);
        let err = m.run(&mut cur).err().unwrap().into_error();
        assert!(
            matches!(err.kind(), ErrorKind::UnknownMarker { marker: 0xFF }),
            "{err:?}"
        );
        assert_eq!(m.stack.len(), 1024);
        let reserved: usize = m
            .stack
            .iter()
            .map(|f| match f {
                Frame::Array { array, .. } => array.values.capacity(),
                Frame::Props { props, .. } => match props {
                    Props::Object(o) => o.properties.capacity(),
                    Props::Ecma(a) => a.properties.capacity(),
                },
            })
            .sum();
        assert!(reserved <= 1024 * MAX_INITIAL_CAPACITY);
    }

    #[test]
    fn resumes_at_every_byte() {
        let samples: [&[u8]; 4] = [
            b"\x03\x00\x04name\x02\x00\x03AMF\x00\x07version\x00\x40\x08\0\0\0\0\0\0\x00\x00\x09",
            b"\x0A\x00\x00\x00\x02\x11\x06\x05ab\x11\x06\x00",
            b"\x08\x00\x00\x00\x01\x00\x01a\x10\x00\x01C\x00\x00\x09\x00\x00\x09",
            b"\x0A\x00\x00\x00\x02\x03\x00\x00\x09\x07\x00\x00",
        ];
        for input in samples {
            let whole = decode_prefix(input, &DecodeOptions::STRICT).unwrap();
            let mut m = Machine::new(DecodeOptions::STRICT);
            let (mut start, mut end) = (0, 0);
            let got = loop {
                let mut cur = Cursor::new(&input[start..end], start as u64);
                match m.run(&mut cur) {
                    Ok(v) => break (v, start + cur.pos()),
                    Err(Short::Fail(e)) => panic!("{e}"),
                    Err(Short::Pause) => unreachable!(),
                    Err(Short::More { .. }) => {
                        start += cur.pos();
                        end += 1;
                    }
                }
            };
            assert_eq!(got, whole);
        }
    }
}
