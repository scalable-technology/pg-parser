//! PostgreSQL 17 WINDOW definitions, OVER clauses and frame bounds.

use super::names::is_col_id;
use super::operators::prefix_operator;
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{node, Node, Token as PgToken, WindowDef};

// parsenodes.h. End-bound flags are the corresponding start flag shifted left.
const NONDEFAULT: i32 = 1 << 0;
const RANGE: i32 = 1 << 1;
const ROWS: i32 = 1 << 2;
const GROUPS: i32 = 1 << 3;
const BETWEEN: i32 = 1 << 4;
const UNBOUNDED_PRECEDING: i32 = 1 << 5;
const UNBOUNDED_FOLLOWING: i32 = 1 << 7;
const CURRENT_ROW: i32 = 1 << 9;
const OFFSET_PRECEDING: i32 = 1 << 11;
const OFFSET_FOLLOWING: i32 = 1 << 13;
const EXCLUDE_CURRENT_ROW: i32 = 1 << 15;
const EXCLUDE_GROUP: i32 = 1 << 16;
const EXCLUDE_TIES: i32 = 1 << 17;
const DEFAULTS: i32 = RANGE | UNBOUNDED_PRECEDING | (CURRENT_ROW << 1);

struct Bound<'a> {
    at: &'a Token,
    flag: i32,
    offset: Option<Box<Node>>,
    height: usize,
}

impl<'a> Parser<'a> {
    #[inline(never)]
    pub(super) fn read_window_clause(&mut self) -> Result<Vec<Node>> {
        let mut windows = Vec::new();
        let mut tallest = 0;
        loop {
            let name = self.read_col_id()?;
            self.require_keyword(PgToken::As)?;
            let mut window = self.read_window_specification()?;
            tallest = tallest.max(self.height);
            window.name = name;
            windows.push(Node {
                node: Some(node::Node::WindowDef(window)),
            });
            if !self.eat_kind(TokenKind::Comma) {
                self.height = tallest;
                return Ok(windows);
            }
        }
    }

    #[inline(never)]
    pub(super) fn read_over_clause(&mut self) -> Result<Box<WindowDef>> {
        self.require_keyword(PgToken::Over)?;
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        if at.kind == TokenKind::LParen {
            return self.read_window_specification();
        }
        self.height = 0;
        Ok(Box::new(WindowDef {
            name: self.read_col_id()?,
            frame_options: DEFAULTS,
            location: offset_i32(at.span.start)?,
            ..Default::default()
        }))
    }

    #[inline(never)]
    fn read_window_specification(&mut self) -> Result<Box<WindowDef>> {
        let open = self.require_kind(TokenKind::LParen)?;
        // A nested window retains both the call reader and the frame or
        // sort reader while reading the next expression.
        const WINDOW_LEVELS: usize = 16;
        self.enter_levels(open, WINDOW_LEVELS)?;
        let mut window = Box::new(WindowDef {
            frame_options: DEFAULTS,
            location: offset_i32(open.span.start)?,
            ..Default::default()
        });
        self.read_window_parts(&mut window)?;
        self.require_kind(TokenKind::RParen)?;
        self.depth -= WINDOW_LEVELS;
        Ok(window)
    }

    #[inline(never)]
    fn read_window_parts(&mut self, window: &mut WindowDef) -> Result<()> {
        if self.peek().is_some_and(|t| {
            is_col_id(&t.kind)
                && ![
                    PgToken::Partition,
                    PgToken::Range,
                    PgToken::Rows,
                    PgToken::Groups,
                ]
                .into_iter()
                .any(|id| is_keyword(t, id))
        }) {
            window.refname = self.read_col_id()?;
        }
        let mut height = 0;
        if self.eat_keyword(PgToken::Partition) {
            self.require_keyword(PgToken::By)?;
            loop {
                self.expect_expression_start()?;
                window.partition_clause.push(*self.parse_expr()?);
                height = height.max(self.height + 1);
                if !self.eat_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Order)) {
            let sort = self.read_sort_clause()?;
            window.order_clause = sort.items;
            height = height.max(sort.height + 1);
        }
        let mode = if self.eat_keyword(PgToken::Range) {
            RANGE
        } else if self.eat_keyword(PgToken::Rows) {
            ROWS
        } else if self.eat_keyword(PgToken::Groups) {
            GROUPS
        } else {
            self.height = height;
            return Ok(());
        };
        window.frame_options = NONDEFAULT | mode;
        self.read_window_frame(window)?;
        self.height = height.max(self.height);
        Ok(())
    }

    #[inline(never)]
    fn read_window_frame(&mut self, window: &mut WindowDef) -> Result<()> {
        let between = self.eat_frame_between()?;
        let start = self.read_window_bound()?;
        let end = if between {
            self.require_keyword(PgToken::And)?;
            Some(self.read_window_bound()?)
        } else {
            None
        };
        if start.flag == UNBOUNDED_FOLLOWING {
            return Err(frame_error(
                start.at,
                "frame start cannot be UNBOUNDED FOLLOWING",
            ));
        }
        let mut height = start.height;
        window.frame_options |= start.flag;
        window.start_offset = start.offset;
        if let Some(end) = end {
            let message = match (start.flag, end.flag) {
                (_, UNBOUNDED_PRECEDING) => Some("frame end cannot be UNBOUNDED PRECEDING"),
                (CURRENT_ROW, OFFSET_PRECEDING) => {
                    Some("frame starting from current row cannot have preceding rows")
                }
                (OFFSET_FOLLOWING, OFFSET_PRECEDING | CURRENT_ROW) => {
                    Some("frame starting from following row cannot have preceding rows")
                }
                _ => None,
            };
            if let Some(message) = message {
                return Err(frame_error(end.at, message));
            }
            window.frame_options |= BETWEEN | (end.flag << 1);
            window.end_offset = end.offset;
            height = height.max(end.height);
        } else {
            if start.flag == OFFSET_FOLLOWING {
                return Err(frame_error(
                    start.at,
                    "frame starting from following row cannot end with current row",
                ));
            }
            window.frame_options |= CURRENT_ROW << 1;
        }
        if self.eat_keyword(PgToken::Exclude) {
            window.frame_options |= if self.eat_keyword(PgToken::CurrentP) {
                self.require_keyword(PgToken::Row)?;
                EXCLUDE_CURRENT_ROW
            } else if self.eat_keyword(PgToken::GroupP) {
                EXCLUDE_GROUP
            } else if self.eat_keyword(PgToken::Ties) {
                EXCLUDE_TIES
            } else {
                self.require_keyword(PgToken::No)?;
                self.require_keyword(PgToken::Others)?;
                0
            };
        }
        self.height = height;
        Ok(())
    }

    /// BETWEEN is itself a ColId. The frame keyword wins when the next
    /// token can start the first bound. An infix-only token or indirection
    /// selects the single offset expression instead.
    fn eat_frame_between(&mut self) -> Result<bool> {
        if !self.peek().is_some_and(|t| is_keyword(t, PgToken::Between)) {
            return Ok(false);
        }
        if let Some(next) = self.tokens.get(self.pos + 1) {
            match next.kind {
                TokenKind::Keyword {
                    token:
                        PgToken::Between
                        | PgToken::Like
                        | PgToken::Ilike
                        | PgToken::Similar
                        | PgToken::NotLa,
                    ..
                } => return Err(self.syntax(Some(next))),
                TokenKind::Keyword {
                    token:
                        PgToken::And
                        | PgToken::Or
                        | PgToken::Collate
                        | PgToken::InP
                        | PgToken::Is
                        | PgToken::Isnull
                        | PgToken::Notnull,
                    ..
                }
                | TokenKind::Dot
                | TokenKind::LBracket
                | TokenKind::Typecast => return Ok(false),
                TokenKind::Operator if prefix_operator(self.sql, next).is_none() => {
                    return Ok(false)
                }
                _ => {}
            }
        }
        self.bump();
        Ok(true)
    }

    #[inline(never)]
    fn read_window_bound(&mut self) -> Result<Bound<'a>> {
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        // These two keywords are also ColIds, so commit to the special
        // production only when its second token matches.
        let next = self.tokens.get(self.pos + 1);
        let special = if is_keyword(at, PgToken::Unbounded) {
            next.and_then(|t| {
                if is_keyword(t, PgToken::Preceding) {
                    Some(UNBOUNDED_PRECEDING)
                } else if is_keyword(t, PgToken::Following) {
                    Some(UNBOUNDED_FOLLOWING)
                } else {
                    None
                }
            })
        } else if is_keyword(at, PgToken::CurrentP)
            && next.is_some_and(|t| is_keyword(t, PgToken::Row))
        {
            Some(CURRENT_ROW)
        } else {
            None
        };
        if let Some(flag) = special {
            self.bump();
            self.bump();
            return Ok(Bound {
                at,
                flag,
                offset: None,
                height: 0,
            });
        }
        if let Some(err) = self.clause_expr_start_error() {
            return Err(err);
        }
        let offset = self.parse_expr()?;
        let flag = if self.eat_keyword(PgToken::Preceding) {
            OFFSET_PRECEDING
        } else {
            self.require_keyword(PgToken::Following)?;
            OFFSET_FOLLOWING
        };
        Ok(Bound {
            at,
            flag,
            offset: Some(offset),
            height: self.height + 1,
        })
    }
}

fn frame_error(at: &Token, message: &str) -> Error {
    Error::Syntax {
        message: message.into(),
        offset: at.span.start,
    }
}
