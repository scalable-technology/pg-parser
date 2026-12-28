//! SQL envelopes for the pinned libpg_query PL/pgSQL compiler.

use crate::{Error, Result};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Routine {
    /// The outermost block label: the first name of a function, or
    /// `inline_code_block` for DO.
    pub name: Option<String>,
    /// A DO body, which PostgreSQL's own `plpgsql_compile_inline`
    /// compiles; libpg_query compiles a function with its own copy.
    pub inline: bool,
    pub body: Option<String>,
    pub body_offset: usize,
    pub params: Vec<Parameter>,
    pub is_trigger: bool,
    pub set_returning: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Parameter {
    pub name: Option<String>,
    pub type_name: String,
    pub is_record: bool,
    pub output: bool,
}

// Decoded values stay with their token, including after consuming UESCAPE.
struct Atom {
    token: crate::lexer::Token,
    value: Option<String>,
}

fn syntax(offset: usize) -> Error {
    Error::Syntax {
        message: "invalid routine envelope".into(),
        offset,
    }
}

fn plain_string(sql: &str, t: &crate::lexer::Token) -> Result<String> {
    use crate::values::{escapes, strings};
    match t.kind {
        K::StringLiteral => strings::string_literal(t.text(sql), t.span.start),
        K::EscapeStringLiteral => escapes::escape_string(t.text(sql), t.span.start),
        K::DollarQuotedString => strings::dollar_quoted_string(t.text(sql), t.span.start),
        _ => Err(syntax(t.span.start)),
    }
}

use crate::lexer::TokenKind as K;
use crate::protobuf::{node::Node as N, KeywordKind as Q, TypeName};

fn atoms(sql: &str) -> Result<Vec<Atom>> {
    let mut core = crate::lexer::tokenize_with_comments(sql)?;
    crate::lookahead::apply(&mut core);
    let mut out = Vec::with_capacity(core.len());
    let mut at = 0;
    while let Some(t) = core.get(at) {
        let mut next = at + 1;
        let value = match t.kind {
            K::SqlComment | K::CComment => {
                at = next;
                continue;
            }
            K::UnicodeQuotedIdent | K::UnicodeStringLiteral => {
                let escape = crate::lookahead::unicode_escape(&core, at, |t| plain_string(sql, t))?;
                next += escape.consumed;
                Some(if t.kind == K::UnicodeQuotedIdent {
                    crate::values::unicode::uident(t.text(sql), escape.escape, t.span.start)?
                } else {
                    crate::values::unicode::usconst(t.text(sql), escape.escape, t.span.start)?
                })
            }
            K::QuotedIdent => Some(crate::values::ident::quoted_ident(
                t.text(sql),
                t.span.start,
            )?),
            K::Ident | K::Keyword { .. } => Some(crate::values::ident::ident(t.text(sql))),
            K::StringLiteral | K::EscapeStringLiteral | K::DollarQuotedString => {
                Some(plain_string(sql, t)?)
            }
            _ => None,
        };
        let mut token = t.clone();
        if next > at + 1 {
            token.span.end = core.get(next - 1).map_or(token.span.end, |t| t.span.end);
        }
        out.push(Atom { token, value });
        at = next;
    }
    Ok(out)
}

fn keyword(a: Option<&Atom>, word: &str) -> bool {
    a.is_some_and(|a| matches!(a.token.kind, K::Keyword { .. }) && a.value.as_deref() == Some(word))
}
fn is_string(a: &Atom) -> bool {
    matches!(
        a.token.kind,
        K::StringLiteral | K::EscapeStringLiteral | K::DollarQuotedString | K::UnicodeStringLiteral
    )
}
fn name(a: &Atom, class: u8) -> bool {
    match a.token.kind {
        K::Ident | K::QuotedIdent | K::UnicodeQuotedIdent => true,
        K::Keyword {
            token:
                crate::protobuf::Token::FormatLa
                | crate::protobuf::Token::NotLa
                | crate::protobuf::Token::NullsLa
                | crate::protobuf::Token::WithLa
                | crate::protobuf::Token::WithoutLa,
            ..
        } => false,
        K::Keyword { kind, .. } => match class {
            0 => matches!(kind, Q::UnreservedKeyword | Q::TypeFuncNameKeyword),
            1 => matches!(kind, Q::UnreservedKeyword | Q::ColNameKeyword),
            2 => kind != Q::ReservedKeyword,
            _ => true,
        },
        _ => false,
    }
}

struct Cursor<'a> {
    sql: &'a str,
    t: &'a [Atom],
    pos: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> Option<&Atom> {
        self.t.get(self.pos)
    }
    fn err(&self) -> Error {
        syntax(self.peek().map_or(self.sql.len(), |a| a.token.span.start))
    }
    fn eat(&mut self, word: &str) -> bool {
        if keyword(self.peek(), word) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, word: &str) -> Result<()> {
        if self.eat(word) {
            Ok(())
        } else {
            Err(self.err())
        }
    }
    fn punct(&mut self, kind: K) -> bool {
        if self.peek().is_some_and(|a| a.token.kind == kind) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn value(&mut self, class: u8, string: bool) -> Result<String> {
        let a = self.peek().ok_or_else(|| self.err())?;
        if !(name(a, class) || string && is_string(a)) {
            return Err(self.err());
        }
        let value = a.value.clone().ok_or_else(|| self.err())?;
        self.pos += 1;
        Ok(value)
    }
    fn source(&self, start: usize, end: usize) -> Result<&str> {
        let first = self.t.get(start).ok_or_else(|| self.err())?;
        let last = end
            .checked_sub(1)
            .and_then(|i| self.t.get(i))
            .ok_or_else(|| self.err())?;
        self.sql
            .get(first.token.span.start..last.token.span.end)
            .ok_or_else(|| self.err())
    }
    fn string(&mut self) -> Result<(String, usize)> {
        let a = self
            .peek()
            .filter(|a| is_string(a))
            .ok_or_else(|| self.err())?;
        let value = a.value.clone().ok_or_else(|| self.err())?;
        let text = a.token.text(self.sql);
        let prefix = match a.token.kind {
            K::DollarQuotedString => text
                .get(1..)
                .and_then(|s| s.find('$'))
                .map(|i| i + 2)
                .unwrap_or(0),
            K::EscapeStringLiteral => 2,
            K::UnicodeStringLiteral => 3,
            _ => 1,
        };
        let offset = a.token.span.start + prefix;
        self.pos += 1;
        Ok((value, offset))
    }
    // All callers scan disjoint ranges, with at most two type parses per parameter.
    fn boundary(&self, start: usize, stop: impl Fn(&Atom) -> bool) -> usize {
        let mut depth = 0usize;
        let mut end = start;
        while let Some(a) = self.t.get(end) {
            if depth == 0 && stop(a) {
                break;
            }
            match a.token.kind {
                K::LParen | K::LBracket => depth += 1,
                K::RParen | K::RBracket => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            end += 1;
        }
        end
    }
    fn mode(&mut self) -> Option<bool> {
        if self.eat("inout") || self.eat("out") {
            Some(true)
        } else if self.eat("in") {
            Some(self.eat("out"))
        } else if self.eat("variadic") {
            Some(false)
        } else {
            None
        }
    }
    fn params(&mut self, table: bool) -> Result<(Vec<Parameter>, bool)> {
        if !self.punct(K::LParen) {
            return Err(self.err());
        }
        let mut params = Vec::new();
        if self.punct(K::RParen) {
            return if table {
                Err(self.err())
            } else {
                Ok((params, false))
            };
        }
        loop {
            let end = self.boundary(self.pos, |a| a.token.kind == K::Comma);
            let default = self.boundary(self.pos, |a| {
                a.token.kind == K::Comma
                    || keyword(Some(a), "default")
                    || a.token.kind == K::Operator && a.token.text(self.sql) == "="
            });
            let type_end = default.min(end);
            let mut output = table;
            let mut param_name = None;
            if table {
                param_name = Some(self.value(0, false)?);
            } else if let Some(mode) = self.mode() {
                output = mode;
            } else if self.t.get(self.pos).is_some_and(|a| name(a, 0)) {
                let saved = self.pos;
                self.pos += 1;
                if let Some(mode) = self.mode() {
                    output = mode;
                    param_name = self.t.get(saved).and_then(|a| a.value.clone());
                } else {
                    self.pos = saved;
                }
            }
            let ty = match read_type(self.source(self.pos, type_end)?) {
                Ok(ty) => ty,
                Err(_) if param_name.is_none() => {
                    param_name = Some(self.value(0, false)?);
                    read_type(self.source(self.pos, type_end)?)?
                }
                Err(e) => return Err(e),
            };
            let trigger = ty
                .names
                .iter()
                .any(|n| matches!(&n.node, Some(N::String(s)) if s.sval == "trigger"));
            params.push(Parameter {
                name: param_name,
                type_name: format_type(&ty)?,
                is_record: matches!(ty.names.as_slice(), [first, _]
                    if matches!(&first.node, Some(N::String(name)) if name.sval != "pg_catalog")),
                output,
            });
            if type_end < end {
                if table {
                    return Err(self.err());
                }
                expression(self.source(type_end + 1, end)?)?;
            }
            self.pos = end;
            if self.punct(K::RParen) {
                let single_trigger = params.len() == 1 && trigger;
                return Ok((params, single_trigger));
            }
            if !self.punct(K::Comma) {
                return Err(self.err());
            }
        }
    }
    fn numeric(&mut self) -> Result<()> {
        if self.peek().is_some_and(|a| {
            a.token.kind == K::Operator && matches!(a.token.text(self.sql), "+" | "-")
        }) {
            self.pos += 1;
        }
        if self
            .peek()
            .is_some_and(|a| matches!(a.token.kind, K::IntegerLiteral | K::FloatLiteral))
        {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err())
        }
    }
    fn qualified(&mut self, first: u8) -> Result<Vec<String>> {
        let mut names = vec![self.value(first, false)?];
        while self.punct(K::Dot) {
            names.push(self.value(3, false)?);
        }
        Ok(names)
    }
    fn variable(&mut self) -> Result<()> {
        self.value(1, false)?;
        while self.punct(K::Dot) {
            self.value(1, false)?;
        }
        Ok(())
    }
    fn setting(&mut self, reset: bool) -> Result<()> {
        if reset {
            if self.eat("all") {
                return Ok(());
            }
            if self.eat("time") {
                return self.need("zone");
            }
            if self.eat("session") {
                return self.need("authorization");
            }
            if self.eat("transaction") {
                self.need("isolation")?;
                return self.need("level");
            }
            self.variable()?;
            return Ok(());
        }
        // gram.y resolves a ColId followed by TO, FROM, '.' or '=' as a
        // generic setting, even if the name also starts a special form.
        if self.peek().is_some_and(|a| name(a, 1))
            && self.t.get(self.pos + 1).is_some_and(|a| {
                keyword(Some(a), "to")
                    || keyword(Some(a), "from")
                    || a.token.kind == K::Dot
                    || a.token.kind == K::Operator && a.token.text(self.sql) == "="
            })
        {
            return self.generic_setting();
        }
        if self.eat("time") {
            self.need("zone")?;
            if self.eat("local") || self.eat("default") {
                return Ok(());
            }
            if self.eat("interval") {
                let has_precision = self.punct(K::LParen);
                if has_precision {
                    if !self.peek().is_some_and(|atom| {
                        atom.token.kind == K::IntegerLiteral
                            && crate::values::numbers::integer(atom.token.text(self.sql)).is_some()
                    }) {
                        return Err(self.err());
                    }
                    self.pos += 1;
                    if !self.punct(K::RParen) {
                        return Err(self.err());
                    }
                }
                self.string()?;
                if !has_precision {
                    if self.eat("hour") {
                        if self.eat("to") {
                            self.need("minute")?;
                        }
                    } else {
                        self.eat("minute");
                    }
                }
                return Ok(());
            }
            if self.peek().is_some_and(is_string) {
                self.string()?;
                return Ok(());
            }
            return self.numeric();
        }
        if self.eat("schema") {
            self.string()?;
            return Ok(());
        }
        if self.eat("names") {
            if self.peek().is_some_and(is_string) {
                self.string()?;
            } else {
                self.eat("default");
            }
            return Ok(());
        }
        if self.eat("role") {
            self.value(2, true)?;
            return Ok(());
        }
        if self.eat("session") {
            self.need("authorization")?;
            if !self.eat("default") {
                self.value(2, true)?;
            }
            return Ok(());
        }
        if self.eat("xml") {
            self.need("option")?;
            if !self.eat("document") && !self.eat("content") {
                return Err(self.err());
            }
            return Ok(());
        }
        if self.eat("transaction") {
            self.need("snapshot")?;
            self.string()?;
            return Ok(());
        }
        self.generic_setting()
    }
    fn generic_setting(&mut self) -> Result<()> {
        self.variable()?;
        if self.eat("from") {
            return self.need("current");
        }
        if !self.eat("to") {
            if !self
                .peek()
                .is_some_and(|a| a.token.kind == K::Operator && a.token.text(self.sql) == "=")
            {
                return Err(self.err());
            }
            self.pos += 1;
        }
        if self.eat("default") {
            return Ok(());
        }
        loop {
            if self.eat("true") || self.eat("false") || self.eat("on") {
            } else if self.peek().is_some_and(|a| name(a, 2) || is_string(a)) {
                self.value(2, true)?;
            } else {
                self.numeric()?;
            }
            if !self.punct(K::Comma) {
                return Ok(());
            }
        }
    }
    fn routine(&mut self, is_do: bool) -> Result<Routine> {
        let mut r = Routine {
            name: is_do.then(|| "inline_code_block".to_owned()),
            inline: is_do,
            body: None,
            body_offset: 0,
            params: Vec::new(),
            is_trigger: false,
            set_returning: false,
        };
        if !is_do {
            self.need("create")?;
            if self.eat("or") {
                self.need("replace")?;
            }
            let procedure = self.eat("procedure");
            if !procedure {
                self.need("function")?;
            }
            let start = self.pos;
            let first = self.value(3, false)?;
            let mut dotted = false;
            while self.punct(K::Dot) {
                dotted = true;
                self.value(3, false)?;
            }
            if !self
                .t
                .get(start)
                .is_some_and(|a| name(a, if dotted { 1 } else { 0 }))
            {
                return Err(self.err());
            }
            r.name = Some(first);
            r.params = self.params(false)?.0;
            if !procedure
                && keyword(self.peek(), "returns")
                && !keyword(self.t.get(self.pos + 1), "null")
            {
                self.pos += 1;
                if self.eat("table") {
                    if r.params.iter().any(|p| p.output) {
                        return Err(self.err());
                    }
                    let (table, trigger) = self.params(true)?;
                    r.is_trigger = trigger;
                    r.params.extend(table);
                    r.set_returning = true;
                } else {
                    let start = self.pos;
                    let mut end = self.boundary(start, option);
                    while end < self.t.len()
                        && (end == start
                            || end == start + 1 && keyword(self.t.get(start), "setof")
                            || end
                                .checked_sub(1)
                                .and_then(|i| self.t.get(i))
                                .is_some_and(|a| a.token.kind == K::Dot))
                    {
                        end = self.boundary(end + 1, option);
                    }
                    let ty = read_type(self.source(start, end)?)?;
                    r.set_returning = ty.setof;
                    r.is_trigger = ty
                        .names
                        .iter()
                        .any(|n| matches!(&n.node, Some(N::String(s)) if s.sval == "trigger"));
                    self.pos = end;
                }
            }
        } else {
            self.need("do")?;
        }
        let mut language = "plpgsql".to_owned();
        let mut body = None;
        while self.peek().is_some() {
            if self.eat("language") {
                language = self.value(2, true)?;
            } else if is_do && self.peek().is_some_and(is_string) {
                body = Some(self.string()?);
            } else if !is_do && self.eat("as") {
                body = Some(self.string()?);
                if self.punct(K::Comma) {
                    body = Some(self.string()?);
                }
            } else if is_do {
                return Err(self.err());
            } else if self.eat("return") {
                // opt_routine_body follows all options, including AS. Let
                // the SQL grammar check its a_expr and end-of-statement.
                crate::parse(self.source(0, self.t.len())?)?;
                self.pos = self.t.len();
            } else if self.eat("window")
                || self.eat("strict")
                || self.eat("immutable")
                || self.eat("stable")
                || self.eat("volatile")
                || self.eat("leakproof")
            {
            } else if self.eat("not") {
                self.need("leakproof")?;
            } else if self.eat("external") {
                self.need("security")?;
                if !self.eat("definer") && !self.eat("invoker") {
                    return Err(self.err());
                }
            } else if self.eat("security") {
                if !self.eat("definer") && !self.eat("invoker") {
                    return Err(self.err());
                }
            } else if self.eat("called") {
                self.need("on")?;
                self.need("null")?;
                self.need("input")?;
            } else if self.eat("returns") {
                self.need("null")?;
                self.need("on")?;
                self.need("null")?;
                self.need("input")?;
            } else if self.eat("cost") || self.eat("rows") {
                self.numeric()?;
            } else if self.eat("parallel") {
                self.value(1, false)?;
            } else if self.eat("support") {
                self.qualified(1)?;
            } else if self.eat("set") {
                self.setting(false)?;
            } else if self.eat("reset") {
                self.setting(true)?;
            } else if self.eat("transform") {
                loop {
                    self.need("for")?;
                    self.need("type")?;
                    let start = self.pos;
                    let end = self.boundary(start, |a| a.token.kind == K::Comma || option(a));
                    read_type(self.source(start, end)?)?;
                    self.pos = end;
                    if !self.punct(K::Comma) {
                        break;
                    }
                }
            } else {
                return Err(self.err());
            }
        }
        let (text, offset) = body.ok_or_else(|| self.err())?;
        r.body_offset = offset;
        if language == "plpgsql" {
            r.body = Some(text);
        }
        Ok(r)
    }

    /// Validate RuleStmt without extracting routines from its actions.
    /// The SQL parser does not yet build RuleStmt nodes, so validate the
    /// envelope here and reuse SQL parsing for its expressions and actions.
    fn rule(&mut self) -> Result<()> {
        self.need("create")?;
        if self.eat("or") {
            self.need("replace")?;
        }
        self.need("rule")?;
        self.value(1, false)?;
        self.need("as")?;
        self.need("on")?;
        if !["select", "update", "delete", "insert"]
            .iter()
            .any(|word| self.eat(word))
        {
            return Err(self.err());
        }
        self.need("to")?;
        if self.qualified(1)?.len() > 3 {
            return Err(self.err());
        }
        if self.eat("where") {
            let start = self.pos;
            let mut end = self.boundary(start, |a| keyword(Some(a), "do"));
            // A reserved word after '.' is an attribute name, not the DO.
            while end > start && self.t.get(end - 1).is_some_and(|a| a.token.kind == K::Dot) {
                end = self.boundary(end + 1, |a| keyword(Some(a), "do"));
            }
            expression(self.source(start, end)?)?;
            self.pos = end;
        }
        self.need("do")?;
        if !self.eat("instead") {
            self.eat("also");
        }
        if self.eat("nothing") {
        } else if self.rule_action(self.pos, self.t.len()).is_ok() {
            // Includes parenthesized SELECT with an outer ORDER BY, etc.
            self.pos = self.t.len();
        } else if self.punct(K::LParen) {
            loop {
                let end = self.boundary(self.pos, |a| a.token.kind == K::Semicolon);
                if end > self.pos {
                    self.rule_action(self.pos, end)?;
                }
                self.pos = end;
                if self.punct(K::RParen) {
                    break;
                }
                if !self.punct(K::Semicolon) {
                    return Err(self.err());
                }
            }
        } else {
            self.rule_action(self.pos, self.t.len())?;
            self.pos = self.t.len();
        }
        if self.peek().is_some() {
            return Err(self.err());
        }
        Ok(())
    }

    fn rule_action(&self, start: usize, end: usize) -> Result<()> {
        if !self.t.get(start).is_some_and(|a| {
            a.token.kind == K::LParen
                || [
                    "select", "values", "table", "with", "insert", "update", "delete", "notify",
                ]
                .iter()
                .any(|word| keyword(Some(a), word))
        }) {
            return Err(self.err());
        }
        let parsed = crate::parse(self.source(start, end)?)?;
        if parsed.protobuf.stmts.len() != 1
            || !matches!(
                parsed
                    .protobuf
                    .stmts
                    .first()
                    .and_then(|s| s.stmt.as_deref())
                    .and_then(|n| n.node.as_ref()),
                Some(
                    N::SelectStmt(_)
                        | N::InsertStmt(_)
                        | N::UpdateStmt(_)
                        | N::DeleteStmt(_)
                        | N::NotifyStmt(_)
                )
            )
        {
            return Err(self.err());
        }
        Ok(())
    }
}

fn option(a: &Atom) -> bool {
    [
        "as",
        "language",
        "window",
        "strict",
        "immutable",
        "stable",
        "volatile",
        "leakproof",
        "not",
        "external",
        "security",
        "called",
        "returns",
        "cost",
        "rows",
        "parallel",
        "support",
        "set",
        "reset",
        "transform",
        "return",
        "begin",
    ]
    .iter()
    .any(|word| keyword(Some(a), word))
}

// A wrapped fragment never ends a statement: `SELECT int;` would still parse.
fn reject_semicolon(tokens: &[Atom]) -> Result<()> {
    match tokens.iter().find(|a| a.token.kind == K::Semicolon) {
        Some(a) => Err(syntax(a.token.span.start)),
        None => Ok(()),
    }
}

// Reuse the SQL grammar, checking the exact node shape so aliases, extra casts
// and statement injection cannot turn a malformed type/default into success.
fn expression(sql: &str) -> Result<crate::protobuf::Node> {
    reject_semicolon(&atoms(sql)?)?;
    let parsed = crate::parse(&format!("SELECT {sql}"))?;
    if parsed.protobuf.stmts.len() != 1 {
        return Err(syntax(0));
    }
    let stmt = parsed
        .protobuf
        .stmts
        .into_iter()
        .next()
        .and_then(|s| s.stmt)
        .and_then(|s| s.node);
    let Some(N::SelectStmt(mut select)) = stmt else {
        return Err(syntax(0));
    };
    let targets = std::mem::take(&mut select.target_list);
    let expected = crate::protobuf::SelectStmt {
        limit_option: crate::protobuf::LimitOption::Default as i32,
        op: crate::protobuf::SetOperation::SetopNone as i32,
        ..Default::default()
    };
    if *select != expected || targets.len() != 1 {
        return Err(syntax(0));
    }
    let Some(N::ResTarget(target)) = targets.into_iter().next().and_then(|n| n.node) else {
        return Err(syntax(0));
    };
    if !target.name.is_empty() {
        return Err(syntax(0));
    }
    let value = target.val.map(|n| *n).ok_or_else(|| syntax(0))?;
    // SELECT permits a bare '*' target where gram.y's a_expr does not.
    if matches!(&value.node, Some(N::ColumnRef(column))
        if matches!(column.fields.as_slice(), [field] if matches!(field.node, Some(N::AStar(_)))))
    {
        return Err(syntax(0));
    }
    Ok(value)
}
fn read_type(sql: &str) -> Result<TypeName> {
    let tokens = atoms(sql)?;
    reject_semicolon(&tokens)?;
    if keyword(tokens.last(), "type")
        && tokens
            .len()
            .checked_sub(2)
            .and_then(|i| tokens.get(i))
            .is_some_and(|a| a.token.kind == K::Operator && a.token.text(sql) == "%")
    {
        let end = tokens.len() - 2;
        let setof = keyword(tokens.first(), "setof");
        let mut pos = usize::from(setof);
        let first = tokens
            .get(pos)
            .filter(|a| name(a, 0))
            .ok_or_else(|| syntax(0))?;
        let mut names = vec![first.value.clone().ok_or_else(|| syntax(0))?];
        pos += 1;
        while pos < end {
            if !tokens.get(pos).is_some_and(|a| a.token.kind == K::Dot) {
                return Err(syntax(0));
            }
            let part = tokens
                .get(pos + 1)
                .filter(|a| name(a, 3))
                .ok_or_else(|| syntax(0))?;
            names.push(part.value.clone().ok_or_else(|| syntax(0))?);
            pos += 2;
        }
        if pos != end || names.len() < 2 {
            return Err(syntax(0));
        }
        return Ok(TypeName {
            names: names
                .into_iter()
                .map(|sval| crate::protobuf::Node {
                    node: Some(N::String(crate::protobuf::String { sval })),
                })
                .collect(),
            pct_type: true,
            setof,
            ..Default::default()
        });
    }
    let expr = expression(&format!("NULL::{sql}"))?;
    let Some(N::TypeCast(cast)) = expr.node else {
        return Err(syntax(0));
    };
    if !matches!(cast.arg.as_deref().and_then(|n| n.node.as_ref()), Some(N::AConst(c)) if c.isnull)
    {
        return Err(syntax(0));
    }
    cast.type_name.ok_or_else(|| syntax(0))
}

fn format_type(ty: &TypeName) -> Result<String> {
    let mut names = Vec::new();
    for n in &ty.names {
        let Some(N::String(s)) = &n.node else {
            return Err(syntax(0));
        };
        let text = &s.sval;
        let mut bytes = text.bytes();
        let safe = bytes
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
            && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && crate::keywords::lookup_keyword(text).is_none_or(|k| k.kind == Q::UnreservedKeyword);
        names.push(if safe {
            text.clone()
        } else {
            format!("\"{}\"", text.replace('"', "\"\""))
        });
    }
    // The reference leaves typname NULL for names longer than two components.
    if names.len() > 2 {
        return Ok(String::new());
    }
    Ok(names.join("."))
}

pub(super) fn extract(sql: &str) -> Result<Vec<Routine>> {
    crate::input::reject_nul(sql)?;
    crate::input::reject_oversized(sql)?;
    let t = atoms(sql)?;
    let mut stack = Vec::new();
    // Each statement keeps the offset of its first ';' inside brackets.
    let mut statements = Vec::new();
    let mut nested = None;
    let mut start = 0;
    for (index, a) in t.iter().enumerate() {
        match a.token.kind {
            K::LParen | K::LBracket => {
                stack.push(a.token.kind.clone());
                if stack.len() > crate::ParserOptions::default().max_depth {
                    return Err(Error::RecursionLimit {
                        limit: crate::ParserOptions::default().max_depth,
                        offset: a.token.span.start,
                    });
                }
            }
            K::RParen | K::RBracket => {
                let expected = if a.token.kind == K::RParen {
                    K::LParen
                } else {
                    K::LBracket
                };
                if stack.pop() != Some(expected) {
                    return Err(syntax(a.token.span.start));
                }
            }
            K::Semicolon if stack.is_empty() => {
                statements.push((&t[start..index], nested.take()));
                start = index + 1;
            }
            K::Semicolon => {
                nested.get_or_insert(a.token.span.start);
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(syntax(sql.len()));
    }
    statements.push((&t[start..], nested));
    let mut routines = Vec::new();
    for (stmt, nested) in statements {
        if stmt.is_empty() {
            continue;
        }
        let mut c = Cursor {
            sql,
            t: stmt,
            pos: 0,
        };
        let is_do = keyword(c.peek(), "do");
        let create = keyword(c.peek(), "create");
        let kind = if keyword(stmt.get(1), "or") && keyword(stmt.get(2), "replace") {
            3
        } else {
            1
        };
        let rule = create && keyword(stmt.get(kind), "rule");
        // Only RuleActionMulti puts ';' inside parentheses.
        if let Some(offset) = nested.filter(|_| !rule) {
            return Err(syntax(offset));
        }
        if is_do
            || create
                && (keyword(stmt.get(kind), "function") || keyword(stmt.get(kind), "procedure"))
        {
            routines.push(c.routine(is_do)?);
        } else if rule {
            c.rule()?;
        } else {
            crate::parse(c.source(0, stmt.len())?)?;
        }
    }
    Ok(routines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_placement_and_case() {
        for sql in [
            "DO LANGUAGE plpgsql $$BEGIN END$$",
            "DO $$BEGIN END$$ LANGUAGE plpgsql",
            "DO $$BEGIN END$$",
        ] {
            let r = extract(sql).expect("valid DO");
            assert_eq!(r.len(), 1);
            assert_eq!(r[0].name.as_deref(), Some("inline_code_block"));
            assert!(r[0].inline);
            assert_eq!(r[0].body.as_deref(), Some("BEGIN END"));
            assert_eq!(
                sql.get(r[0].body_offset..r[0].body_offset + 9),
                Some("BEGIN END")
            );
        }
        assert!(
            extract("DO $$garbage$$ LANGUAGE \"PLPGSQL\"").expect("other language")[0]
                .body
                .is_none()
        );
    }

    #[test]
    fn parameters_and_table_returns() {
        let sql = "CREATE OR REPLACE FUNCTION app.f(IN a integer DEFAULT 2, b IN OUT text, VARIADIC c numeric(3,2)[]) RETURNS SETOF trigger LANGUAGE plpgsql AS $$BEGIN END$$";
        let r = extract(sql).expect("valid function");
        assert_eq!(r[0].name.as_deref(), Some("app"));
        assert!(r[0].is_trigger && r[0].set_returning);
        assert_eq!(
            r[0].params,
            vec![
                Parameter {
                    name: Some("a".into()),
                    type_name: "pg_catalog.int4".into(),
                    is_record: false,
                    output: false
                },
                Parameter {
                    name: Some("b".into()),
                    type_name: "text".into(),
                    is_record: false,
                    output: true
                },
                Parameter {
                    name: Some("c".into()),
                    type_name: "pg_catalog.\"numeric\"".into(),
                    is_record: false,
                    output: false
                },
            ]
        );
        let r = extract("CREATE FUNCTION f(int) RETURNS TABLE(x text, y integer) AS $$BEGIN END$$")
            .expect("table return");
        assert!(r[0].set_returning);
        assert_eq!(r[0].params.len(), 3);
        assert!(r[0].params[1].output && r[0].params[2].output);
    }

    #[test]
    fn quoting_options_multiple_and_ordinary_sql() {
        let sql = "SELECT 1; CREATE PROCEDURE \"F\"(\"A\" timestamp with time zone) SECURITY DEFINER SET search_path TO public, pg_catalog AS 'ignored', E'BEGIN\\nEND' LANGUAGE 'plpgsql'; DO $x$BEGIN END$x$;";
        let r = extract(sql).expect("several statements");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name.as_deref(), Some("F"));
        assert_eq!(r[0].body.as_deref(), Some("BEGIN\nEND"));
        assert_eq!(r[0].params[0].name.as_deref(), Some("A"));
        assert_eq!(r[0].params[0].type_name, "pg_catalog.timestamptz");
        assert!(extract("SELECT 1; ; -- empty\n")
            .expect("SQL only")
            .is_empty());
    }

    #[test]
    fn malformed_envelopes_fail_closed() {
        for sql in [
            "DO",
            "DO LANGUAGE plpgsql",
            "DO AS $$BEGIN END$$",
            "DO $$BEGIN END$$ junk",
            "CREATE FUNCTION f(,) AS $$BEGIN END$$",
            "CREATE FUNCTION f(x int DEFAULT) AS $$BEGIN END$$",
            "CREATE FUNCTION f(x int,) AS $$BEGIN END$$",
            "CREATE FUNCTION f() RETURNS AS $$BEGIN END$$",
            "CREATE PROCEDURE f() RETURNS int AS $$BEGIN END$$",
            "CREATE FUNCTION f() AS $$BEGIN END$$ garbage",
            "CREATE FUNCTION f() AS $$BEGIN END$$ LANGUAGE",
            "CREATE FUNCTION f() AS $$BEGIN END$$; garbage",
            "CREATE FUNCTION f(OUT x int) RETURNS TABLE(y text) AS $$BEGIN END$$",
            "DO $$BEGIN END$$\0",
        ] {
            assert!(extract(sql).is_err(), "accepted {sql:?}");
        }
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    #[test]
    fn unicode_and_percent_types() {
        let r = extract("CREATE FUNCTION U&\"f!006f\" UESCAPE '!'(U&\"a!0062\" UESCAPE '!' a.b%TYPE) AS U&'BEGIN END' UESCAPE '!'").expect("Unicode envelope");
        assert_eq!(r[0].name.as_deref(), Some("fo"));
        assert_eq!(r[0].params[0].name.as_deref(), Some("ab"));
        assert_eq!(r[0].params[0].type_name, "a.b");
        assert_eq!(r[0].body.as_deref(), Some("BEGIN END"));
    }

    #[test]
    fn last_options_and_non_plpgsql_placeholder() {
        let r = extract("CREATE FUNCTION f() AS 'ignored', 'BEGIN END' LANGUAGE sql LANGUAGE plpgsql; DO 'ignored' 'BEGIN END'; CREATE PROCEDURE p() LANGUAGE sql AS 'any text'").expect("options");
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].body.as_deref(), Some("BEGIN END"));
        assert_eq!(r[1].body.as_deref(), Some("BEGIN END"));
        assert!(r[2].body.is_none());
    }

    #[test]
    fn option_and_lookahead_errors_are_not_parameters() {
        for sql in [
            "CREATE FUNCTION f(nulls first) AS 'BEGIN END'",
            "CREATE FUNCTION f(x int DEFAULT 1 AS alias) AS 'BEGIN END'",
            "CREATE FUNCTION f() SET x TO = public AS 'BEGIN END'",
            "CREATE FUNCTION f() SET x.select TO 1 AS 'BEGIN END'",
            "CREATE FUNCTION f(x int DEFAULT 1 ORDER BY 1) AS 'BEGIN END'",
        ] {
            assert!(extract(sql).is_err(), "accepted {sql}");
        }
        assert!(extract("CREATE FUNCTION f(nulls /* comment */ first) AS 'BEGIN END'").is_ok());
    }

    #[test]
    fn depth_and_large_parameter_lists() {
        let deep = format!(
            "CREATE FUNCTION f(x int DEFAULT {}1{}) AS 'BEGIN END'",
            "(".repeat(300),
            ")".repeat(300)
        );
        assert!(matches!(extract(&deep), Err(Error::RecursionLimit { .. })));
        let params = (0..1000)
            .map(|i| format!("p{i} int"))
            .collect::<Vec<_>>()
            .join(",");
        let r = extract(&format!("CREATE FUNCTION f({params}) AS 'BEGIN END'"))
            .expect("long parameter list");
        assert_eq!(r[0].params.len(), 1000);
    }

    #[test]
    fn wrapped_fragments_reject_semicolons() {
        // `SELECT 1;` and `SELECT NULL::int;` parse, so the guard must fire.
        for sql in ["1;", "1 /* c */ ;", "(1;)"] {
            assert!(
                matches!(expression(sql), Err(Error::Syntax { .. })),
                "{sql}"
            );
        }
        for sql in ["int;", "int /* c */ ;", "t.c%TYPE;"] {
            assert!(matches!(read_type(sql), Err(Error::Syntax { .. })), "{sql}");
        }
        assert!(expression("1").is_ok() && read_type("int").is_ok());
    }

    #[test]
    fn nested_semicolons_only_in_rules() {
        // The statement split rejects at the ';' itself, before any fragment.
        for (sql, offset) in [
            ("CREATE FUNCTION f(a int;) AS 'BEGIN END'", 23),
            (
                "CREATE OR REPLACE PROCEDURE p(a int DEFAULT 1;) AS 'BEGIN END'",
                45,
            ),
            ("DO $$BEGIN END$$; SELECT (1;)", 27),
        ] {
            assert!(
                matches!(extract(sql), Err(Error::Syntax { offset: o, .. }) if o == offset),
                "{sql}: {:?}",
                extract(sql)
            );
        }
        assert!(extract("CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a; NOTIFY b)").is_ok());
    }
}
