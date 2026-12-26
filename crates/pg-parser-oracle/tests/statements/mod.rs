//! The statement tables of `statements.rs`, one file per M3 lane, so
//! parallel lane slices edit different files (M3a-0b). Each lane's
//! unsupported counts are pinned in its own baseline file,
//! `corpus/statements/<lane>-baseline.txt`, for the same reason.
//!
//! A row ([`Statement`]) is an id, its lane, a complete SQL statement with a
//! `{}` for each slot, the kind of each slot ([`Slot`]), the statement
//! contexts gram.y allows it in ([`Ctx`]), and optionally a nesting
//! generator ([`Nest`]). Each row was confirmed with `cargo run -p
//! pg-parser-oracle -- dump-ast "<sql>"`, its slots filled plainly
//! ([`Statement::plain`]); the sweep checks that again (the oracle must
//! accept each row alone, and accept it in exactly its allowed contexts).

pub mod cte;
pub mod dml;
pub mod from;
pub mod merge;
pub mod select;
pub mod table_func;
pub mod window;

use crate::common::operators::Names;
use crate::common::stack::{Frame, Shape};

/// The M3 lanes, one per parser module (`crates/pg-parser/src/parser`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// parser/select.rs (and sort.rs): the SELECT clauses, VALUES, TABLE,
    /// set operations, ORDER BY, LIMIT, locking.
    Select,
    /// parser/from.rs: FROM items, joins, function tables.
    From,
    /// parser/window.rs: OVER and the WINDOW clause.
    Window,
    /// parser/cte.rs: WITH, and the data-modifying CTEs (with dml.rs).
    Cte,
    /// parser/dml.rs: INSERT, ON CONFLICT, UPDATE, DELETE, RETURNING.
    Dml,
    /// parser/merge.rs: MERGE.
    Merge,
    /// parser/xmltable.rs and parser/json_table.rs: the table functions.
    TableFunc,
}

pub const LANES: [Lane; 7] = [
    Lane::Select,
    Lane::From,
    Lane::Window,
    Lane::Cte,
    Lane::Dml,
    Lane::Merge,
    Lane::TableFunc,
];

impl Lane {
    /// The lane's name: its table's and its baseline's file stem.
    pub fn id(self) -> &'static str {
        match self {
            Lane::Select => "select",
            Lane::From => "from",
            Lane::Window => "window",
            Lane::Cte => "cte",
            Lane::Dml => "dml",
            Lane::Merge => "merge",
            Lane::TableFunc => "table_func",
        }
    }

    /// The lane's statement table.
    pub fn rows(self) -> &'static [Statement] {
        match self {
            Lane::Select => select::ROWS,
            Lane::From => from::ROWS,
            Lane::Window => window::ROWS,
            Lane::Cte => cte::ROWS,
            Lane::Dml => dml::ROWS,
            Lane::Merge => merge::ROWS,
            Lane::TableFunc => table_func::ROWS,
        }
    }

    /// The text of the lane's baseline file.
    pub fn baseline(self) -> &'static str {
        match self {
            Lane::Select => include_str!("../../../../corpus/statements/select-baseline.txt"),
            Lane::From => include_str!("../../../../corpus/statements/from-baseline.txt"),
            Lane::Window => include_str!("../../../../corpus/statements/window-baseline.txt"),
            Lane::Cte => include_str!("../../../../corpus/statements/cte-baseline.txt"),
            Lane::Dml => include_str!("../../../../corpus/statements/dml-baseline.txt"),
            Lane::Merge => include_str!("../../../../corpus/statements/merge-baseline.txt"),
            Lane::TableFunc => {
                include_str!("../../../../corpus/statements/table_func-baseline.txt")
            }
        }
    }

    /// The path of the lane's baseline file, from the repository root.
    pub fn baseline_path(self) -> String {
        format!("corpus/statements/{}-baseline.txt", self.id())
    }
}

/// What a `{}` slot of a row takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// An expression: a WHERE, ON or HAVING condition, a GROUP BY item, a
    /// RETURNING item, a SET value, a VALUES item, a LIMIT count, a target.
    Expr,
    /// A `table_ref` or a `relation_expr`.
    Relation,
    /// A name: an alias, a CTE name, a column.
    Name,
    /// A sub-statement: a CTE body, an INSERT source, a FROM subquery.
    Stmt,
}

impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Slot::Expr => "expr",
            Slot::Relation => "relation",
            Slot::Name => "name",
            Slot::Stmt => "stmt",
        }
    }
}

/// A statement context a row is put in (the context family), `{}` the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctx {
    /// `SELECT (<row>)`: a scalar subquery.
    Scalar,
    /// `SELECT * FROM (<row>) s`.
    FromSubquery,
    /// `WITH w AS (<row>) SELECT 1`.
    CteBody,
    /// `INSERT INTO v <row>`.
    InsertSource,
    /// `<row> UNION SELECT 1`.
    SetLeft,
    /// `SELECT 1 UNION <row>`.
    SetRight,
    /// `(<row>)`: a parenthesized statement.
    Parens,
}

pub const CONTEXTS: [Ctx; 7] = [
    Ctx::Scalar,
    Ctx::FromSubquery,
    Ctx::CteBody,
    Ctx::InsertSource,
    Ctx::SetLeft,
    Ctx::SetRight,
    Ctx::Parens,
];

impl Ctx {
    pub fn id(self) -> &'static str {
        match self {
            Ctx::Scalar => "scalar",
            Ctx::FromSubquery => "from-subquery",
            Ctx::CteBody => "cte-body",
            Ctx::InsertSource => "insert-source",
            Ctx::SetLeft => "set-left",
            Ctx::SetRight => "set-right",
            Ctx::Parens => "parens",
        }
    }

    pub fn template(self) -> &'static str {
        match self {
            Ctx::Scalar => "SELECT ({})",
            Ctx::FromSubquery => "SELECT * FROM ({}) s",
            Ctx::CteBody => "WITH w AS ({}) SELECT 1",
            Ctx::InsertSource => "INSERT INTO v {}",
            Ctx::SetLeft => "{} UNION SELECT 1",
            Ctx::SetRight => "SELECT 1 UNION {}",
            Ctx::Parens => "({})",
        }
    }
}

/// A `simple_select` (no ORDER BY, LIMIT, locking or WITH of its own): it
/// may stand anywhere a SELECT may.
pub const ANYWHERE: &[Ctx] = &CONTEXTS;
/// A SELECT with ORDER BY, LIMIT, OFFSET, FETCH or locking: not a set
/// operation's left operand without parentheses (gram.y's `select_clause`
/// is a `simple_select` or a `select_with_parens`), but a right operand,
/// where the clause applies to the whole set operation.
pub const NOT_SET_LEFT: &[Ctx] = &[
    Ctx::Scalar,
    Ctx::FromSubquery,
    Ctx::CteBody,
    Ctx::InsertSource,
    Ctx::SetRight,
    Ctx::Parens,
];
/// A SELECT that starts with WITH: its WITH takes a set operation after it
/// (`WITH ... SELECT 1 UNION SELECT 1`), but it is no right operand.
pub const NOT_SET_RIGHT: &[Ctx] = &[
    Ctx::Scalar,
    Ctx::FromSubquery,
    Ctx::CteBody,
    Ctx::InsertSource,
    Ctx::SetLeft,
    Ctx::Parens,
];
/// INSERT, UPDATE, DELETE and MERGE: gram.y's `PreparableStmt`, so only a
/// CTE body.
pub const CTE_ONLY: &[Ctx] = &[Ctx::CteBody];
/// An INSERT whose source is a SELECT or VALUES at its end: a CTE body,
/// and `<row> UNION SELECT 1`, where the UNION extends the INSERT's source
/// (`INSERT INTO t VALUES (a) UNION SELECT 1` is one InsertStmt).
pub const INSERT_SOURCE_LAST: &[Ctx] = &[Ctx::CteBody, Ctx::SetLeft];

/// A nesting generator: [`Shape`] repeated in a [`Frame`]. Level `n` is
/// [`crate::common::stack::nest_sql`] with `n` repeats; a later slice
/// passes the same shape to [`crate::common::stack::check_frame`].
#[derive(Clone, Copy, Debug)]
pub struct Nest {
    pub frame: Frame,
    pub shape: Shape,
}

/// One statement row. See the module doc.
pub struct Statement {
    pub id: &'static str,
    pub lane: Lane,
    /// A complete statement, `{}` for each slot.
    pub text: &'static str,
    /// The kind of each `{}`, in order.
    pub slots: &'static [Slot],
    /// The contexts the oracle accepts the row in; it rejects the others.
    pub allowed: &'static [Ctx],
    pub nest: Option<Nest>,
}

pub const fn stmt(
    id: &'static str,
    lane: Lane,
    text: &'static str,
    slots: &'static [Slot],
    allowed: &'static [Ctx],
) -> Statement {
    Statement {
        id,
        lane,
        text,
        slots,
        allowed,
        nest: None,
    }
}

/// A [`Nest`] whose shape costs `levels` of `max_depth` a repeat.
pub const fn nest(
    name: &'static str,
    outer: &'static str,
    open: &'static str,
    base: &'static str,
    close: &'static str,
    levels: usize,
) -> Nest {
    Nest {
        frame: Frame { outer, base },
        shape: Shape {
            name,
            open,
            close,
            levels,
            flat: false,
        },
    }
}

impl Statement {
    pub const fn nested(self, nest: Nest) -> Self {
        Statement {
            nest: Some(nest),
            ..self
        }
    }

    /// How many `{}` slots the text has.
    pub fn slot_count(&self) -> usize {
        self.text.matches("{}").count()
    }

    /// The text with its `{}` filled in order from `fill(index, kind)`.
    pub fn fill(&self, mut fill: impl FnMut(usize, Slot) -> String) -> String {
        let mut parts = self.text.split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for (i, rest) in parts.enumerate() {
            let kind = self.slots.get(i).copied().unwrap_or(Slot::Expr);
            out.push_str(&fill(i, kind));
            out.push_str(rest);
        }
        out
    }

    /// The row with every slot plain, except `slot`, which takes `text`:
    /// expressions `a`, `b`, ... ([`Names`]), relations `r`, `q`, `p`,
    /// `o`, names `x`, `y`, `z`, `w`, sub-statements `SELECT 1`.
    pub fn with_slot(&self, slot: Option<usize>, text: &str) -> String {
        let mut names = Names(0);
        let (mut relations, mut idents) = (0, 0);
        self.fill(|i, kind| {
            let plain = match kind {
                Slot::Expr => names.next(),
                Slot::Relation => {
                    relations += 1;
                    ["r", "q", "p", "o"][relations - 1].to_owned()
                }
                Slot::Name => {
                    idents += 1;
                    ["x", "y", "z", "w"][idents - 1].to_owned()
                }
                Slot::Stmt => "SELECT 1".to_owned(),
            };
            if slot == Some(i) {
                text.to_owned()
            } else {
                plain
            }
        })
    }

    /// The row with every slot plain.
    pub fn plain(&self) -> String {
        self.with_slot(None, "")
    }

    /// The nesting generator's statement `depth` levels deep, or `None`.
    pub fn nested_sql(&self, depth: usize) -> Option<String> {
        let n = self.nest?;
        Some(crate::common::stack::nest_sql(&n.frame, &[n.shape], depth))
    }
}

/// Every row of every lane, in [`LANES`] order.
pub fn all_rows() -> impl Iterator<Item = &'static Statement> {
    LANES.iter().flat_map(|lane| lane.rows())
}
