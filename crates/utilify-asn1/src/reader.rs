//! The borrowing pull reader over a byte slice.

use crate::core::{Core, Raw, Step};
use crate::error::{Error, ErrorKind, Result};
use crate::header::Header;
use crate::options::DecodeOptions;
use crate::value::Value;

/// One step of a decode, produced by [`Reader`] and the streaming readers.
///
/// Constructed elements are bracketed by [`Start`](Event::Start) and
/// [`End`](Event::End); primitive elements arrive as
/// [`Primitive`](Event::Primitive) with their contents octets. The
/// streaming readers deliver primitive contents longer than
/// [`DecodeOptions::max_buffered_len`] as
/// [`PrimitiveStart`](Event::PrimitiveStart), any number of
/// [`Chunk`](Event::Chunk)s, then [`PrimitiveEnd`](Event::PrimitiveEnd);
/// [`Reader`] never does.
///
/// Every event has already passed the checks of the selected rules that can
/// be made at that point; checks that need later input (SET order, CER
/// fragments, constructed BIT STRING segments) are reported by a later call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event<'a> {
    /// The identifier and length of a constructed element.
    Start(Header),
    /// The end of the constructed element that `Start` opened (after its
    /// end-of-contents octets, if any).
    End(Header),
    /// A primitive element and its contents octets.
    Primitive(Header, &'a [u8]),
    /// The start of a primitive element whose contents follow in chunks
    /// (streaming readers only).
    PrimitiveStart(Header),
    /// Part of the contents of the primitive element being read (streaming
    /// readers only).
    Chunk(&'a [u8]),
    /// The end of a chunked primitive element (streaming readers only).
    PrimitiveEnd(Header),
}

impl<'a> Event<'a> {
    /// The header of a `Start`, `End`, `Primitive`, `PrimitiveStart` or
    /// `PrimitiveEnd` event.
    #[must_use]
    pub fn header(&self) -> Option<&Header> {
        match self {
            Event::Start(h)
            | Event::End(h)
            | Event::Primitive(h, _)
            | Event::PrimitiveStart(h)
            | Event::PrimitiveEnd(h) => Some(h),
            Event::Chunk(_) => None,
        }
    }

    /// The typed value of a universal `Primitive` event (see
    /// [`Value`]).
    #[must_use]
    pub fn value(&self) -> Option<Value<'a>> {
        match *self {
            Event::Primitive(h, contents) => Value::from_primitive(h.tag, contents),
            _ => None,
        }
    }

    pub(crate) fn from_raw(raw: Raw, buf: &'a [u8], base: u64) -> Event<'a> {
        let slice = |s: u64, e: u64| &buf[(s - base) as usize..(e - base) as usize];
        match raw {
            Raw::Start(h) => Event::Start(h),
            Raw::End(h) => Event::End(h),
            Raw::Primitive(h) => {
                let s = h.contents_offset();
                let len = h.length.definite().unwrap_or(0) as u64;
                Event::Primitive(h, slice(s, s + len))
            }
            Raw::PrimitiveStart(h) => Event::PrimitiveStart(h),
            Raw::Chunk(s, e) => Event::Chunk(slice(s, e)),
            Raw::PrimitiveEnd(h) => Event::PrimitiveEnd(h),
        }
    }
}

/// A validating pull reader over a complete encoding in memory.
///
/// Events borrow the input, so contents are never copied. The reader keeps
/// one small frame per open constructed element and never recurses; nesting
/// is limited by [`DecodeOptions::max_depth`]. After an error it keeps
/// returning that error.
///
/// ```
/// use utilify_asn1::{DecodeOptions, Event, Reader, Tag, Value};
/// // X.690 8.9.3: SEQUENCE { name IA5String "Smith", ok BOOLEAN TRUE }
/// let der = b"\x30\x0a\x16\x05Smith\x01\x01\xff";
/// let mut r = Reader::new(der, &DecodeOptions::der());
/// assert!(matches!(r.next()?, Some(Event::Start(h)) if h.tag == Tag::SEQUENCE));
/// assert!(matches!(r.next()?, Some(Event::Primitive(h, b"Smith")) if h.tag == Tag::IA5_STRING));
/// assert_eq!(r.next()?.and_then(|e| e.value()), Some(Value::Boolean(true)));
/// assert!(matches!(r.next()?, Some(Event::End(_))));
/// assert_eq!(r.next()?, None);
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    input: &'a [u8],
    core: Core,
    peeked: Option<(Event<'a>, u64, usize)>,
    failed: Option<Error>,
}

impl<'a> Reader<'a> {
    /// A reader over `input`: any number of concatenated elements.
    #[must_use]
    pub fn new(input: &'a [u8], options: &DecodeOptions) -> Reader<'a> {
        Reader::window(input, 0, input.len(), options)
    }

    /// A reader over `input[start..end]`, reporting offsets in `input`.
    pub(crate) fn window(
        input: &'a [u8],
        start: usize,
        end: usize,
        options: &DecodeOptions,
    ) -> Reader<'a> {
        Reader {
            input: &input[..end],
            core: Core::new(*options, start as u64, false),
            peeked: None,
            failed: None,
        }
    }

    /// The options in use.
    #[must_use]
    pub fn options(&self) -> &DecodeOptions {
        self.core.options()
    }

    /// The whole input.
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.input
    }

    /// Offset of the next byte to be read (a peeked event is not counted).
    #[must_use]
    pub fn position(&self) -> usize {
        match &self.peeked {
            Some((_, pos, _)) => *pos as usize,
            None => self.core.position() as usize,
        }
    }

    /// Number of constructed elements currently open (a peeked event is not
    /// counted).
    #[must_use]
    pub fn depth(&self) -> usize {
        match &self.peeked {
            Some((_, _, depth)) => *depth,
            None => self.core.depth(),
        }
    }

    /// `true` if every element has been read and no input remains.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.peeked.is_none()
            && self.failed.is_none()
            && self.core.at_top()
            && self.core.position() as usize == self.input.len()
    }

    fn advance(&mut self) -> Result<Option<Event<'a>>> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let mut step = self.core.step(self.input, 0, true);
        while let Ok(Step::Busy) = step {
            step = self.core.step(self.input, 0, true);
        }
        match step {
            Ok(Step::Event(raw)) => Ok(Some(Event::from_raw(raw, self.input, 0))),
            Ok(Step::Done) => Ok(None),
            Ok(Step::Busy) => Ok(None),
            Ok(Step::Need(_)) => {
                let e = Error::at(ErrorKind::UnexpectedEnd, self.input.len() as u64, "");
                self.failed = Some(e.clone());
                Err(e)
            }
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    /// The next event, or `None` at the end of the input.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Event<'a>>> {
        if let Some((e, _, _)) = self.peeked.take() {
            return Ok(Some(e));
        }
        self.advance()
    }

    /// The next event without consuming it.
    pub fn peek(&mut self) -> Result<Option<Event<'a>>> {
        if let Some((e, _, _)) = &self.peeked {
            return Ok(Some(*e));
        }
        let pos = self.core.position();
        let depth = self.core.depth();
        let e = self.advance()?;
        if let Some(e) = e {
            self.peeked = Some((e, pos, depth));
        }
        Ok(e)
    }

    /// Read the next complete element (validating everything inside it)
    /// and return its encoding, or `None` if there is no next element at
    /// this level (end of input, or the end of the enclosing constructed
    /// element, which is not consumed).
    pub fn read_raw(&mut self) -> Result<Option<&'a [u8]>> {
        let start = self.position();
        let target = self.depth();
        match self.peek()? {
            None | Some(Event::End(_)) => return Ok(None),
            Some(_) => {}
        }
        loop {
            let Some(e) = self.next()? else {
                return Err(Error::at(
                    ErrorKind::UnexpectedEnd,
                    self.position() as u64,
                    "",
                ));
            };
            let done = match e {
                Event::Primitive(..) | Event::PrimitiveEnd(_) => self.depth() == target,
                Event::End(_) => self.depth() == target,
                _ => false,
            };
            if done {
                return Ok(Some(&self.input[start..self.position()]));
            }
        }
    }

    /// Skip the next element (validating it), returning its header, or
    /// `None` as for [`Reader::read_raw`].
    pub fn skip(&mut self) -> Result<Option<Header>> {
        let header = match self.peek()? {
            Some(e) => e.header().copied(),
            None => None,
        };
        Ok(self.read_raw()?.and(header))
    }
}
