//! Parser state, SQL spans, and the compiler's namespace and datum numbering.

mod conditions;

#[path = "control.rs"]
mod control;
#[path = "decl.rs"]
mod decl;
#[path = "statements.rs"]
mod statements;

use std::collections::HashMap;

use crate::{Error, Result};

use super::envelope::Routine;
use super::json::{nz, yes, Arena, J};
use super::scan::{Scan, MAX_DEPTH};
use super::PlPgSqlFunction;

const BOOL: &str = "pg_catalog.\"boolean\"";
const INT: &str = "pg_catalog.\"integer\"";
const TEXT: &str = "pg_catalog.text";
const CURSOR: &str = "pg_catalog.refcursor";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Scalar,
    Record,
    Row,
    Field,
}

#[derive(Debug)]
struct Datum {
    name: String,
    kind: Kind,
    line: i64,
    type_name: String,
    constant: bool,
    not_null: bool,
    is_cursor: bool,
    cursor_args: Option<usize>,
    cursor_query: J,
    cursor_options: i64,
    default: J,
    fields: Vec<usize>,
    row_labels: Option<Vec<String>>,
    parent: usize,
}

impl Datum {
    fn variable(name: String, line: i64, type_name: String) -> Self {
        let kind = if declaration_type_matches(&type_name, "record") {
            Kind::Record
        } else {
            Kind::Scalar
        };
        let is_cursor = declaration_type_matches(&type_name, "refcursor")
            || declaration_type_matches(&type_name, "cursor")
            || type_name == CURSOR;
        Self {
            name,
            kind,
            line,
            type_name,
            constant: false,
            not_null: false,
            is_cursor,
            cursor_args: None,
            cursor_query: J::Omit,
            cursor_options: 0,
            default: J::Omit,
            fields: Vec::new(),
            row_labels: None,
            parent: 0,
        }
    }

    fn row(line: i64, fields: Vec<usize>) -> Self {
        Self {
            kind: Kind::Row,
            fields,
            ..Self::variable("(unnamed row)".into(), line, String::new())
        }
    }

    fn field(name: String, parent: usize, constant: bool) -> Self {
        Self {
            kind: Kind::Field,
            parent,
            constant,
            ..Self::variable(name, 0, String::new())
        }
    }
}

#[derive(Default)]
struct Scope {
    label: Option<String>,
    is_loop: bool,
    names: HashMap<String, usize>,
}

struct Parser<'a> {
    sql: &'a str,
    scan: Scan<'a>,
    pos: usize,
    base_offset: usize,
    datums: Vec<Datum>,
    scope: Vec<Scope>,
    fields: HashMap<(usize, String), usize>,
    tree: Arena,
    last_target_name: Option<String>,
    out_param: i64,
    set_returning: bool,
    inline: bool,
}

pub(super) fn function(routine: Routine) -> Result<PlPgSqlFunction> {
    let Some(body) = routine.body else {
        let mut tree = Arena::default();
        let datums = tree.array(Vec::new());
        let root = tree.node("PLpgSQL_function", [("datums", datums)]);
        return Ok(PlPgSqlFunction { tree, root });
    };
    let mut p = Parser {
        sql: &body,
        scan: Scan::new(&body)?,
        pos: 0,
        base_offset: routine.body_offset,
        datums: Vec::new(),
        scope: vec![Scope {
            label: routine.name.clone(),
            ..Scope::default()
        }],
        fields: HashMap::new(),
        tree: Arena::default(),
        last_target_name: None,
        out_param: -1,
        set_returning: routine.set_returning,
        inline: routine.inline,
    };
    for (index, param) in routine.params.into_iter().enumerate() {
        let positional = format!("${}", index + 1);
        let name = param.name.unwrap_or_else(|| positional.clone());
        let mut datum = Datum::variable(name.clone(), 0, param.type_name);
        datum.kind = if param.is_record {
            Kind::Record
        } else {
            Kind::Scalar
        };
        datum.is_cursor = false;
        // compile_create_function_stmt adds argument names directly to the
        // namespace. A later argument with the same name shadows the first;
        // declaration duplicate checks do not apply to these bindings.
        let id = p.add(datum);
        p.bind(positional.clone(), id)?;
        if name != positional {
            p.bind(name, id)?;
        }
        if param.output {
            p.out_param = id as i64;
        }
    }
    // The magic variable is added after the argument namespace, even when an
    // argument has the same name.
    let found = p.add(Datum::variable("found".into(), 0, BOOL.into()));
    p.bind("found".into(), found)?;
    let (new, old) = if routine.is_trigger {
        let new = p.add(Datum::variable("new".into(), 0, "record".into()));
        p.bind("new".into(), new)?;
        let old = p.add(Datum::variable("old".into(), 0, "record".into()));
        p.bind("old".into(), old)?;
        (new as i64, old as i64)
    } else {
        (0, 0)
    };
    p.directives()?;
    let action = p.action()?;
    let datums = (0..p.datums.len())
        .map(|id| p.datum_json(id))
        .collect::<Result<Vec<_>>>()?;
    let datums = p.tree.array(datums);
    let root = p.tree.node(
        "PLpgSQL_function",
        [
            ("new_varno", nz(new)),
            ("old_varno", nz(old)),
            ("datums", datums),
            ("action", action),
        ],
    );
    Ok(PlPgSqlFunction { tree: p.tree, root })
}

impl<'a> Parser<'a> {
    fn text(&self) -> &'a str {
        self.scan.text(self.pos)
    }

    fn at(&self, word: &str) -> bool {
        token_is(self.text(), word)
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.at(word) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn require(&mut self, word: &str) -> Result<()> {
        if self.eat(word) {
            Ok(())
        } else {
            Err(self.error(format!("expected {word}")))
        }
    }

    fn bump(&mut self) -> Result<()> {
        if self.text().is_empty() {
            return Err(self.error("unexpected end of PL/pgSQL body"));
        }
        self.pos += 1;
        Ok(())
    }

    fn line(&self) -> i64 {
        self.scan.line(self.pos)
    }

    /// Body-relative offset, for extracting exact SQL substrings.
    fn offset(&self) -> usize {
        self.scan.offset(self.pos)
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error::PlPgSql {
            message: message.into(),
            offset: self.base_offset.saturating_add(self.offset()),
        }
    }

    fn name(&mut self) -> Result<String> {
        let name = self.scan.name(self.pos)?;
        self.bump()?;
        Ok(name)
    }

    fn sconst(&mut self) -> Result<String> {
        let string = self.scan.sconst(self.pos)?;
        self.bump()?;
        Ok(string)
    }

    fn directives(&mut self) -> Result<()> {
        while self.eat("#") {
            if self.eat("option") {
                self.require("dump")?;
            } else if self.eat("print_strict_params") {
                if !self.eat("on") && !self.eat("off") {
                    return Err(self.error("expected ON or OFF"));
                }
            } else if self.eat("variable_conflict") {
                if !self.eat("error") && !self.eat("use_variable") && !self.eat("use_column") {
                    return Err(self.error("expected a variable conflict setting"));
                }
            } else {
                return Err(self.error("unknown PL/pgSQL compiler directive"));
            }
        }
        Ok(())
    }

    fn read(&mut self, stops: &[&str]) -> Result<&'a str> {
        self.read_span(stops, true)
    }

    fn read_span(&mut self, stops: &[&str], trim: bool) -> Result<&'a str> {
        let start = self.offset();
        let mut nesting = Vec::new();
        loop {
            let text = self.text();
            if nesting.is_empty() && stops.iter().any(|stop| token_is(text, stop)) {
                break;
            }
            match text {
                "" | ";" => return Err(self.error("unexpected end of embedded SQL")),
                "(" => nesting.push(")"),
                "[" => nesting.push("]"),
                ")" | "]" if nesting.pop() != Some(text) => {
                    return Err(self.error("unmatched SQL delimiter"));
                }
                _ => {}
            }
            if nesting.len() > MAX_DEPTH {
                return Err(Error::RecursionLimit {
                    limit: MAX_DEPTH,
                    offset: self.base_offset.saturating_add(self.offset()),
                });
            }
            if trim {
                self.observe_sql_reference()?;
            }
            self.bump()?;
        }
        let end = if trim && self.offset() > start {
            self.pos
                .checked_sub(1)
                .and_then(|index| self.scan.tokens.get(index))
                .map_or(start, |token| token.span.end)
        } else {
            self.offset()
        };
        let query = self
            .sql
            .get(start..end)
            .ok_or_else(|| self.error("invalid SQL span"))?;
        if query.is_empty() {
            return Err(self.error("missing SQL expression"));
        }
        Ok(query)
    }

    fn validate(&self, sql: &str, mode: i64) -> Result<()> {
        if mode == 2 {
            crate::parser::parse_plpgsql_expr(sql)
        } else {
            crate::parse(sql).map(|_| ())
        }
    }

    fn expr(&mut self, sql: &str, mode: i64) -> Result<J> {
        self.validate(sql, mode)?;
        Ok(self.raw_expr(sql, mode))
    }

    fn raw_expr(&mut self, sql: &str, mode: i64) -> J {
        self.tree.node(
            "PLpgSQL_expr",
            [("query", sql.into()), ("parseMode", mode.into())],
        )
    }

    fn read_expr(&mut self, stops: &[&str], mode: i64) -> Result<J> {
        let sql = self.read(stops)?;
        self.expr(sql, mode)
    }

    fn push_scope(&mut self, label: Option<String>, is_loop: bool) {
        self.scope.push(Scope {
            label,
            is_loop,
            ..Scope::default()
        });
    }

    fn lookup(&self, name: &str) -> Option<usize> {
        self.scope
            .iter()
            .rev()
            .find_map(|scope| scope.names.get(name).copied())
    }

    /// `plpgsql_ns_lookup` (pl_funcs.c) of `name1`, `name1.name2` or
    /// `name1.name2.name3`: the datum and how many names it used (1, or 2
    /// for a block label and a name in that block). Blocks are searched
    /// innermost first, and in each block an unqualified `name1` comes
    /// before `name1` as the block's label. A scalar takes no field, so a
    /// scalar `name1` is passed over when `name2` follows, and a scalar
    /// `name2` when `name3` follows: in `FOR r IN 1..3`, whose `r` is a new
    /// integer, `r.x` is still the field of an outer record `r` (report
    /// f524g7).
    pub(super) fn ns_lookup(
        &self,
        name1: &str,
        name2: Option<&str>,
        name3: Option<&str>,
    ) -> Option<(usize, usize)> {
        let takes = |id: usize, more: bool| {
            !more
                || self
                    .datums
                    .get(id)
                    .is_some_and(|datum| datum.kind == Kind::Record)
        };
        for scope in self.scope.iter().rev() {
            if let Some(&id) = scope.names.get(name1) {
                if takes(id, name2.is_some()) {
                    return Some((id, 1));
                }
            }
            if let Some(name2) = name2 {
                if scope.label.as_deref() == Some(name1) {
                    if let Some(&id) = scope.names.get(name2) {
                        if takes(id, name3.is_some()) {
                            return Some((id, 2));
                        }
                    }
                }
            }
        }
        None
    }

    /// The datum of `first.second` or `first.second.third`, as
    /// `plpgsql_parse_dblword` and `plpgsql_parse_tripword` (pl_comp.c)
    /// make it: a record's field (built here when it is new), or a
    /// block-qualified variable; and how many names PostgreSQL keeps for it
    /// (the field `r.x` of `r.x.y` keeps two). `None` if the names are no
    /// datum (a `T_CWORD`).
    fn dotted_datum(
        &mut self,
        first: &str,
        second: String,
        third: Option<String>,
    ) -> Result<Option<(usize, usize)>> {
        let Some((id, used)) = self.ns_lookup(first, Some(&second), third.as_deref()) else {
            return Ok(None);
        };
        // `ns_lookup` passes over scalars, so a field's parent is a record.
        Ok(Some(match (used, third) {
            (1, _) => (self.record_field(id, second)?, 2),
            (_, Some(third)) => (self.record_field(id, third)?, 3),
            // `label.name`: the variable itself, of any kind.
            (_, None) => (id, 2),
        }))
    }

    fn add(&mut self, datum: Datum) -> usize {
        let id = self.datums.len();
        self.datums.push(datum);
        id
    }

    fn bind(&mut self, name: String, id: usize) -> Result<()> {
        let error = self.error("PL/pgSQL namespace is missing");
        let scope = self.scope.last_mut().ok_or(error)?;
        scope.names.insert(name, id);
        Ok(())
    }

    fn add_alias(&mut self, name: String, id: usize) -> Result<()> {
        if self
            .scope
            .last()
            .is_some_and(|s| s.names.contains_key(&name))
        {
            return Err(self.error(format!("duplicate declaration of {name}")));
        }
        self.bind(name, id)
    }

    fn add_named(&mut self, datum: Datum) -> Result<usize> {
        let name = datum.name.clone();
        let id = self.add(datum);
        self.add_alias(name, id)?;
        Ok(id)
    }

    fn datum(&self, id: usize) -> Result<&Datum> {
        self.datums
            .get(id)
            .ok_or_else(|| self.error("unknown PL/pgSQL datum"))
    }

    fn datum_json(&mut self, id: usize) -> Result<J> {
        let datum = self
            .datums
            .get(id)
            .ok_or_else(|| self.error("unknown PL/pgSQL datum"))?;
        let name = datum.name.as_str().into();
        let line = nz(datum.line);
        let value = match datum.kind {
            Kind::Scalar => {
                let typname = if datum.type_name.is_empty() {
                    J::Omit
                } else {
                    datum.type_name.as_str().into()
                };
                let datatype = self.tree.node("PLpgSQL_type", [("typname", typname)]);
                let argrow = if datum.cursor_query == J::Omit {
                    J::Omit
                } else {
                    nz(datum.cursor_args.map_or(-1, |id| id as i64))
                };
                self.tree.node(
                    "PLpgSQL_var",
                    [
                        ("refname", name),
                        ("lineno", line),
                        ("datatype", datatype),
                        ("isconst", yes(datum.constant)),
                        ("notnull", yes(datum.not_null)),
                        ("default_val", datum.default.clone()),
                        ("cursor_explicit_expr", datum.cursor_query.clone()),
                        ("cursor_explicit_argrow", argrow),
                        ("cursor_options", nz(datum.cursor_options)),
                    ],
                )
            }
            Kind::Record => self.tree.node(
                "PLpgSQL_rec",
                [("refname", name), ("dno", nz(id as i64)), ("lineno", line)],
            ),
            Kind::Field => self.tree.node(
                "PLpgSQL_recfield",
                [
                    ("fieldname", name),
                    ("recparentno", nz(datum.parent as i64)),
                ],
            ),
            Kind::Row => {
                let mut fields = Vec::with_capacity(datum.fields.len());
                for (index, field) in datum.fields.iter().enumerate() {
                    let value = if let Some(value) = self.datums.get(*field) {
                        let name = datum
                            .row_labels
                            .as_ref()
                            .and_then(|names| names.get(index))
                            .unwrap_or(&value.name);
                        self.tree.object(
                            None,
                            [("name", name.as_str().into()), ("varno", nz(*field as i64))],
                        )
                    } else {
                        J::Null
                    };
                    fields.push(value);
                }
                let fields = self.tree.array(fields);
                self.tree.node(
                    "PLpgSQL_row",
                    [("refname", name), ("lineno", line), ("fields", fields)],
                )
            }
        };
        Ok(value)
    }

    /// Just as PL/pgSQL's scanner does, remember record fields mentioned
    /// inside SQL before compiling any later targets in the same statement.
    fn observe_sql_reference(&mut self) -> Result<()> {
        let pos = self.pos;
        if self.scan.text(pos + 1) != "."
            || pos
                .checked_sub(1)
                .is_some_and(|before| self.scan.text(before) == ".")
        {
            return Ok(());
        }
        self.resolve_reference(pos)?;
        Ok(())
    }

    fn resolve_reference(&mut self, index: usize) -> Result<(Option<usize>, usize)> {
        let Ok(first) = self.scan.name(index) else {
            return Ok((None, 1));
        };
        if self.scan.text(index + 1) != "." {
            return Ok((self.lookup(&first), 1));
        }
        let Ok(second) = self.scan.name(index + 2) else {
            return Ok((None, 1));
        };
        let third = if self.scan.text(index + 3) == "." {
            self.scan.name(index + 4).ok()
        } else {
            None
        };
        let consumed = if third.is_some() { 5 } else { 3 };
        let datum = self.dotted_datum(&first, second, third)?;
        Ok((datum.map(|(id, _)| id), consumed))
    }

    fn var_target(&mut self) -> Result<usize> {
        self.var_target_names().map(|(id, _)| id)
    }

    /// An assignable datum at the cursor, and how many names PostgreSQL
    /// keeps for it (its assignment's `RAW_PARSE_PLPGSQL_ASSIGN` mode). As
    /// PL/pgSQL's scanner, it takes `a`, `a.b` or `a.b.c` as one word
    /// ([`Parser::dotted_datum`]); what follows, as `.d` or `[1]`, is the
    /// caller's.
    pub(super) fn var_target_names(&mut self) -> Result<(usize, usize)> {
        let first = self.name()?;
        let (id, names, name) = if self.at(".") && self.scan.name(self.pos + 1).is_ok() {
            self.bump()?;
            let second = self.name()?;
            let two = format!("{first}.{second}");
            let third = if self.at(".") && self.scan.name(self.pos + 1).is_ok() {
                self.bump()?;
                Some(self.name()?)
            } else {
                None
            };
            let three = third.as_ref().map(|third| format!("{two}.{third}"));
            let Some((id, names)) = self.dotted_datum(&first, second, third)? else {
                return Err(self.error(format!("unknown variable {}", three.unwrap_or(two))));
            };
            // The field `r.x` of `r.x.y` keeps its two names.
            let name = if names == 3 {
                three.unwrap_or(two)
            } else {
                two
            };
            (id, names, name)
        } else {
            let id = self
                .lookup(&first)
                .ok_or_else(|| self.error(format!("unknown variable {first}")))?;
            (id, 1, first)
        };
        if self.datum(id)?.constant {
            return Err(self.error("cannot assign to a constant"));
        }
        self.last_target_name = Some(name);
        Ok((id, names))
    }

    fn record_field(&mut self, parent: usize, name: String) -> Result<usize> {
        let datum = self.datum(parent)?;
        if datum.kind != Kind::Record {
            return Err(self.error("expected a record variable"));
        }
        let constant = datum.constant;
        let key = (parent, name.clone());
        if let Some(&id) = self.fields.get(&key) {
            return Ok(id);
        }
        let id = self.add(Datum::field(name, parent, constant));
        self.fields.insert(key, id);
        Ok(id)
    }

    fn target_list(&mut self) -> Result<usize> {
        let line = self.line();
        let id = self.var_target()?;
        if matches!(self.datum(id)?.kind, Kind::Record | Kind::Row) {
            if self.at(",") {
                return Err(self.error("a record cannot be part of an INTO target list"));
            }
            return Ok(id);
        }
        self.scalar_list(id, line)
    }

    fn scalar_list(&mut self, id: usize, line: i64) -> Result<usize> {
        let first = match self.last_target_name.take() {
            Some(name) => name,
            None => self.datum(id)?.name.clone(),
        };
        let mut labels = vec![first];
        let mut fields = vec![id];
        while self.eat(",") {
            let field = self.var_target()?;
            if fields.len() == 1024 || matches!(self.datum(field)?.kind, Kind::Record | Kind::Row) {
                return Err(self.error("invalid scalar target list"));
            }
            if let Some(name) = self.last_target_name.take() {
                labels.push(name);
            }
            fields.push(field);
        }
        let mut row = Datum::row(line, fields);
        row.row_labels = Some(labels);
        Ok(self.add(row))
    }
}

fn token_is(text: &str, word: &str) -> bool {
    text.eq_ignore_ascii_case(word)
}

// The oracle's raw datatype shim compares the significant SQL bytes against
// the same-length prefix of each built-in name.
fn declaration_type_matches(source: &str, builtin: &str) -> bool {
    let source = source.trim_end_matches([' ', '\t', '\r', '\n', '\x0b', '\x0c']);
    !source.is_empty()
        && builtin
            .get(..source.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(source))
}
