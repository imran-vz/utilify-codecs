//! AMF 0 encoder (iterative).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::Value;
use crate::write::Out;
use crate::{EncodeOptions, Error, ErrorKind, Result, TableKind, amf3};

/// Encodes an AMF 0 value with [`EncodeOptions::DEFAULT`].
///
/// ```
/// use utilify_amf::amf0::{encode, Object, Value};
///
/// let v = Value::Object(Object {
///     class_name: None,
///     properties: vec![("a".into(), Value::Null)],
/// });
/// // object-marker, "a", null-marker, UTF-8-empty, object-end-marker
/// assert_eq!(encode(&v)?, b"\x03\x00\x01a\x05\x00\x00\x09");
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn encode(value: &Value) -> Result<Vec<u8>> {
    encode_with(value, &EncodeOptions::DEFAULT)
}

/// Encodes an AMF 0 value. Values after an AVM+ switch share one AMF 3
/// encoding context (reference tables).
pub fn encode_with(value: &Value, options: &EncodeOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    encode_into(value, &mut out, options)?;
    Ok(out)
}

/// Encodes an AMF 0 value, appending it to `out`. The value is checked
/// before anything is appended: on error `out` is left as it was, capacity
/// included.
pub fn encode_into(value: &Value, out: &mut Vec<u8>, options: &EncodeOptions) -> Result<()> {
    // Validate (and measure) first, so a failing value leaves `out` alone,
    // capacity included.
    let mut size = crate::write::Count(0);
    write_value_to(&mut size, value, options)?;
    out.try_reserve(size.0)
        .map_err(|_| Error::unencodable("encoding larger than the memory available"))?;
    write_value_to(out, value, options)
}

/// Encodes `value` into any sink.
pub(crate) fn write_value_to(
    mut out: impl Out,
    value: &Value,
    options: &EncodeOptions,
) -> Result<()> {
    // `run` pauses after a bounded number of tasks; go on to the end.
    let mut encoding = Encoding::new(value, options);
    while !encoding.run(&mut out, |_| false)? {}
    Ok(())
}

/// Checks that `value` encodes, returning its size.
#[cfg_attr(not(feature = "std"), allow(dead_code))]
pub(crate) fn check(value: &Value, options: &EncodeOptions) -> Result<usize> {
    let mut size = crate::write::Count(0);
    write_value_to(&mut size, value, options)?;
    Ok(size.0)
}

/// Checks that `value` encodes in at most `limit` bytes, returning its
/// size; stops as soon as it passes the limit.
#[cfg(feature = "tokio-util")]
pub(crate) fn check_within(value: &Value, options: &EncodeOptions, limit: usize) -> Result<usize> {
    let mut size = crate::write::CountWithin { n: 0, limit };
    write_value_to(&mut size, value, options)?;
    Ok(size.n)
}

/// A resumable encoding of one AMF 0 value (with the AMF 3 context of its
/// AVM+ values).
pub(crate) struct Encoding<'a> {
    amf3: amf3::Encoder<'a>,
    objects: u32,
    tasks: Vec<Task<'a>>,
}

impl<'a> Encoding<'a> {
    pub(crate) fn new(value: &'a Value, options: &EncodeOptions) -> Self {
        Encoding {
            amf3: amf3::Encoder::new(*options),
            objects: 0,
            tasks: vec![Task::Value(value)],
        }
    }

    /// Runs tasks until the value is written (`true`) or `full(out)` says
    /// to stop (`false`; call again to continue). Each task writes a
    /// bounded amount.
    pub(crate) fn run<O: Out>(&mut self, out: &mut O, full: impl Fn(&O) -> bool) -> Result<bool> {
        let mut children: Vec<Task<'a>> = Vec::new();
        let mut a3_children: Vec<amf3::Task<'a>> = Vec::new();
        let mut n = 0;
        while let Some(task) = self.tasks.pop() {
            n += 1;
            match task {
                Task::A3(t) => {
                    self.amf3.step(out, t, &mut a3_children)?;
                    self.tasks.extend(a3_children.drain(..).rev().map(Task::A3));
                }
                task => {
                    self.step(out, task, &mut children)?;
                    self.tasks.extend(children.drain(..).rev());
                }
            }
            // Paused after a bounded number of tasks too.
            if full(out) || n >= amf3::encode::TASKS_PER_RUN {
                return Ok(self.tasks.is_empty());
            }
        }
        Ok(true)
    }

    fn step(
        &mut self,
        out: &mut impl Out,
        task: Task<'a>,
        children: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        let v = match task {
            Task::Key(k) => {
                let len = u16::try_from(k.len())
                    .map_err(|_| Error::unencodable("property name longer than 65535 bytes"))?;
                out.put(&len.to_be_bytes())?;
                children.push(Task::Raw(k.as_bytes()));
                return Ok(());
            }
            Task::End => return out.put(&[0x00, 0x00, 0x09]),
            Task::Raw(b) => {
                let (now, rest) = b.split_at(b.len().min(amf3::PIECE));
                out.put(now)?;
                if !rest.is_empty() {
                    children.push(Task::Raw(rest));
                }
                return Ok(());
            }
            Task::A3(_) => return Ok(()),
            Task::Values(values) => {
                if let Some((first, rest)) = values.split_first() {
                    children.push(Task::Value(first));
                    children.push(Task::Values(rest));
                }
                return Ok(());
            }
            Task::Props(props) => {
                if let Some(((k, v), rest)) = props.split_first() {
                    children.push(Task::Key(k));
                    children.push(Task::Value(v));
                    children.push(Task::Props(rest));
                }
                return Ok(());
            }
            Task::Value(v) => v,
        };
        match v {
            Value::Number(n) => {
                out.byte(0x00)?;
                out.put(&n.to_be_bytes())?;
            }
            Value::Boolean(b) => out.put(&[0x01, u8::from(*b)])?,
            Value::String(s) if s.len() <= 0xFFFF => {
                out.byte(0x02)?;
                out.put(&(s.len() as u16).to_be_bytes())?;
                children.push(Task::Raw(s.as_bytes()));
            }
            Value::String(s) | Value::LongString(s) => {
                let len = u32::try_from(s.len())
                    .map_err(|_| Error::unencodable("string longer than 2^32 - 1 bytes"))?;
                out.byte(0x0C)?;
                out.put(&len.to_be_bytes())?;
                children.push(Task::Raw(s.as_bytes()));
            }
            Value::XmlDocument(s) => {
                let len = u32::try_from(s.len())
                    .map_err(|_| Error::unencodable("XML document longer than 2^32 - 1 bytes"))?;
                out.byte(0x0F)?;
                out.put(&len.to_be_bytes())?;
                children.push(Task::Raw(s.as_bytes()));
            }
            Value::Object(o) => {
                match &o.class_name {
                    None => out.byte(0x03)?,
                    Some(c) => {
                        out.byte(0x10)?;
                        write_utf8(out, c, "class name longer than 65535 bytes")?;
                    }
                }
                self.objects = self.objects.saturating_add(1);
                children.push(Task::Props(&o.properties));
                children.push(Task::End);
            }
            Value::Null => out.byte(0x05)?,
            Value::Undefined => out.byte(0x06)?,
            Value::Reference(index) => {
                if u32::from(*index) >= self.objects {
                    return Err(Error::new(ErrorKind::InvalidReference {
                        table: TableKind::Amf0Object,
                        index: (*index).into(),
                    }));
                }
                out.byte(0x07)?;
                out.put(&index.to_be_bytes())?;
            }
            Value::EcmaArray(a) => {
                out.byte(0x08)?;
                out.put(&a.count.to_be_bytes())?;
                self.objects = self.objects.saturating_add(1);
                children.push(Task::Props(&a.properties));
                children.push(Task::End);
            }
            Value::StrictArray(a) => {
                let count = u32::try_from(a.values.len())
                    .map_err(|_| Error::unencodable("strict array longer than 2^32 - 1"))?;
                out.byte(0x0A)?;
                out.put(&count.to_be_bytes())?;
                self.objects = self.objects.saturating_add(1);
                children.push(Task::Values(&a.values));
            }
            Value::Date(d) => {
                out.byte(0x0B)?;
                out.put(&d.millis.to_be_bytes())?;
                out.put(&d.time_zone.to_be_bytes())?;
            }
            Value::Unsupported => out.byte(0x0D)?,
            Value::AvmPlus(v) => {
                out.byte(0x11)?;
                children.push(Task::A3(amf3::Task::Value(v)));
            }
        }
        Ok(())
    }
}

/// A unit of AMF 0 encoding work.
pub(crate) enum Task<'a> {
    Value(&'a Value),
    /// A property name.
    Key(&'a str),
    /// `UTF-8-empty object-end-marker` (AMF 0 §2.11).
    End,
    Raw(&'a [u8]),
    /// AMF 3 work after an AVM+ marker.
    A3(amf3::Task<'a>),
    /// The rest of a container's children, one at a time.
    Values(&'a [Value]),
    Props(&'a [(String, Value)]),
}

/// `UTF-8` with a U16 length (AMF 0 §1.3.1).
pub(crate) fn write_utf8(
    out: &mut (impl Out + ?Sized),
    s: &str,
    reason: &'static str,
) -> Result<()> {
    let len = u16::try_from(s.len()).map_err(|_| Error::unencodable(reason))?;
    out.put(&len.to_be_bytes())?;
    out.put(s.as_bytes())
}

/// `UTF-8-long` with a U32 length (AMF 0 §1.3.1).
#[cfg(feature = "serde")]
pub(crate) fn write_long(
    out: &mut (impl Out + ?Sized),
    s: &str,
    reason: &'static str,
) -> Result<()> {
    let len = u32::try_from(s.len()).map_err(|_| Error::unencodable(reason))?;
    out.put(&len.to_be_bytes())?;
    out.put(s.as_bytes())
}
