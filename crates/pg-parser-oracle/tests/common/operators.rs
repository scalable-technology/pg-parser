//! The M2d operator forms and their operand slots and kinds, shared by
//! `operator_pairs.rs` (which sweeps them; its module doc says how) and
//! `special_forms.rs` (which puts each special form in each operand slot of
//! each form here). Moved here from `operator_pairs.rs` in M2e-0b, unchanged.
//!
//! [`FORMS`] is the one table of the operator forms of gram.y's `a_expr`.
//! Later slices extend this table; they never add a second one.

use super::sweep::kwlist_keywords;

/// Which operands a form takes. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Binary,
    Ternary,
    Postfix,
    Prefix,
    List,
}

pub const SHAPES: [Shape; 5] = [
    Shape::Binary,
    Shape::Ternary,
    Shape::Postfix,
    Shape::Prefix,
    Shape::List,
];

impl Shape {
    pub fn takes_left(self) -> bool {
        self != Shape::Prefix
    }

    pub fn takes_right(self) -> bool {
        matches!(self, Shape::Binary | Shape::Ternary | Shape::Prefix)
    }

    /// How many `{}` operands the form's text holds inside it.
    pub fn inside_operands(self) -> std::ops::RangeInclusive<usize> {
        match self {
            Shape::Ternary => 1..=1,
            Shape::List => 1..=2,
            Shape::Binary | Shape::Postfix | Shape::Prefix => 0..=0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Shape::Binary => "binary",
            Shape::Ternary => "ternary",
            Shape::Postfix => "postfix",
            Shape::Prefix => "prefix",
            Shape::List => "list",
        }
    }
}

/// One operator form: a stable id, its shape and its SQL text.
pub struct Form {
    pub id: &'static str,
    pub shape: Shape,
    pub text: &'static str,
}

pub const fn form(id: &'static str, shape: Shape, text: &'static str) -> Form {
    Form { id, shape, text }
}

use Shape::{Binary, List, Postfix, Prefix, Ternary};

/// The M2d forms (gram.y `a_expr` / `b_expr`). The single source of the
/// sweep: later slices add rows here.
pub const FORMS: &[Form] = &[
    // Binary infix: the math and comparison operators, generic `Op`
    // samples, `OPERATOR(...)`, the boolean and pattern operators.
    form("plus", Binary, "+"),
    form("minus", Binary, "-"),
    form("mul", Binary, "*"),
    form("div", Binary, "/"),
    form("mod", Binary, "%"),
    form("pow", Binary, "^"),
    form("lt", Binary, "<"),
    form("gt", Binary, ">"),
    form("eq", Binary, "="),
    form("le", Binary, "<="),
    form("ge", Binary, ">="),
    form("ne", Binary, "<>"),
    form("ne-bang", Binary, "!="),
    form("op-concat", Binary, "||"),
    form("op-arrow", Binary, "->>"),
    form("op-contains", Binary, "@>"),
    form("op-tilde", Binary, "~"),
    form("operator-plus", Binary, "OPERATOR(pg_catalog.+)"),
    form("and", Binary, "AND"),
    form("or", Binary, "OR"),
    form("like", Binary, "LIKE"),
    form("ilike", Binary, "ILIKE"),
    form("similar", Binary, "SIMILAR TO"),
    form("not-like", Binary, "NOT LIKE"),
    form("not-ilike", Binary, "NOT ILIKE"),
    form("not-similar", Binary, "NOT SIMILAR TO"),
    form("is-distinct", Binary, "IS DISTINCT FROM"),
    form("is-not-distinct", Binary, "IS NOT DISTINCT FROM"),
    form("at-time-zone", Binary, "AT TIME ZONE"),
    // Ternary-shaped: one operand inside the form.
    form("between", Ternary, "BETWEEN {} AND"),
    form("not-between", Ternary, "NOT BETWEEN {} AND"),
    form("between-symmetric", Ternary, "BETWEEN SYMMETRIC {} AND"),
    form("between-asymmetric", Ternary, "BETWEEN ASYMMETRIC {} AND"),
    form("like-escape", Ternary, "LIKE {} ESCAPE"),
    form("similar-escape", Ternary, "SIMILAR TO {} ESCAPE"),
    // The review fix of M2d (A2): the rest of BETWEEN's and ESCAPE's
    // spellings.
    form(
        "not-between-symmetric",
        Ternary,
        "NOT BETWEEN SYMMETRIC {} AND",
    ),
    form(
        "not-between-asymmetric",
        Ternary,
        "NOT BETWEEN ASYMMETRIC {} AND",
    ),
    form("ilike-escape", Ternary, "ILIKE {} ESCAPE"),
    form("not-like-escape", Ternary, "NOT LIKE {} ESCAPE"),
    form("not-ilike-escape", Ternary, "NOT ILIKE {} ESCAPE"),
    form("not-similar-escape", Ternary, "NOT SIMILAR TO {} ESCAPE"),
    // Postfix. `::int` was built in M2c; it is here so later slices test
    // mixes with casts.
    form("is-null", Postfix, "IS NULL"),
    form("is-not-null", Postfix, "IS NOT NULL"),
    form("isnull", Postfix, "ISNULL"),
    form("notnull", Postfix, "NOTNULL"),
    form("is-true", Postfix, "IS TRUE"),
    form("is-not-true", Postfix, "IS NOT TRUE"),
    form("is-false", Postfix, "IS FALSE"),
    form("is-unknown", Postfix, "IS UNKNOWN"),
    form("is-not-unknown", Postfix, "IS NOT UNKNOWN"),
    form("is-document", Postfix, "IS DOCUMENT"),
    form("is-normalized", Postfix, "IS NORMALIZED"),
    form("is-nfc-normalized", Postfix, "IS NFC NORMALIZED"),
    form("is-not-nfkd-normalized", Postfix, "IS NOT NFKD NORMALIZED"),
    // The review fix of M2d (A2): the other IS spellings.
    form("is-not-false", Postfix, "IS NOT FALSE"),
    form("is-not-document", Postfix, "IS NOT DOCUMENT"),
    form("is-not-normalized", Postfix, "IS NOT NORMALIZED"),
    form("is-nfd-normalized", Postfix, "IS NFD NORMALIZED"),
    form("is-nfkc-normalized", Postfix, "IS NFKC NORMALIZED"),
    form("is-nfkd-normalized", Postfix, "IS NFKD NORMALIZED"),
    form("is-not-nfc-normalized", Postfix, "IS NOT NFC NORMALIZED"),
    form("is-not-nfd-normalized", Postfix, "IS NOT NFD NORMALIZED"),
    form("is-not-nfkc-normalized", Postfix, "IS NOT NFKC NORMALIZED"),
    // M2e-12: `IS [NOT] JSON`, each type and uniqueness clause, at IS's
    // level like the forms above (a b_expr has none of them).
    form("is-json", Postfix, "IS JSON"),
    form("is-not-json", Postfix, "IS NOT JSON"),
    form("is-json-value", Postfix, "IS JSON VALUE"),
    form("is-json-array", Postfix, "IS JSON ARRAY"),
    form("is-json-with-unique", Postfix, "IS JSON WITH UNIQUE"),
    form(
        "is-json-object-unique-keys",
        Postfix,
        "IS JSON OBJECT WITH UNIQUE KEYS",
    ),
    form(
        "is-not-json-scalar-without-unique",
        Postfix,
        "IS NOT JSON SCALAR WITHOUT UNIQUE",
    ),
    form("collate", Postfix, "COLLATE \"C\""),
    form("at-local", Postfix, "AT LOCAL"),
    form("cast", Postfix, "::int"),
    // Prefix.
    form("neg", Prefix, "-"),
    form("pos", Prefix, "+"),
    form("not", Prefix, "NOT"),
    form("prefix-tilde", Prefix, "~"),
    form("operator-minus", Prefix, "OPERATOR(pg_catalog.-)"),
    // `NOT` before `BETWEEN` is scan.l's `NOT_LA` (parser.c's lookahead),
    // and gram.y has `NOT_LA a_expr %prec NOT`: BETWEEN is a col_name
    // keyword, so `between . a` is a column reference (review fix, A2).
    form("not-la", Prefix, "NOT between ."),
    // List and array: operands inside their own parentheses.
    form("in", List, "IN ({}, {})"),
    form("not-in", List, "NOT IN ({})"),
    form("eq-any", List, "= ANY ({})"),
    form("lt-all", List, "< ALL ({})"),
    form("like-any", List, "LIKE ANY ({})"),
    form("eq-some", List, "= SOME ({})"),
    // The review fix of M2d (A2): more operator and quantifier mixes.
    form("ilike-any", List, "ILIKE ANY ({})"),
    form("not-like-all", List, "NOT LIKE ALL ({})"),
    form("not-ilike-all", List, "NOT ILIKE ALL ({})"),
    form("ne-all", List, "<> ALL ({})"),
    form("gt-some", List, ">= SOME ({})"),
    form("operator-some", List, "OPERATOR(pg_catalog.=) SOME ({})"),
];

/// Hands out the operand names `a`, `b`, `c`, ... in text order.
pub struct Names(pub u8);

impl Names {
    pub fn next(&mut self) -> String {
        assert!(self.0 < 26, "out of operand names");
        let name = char::from(b'a' + self.0).to_string();
        self.0 += 1;
        name
    }

    /// The form's text with each `{}` replaced by the next name.
    pub fn fill(&mut self, text: &str) -> String {
        let mut parts = text.split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for rest in parts {
            out.push_str(&self.next());
            out.push_str(rest);
        }
        out
    }
}

/// The form with all its operands, `X [r]`, taking names from `names`.
pub fn single_expr(op: &Form, names: &mut Names) -> String {
    let mut x = String::new();
    if op.shape.takes_left() {
        x.push_str(&names.next());
        x.push(' ');
    }
    x.push_str(&names.fill(op.text));
    if op.shape.takes_right() {
        x.push(' ');
        x.push_str(&names.next());
    }
    x
}

/// What an operand kind of the operand-kind family is. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindClass {
    /// [`VALUE_KINDS`]: DEFAULT, the constants, a typed literal, a
    /// parenthesis, a cast, a subscript, a qualified name.
    Value,
    /// A [`Shape::Prefix`] form over `k`.
    Prefix,
    /// A [`Shape::Postfix`] form over `k`.
    Postfix,
    /// A kwlist.h keyword alone, as a name: `abort`, `default`.
    Keyword,
    /// A call shape of a kwlist.h keyword: `kw(k)`, `kw(k, 1)`, `kw()`.
    Call,
}

pub const KIND_CLASSES: [KindClass; 5] = [
    KindClass::Value,
    KindClass::Prefix,
    KindClass::Postfix,
    KindClass::Keyword,
    KindClass::Call,
];

/// One operand kind: an id for the failure lines, its class and its text.
pub struct OperandKind {
    pub id: String,
    pub class: KindClass,
    pub text: String,
}

/// The operand kinds that are no form and no call. Their own names are
/// `k` and `l`, so a case reads apart from the form's `a`, `b`, ...
pub const VALUE_KINDS: &[(&str, &str)] = &[
    ("default", "DEFAULT"),
    ("null", "NULL"),
    ("true", "TRUE"),
    ("false", "FALSE"),
    ("integer", "1"),
    ("float", "1.5"),
    ("string", "'x'"),
    ("bit-string", "B'101'"),
    ("hex-string", "X'1F'"),
    ("param", "$1"),
    ("typed-literal", "text 'x'"),
    ("paren", "(k)"),
    ("paren-default", "(DEFAULT)"),
    ("cast", "k::int"),
    ("subscript", "k[1]"),
    ("qualified", "k.l"),
];

/// The call shapes, `{}` the keyword.
pub const CALL_SHAPES: [&str; 3] = ["{}(k)", "{}(k, 1)", "{}()"];

/// Every operand kind: [`VALUE_KINDS`], each prefix and postfix form of
/// [`FORMS`] over `k`, and every kwlist.h keyword (lower case) alone and
/// in the three [`CALL_SHAPES`].
pub fn operand_kinds() -> Vec<OperandKind> {
    let mut kinds: Vec<OperandKind> = VALUE_KINDS
        .iter()
        .map(|(id, text)| OperandKind {
            id: (*id).to_owned(),
            class: KindClass::Value,
            text: (*text).to_owned(),
        })
        .collect();
    for f in FORMS {
        let (class, text) = match f.shape {
            Shape::Prefix => (KindClass::Prefix, format!("{} k", f.text)),
            Shape::Postfix => (KindClass::Postfix, format!("k {}", f.text)),
            _ => continue,
        };
        kinds.push(OperandKind {
            id: f.id.to_owned(),
            class,
            text,
        });
    }
    for (kw, _) in kwlist_keywords() {
        kinds.push(OperandKind {
            id: kw.clone(),
            class: KindClass::Keyword,
            text: kw.clone(),
        });
        for shape in CALL_SHAPES {
            let text = shape.replace("{}", &kw);
            kinds.push(OperandKind {
                id: text.clone(),
                class: KindClass::Call,
                text,
            });
        }
    }
    kinds
}

/// The contexts a kind takes inside a ternary form's slot, `{}` the kind:
/// in a BETWEEN's lower bound (gram.y's `b_expr`), after a prefix operator,
/// a binary operator, `OPERATOR(+)` or `IS DISTINCT FROM`, and before a
/// cast or `IS DOCUMENT`.
pub const LOWER_CONTEXTS: [&str; 6] = [
    "- {}",
    "m + {}",
    "OPERATOR(+) {}",
    "m IS DISTINCT FROM {}",
    "{}::int",
    "{} IS DOCUMENT",
];

/// Where the operand-kind family puts the kind in a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperandSlot {
    /// The left operand.
    Left,
    /// The `n`th `{}` inside the form: BETWEEN's lower bound, the pattern
    /// of an ESCAPE form, an IN element, the ANY operand.
    Inside(usize),
    /// The right operand: a BETWEEN's upper bound, the ESCAPE operand, the
    /// AT TIME ZONE zone, a prefix or `OPERATOR` operand.
    Right,
    /// The first `{}` of a ternary form, in the [`LOWER_CONTEXTS`] entry.
    Lower(usize),
}

pub const SLOT_LABELS: [&str; 4] = ["left", "inside", "right", "lower"];

impl OperandSlot {
    pub fn label_index(self) -> usize {
        match self {
            OperandSlot::Left => 0,
            OperandSlot::Inside(_) => 1,
            OperandSlot::Right => 2,
            OperandSlot::Lower(_) => 3,
        }
    }
}

/// Every operand slot of `form`, in text order, then the lower-bound
/// contexts of a ternary form.
pub fn operand_slots(form: &Form) -> Vec<OperandSlot> {
    let mut slots = Vec::new();
    if form.shape.takes_left() {
        slots.push(OperandSlot::Left);
    }
    slots.extend((0..form.text.matches("{}").count()).map(OperandSlot::Inside));
    if form.shape.takes_right() {
        slots.push(OperandSlot::Right);
    }
    if form.shape == Shape::Ternary {
        slots.extend((0..LOWER_CONTEXTS.len()).map(OperandSlot::Lower));
    }
    slots
}

/// The statement for `kind` in `slot` of `form`: the form's single
/// expression ([`single_expr`]) with `kind` in place of one operand name.
pub fn case_operand(form: &Form, slot: OperandSlot, kind: &str) -> String {
    let mut names = Names(0);
    let operand = |here: bool, names: &mut Names| {
        if here {
            kind.to_owned()
        } else {
            names.next()
        }
    };
    let mut x = String::new();
    if form.shape.takes_left() {
        x.push_str(&operand(slot == OperandSlot::Left, &mut names));
        x.push(' ');
    }
    let mut parts = form.text.split("{}");
    x.push_str(parts.next().unwrap_or_default());
    for (i, rest) in parts.enumerate() {
        match slot {
            OperandSlot::Lower(c) if i == 0 => {
                x.push_str(&LOWER_CONTEXTS[c].replace("{}", kind));
            }
            _ => x.push_str(&operand(slot == OperandSlot::Inside(i), &mut names)),
        }
        x.push_str(rest);
    }
    if form.shape.takes_right() {
        x.push(' ');
        x.push_str(&operand(slot == OperandSlot::Right, &mut names));
    }
    format!("SELECT {x}")
}
