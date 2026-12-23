//! Parser for the proto3 constructs in the complete, pinned pg_query.proto.
//! Retain messages, oneofs, field tags and JSON names for the M2 emitter.

use std::collections::BTreeSet;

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
