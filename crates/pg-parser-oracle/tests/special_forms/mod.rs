//! The special-form tables of `special_forms.rs`, one file per M2e lane, so
//! parallel lane slices edit different files (M2e-0b). Each lane's
//! unsupported counts are pinned in its own baseline file,
//! `corpus/special-forms/<lane>-baseline.txt`, for the same reason.
//!
//! A row ([`SpecialForm`]) is an id, its lane, a complete SQL expression
//! with a `{}` for each operand slot, and optionally a nesting template:
//! the same kind of text with exactly one `{}`, where the next level goes
//! ([`SpecialForm::nested`]). Each row was confirmed with
//! `cargo run -p pg-parser-oracle -- dump-ast "SELECT <text>"`, its `{}`
//! filled with column names; the sweep checks that again (the oracle must
//! accept each form alone).

pub mod array_row;
pub mod func;
pub mod json;
pub mod special;
pub mod sqlfunc;
pub mod sublink;
pub mod xml;

/// The M2e lanes, one per parser module (`crates/pg-parser/src/parser`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// parser/func.rs.
    Func,
    /// parser/special.rs.
    Special,
    /// parser/sqlfunc.rs.
    SqlFunc,
    /// parser/array_row.rs.
    ArrayRow,
    /// parser/sublink.rs.
    Sublink,
    /// parser/xml.rs.
    Xml,
    /// parser/json.rs.
    Json,
}

pub const LANES: [Lane; 7] = [
    Lane::Func,
    Lane::Special,
    Lane::SqlFunc,
    Lane::ArrayRow,
    Lane::Sublink,
    Lane::Xml,
    Lane::Json,
];

impl Lane {
    /// The lane's name: its parser module's and its table's file stem.
    pub fn id(self) -> &'static str {
        match self {
            Lane::Func => "func",
            Lane::Special => "special",
            Lane::SqlFunc => "sqlfunc",
            Lane::ArrayRow => "array_row",
            Lane::Sublink => "sublink",
            Lane::Xml => "xml",
            Lane::Json => "json",
        }
    }

    /// The lane's form table.
    pub fn forms(self) -> &'static [SpecialForm] {
        match self {
            Lane::Func => func::FORMS,
            Lane::Special => special::FORMS,
            Lane::SqlFunc => sqlfunc::FORMS,
            Lane::ArrayRow => array_row::FORMS,
            Lane::Sublink => sublink::FORMS,
            Lane::Xml => xml::FORMS,
            Lane::Json => json::FORMS,
        }
    }

    /// The text of the lane's baseline file.
    pub fn baseline(self) -> &'static str {
        match self {
            Lane::Func => include_str!("../../../../corpus/special-forms/func-baseline.txt"),
            Lane::Special => include_str!("../../../../corpus/special-forms/special-baseline.txt"),
            Lane::SqlFunc => include_str!("../../../../corpus/special-forms/sqlfunc-baseline.txt"),
            Lane::ArrayRow => {
                include_str!("../../../../corpus/special-forms/array_row-baseline.txt")
            }
            Lane::Sublink => include_str!("../../../../corpus/special-forms/sublink-baseline.txt"),
            Lane::Xml => include_str!("../../../../corpus/special-forms/xml-baseline.txt"),
            Lane::Json => include_str!("../../../../corpus/special-forms/json-baseline.txt"),
        }
    }

    /// The path of the lane's baseline file, from the repository root.
    pub fn baseline_path(self) -> String {
        format!("corpus/special-forms/{}-baseline.txt", self.id())
    }
}

/// One special form. See the module doc.
pub struct SpecialForm {
    pub id: &'static str,
    pub lane: Lane,
    /// A complete SQL expression, `{}` for each operand slot.
    pub text: &'static str,
    /// A nesting template with exactly one `{}`, or `None`.
    pub nest: Option<&'static str>,
}

pub const fn special(
    id: &'static str,
    lane: Lane,
    text: &'static str,
    nest: Option<&'static str>,
) -> SpecialForm {
    SpecialForm {
        id,
        lane,
        text,
        nest,
    }
}

impl SpecialForm {
    /// How many operand slots (`{}`) the text has.
    pub fn slots(&self) -> usize {
        self.text.matches("{}").count()
    }

    /// The text with its `{}` filled in order from `operands`.
    pub fn fill(&self, mut operands: impl FnMut(usize) -> String) -> String {
        let mut parts = self.text.split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for (i, rest) in parts.enumerate() {
            out.push_str(&operands(i));
            out.push_str(rest);
        }
        out
    }

    /// The expression nested `depth` levels deep: the nesting template
    /// applied `depth` times around the column `a`. `None` if the form has
    /// no template. `nested(1)` is the template around `a`; `nested(2)`
    /// puts that in the template's `{}` again.
    pub fn nested(&self, depth: usize) -> Option<String> {
        let template = self.nest?;
        let (before, after) = template.split_once("{}")?;
        let mut sql = String::with_capacity((before.len() + after.len()) * depth + 1);
        for _ in 0..depth {
            sql.push_str(before);
        }
        sql.push('a');
        for _ in 0..depth {
            sql.push_str(after);
        }
        Some(sql)
    }
}

/// Every special form of every lane, in [`LANES`] order.
pub fn all_forms() -> impl Iterator<Item = &'static SpecialForm> {
    LANES.iter().flat_map(|lane| lane.forms())
}
