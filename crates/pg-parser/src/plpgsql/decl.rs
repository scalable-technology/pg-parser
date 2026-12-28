//! Declarations and bound cursor compilation.

use super::{Datum, Kind, Parser, CURSOR};
use crate::Result;

impl Parser<'_> {
    pub(super) fn declarations(&mut self) -> Result<()> {
        if !self.eat("declare") {
            return Ok(());
        }
        while !self.at("begin") {
            if self.eat("declare") {
                continue;
            }
            self.declaration()?;
        }
        Ok(())
    }

    fn declaration(&mut self) -> Result<()> {
        let line = self.line();
        let name = self.name()?;
        if self.eat("alias") {
            self.require("for")?;
            // `decl_aliasitem` (pl_gram.y): one, two or three names, looked
            // up as they are, so `r.x` of a record `r` names `r`.
            let target = self.name()?;
            let second = if self.eat(".") {
                Some(self.name()?)
            } else {
                None
            };
            let third = if second.is_some() && self.eat(".") {
                Some(self.name()?)
            } else {
                None
            };
            let id = self
                .ns_lookup(&target, second.as_deref(), third.as_deref())
                .map(|(id, _)| id)
                .ok_or_else(|| self.error("ALIAS FOR refers to an unknown variable"))?;
            self.require(";")?;
            return self.add_alias(name, id);
        }
        let constant = self.eat("constant");
        if !constant && (self.at("cursor") || self.at("no") || self.at("scroll")) {
            return self.declare_cursor(name, line);
        }
        let type_name = self.read_type()?;
        let mut datum = Datum::variable(name, line, type_name);
        datum.constant = constant;
        if self.eat("collate") {
            self.name()?;
            if self.eat(".") {
                self.name()?;
            }
            if !super::declaration_type_matches(&datum.type_name, "text") {
                return Err(self.error("collations are not supported by this type"));
            }
        }
        if self.eat("not") {
            self.require("null")?;
            datum.not_null = true;
        }
        if self.eat(":=") || self.eat("=") || self.eat("default") {
            datum.default = self.read_expr(&[";"], 2)?;
        } else if datum.not_null {
            return Err(self.error("a NOT NULL variable requires an initializer"));
        }
        self.require(";")?;
        self.add_named(datum)?;
        Ok(())
    }

    fn read_type(&mut self) -> Result<String> {
        // pl_gram.y's read_datatype stops at these followers even outside
        // cursor arguments. Unlike read_sql_construct, it stops at ';' or
        // an initializer even with an unfinished typmod. The reference's
        // parse_datatype shim retains that raw text without SQL validation.
        let start = self.offset();
        let mut parens = 0;
        loop {
            if self.text().is_empty() {
                return Err(self.error("incomplete data type declaration"));
            }
            if [";", "collate", "not", "=", ":=", "default"]
                .iter()
                .any(|word| self.at(word))
                || parens == 0 && (self.at(",") || self.at(")"))
            {
                break;
            }
            if self.at("(") {
                parens += 1;
                if parens > super::MAX_DEPTH {
                    return Err(crate::Error::RecursionLimit {
                        limit: super::MAX_DEPTH,
                        offset: self.base_offset.saturating_add(self.offset()),
                    });
                }
            } else if self.at(")") {
                parens -= 1;
            }
            self.bump()?;
        }
        let text = self
            .sql
            .get(start..self.offset())
            .filter(|text| !text.is_empty())
            .ok_or_else(|| self.error("missing data type declaration"))?;
        Ok(text.into())
    }

    fn declare_cursor(&mut self, name: String, line: i64) -> Result<()> {
        let options = self.scroll_options()?;
        self.require("cursor")?;
        self.push_scope(Some(name.clone()), false);
        let args = if self.eat("(") {
            let mut arguments = Vec::new();
            loop {
                let line = self.line();
                let name = self.name()?;
                let ty = self.read_type()?;
                arguments.push(self.add_named(Datum::variable(name, line, ty))?);
                if !self.eat(",") {
                    break;
                }
            }
            self.require(")")?;
            Some(self.add(Datum::row(line, arguments)))
        } else {
            None
        };
        if !self.eat("for") {
            self.require("is")?;
        }
        let query = self.read_expr(&[";"], 0)?;
        self.require(";")?;
        self.scope.pop();
        let mut datum = Datum::variable(name, line, CURSOR.into());
        datum.cursor_args = args;
        datum.cursor_query = query;
        datum.cursor_options = options;
        self.add_named(datum)?;
        Ok(())
    }

    pub(super) fn scroll_options(&mut self) -> Result<i64> {
        let scroll = if self.eat("no") {
            self.require("scroll")?;
            4
        } else if self.eat("scroll") {
            2
        } else {
            0
        };
        Ok(256 | scroll)
    }

    /// A row, record, or scalar list for a query FOR loop. The row is created
    /// before the loop's statements, so its index appears in datum order.
    pub(super) fn for_target(&mut self, id: Option<usize>, line: i64) -> Result<usize> {
        let id = id.ok_or_else(|| self.error("query FOR requires a record or scalar variable"))?;
        let datum = self.datum(id)?;
        if datum.constant {
            return Err(self.error(format!("variable \"{}\" is declared CONSTANT", datum.name)));
        }
        if matches!(datum.kind, Kind::Record | Kind::Row) {
            if self.at(",") {
                return Err(self.error("a record cannot be part of a scalar list"));
            }
            Ok(id)
        } else {
            self.scalar_list(id, line)
        }
    }
}
