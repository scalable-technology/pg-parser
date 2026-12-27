//! Simple statements, following PG17's patched `pl_gram.c` and JSON writer.
//!
//! SQL text stays verbatim except for the two rewrites made by PostgreSQL:
//! PERFORM becomes SELECT, and an INTO target becomes byte-for-byte spaces.

use super::{nz, yes, Kind, Parser, Result, J};

const SQL: i64 = 0;
const EXPR: i64 = 2;

impl<'a> Parser<'a> {
    /// Parse one simple statement, including its terminating semicolon.
    pub(super) fn simple(&mut self) -> Result<J> {
        if self.at(";") {
            return Err(self.error("empty PL/pgSQL statement"));
        }
        if self.at("#") {
            return Err(self.error("compiler directives must precede the block"));
        }
        let lineno = self.line();
        // The PL scanner gives assignment syntax priority over unreserved
        // statement keywords. Reserved PL keywords cannot name a variable.
        let reserved = [
            "all", "begin", "by", "case", "declare", "else", "end", "execute", "for", "foreach",
            "from", "if", "in", "into", "loop", "not", "null", "or", "strict", "then", "to",
            "using", "when", "while",
        ];
        let mut assignment = false;
        if !reserved.iter().any(|word| self.at(word)) {
            let saved = self.pos;
            if self.name().is_ok() {
                let mut names = 1;
                while names < 3 && self.at(".") && self.scan.name(self.pos + 1).is_ok() {
                    self.bump()?;
                    self.name()?;
                    names += 1;
                }
                if self.at(":=") || self.at("=") || self.at("[") || self.at(".") {
                    assignment = true;
                }
            }
            self.pos = saved;
        }
        let stmt = if assignment {
            self.simple_assignment(lineno)?
        } else if self.eat("null") {
            J::Omit
        } else if self.eat("return") {
            self.simple_return(lineno)?
        } else if self.eat("raise") {
            self.simple_raise(lineno)?
        } else if self.eat("assert") {
            let cond = self.simple_expression(&[",", ";"])?;
            let message = if self.eat(",") {
                self.simple_expression(&[";"])?
            } else {
                J::Omit
            };
            self.tree.node(
                "PLpgSQL_stmt_assert",
                [("lineno", nz(lineno)), ("cond", cond), ("message", message)],
            )
        } else if self.at("perform") {
            let original = self.read(&[";"])?;
            let tail = original
                .get(7..)
                .ok_or_else(|| self.error("invalid PERFORM"))?;
            let query = format!("SELECT{tail}");
            let expr = self.expr(&query, SQL)?;
            self.tree.node(
                "PLpgSQL_stmt_perform",
                [("lineno", nz(lineno)), ("expr", expr)],
            )
        } else if self.eat("execute") {
            self.simple_execute(lineno)?
        } else if self.eat("get") {
            self.simple_diagnostics(lineno)?
        } else if self.eat("open") {
            self.simple_open(lineno)?
        } else if self.at("fetch") || self.at("move") {
            let is_move = self.at("move");
            self.bump()?;
            self.simple_fetch(lineno, is_move)?
        } else if self.eat("close") {
            let curvar = self.simple_cursor()?;
            self.tree.node(
                "PLpgSQL_stmt_close",
                [("lineno", nz(lineno)), ("curvar", nz(curvar as i64))],
            )
        } else if self.at("call") || self.at("do") {
            let is_call = self.at("call");
            let sql = self.read(&[";"])?;
            let expr = self.expr(sql, SQL)?;
            self.tree.node(
                "PLpgSQL_stmt_call",
                [
                    ("lineno", nz(lineno)),
                    ("expr", expr),
                    ("is_call", yes(is_call)),
                ],
            )
        } else if self.at("commit") || self.at("rollback") {
            let tag = if self.at("commit") {
                "PLpgSQL_stmt_commit"
            } else {
                "PLpgSQL_stmt_rollback"
            };
            self.bump()?;
            let chain = if self.eat("and") {
                let no = self.eat("no");
                self.require("chain")?;
                !no
            } else {
                false
            };
            self.tree
                .node(tag, [("lineno", nz(lineno)), ("chain", yes(chain))])
        } else {
            self.simple_execsql(lineno)?
        };
        self.require(";")?;
        Ok(stmt)
    }

    fn simple_expression(&mut self, stops: &[&str]) -> Result<J> {
        let text = self.read(stops)?;
        if text.is_empty() {
            return Err(self.error("missing expression"));
        }
        self.expr(text, EXPR)
    }

    fn simple_params(&mut self, stops: &[&str]) -> Result<J> {
        let mut params = Vec::new();
        loop {
            params.push(self.simple_expression(stops)?);
            if !self.eat(",") {
                break;
            }
        }
        Ok(self.tree.array(params))
    }

    fn simple_assignment(&mut self, lineno: i64) -> Result<J> {
        let start = self.offset();
        let initial = self.pos;
        let varno = self.var_target()?;
        // r.f.g denotes field r.f plus SQL indirection .g. The scanner
        // reports two names in that datum, so use assignment mode 4.
        let names = self.pos.saturating_sub(initial).div_ceil(2) as i64;
        loop {
            if self.eat("[") {
                self.read(&["]"])?;
                self.require("]")?;
            } else if self.eat(".") {
                if self.eat("*") {
                    break;
                }
                self.name()?;
            } else {
                break;
            }
        }
        let target = self
            .sql
            .get(start..self.offset())
            .ok_or_else(|| self.error("invalid assignment target"))?;
        if !self.eat(":=") {
            self.require("=")?;
        }
        self.validate(target, EXPR)?;
        // RAW_PARSE_PLPGSQL_ASSIGN accepts an empty RHS. Other expressions,
        // including declaration initializers, still require a value.
        if !self.at(";") {
            let rhs = self.read(&[";"])?;
            self.validate(rhs, EXPR)?;
        }
        let end = self
            .pos
            .checked_sub(1)
            .and_then(|index| self.scan.tokens.get(index))
            .map_or(start, |token| token.span.end);
        let sql = self
            .sql
            .get(start..end)
            .ok_or_else(|| self.error("invalid assignment span"))?;
        let expr = self.raw_expr(sql, 2 + names);
        Ok(self.tree.node(
            "PLpgSQL_stmt_assign",
            [
                ("lineno", nz(lineno)),
                ("varno", nz(varno as i64)),
                ("expr", expr),
            ],
        ))
    }

    fn simple_return(&mut self, lineno: i64) -> Result<J> {
        if self.eat("query") {
            if !self.set_returning {
                return Err(self.error("cannot use RETURN QUERY in a non-SETOF function"));
            }
            let (query, dynquery, params) = self.simple_query()?;
            return Ok(self.tree.node(
                "PLpgSQL_stmt_return_query",
                [
                    ("lineno", nz(lineno)),
                    ("query", query),
                    ("dynquery", dynquery),
                    ("params", params),
                ],
            ));
        }
        let next = self.eat("next");
        let expr = if next {
            if !self.set_returning {
                return Err(self.error("cannot use RETURN NEXT in a non-SETOF function"));
            }
            if self.out_param >= 0 {
                if !self.at(";") {
                    return Err(
                        self.error("RETURN NEXT cannot have a parameter with OUT parameters")
                    );
                }
                J::Omit
            } else {
                // The C writer omits retvarno. A bare scalar, row or record
                // datum therefore produces no expr field for RETURN NEXT.
                let saved = self.pos;
                let (id, consumed) = self.resolve_reference(saved)?;
                self.pos += consumed;
                let bare = self.at(";")
                    && id.is_some_and(|id| {
                        self.datum(id).is_ok_and(|datum| {
                            matches!(&datum.kind, Kind::Scalar | Kind::Row | Kind::Record)
                        })
                    });
                if bare {
                    J::Omit
                } else {
                    self.pos = saved;
                    self.simple_expression(&[";"])?
                }
            }
        } else if self.at(";") {
            J::Omit
        } else {
            // libpg_query replaces make_return_stmt: unlike stock PG17 it
            // permits an expression regardless of the declared return type.
            self.simple_expression(&[";"])?
        };
        let tag = if next {
            "PLpgSQL_stmt_return_next"
        } else {
            "PLpgSQL_stmt_return"
        };
        Ok(self
            .tree
            .node(tag, [("lineno", nz(lineno)), ("expr", expr)]))
    }

    /// RETURN QUERY and OPEN share the static/dynamic query tail.
    fn simple_query(&mut self) -> Result<(J, J, J)> {
        if self.eat("execute") {
            let dynquery = self.simple_expression(&["using", ";"])?;
            let params = if self.eat("using") {
                self.simple_params(&[",", ";"])?
            } else {
                J::Omit
            };
            Ok((J::Omit, dynquery, params))
        } else {
            let sql = self.read(&[";"])?;
            if sql.is_empty() {
                return Err(self.error("missing SQL statement"));
            }
            let query = self.expr(sql, SQL)?;
            Ok((query, J::Omit, J::Omit))
        }
    }

    fn simple_execute(&mut self, lineno: i64) -> Result<J> {
        let query = self.simple_expression(&["into", "using", ";"])?;
        let mut into = false;
        let mut strict = false;
        let mut target = J::Omit;
        let mut params = J::Omit;
        let mut using = false;
        loop {
            if self.eat("into") {
                if into {
                    return Err(self.error("INTO specified more than once"));
                }
                into = true;
                strict = self.eat("strict");
                let id = self.target_list()?;
                target = self.datum_json(id)?;
            } else if self.eat("using") {
                if using {
                    return Err(self.error("USING specified more than once"));
                }
                using = true;
                params = self.simple_params(&[",", ";", "into"])?;
            } else if self.at(";") {
                break;
            } else {
                return Err(self.error("expected INTO, USING or semicolon"));
            }
        }
        Ok(self.tree.node(
            "PLpgSQL_stmt_dynexecute",
            [
                ("lineno", nz(lineno)),
                ("query", query),
                ("into", yes(into)),
                ("strict", yes(strict)),
                ("target", target),
                ("params", params),
            ],
        ))
    }

    fn simple_diagnostics(&mut self, lineno: i64) -> Result<J> {
        let stacked = if self.eat("stacked") {
            true
        } else {
            self.eat("current");
            false
        };
        self.require("diagnostics")?;
        let mut items = Vec::new();
        loop {
            let target = self.var_target()?;
            let datum = self.datum(target)?;
            if datum.constant || matches!(&datum.kind, Kind::Row | Kind::Record) || self.at("[") {
                return Err(self.error("diagnostics target must be an assignable scalar variable"));
            }
            if !self.eat(":=") {
                self.require("=")?;
            }
            let kinds = [
                ("row_count", "ROW_COUNT", false),
                ("pg_routine_oid", "PG_ROUTINE_OID", false),
                ("pg_context", "PG_CONTEXT", stacked),
                ("pg_exception_context", "PG_EXCEPTION_CONTEXT", true),
                ("pg_exception_detail", "PG_EXCEPTION_DETAIL", true),
                ("pg_exception_hint", "PG_EXCEPTION_HINT", true),
                ("returned_sqlstate", "RETURNED_SQLSTATE", true),
                ("column_name", "COLUMN_NAME", true),
                ("constraint_name", "CONSTRAINT_NAME", true),
                ("pg_datatype_name", "PG_DATATYPE_NAME", true),
                ("message_text", "MESSAGE_TEXT", true),
                ("table_name", "TABLE_NAME", true),
                ("schema_name", "SCHEMA_NAME", true),
            ];
            let (_, kind, allowed_stacked) =
                kinds
                    .into_iter()
                    .find(|(word, _, _)| self.at(word))
                    .ok_or_else(|| self.error("unrecognized GET DIAGNOSTICS item"))?;
            if stacked != allowed_stacked {
                return Err(self.error("diagnostics item is not allowed in this diagnostics area"));
            }
            self.bump()?;
            items.push(self.tree.node(
                "PLpgSQL_diag_item",
                [("kind", kind.into()), ("target", nz(target as i64))],
            ));
            if !self.eat(",") {
                break;
            }
        }
        let items = self.tree.array(items);
        Ok(self.tree.node(
            "PLpgSQL_stmt_getdiag",
            [
                ("lineno", nz(lineno)),
                ("is_stacked", yes(stacked)),
                ("diag_items", items),
            ],
        ))
    }

    fn simple_cursor(&mut self) -> Result<usize> {
        // Cursor operations read the cursor variable; CONSTANT is legal here.
        let (id, consumed) = self.resolve_reference(self.pos)?;
        let id = id.ok_or_else(|| self.error("unknown cursor variable"))?;
        self.pos += consumed;
        let datum = self.datum(id)?;
        if !matches!(&datum.kind, Kind::Scalar) || !datum.is_cursor || self.at("[") {
            return Err(self.error("cursor variable must be a simple cursor or refcursor variable"));
        }
        Ok(id)
    }

    fn simple_open(&mut self, lineno: i64) -> Result<J> {
        let id = self.simple_cursor()?;
        let bound = self.datum(id)?.cursor_query != J::Omit;
        let mut options = 256_i64; // CURSOR_OPT_FAST_PLAN
        let mut argquery = J::Omit;
        let mut query = J::Omit;
        let mut dynquery = J::Omit;
        let mut params = J::Omit;
        if bound {
            argquery = self.simple_cursor_args(id)?;
        } else {
            if self.eat("no") {
                self.require("scroll")?;
                options |= 4;
            } else if self.eat("scroll") {
                options |= 2;
            }
            self.require("for")?;
            (query, dynquery, params) = self.simple_query()?;
        }
        Ok(self.tree.node(
            "PLpgSQL_stmt_open",
            [
                ("lineno", nz(lineno)),
                ("curvar", nz(id as i64)),
                ("cursor_options", options.into()),
                ("argquery", argquery),
                ("query", query),
                ("dynquery", dynquery),
                ("params", params),
            ],
        ))
    }

    pub(super) fn simple_cursor_args(&mut self, cursor: usize) -> Result<J> {
        let Some(row) = self.datum(cursor)?.cursor_args else {
            if self.at("(") {
                return Err(self.error("cursor has no arguments"));
            }
            return Ok(J::Omit);
        };
        let fields = self.datum(row)?.fields.clone();
        let names = fields
            .into_iter()
            .map(|id| self.datum(id).map(|datum| datum.name.clone()))
            .collect::<Result<Vec<_>>>()?;
        let positions = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), index))
            .collect::<std::collections::HashMap<_, _>>();
        self.require("(")?;
        let mut values = vec![None; names.len()];
        let mut named = false;
        for index in 0..names.len() {
            let saved = self.pos;
            let argument = self.name().ok();
            let position = if let Some(name) = argument.filter(|_| self.at(":=")) {
                self.bump()?;
                named = true;
                positions
                    .get(name.as_str())
                    .copied()
                    .ok_or_else(|| self.error("unknown named cursor argument"))?
            } else {
                self.pos = saved;
                index
            };
            if values.get(position).is_some_and(Option::is_some) {
                return Err(self.error("cursor argument specified more than once"));
            }
            let text = self.read(&[",", ")"])?;
            self.validate(text, EXPR)?;
            let slot = values
                .get_mut(position)
                .ok_or_else(|| self.error("invalid cursor argument"))?;
            *slot = Some(text);
            if index + 1 < names.len() {
                self.require(",")?;
            }
        }
        self.require(")")?;
        let mut query = String::new();
        for (index, (name, value)) in names.iter().zip(values).enumerate() {
            let value = value.ok_or_else(|| self.error("missing cursor argument"))?;
            if index != 0 {
                query.push_str(", ");
            }
            query.push_str(value);
            if named {
                query.push_str(" AS ");
                query.push_str(&cursor_argument_label(name));
            }
        }
        Ok(self.raw_expr(&query, EXPR))
    }

    fn simple_fetch(&mut self, lineno: i64, is_move: bool) -> Result<J> {
        let mut direction = 0_i64; // FetchDirection: forward, backward, absolute, relative
        let mut how_many = 1_i64;
        let mut multiple = false;
        let mut expr = J::Omit;
        let mut separator = true;
        if self.eat("next") {
        } else if self.eat("prior") {
            direction = 1;
        } else if self.eat("first") {
            direction = 2;
        } else if self.eat("last") {
            direction = 2;
            how_many = -1;
        } else if self.at("absolute") || self.at("relative") {
            direction = if self.at("absolute") { 2 } else { 3 };
            self.bump()?;
            expr = self.simple_expression(&["from", "in"])?;
        } else if self.eat("all") {
            how_many = i64::MAX;
            multiple = true;
        } else if self.at("forward") || self.at("backward") {
            direction = i64::from(self.at("backward"));
            self.bump()?;
            if self.eat("all") {
                how_many = i64::MAX;
                multiple = true;
            } else if !self.at("from") && !self.at("in") {
                expr = self.simple_expression(&["from", "in"])?;
                multiple = true;
            }
        } else if !self.at("from") && !self.at("in") {
            // A datum here wins over a count expression, even for MOVE n
            // IN c. This ambiguity is explicitly preserved by pl_gram.c.
            let (datum, _) = self.resolve_reference(self.pos)?;
            if datum.is_some() {
                separator = false;
            } else {
                expr = self.simple_expression(&["from", "in"])?;
                multiple = true;
            }
        }
        if separator && !self.eat("from") {
            self.require("in")?;
        }
        let curvar = self.simple_cursor()?;
        let target = if is_move {
            J::Omit
        } else {
            self.require("into")?;
            let id = self.target_list()?;
            self.datum_json(id)?
        };
        if multiple && !is_move {
            return Err(self.error("FETCH statement cannot return multiple rows"));
        }
        Ok(self.tree.node(
            "PLpgSQL_stmt_fetch",
            [
                ("lineno", nz(lineno)),
                ("curvar", nz(curvar as i64)),
                ("target", target),
                ("direction", direction.into()),
                ("how_many", nz(how_many)),
                ("expr", expr),
                ("is_move", yes(is_move)),
                ("returns_multiple_rows", yes(multiple)),
            ],
        ))
    }

    fn simple_raise(&mut self, lineno: i64) -> Result<J> {
        let levels = [
            ("exception", 21_i64),
            ("warning", 19),
            ("notice", 18),
            ("info", 17),
            ("log", 15),
            ("debug", 14),
        ];
        let mut level = 21;
        let mut condname = J::Omit;
        let mut message = J::Omit;
        let mut params = Vec::new();
        let mut options = Vec::new();
        if !self.at(";") {
            if let Some((_, value)) = levels.into_iter().find(|(word, _)| self.at(word)) {
                level = value;
                self.bump()?;
            }
            if self.scan.is_sconst(self.pos) {
                let text = self.sconst()?;
                while self.eat(",") {
                    params.push(self.simple_expression(&[",", ";", "using"])?);
                }
                if raise_parameters(&text) != params.len() {
                    return Err(self.error("RAISE message parameter count does not match"));
                }
                message = text.into();
            } else if !self.at("using") {
                let condition = if self.eat("sqlstate") {
                    let code = self.sconst()?;
                    if !sqlstate(&code) {
                        return Err(self.error("invalid SQLSTATE code"));
                    }
                    code
                } else {
                    let name = self.name()?;
                    if !super::conditions::known(&name) {
                        return Err(
                            self.error(format!("unrecognized exception condition \"{name}\""))
                        );
                    }
                    name
                };
                condname = condition.into();
            }
            if self.eat("using") {
                let names = [
                    "errcode",
                    "message",
                    "detail",
                    "hint",
                    "column",
                    "constraint",
                    "datatype",
                    "table",
                    "schema",
                ];
                loop {
                    let kind = names
                        .iter()
                        .position(|name| self.at(name))
                        .ok_or_else(|| self.error("unrecognized RAISE statement option"))?;
                    self.bump()?;
                    if !self.eat(":=") {
                        self.require("=")?;
                    }
                    let expr = self.simple_expression(&[",", ";"])?;
                    options.push(self.tree.node(
                        "PLpgSQL_raise_option",
                        [("opt_type", kind.into()), ("expr", expr)],
                    ));
                    if !self.eat(",") {
                        break;
                    }
                }
            }
        }
        let params = if params.is_empty() {
            J::Omit
        } else {
            self.tree.array(params)
        };
        let options = if options.is_empty() {
            J::Omit
        } else {
            self.tree.array(options)
        };
        Ok(self.tree.node(
            "PLpgSQL_stmt_raise",
            [
                ("lineno", nz(lineno)),
                ("elog_level", nz(level)),
                ("condname", condname),
                ("message", message),
                ("params", params),
                ("options", options),
            ],
        ))
    }

    fn simple_execsql(&mut self, lineno: i64) -> Result<J> {
        // PG17 pl_gram.y stmt_execsql starts with an unparenthesized SQL
        // command keyword (not `(` and not `TABLE`), whereas query contexts
        // (FOR, RETURN QUERY, OPEN, DECLARE CURSOR) allow both.
        if self.at("(") || self.at("table") {
            return Err(self.error("expected a SQL statement"));
        }
        let start = self.offset();
        let import = self.at("import");
        let create = self.at("create");
        let mut head = Vec::new();
        let mut routine = false;
        let mut parens = 0_usize;
        let mut blocks = 0_usize;
        let mut previous_insert = false;
        let mut previous_merge = false;
        let mut redaction = None;
        let mut strict = false;
        let mut target = J::Omit;
        let mut reference_end = self.pos;
        while !(self.at(";") && parens == 0 && blocks == 0) {
            if self.text().is_empty() {
                return Err(self.error("unexpected end of SQL statement"));
            }
            if self.pos >= reference_end {
                let (_, consumed) = self.resolve_reference(self.pos)?;
                reference_end = self.pos + consumed;
            }
            if create && head.len() < 4 {
                head.push(self.text().to_ascii_lowercase());
                routine = head
                    .get(1)
                    .is_some_and(|word| word == "function" || word == "procedure")
                    || (head.get(1).is_some_and(|word| word == "or")
                        && head.get(2).is_some_and(|word| word == "replace")
                        && head
                            .get(3)
                            .is_some_and(|word| word == "function" || word == "procedure"));
            }
            if self.at("(") {
                parens += 1;
            } else if self.at(")") {
                parens = parens.saturating_sub(1);
            }
            if routine && parens == 0 {
                if self.at("begin") || self.at("case") {
                    blocks += 1;
                } else if self.at("end") {
                    blocks = blocks.saturating_sub(1);
                }
            }
            if self.at("into") && !previous_insert && !previous_merge && !import {
                if redaction.is_some() {
                    return Err(self.error("INTO specified more than once"));
                }
                let into_start = self.offset();
                self.bump()?;
                strict = self.eat("strict");
                let id = self.target_list()?;
                target = self.datum_json(id)?;
                redaction = Some((into_start, self.offset()));
                previous_insert = false;
                previous_merge = false;
            } else {
                previous_insert = self.at("insert");
                previous_merge = self.at("merge");
                self.bump()?;
            }
        }
        let end = self.offset();
        let query = if let Some((from, to)) = redaction {
            let before = self
                .sql
                .get(start..from)
                .ok_or_else(|| self.error("invalid INTO span"))?;
            let after = self
                .sql
                .get(to..end)
                .ok_or_else(|| self.error("invalid SQL span"))?;
            let width = to
                .checked_sub(from)
                .ok_or_else(|| self.error("invalid INTO span"))?;
            format!("{before}{}{after}", " ".repeat(width))
        } else {
            self.sql
                .get(start..end)
                .ok_or_else(|| self.error("invalid SQL span"))?
                .to_owned()
        };
        if query.trim().is_empty() {
            return Err(self.error("missing SQL statement"));
        }
        let sqlstmt = self.expr(query.trim_end_matches(sql_space), SQL)?;
        Ok(self.tree.node(
            "PLpgSQL_stmt_execsql",
            [
                ("lineno", nz(lineno)),
                ("sqlstmt", sqlstmt),
                ("into", yes(redaction.is_some())),
                ("strict", yes(strict)),
                ("target", target),
            ],
        ))
    }
}

fn sql_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

fn cursor_argument_label(name: &str) -> String {
    let mut bytes = name.bytes();
    let safe = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    let keyword = crate::keywords::lookup_keyword(name);
    if safe
        && keyword.is_none_or(|word| word.kind == crate::protobuf::KeywordKind::UnreservedKeyword)
    {
        name.into()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn sqlstate(code: &str) -> bool {
    code.len() == 5
        && code
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

fn raise_parameters(message: &str) -> usize {
    let mut bytes = message.bytes().peekable();
    let mut count = 0;
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if bytes.peek() == Some(&b'%') {
                bytes.next();
            } else {
                count += 1;
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::{cursor_argument_label, raise_parameters, sql_space, sqlstate};

    #[test]
    fn raise_placeholders_skip_pairs_and_count_trailing_percent() {
        for (message, count) in [
            ("", 0),
            ("%", 1),
            ("%%", 0),
            ("%%%", 1),
            ("%%%%", 0),
            ("é % / %% / %", 2),
        ] {
            assert_eq!(raise_parameters(message), count, "{message:?}");
        }
    }

    #[test]
    fn explicit_sqlstate_is_five_ascii_uppercase_letters_or_digits() {
        for code in ["00000", "22012", "P0001", "ZZZZZ"] {
            assert!(sqlstate(code), "{code}");
        }
        for code in ["", "2201", "220120", "p0001", "22é0", "22 12"] {
            assert!(!sqlstate(code), "{code}");
        }
    }

    #[test]
    fn named_cursor_labels_use_postgres_identifier_quoting() {
        for (name, quoted) in [
            ("arg_1", "arg_1"),
            ("abort", "abort"),
            ("select", "\"select\""),
            ("Arg", "\"Arg\""),
            ("é", "\"é\""),
            ("a\"b", "\"a\"\"b\""),
        ] {
            assert_eq!(cursor_argument_label(name), quoted);
        }
    }

    #[test]
    fn only_scanner_whitespace_is_trimmed() {
        assert_eq!("x \t\r\n\x0b\x0c".trim_end_matches(sql_space), "x");
        assert_eq!("x\u{a0}".trim_end_matches(sql_space), "x\u{a0}");
    }
}
