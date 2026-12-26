//! Flat storage for the oracle JSON tree. Child links are indices, so rendering
//! and dropping a deep procedural block do not use the call stack.

use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum J {
    Omit,
    Null,
    Bool(bool),
    Int(i64),
    String(String),
    Node(usize),
}

impl From<i64> for J {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<usize> for J {
    fn from(value: usize) -> Self {
        // Node and datum counts are bounded by the maximum input size.
        Self::Int(value as i64)
    }
}

impl From<bool> for J {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<&str> for J {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}

impl From<String> for J {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

pub(super) fn nz(value: i64) -> J {
    if value == 0 {
        J::Omit
    } else {
        value.into()
    }
}

pub(super) fn yes(value: bool) -> J {
    if value {
        value.into()
    } else {
        J::Omit
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    Object {
        tag: Option<&'static str>,
        fields: Vec<(&'static str, J)>,
    },
    Array(Vec<J>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Arena(Vec<Node>);

impl Arena {
    fn push(&mut self, node: Node) -> J {
        let id = self.0.len();
        self.0.push(node);
        J::Node(id)
    }

    pub(super) fn node(
        &mut self,
        tag: &'static str,
        fields: impl IntoIterator<Item = (&'static str, J)>,
    ) -> J {
        self.object(Some(tag), fields)
    }

    pub(super) fn object(
        &mut self,
        tag: Option<&'static str>,
        fields: impl IntoIterator<Item = (&'static str, J)>,
    ) -> J {
        self.push(Node::Object {
            tag,
            fields: fields
                .into_iter()
                .filter(|(_, value)| *value != J::Omit)
                .collect(),
        })
    }

    pub(super) fn array(&mut self, values: Vec<J>) -> J {
        self.push(Node::Array(values))
    }

    pub(super) fn list(&mut self, values: Vec<J>) -> J {
        if values.is_empty() {
            J::Omit
        } else {
            self.array(values)
        }
    }

    pub(super) fn has_tag(&self, value: &J, tag: &str) -> bool {
        if let J::Node(id) = value {
            matches!(self.0.get(*id), Some(Node::Object { tag: Some(found), .. }) if *found == tag)
        } else {
            false
        }
    }

    pub(super) fn render(&self, root: &J, out: &mut String) {
        enum WriteNext<'a> {
            Value(&'a J),
            Key(&'static str),
            Punctuation(char),
        }

        let mut pending = vec![WriteNext::Value(root)];
        while let Some(next) = pending.pop() {
            let id = match next {
                WriteNext::Key(key) => {
                    quoted(key, out);
                    out.push(':');
                    continue;
                }
                WriteNext::Punctuation(ch) => {
                    out.push(ch);
                    continue;
                }
                WriteNext::Value(value) => match value {
                    J::Node(id) => *id,
                    J::String(text) => {
                        quoted(text, out);
                        continue;
                    }
                    J::Int(number) => {
                        let _ = write!(out, "{number}");
                        continue;
                    }
                    J::Bool(boolean) => {
                        out.push_str(if *boolean { "true" } else { "false" });
                        continue;
                    }
                    J::Omit | J::Null => {
                        out.push_str("null");
                        continue;
                    }
                },
            };

            match self.0.get(id) {
                Some(Node::Array(values)) => {
                    out.push('[');
                    pending.push(WriteNext::Punctuation(']'));
                    for (index, value) in values.iter().enumerate().rev() {
                        pending.push(WriteNext::Value(value));
                        if index != 0 {
                            pending.push(WriteNext::Punctuation(','));
                        }
                    }
                }
                Some(Node::Object { tag, fields }) => {
                    out.push('{');
                    if let Some(tag) = tag {
                        quoted(tag, out);
                        out.push_str(":{");
                        pending.push(WriteNext::Punctuation('}'));
                    }
                    pending.push(WriteNext::Punctuation('}'));
                    for (index, (key, value)) in fields.iter().enumerate().rev() {
                        pending.push(WriteNext::Value(value));
                        pending.push(WriteNext::Key(key));
                        if index != 0 {
                            pending.push(WriteNext::Punctuation(','));
                        }
                    }
                }
                None => out.push_str("null"),
            }
        }
    }
}

fn quoted(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\u{0000}'..='\u{001f}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(ch));
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
}
