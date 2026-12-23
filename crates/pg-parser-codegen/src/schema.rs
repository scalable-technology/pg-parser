//! Parser for the proto3 constructs in the complete, pinned pg_query.proto.
//! Retain messages, oneofs, field tags and JSON names, and the message graph
//! that decides where the emitter boxes a field.

use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Default)]
pub struct Schema {
    pub messages: Vec<Message>,
    pub enums: Vec<Enumeration>,
}

#[derive(Debug)]
pub struct Message {
    pub name: String,
    pub fields: Vec<Field>,
    pub oneofs: Vec<Oneof>,
}

#[derive(Debug)]
pub struct Oneof {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Debug)]
pub struct Field {
    pub name: String,
    pub type_name: String,
    pub number: i32,
    pub repeated: bool,
    pub json_name: Option<String>,
}

#[derive(Debug)]
pub struct Enumeration {
    pub name: String,
    pub values: Vec<EnumValue>,
}

#[derive(Debug)]
pub struct EnumValue {
    pub name: String,
    pub number: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Word,
    Number,
    Quoted,
    Symbol,
}

#[derive(Debug)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    offset: usize,
}

fn lex(source: &str) -> Result<Vec<Token<'_>>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let kind = match bytes[pos] {
            byte if byte.is_ascii_whitespace() => {
                pos += 1;
                continue;
            }
            b'/' if bytes.get(pos + 1) == Some(&b'/') => {
                pos += 2;
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            b'/' if bytes.get(pos + 1) == Some(&b'*') => {
                let end = source[pos + 2..]
                    .find("*/")
                    .ok_or_else(|| format!("unterminated block comment at byte {pos}"))?;
                pos += end + 4;
                continue;
            }
            b'"' => {
                pos += 1;
                while pos < bytes.len() && bytes[pos] != b'"' {
                    if bytes[pos] == b'\\' {
                        return Err(format!("unsupported escaped proto string at byte {pos}"));
                    }
                    pos += 1;
                }
                if pos == bytes.len() {
                    return Err(format!("unterminated proto string at byte {start}"));
                }
                pos += 1;
                Kind::Quoted
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' => {
                pos += 1;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                Kind::Word
            }
            byte if byte.is_ascii_digit() || byte == b'-' => {
                pos += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                Kind::Number
            }
            b'{' | b'}' | b'[' | b']' | b'=' | b';' | b',' | b'.' => {
                pos += 1;
                Kind::Symbol
            }
            _ => return Err(format!("unsupported proto character at byte {pos}")),
        };
        tokens.push(Token {
            kind,
            text: &source[start..pos],
            offset: start,
        });
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self, text: &str) -> bool {
        self.tokens.get(self.pos).is_some_and(|t| t.text == text)
    }

    fn error(&self, expected: &str) -> String {
        match self.tokens.get(self.pos) {
            Some(token) => format!(
                "expected {expected}, found {:?} at byte {} (unsupported or malformed proto construct)",
                token.text, token.offset
            ),
            None => format!("expected {expected}, found end of proto"),
        }
    }

    fn expect(&mut self, text: &str) -> Result<()> {
        if !self.peek(text) {
            return Err(self.error(text));
        }
        self.pos += 1;
        Ok(())
    }

    fn take(&mut self, kind: Kind) -> Result<&'a str> {
        let token = self
            .tokens
            .get(self.pos)
            .filter(|token| token.kind == kind)
            .ok_or_else(|| self.error(&format!("{kind:?}")))?;
        self.pos += 1;
        Ok(token.text)
    }

    fn word(&mut self) -> Result<String> {
        Ok(self.take(Kind::Word)?.to_owned())
    }

    fn quoted(&mut self) -> Result<String> {
        let text = self.take(Kind::Quoted)?;
        Ok(text[1..text.len() - 1].to_owned())
    }

    fn number(&mut self) -> Result<i32> {
        let text = self.take(Kind::Number)?;
        text.parse().map_err(|_| format!("invalid i32: {text}"))
    }

    fn field(&mut self, in_oneof: bool) -> Result<Field> {
        let repeated = self.peek("repeated");
        if repeated {
            self.pos += 1;
            if in_oneof {
                return Err(self.error("a non-repeated oneof field"));
            }
        }
        let type_name = self.word()?;
        let name = self.word()?;
        self.expect("=")?;
        let number = self.number()?;
        let json_name = if self.peek("[") {
            self.pos += 1;
            self.expect("json_name")?;
            self.expect("=")?;
            let name = self.quoted()?;
            self.expect("]")?;
            Some(name)
        } else {
            None
        };
        self.expect(";")?;
        Ok(Field {
            name,
            type_name,
            number,
            repeated,
            json_name,
        })
    }

    fn message(&mut self) -> Result<Message> {
        self.expect("message")?;
        let name = self.word()?;
        self.expect("{")?;
        let mut message = Message {
            name,
            fields: Vec::new(),
            oneofs: Vec::new(),
        };
        while !self.peek("}") {
            if self.peek("oneof") {
                self.pos += 1;
                let name = self.word()?;
                self.expect("{")?;
                let mut fields = Vec::new();
                while !self.peek("}") {
                    fields.push(self.field(true)?);
                }
                self.expect("}")?;
                message.oneofs.push(Oneof { name, fields });
            } else {
                message.fields.push(self.field(false)?);
            }
        }
        self.expect("}")?;
        Ok(message)
    }

    fn enumeration(&mut self) -> Result<Enumeration> {
        self.expect("enum")?;
        let name = self.word()?;
        self.expect("{")?;
        let mut values = Vec::new();
        while !self.peek("}") {
            let name = self.word()?;
            self.expect("=")?;
            let number = self.number()?;
            self.expect(";")?;
            values.push(EnumValue { name, number });
        }
        self.expect("}")?;
        Ok(Enumeration { name, values })
    }
}

impl Schema {
    pub fn parse(source: &str) -> Result<Self> {
        let mut parser = Parser {
            tokens: lex(source)?,
            pos: 0,
        };
        parser.expect("syntax")?;
        parser.expect("=")?;
        if parser.quoted()? != "proto3" {
            return Err("only proto3 is supported".to_owned());
        }
        parser.expect(";")?;
        parser.expect("package")?;
        parser.expect("pg_query")?;
        parser.expect(";")?;
        let mut schema = Self::default();
        while parser.pos < parser.tokens.len() {
            if parser.peek("message") {
                schema.messages.push(parser.message()?);
            } else if parser.peek("enum") {
                schema.enums.push(parser.enumeration()?);
            } else {
                return Err(parser.error("message or enum"));
            }
        }
        schema.validate()?;
        Ok(schema)
    }

    fn validate(&self) -> Result<()> {
        let mut types = BTreeSet::new();
        for name in self
            .messages
            .iter()
            .map(|m| &m.name)
            .chain(self.enums.iter().map(|e| &e.name))
        {
            if !types.insert(name.as_str()) {
                return Err(format!("duplicate type {name}"));
            }
        }
        for message in &self.messages {
            let mut names = BTreeSet::new();
            let mut tags = BTreeSet::new();
            for oneof in &message.oneofs {
                if !names.insert(oneof.name.as_str()) {
                    return Err(format!("duplicate oneof {}.{}", message.name, oneof.name));
                }
            }
            for field in message
                .fields
                .iter()
                .chain(message.oneofs.iter().flat_map(|o| &o.fields))
            {
                if !names.insert(&field.name) || !tags.insert(field.number) {
                    return Err(format!(
                        "duplicate field or tag {}.{}",
                        message.name, field.name
                    ));
                }
                if field.number <= 0
                    || field.number > 536_870_911
                    || (19000..=19999).contains(&field.number)
                {
                    return Err(format!(
                        "invalid field tag {}.{}: {}",
                        message.name, field.name, field.number
                    ));
                }
                if !types.contains(field.type_name.as_str())
                    && !matches!(
                        field.type_name.as_str(),
                        "double"
                            | "float"
                            | "int32"
                            | "int64"
                            | "uint32"
                            | "uint64"
                            | "sint32"
                            | "sint64"
                            | "fixed32"
                            | "fixed64"
                            | "sfixed32"
                            | "sfixed64"
                            | "bool"
                            | "string"
                            | "bytes"
                    )
                {
                    return Err(format!(
                        "unknown field type {}.{}: {}",
                        message.name, field.name, field.type_name
                    ));
                }
            }
        }
        for enumeration in &self.enums {
            if enumeration.values.first().map(|v| v.number) != Some(0) {
                return Err(format!("enum {} must start with zero", enumeration.name));
            }
            let mut names = BTreeSet::new();
            let mut numbers = BTreeSet::new();
            for value in &enumeration.values {
                if !names.insert(&value.name) || !numbers.insert(value.number) {
                    return Err(format!(
                        "duplicate enum value or unsupported alias {}.{}",
                        enumeration.name, value.name
                    ));
                }
            }
        }
        Ok(())
    }
}

/// prost-build 0.13's `MessageGraph`: one edge from a message to the type of
/// each of its non-repeated message fields, oneof members included. Repeated
/// fields are not edges, because a `Vec` already gives the type a finite size.
pub struct MessageGraph<'a> {
    edges: BTreeMap<&'a str, Vec<&'a str>>,
}

impl<'a> MessageGraph<'a> {
    pub fn new(schema: &'a Schema) -> Self {
        let messages: BTreeSet<_> = schema.messages.iter().map(|m| m.name.as_str()).collect();
        let edges = schema
            .messages
            .iter()
            .map(|message| {
                let targets = message
                    .fields
                    .iter()
                    .chain(message.oneofs.iter().flat_map(|o| &o.fields))
                    .filter(|f| !f.repeated && messages.contains(f.type_name.as_str()))
                    .map(|f| f.type_name.as_str())
                    .collect();
                (message.name.as_str(), targets)
            })
            .collect();
        Self { edges }
    }

    /// Whether message `outer` reaches message `inner` (petgraph's
    /// `has_path_connecting`, so a message always reaches itself). prost boxes
    /// a non-repeated field of type `outer` in `inner` exactly when this holds.
    pub fn is_nested(&self, outer: &str, inner: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![outer];
        while let Some(name) = stack.pop() {
            if name == inner {
                return true;
            }
            if seen.insert(name) {
                stack.extend(self.edges.get(name).into_iter().flatten().copied());
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_whole_pinned_schema() {
        let schema = Schema::parse(include_str!(
            "../../../third_party/libpg_query/pg_query.proto"
        ))
        .unwrap();
        assert_eq!(schema.messages.len(), 272);
        assert_eq!(schema.enums.len(), 71);
        let node = schema.messages.iter().find(|m| m.name == "Node").unwrap();
        assert_eq!(node.oneofs[0].name, "node");
        assert_eq!(node.oneofs[0].fields.len(), 268);
        assert_eq!(node.oneofs[0].fields[0].json_name.as_deref(), Some("Alias"));
        assert_eq!(node.oneofs[0].fields.last().unwrap().number, 268);
        let token = schema
            .messages
            .iter()
            .find(|m| m.name == "ScanToken")
            .unwrap();
        assert_eq!(
            token.fields.iter().map(|f| f.number).collect::<Vec<_>>(),
            [1, 2, 4, 5]
        );
    }

    /// FIPS 180-4 SHA-256, test-only: pins the schema file without adding a
    /// dependency. Checked against the standard "abc" vector below.
    fn sha256(data: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut message = data.to_vec();
        message.push(0x80);
        while message.len() % 64 != 56 {
            message.push(0);
        }
        message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
        for block in message.chunks(64) {
            let mut w = [0u32; 64];
            for (i, word) in block.chunks(4).enumerate() {
                w[i] = u32::from_be_bytes(word.try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (state, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *state = state.wrapping_add(value);
            }
        }
        h.iter().map(|word| format!("{word:08x}")).collect()
    }

    #[test]
    fn pins_the_schema_file_by_sha256() {
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // A new pg_query.proto must be a deliberate, reviewed bump of this pin.
        assert_eq!(
            sha256(include_bytes!(
                "../../../third_party/libpg_query/pg_query.proto"
            )),
            "f8382251fd044d5e9465a4bdb26728f06f70e8ed599e1486b394b84596c8557d"
        );
    }

    #[test]
    fn rejects_unknown_constructs_instead_of_skipping() {
        let prefix = "syntax = \"proto3\"; package pg_query; ";
        for body in [
            "option foo = true;",
            "message M { optional int32 x = 1; }",
            "message M { int32 x = 1 [deprecated=true]; }",
            "message M {",
            "enum E { ZERO = 0;",
            "message M { Missing x = 1; }",
            "enum E { ZERO = 0; OTHER = 0; }",
        ] {
            assert!(Schema::parse(&format!("{prefix}{body}")).is_err(), "{body}");
        }
    }

    #[test]
    fn handles_comments_and_reports_unterminated_input() {
        let schema = Schema::parse("/* preamble */ syntax = \"proto3\"; // line\n package pg_query; message M { int32 x = 1 [json_name=\"X\"]; }").unwrap();
        assert_eq!(schema.messages[0].fields[0].json_name.as_deref(), Some("X"));
        assert!(lex("/* missing end").is_err());
        assert!(lex("\"missing end").is_err());
    }
}
