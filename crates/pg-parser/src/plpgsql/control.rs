//! Compound statements. The pending blocks live on the heap, including the
//! partially parsed branches of IF, CASE, and exception handlers.

use crate::values::numbers;
use crate::{Error, Result};

use super::{nz, yes, Datum, Parser, INT, J, MAX_DEPTH, TEXT};

type Fields = Vec<(&'static str, J)>;

struct Frame<'a> {
    line: i64,
    body: Vec<J>,
    label: Option<String>,
    form: Form<'a>,
}

enum Form<'a> {
    Block {
        statements: Option<J>,
        handlers: Vec<J>,
        current: J,
    },
    Loop {
        tag: &'static str,
        fields: Fields,
    },
    If {
        cond: J,
        then_body: Option<J>,
        elsifs: Vec<J>,
        current: Option<(i64, J)>,
        have_else: bool,
    },
    Case {
        test: J,
        whens: Vec<(i64, &'a str, J)>,
        current: Option<(i64, &'a str)>,
        have_else: bool,
    },
}

impl<'a> Parser<'a> {
    pub(super) fn action(&mut self) -> Result<J> {
        let label = self.label()?;
        let root = self.block(label)?;
        let mut stack = vec![root];
        loop {
            let frame = stack
                .last_mut()
                .ok_or_else(|| self.error("expected a block"))?;
            if self.at("end") {
                let frame = stack.pop().ok_or_else(|| self.error("unexpected END"))?;
                if let Some(parent) = stack.last_mut() {
                    let node = self.close(frame, false)?;
                    parent.body.push(node);
                    continue;
                }
                let action = self.close(frame, true)?;
                if !self.text().is_empty() {
                    return Err(self.error("unexpected text after PL/pgSQL block"));
                }
                return Ok(action);
            }
            if self.branch(frame)? {
                continue;
            }
            if matches!(
                &frame.form,
                Form::Case {
                    current: None,
                    have_else: false,
                    ..
                }
            ) {
                return Err(self.error("CASE requires WHEN"));
            }
            let label = self.label()?;
            if label.is_some() || self.is_compound() {
                if stack.len() >= MAX_DEPTH {
                    return Err(Error::RecursionLimit {
                        limit: MAX_DEPTH,
                        offset: self.base_offset.saturating_add(self.offset()),
                    });
                }
                stack.push(self.open(label)?);
            } else {
                let statement = if self.at("exit") || self.at("continue") {
                    self.exit()?
                } else {
                    self.simple()?
                };
                if statement != J::Omit {
                    frame.body.push(statement);
                }
            }
        }
    }

    fn label(&mut self) -> Result<Option<String>> {
        if self.eat("<<") {
            let label = self.name()?;
            self.require(">>")?;
            Ok(Some(label))
        } else {
            Ok(None)
        }
    }

    fn is_compound(&self) -> bool {
        [
            "begin", "declare", "loop", "while", "for", "foreach", "if", "case",
        ]
        .iter()
        .any(|kind| self.at(kind))
    }

    fn block(&mut self, label: Option<String>) -> Result<Frame<'a>> {
        self.push_scope(label.clone(), false);
        self.declarations()?;
        let line = self.line();
        self.require("begin")?;
        if self.at(";") {
            return Err(self.error("unexpected semicolon after BEGIN"));
        }
        Ok(Frame {
            line,
            body: Vec::new(),
            label,
            form: Form::Block {
                statements: None,
                handlers: Vec::new(),
                current: J::Omit,
            },
        })
    }

    fn open(&mut self, label: Option<String>) -> Result<Frame<'a>> {
        if self.at("begin") || self.at("declare") {
            return self.block(label);
        }
        let line = self.line();
        let form = if label.is_none() && self.eat("if") {
            let cond = self.read_expr(&["then"], 2)?;
            self.require("then")?;
            Form::If {
                cond,
                then_body: None,
                elsifs: Vec::new(),
                current: None,
                have_else: false,
            }
        } else if label.is_none() && self.eat("case") {
            let test = if self.at("when") {
                J::Omit
            } else {
                self.read_expr(&["when"], 2)?
            };
            Form::Case {
                test,
                whens: Vec::new(),
                current: None,
                have_else: false,
            }
        } else {
            self.push_scope(label.clone(), true);
            self.loop_header()?
        };
        Ok(Frame {
            line,
            body: Vec::new(),
            label,
            form,
        })
    }

    fn loop_header(&mut self) -> Result<Form<'a>> {
        if self.eat("loop") {
            return Ok(Form::Loop {
                tag: "PLpgSQL_stmt_loop",
                fields: Vec::new(),
            });
        }
        let (tag, fields) = if self.eat("while") {
            (
                "PLpgSQL_stmt_while",
                vec![("cond", self.read_expr(&["loop"], 2)?)],
            )
        } else if self.eat("foreach") {
            let target_line = self.line();
            let id = self.var_target()?;
            let id = if self.at(",") {
                self.scalar_list(id, target_line)?
            } else {
                id
            };
            let slice = if self.eat("slice") {
                let n = numbers::integer(self.text())
                    .ok_or_else(|| self.error("expected SLICE integer"))?;
                self.bump()?;
                i64::from(n)
            } else {
                0
            };
            self.require("in")?;
            self.require("array")?;
            let expr = self.read_expr(&["loop"], 2)?;
            (
                "PLpgSQL_stmt_foreach_a",
                vec![
                    ("varno", nz(id as i64)),
                    ("slice", nz(slice)),
                    ("expr", expr),
                ],
            )
        } else if self.eat("for") {
            self.for_header()?
        } else {
            return Err(self.error("expected a loop or block after label"));
        };
        self.require("loop")?;
        Ok(Form::Loop { tag, fields })
    }

    fn for_header(&mut self) -> Result<(&'static str, Fields)> {
        let line = self.line();
        let start = self.pos;
        let name = self.name()?;
        self.last_target_name = Some(name.clone());
        let mut target = self.lookup(&name);
        if self.at(".") {
            self.pos = start;
            target = Some(self.var_target()?);
        }
        let multi = self.at(",");
        if multi {
            target = Some(self.for_target(target, line)?);
        }
        self.require("in")?;

        if self.eat("execute") {
            let query = self.read_expr(&["using", "loop"], 2)?;
            let mut params = Vec::new();
            if self.eat("using") {
                loop {
                    params.push(self.read_expr(&[",", "loop"], 2)?);
                    if !self.eat(",") {
                        break;
                    }
                }
            }
            let params = self.tree.list(params);
            let var = self.query_target(target, line)?;
            return Ok((
                "PLpgSQL_stmt_dynfors",
                vec![("var", var), ("query", query), ("params", params)],
            ));
        }

        let reverse = self.eat("reverse");
        if !reverse {
            if let Ok(cursor_name) = self.scan.name(self.pos) {
                if let Some(id) = self.lookup(&cursor_name) {
                    if self.datum(id)?.is_cursor {
                        if multi || self.datum(id)?.cursor_query == J::Omit {
                            return Err(
                                self.error("cursor FOR requires one target and a bound cursor")
                            );
                        }
                        self.bump()?;
                        let argquery = self.simple_cursor_args(id)?;
                        let id_var =
                            self.add_named(Datum::variable(name, line, "record".into()))?;
                        let var = self.datum_json(id_var)?;
                        return Ok((
                            "PLpgSQL_stmt_forc",
                            vec![
                                ("var", var),
                                ("curvar", nz(id as i64)),
                                ("argquery", argquery),
                            ],
                        ));
                    }
                }
            }
        }

        let sql = self.read(&["..", "loop"])?;
        if self.eat("..") {
            if multi {
                return Err(self.error("integer FOR requires one target"));
            }
            let lower = self.expr(sql, 2)?;
            let upper = self.read_expr(&["by", "loop"], 2)?;
            let step = if self.eat("by") {
                self.read_expr(&["loop"], 2)?
            } else {
                J::Omit
            };
            let id = self.add_named(Datum::variable(name, line, INT.into()))?;
            let var = self.datum_json(id)?;
            Ok((
                "PLpgSQL_stmt_fori",
                vec![
                    ("var", var),
                    ("lower", lower),
                    ("upper", upper),
                    ("step", step),
                    ("reverse", yes(reverse)),
                ],
            ))
        } else {
            if reverse {
                return Err(self.error("REVERSE requires an integer FOR loop"));
            }
            let query = self.expr(sql, 0)?;
            let var = self.query_target(target, line)?;
            Ok(("PLpgSQL_stmt_fors", vec![("var", var), ("query", query)]))
        }
    }

    fn query_target(&mut self, target: Option<usize>, line: i64) -> Result<J> {
        let id = self.for_target(target, line)?;
        self.datum_json(id)
    }

    fn branch(&mut self, frame: &mut Frame<'a>) -> Result<bool> {
        match &mut frame.form {
            Form::Block {
                statements,
                handlers,
                current,
            } => {
                if self.at("exception") {
                    if statements.is_some() {
                        return Err(self.error("a block can have only one EXCEPTION section"));
                    }
                    let line = self.line();
                    self.bump()?;
                    for name in ["sqlstate", "sqlerrm"] {
                        let mut datum = Datum::variable(name.into(), line, TEXT.into());
                        datum.constant = true;
                        let id = self.add(datum);
                        self.bind(name.into(), id)?;
                    }
                    *statements = Some(self.tree.list(std::mem::take(&mut frame.body)));
                    self.require("when")?;
                } else if statements.is_some() && self.eat("when") {
                    handlers.push(self.exception(
                        std::mem::replace(current, J::Omit),
                        std::mem::take(&mut frame.body),
                    ));
                } else {
                    return Ok(false);
                }
                *current = self.conditions()?;
            }
            Form::If {
                then_body,
                elsifs,
                current,
                have_else,
                ..
            } => {
                let line = self.line();
                let elseif = self.eat("elsif") || self.eat("elseif");
                if !elseif && !self.eat("else") {
                    return Ok(false);
                }
                if *have_else {
                    return Err(self.error("unexpected branch after ELSE"));
                }
                let body = self.tree.list(std::mem::take(&mut frame.body));
                if let Some((line, cond)) = current.take() {
                    elsifs.push(self.elsif(line, cond, body));
                } else {
                    *then_body = Some(body);
                }
                if elseif {
                    let cond = self.read_expr(&["then"], 2)?;
                    self.require("then")?;
                    *current = Some((line, cond));
                } else {
                    *have_else = true;
                }
            }
            Form::Case {
                whens,
                current,
                have_else,
                ..
            } => {
                let line = self.line();
                let when = self.eat("when");
                if !when && !self.eat("else") {
                    return Ok(false);
                }
                if *have_else || (!when && current.is_none()) {
                    return Err(self.error("unexpected CASE branch"));
                }
                if let Some((line, sql)) = current.take() {
                    let body = self.tree.list(std::mem::take(&mut frame.body));
                    whens.push((line, sql, body));
                }
                if when {
                    let sql = self.read(&["then"])?;
                    self.validate(sql, 2)?;
                    self.require("then")?;
                    *current = Some((line, sql));
                } else {
                    *have_else = true;
                }
            }
            Form::Loop { .. } => return Ok(false),
        }
        Ok(true)
    }

    fn close(&mut self, frame: Frame<'a>, root: bool) -> Result<J> {
        let Frame {
            line,
            mut body,
            label,
            form,
        } = frame;
        self.require("end")?;
        let label_field = label.as_deref().map_or(J::Omit, J::from);
        let lineno = ("lineno", line.into());

        let node = match form {
            Form::Block {
                statements,
                mut handlers,
                current,
            } => {
                self.end_label(label.as_deref())?;
                self.scope.pop();
                // add_dummy_return puts the RETURN in a new outer block when
                // the root block has an EXCEPTION section. A DO body compiles
                // with pl_comp.c's add_dummy_return, where a root label does
                // too, so that `EXIT label` cannot skip it (report 3at9he).
                let wrap = root && (statements.is_some() || (self.inline && label.is_some()));
                let block = if let Some(statements) = statements {
                    handlers.push(self.exception(current, body));
                    let handlers = self.tree.array(handlers);
                    let exceptions = self
                        .tree
                        .node("PLpgSQL_exception_block", [("exc_list", handlers)]);
                    self.tree.node(
                        "PLpgSQL_stmt_block",
                        [
                            lineno,
                            ("label", label_field),
                            ("body", statements),
                            ("exceptions", exceptions),
                        ],
                    )
                } else {
                    if root
                        && !wrap
                        && !body
                            .last()
                            .is_some_and(|stmt| self.tree.has_tag(stmt, "PLpgSQL_stmt_return"))
                    {
                        body.push(self.tree.node("PLpgSQL_stmt_return", []));
                    }
                    let body = self.tree.list(body);
                    self.tree.node(
                        "PLpgSQL_stmt_block",
                        [lineno, ("label", label_field), ("body", body)],
                    )
                };
                if wrap {
                    let ret = self.tree.node("PLpgSQL_stmt_return", []);
                    let body = self.tree.array(vec![block, ret]);
                    self.tree.node("PLpgSQL_stmt_block", [("body", body)])
                } else {
                    block
                }
            }
            Form::Loop { tag, mut fields } => {
                self.require("loop")?;
                self.end_label(label.as_deref())?;
                self.scope.pop();
                fields.extend([
                    lineno,
                    ("label", label_field),
                    ("body", self.tree.list(body)),
                ]);
                self.tree.node(tag, fields)
            }
            Form::If {
                cond,
                mut then_body,
                mut elsifs,
                current,
                have_else,
            } => {
                self.require("if")?;
                let body = self.tree.list(body);
                let else_body = if have_else {
                    body
                } else {
                    if let Some((line, cond)) = current {
                        elsifs.push(self.elsif(line, cond, body));
                    } else {
                        then_body = Some(body);
                    }
                    J::Omit
                };
                let elsifs = self.tree.list(elsifs);
                self.tree.node(
                    "PLpgSQL_stmt_if",
                    [
                        lineno,
                        ("cond", cond),
                        ("then_body", then_body.unwrap_or(J::Omit)),
                        ("elsif_list", elsifs),
                        ("else_body", else_body),
                    ],
                )
            }
            Form::Case {
                test,
                mut whens,
                current,
                have_else,
            } => {
                self.require("case")?;
                let body = self.tree.list(body);
                let else_body = if have_else {
                    body
                } else if let Some((line, sql)) = current {
                    whens.push((line, sql, body));
                    J::Omit
                } else {
                    return Err(self.error("CASE requires at least one WHEN branch"));
                };
                let (name, id) = if test == J::Omit {
                    (None, 0)
                } else {
                    let name = format!("__Case__Variable_{}__", self.datums.len());
                    // PG17 make_case binds the compiler variable without the
                    // duplicate-name check used for user declarations.
                    let id = self.add(Datum::variable(name.clone(), line, INT.into()));
                    self.bind(name.clone(), id)?;
                    (Some(name), id as i64)
                };
                let mut arms = Vec::with_capacity(whens.len());
                for (line, sql, body) in whens {
                    let expr = if let Some(name) = &name {
                        self.raw_expr(&format!("\"{name}\" IN ({sql})"), 2)
                    } else {
                        self.raw_expr(sql, 2)
                    };
                    arms.push(self.tree.node(
                        "PLpgSQL_case_when",
                        [("lineno", line.into()), ("expr", expr), ("stmts", body)],
                    ));
                }
                let arms = self.tree.array(arms);
                self.tree.node(
                    "PLpgSQL_stmt_case",
                    [
                        lineno,
                        ("t_expr", test),
                        ("t_varno", nz(id)),
                        ("case_when_list", arms),
                        ("have_else", yes(have_else)),
                        ("else_stmts", else_body),
                    ],
                )
            }
        };
        if root {
            self.eat(";");
        } else {
            self.require(";")?;
        }
        Ok(node)
    }

    fn elsif(&mut self, line: i64, cond: J, stmts: J) -> J {
        self.tree.node(
            "PLpgSQL_if_elsif",
            [("lineno", line.into()), ("cond", cond), ("stmts", stmts)],
        )
    }

    fn exception(&mut self, conditions: J, body: Vec<J>) -> J {
        let action = self.tree.list(body);
        self.tree.node(
            "PLpgSQL_exception",
            [("conditions", conditions), ("action", action)],
        )
    }

    fn conditions(&mut self) -> Result<J> {
        let mut conditions = Vec::new();
        loop {
            let mut name = self.name()?;
            let count = if name == "sqlstate" {
                name = self.sconst()?;
                if name.len() != 5
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
                {
                    return Err(self.error("invalid SQLSTATE code"));
                }
                1
            } else if name == "others" {
                1
            } else {
                let count = super::conditions::count(&name);
                if count == 0 {
                    return Err(self.error(format!("unknown exception condition {name}")));
                }
                count
            };
            for _ in 0..count {
                conditions.push(
                    self.tree
                        .node("PLpgSQL_condition", [("condname", name.as_str().into())]),
                );
            }
            if !self.eat("or") {
                break;
            }
        }
        self.require("then")?;
        Ok(self.tree.array(conditions))
    }

    fn end_label(&mut self, label: Option<&str>) -> Result<()> {
        if !self.text().is_empty() && !self.at(";") {
            let found = self.name()?;
            if label != Some(found.as_str()) {
                return Err(self.error("end label does not match opening label"));
            }
        }
        Ok(())
    }

    fn exit(&mut self) -> Result<J> {
        let line = self.line();
        let is_exit = self.eat("exit");
        if !is_exit {
            self.require("continue")?;
        }
        let label = if self.at("when") || self.at(";") {
            None
        } else {
            Some(self.name()?)
        };
        let target = self.scope.iter().rev().find(|scope| {
            if let Some(label) = &label {
                scope.label.as_ref() == Some(label)
            } else {
                scope.is_loop
            }
        });
        if !target.is_some_and(|scope| scope.is_loop || is_exit && label.is_some()) {
            return Err(self.error("EXIT or CONTINUE has no matching loop or block"));
        }
        let cond = if self.eat("when") {
            self.read_expr(&[";"], 2)?
        } else {
            J::Omit
        };
        self.require(";")?;
        Ok(self.tree.node(
            "PLpgSQL_stmt_exit",
            [
                ("lineno", line.into()),
                ("is_exit", yes(is_exit)),
                ("label", label.map_or(J::Omit, J::from)),
                ("cond", cond),
            ],
        ))
    }
}
