//! The `Value` decoder: one pass over the input, no recursion (nesting
//! lives in an explicit stack), linear time apart from the `O(log n)` map
//! insertions.
//!
//! Grammar: the Rison specification's grammar (values, `!t` `!f` `!n`,
//! ids, `'…'` strings with `!` escapes, numbers, `(…)` objects, `!(…)`
//! arrays), plus O-Rison and A-Rison from its "Variations" section.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::read::Scanner;
use crate::{Array, DecodeOptions, Error, ErrorKind, Expected, Form, Map, Value};

enum Frame {
    Array {
        items: Vec<Value>,
        implied: bool,
    },
    Object {
        members: BTreeMap<String, Value>,
        key: Option<String>,
        implied: bool,
    },
}

#[derive(Clone, Copy)]
enum State {
    /// A value must start here.
    Value,
    /// Just after `(`: a key or `)`.
    ObjectStart,
    /// After `,` in an object: a key.
    Key,
    /// After a member: `,` or `)`.
    AfterMember,
    /// Just after `!(`: a value or `)`.
    ArrayStart,
    /// After an element: `,` or `)`.
    AfterElement,
}

fn check_depth(stack: &[Frame], max_depth: usize, position: usize) -> Result<(), Error> {
    if stack.len() >= max_depth {
        Err(Error::at(
            ErrorKind::DepthLimitExceeded { limit: max_depth },
            position,
        ))
    } else {
        Ok(())
    }
}

fn close(frame: Frame) -> Value {
    match frame {
        Frame::Array { items, .. } => Value::Array(Array::from(items)),
        Frame::Object { members, .. } => Value::Object(Map::from(members)),
    }
}

fn top_implied(stack: &[Frame]) -> bool {
    match stack.last() {
        Some(Frame::Array { implied, .. } | Frame::Object { implied, .. }) => *implied,
        None => false,
    }
}

pub(crate) fn decode(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    decode_inner(text, opts).map_err(|e| e.locate(text))
}

fn decode_inner(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    let mut p = Scanner::new(text);
    let mut stack: Vec<Frame> = Vec::new();
    let mut state = match opts.form {
        Form::Rison => State::Value,
        Form::ORison | Form::ARison => {
            check_depth(&stack, opts.max_depth, 0)?;
            if opts.form == Form::ORison {
                stack.push(Frame::Object {
                    members: BTreeMap::new(),
                    key: None,
                    implied: true,
                });
                State::ObjectStart
            } else {
                stack.push(Frame::Array {
                    items: Vec::new(),
                    implied: true,
                });
                State::ArrayStart
            }
        }
    };

    loop {
        // Each arm either changes state and continues, or produces a
        // complete value in `done`.
        let done: Value = match state {
            State::Value => {
                let start = p.pos;
                let Some(b) = p.peek() else {
                    return Err(p.end(Expected::Value));
                };
                match b {
                    b'(' => {
                        check_depth(&stack, opts.max_depth, start)?;
                        p.pos += 1;
                        stack.push(Frame::Object {
                            members: BTreeMap::new(),
                            key: None,
                            implied: false,
                        });
                        state = State::ObjectStart;
                        continue;
                    }
                    b'!' => match p.peek_at(1) {
                        None => {
                            p.pos += 1;
                            return Err(p.end(Expected::Literal));
                        }
                        Some(b'(') => {
                            check_depth(&stack, opts.max_depth, start)?;
                            p.pos += 2;
                            stack.push(Frame::Array {
                                items: Vec::new(),
                                implied: false,
                            });
                            state = State::ArrayStart;
                            continue;
                        }
                        Some(b't') => {
                            p.pos += 2;
                            Value::Bool(true)
                        }
                        Some(b'f') => {
                            p.pos += 2;
                            Value::Bool(false)
                        }
                        Some(b'n') => {
                            p.pos += 2;
                            Value::Null
                        }
                        Some(_) => {
                            return Err(p.err(
                                ErrorKind::UnknownLiteral {
                                    found: p.char_at(start + 1),
                                },
                                start,
                            ));
                        }
                    },
                    b'\'' => Value::String(p.string()?.into_owned()),
                    b'-' | b'0'..=b'9' => Value::Number(p.number()?),
                    _ if p.idstart_here() => Value::String(String::from(p.id())),
                    _ => return Err(p.unexpected(Expected::Value)),
                }
            }
            State::ObjectStart | State::ArrayStart => {
                let implied = top_implied(&stack);
                let closes = if implied {
                    p.at_end()
                } else {
                    p.peek() == Some(b')')
                };
                if closes {
                    if !implied {
                        p.pos += 1;
                    }
                    match stack.pop() {
                        Some(frame) => close(frame),
                        None => return Err(p.unexpected(Expected::Value)),
                    }
                } else {
                    state = if matches!(state, State::ObjectStart) {
                        State::Key
                    } else {
                        State::Value
                    };
                    continue;
                }
            }
            State::Key => {
                let k = p.key()?.into_owned();
                if !p.eat(b':') {
                    return Err(p.unexpected(Expected::Colon));
                }
                if let Some(Frame::Object { key, .. }) = stack.last_mut() {
                    *key = Some(k);
                }
                state = State::Value;
                continue;
            }
            State::AfterMember | State::AfterElement => {
                let implied = top_implied(&stack);
                let expected = if matches!(state, State::AfterMember) {
                    Expected::CommaOrObjectEnd
                } else {
                    Expected::CommaOrArrayEnd
                };
                match p.peek() {
                    Some(b',') => {
                        p.pos += 1;
                        state = if matches!(state, State::AfterMember) {
                            State::Key
                        } else {
                            State::Value
                        };
                        continue;
                    }
                    Some(b')') if !implied => {
                        p.pos += 1;
                        match stack.pop() {
                            Some(frame) => close(frame),
                            None => return Err(p.unexpected(expected)),
                        }
                    }
                    None if implied => match stack.pop() {
                        Some(frame) => close(frame),
                        None => return Err(p.unexpected(expected)),
                    },
                    _ => return Err(p.unexpected(expected)),
                }
            }
        };

        // A value is complete: hand it to the enclosing container.
        match stack.last_mut() {
            None => {
                if !p.at_end() {
                    return Err(p.err(ErrorKind::TrailingCharacters, p.pos));
                }
                return Ok(done);
            }
            Some(Frame::Array { items, .. }) => {
                items.push(done);
                state = State::AfterElement;
            }
            Some(Frame::Object { members, key, .. }) => {
                // The key was read (state Key) before the value. A repeated
                // key keeps the last value.
                members.insert(key.take().unwrap_or_default(), done);
                state = State::AfterMember;
            }
        }
    }
}
