//! Lane M2e-9, parser/xml.rs: the XML functions.

use super::{special, Lane::Xml, SpecialForm};

// M2e-9: a row for each gram.y alternative (and each constant an action
// adds), every expression a slot; the XMLEXISTS operands are `c_expr`s,
// where the operand family's operators, casts and DEFAULT are rejected.
pub const FORMS: &[SpecialForm] = &[
    special("xmlconcat", Xml, "xmlconcat({}, {})", Some("xmlconcat({})")),
    special(
        "xmlelement",
        Xml,
        "xmlelement(name a, {})",
        Some("xmlelement(name a, {})"),
    ),
    special("xmlelement-bare", Xml, "xmlelement(name a)", None),
    special(
        "xmlelement-attributes",
        Xml,
        "xmlelement(name a, xmlattributes({} AS b, {}))",
        Some("xmlelement(name a, xmlattributes({} AS b))"),
    ),
    special(
        "xmlelement-full",
        Xml,
        "xmlelement(name \"A\", xmlattributes({}), {}, {})",
        None,
    ),
    special(
        "xmlforest",
        Xml,
        "xmlforest({} AS b, {})",
        Some("xmlforest({})"),
    ),
    special(
        "xmlparse",
        Xml,
        "xmlparse(document {})",
        Some("xmlparse(content {})"),
    ),
    special(
        "xmlparse-preserve",
        Xml,
        "xmlparse(content {} preserve whitespace)",
        None,
    ),
    special(
        "xmlparse-strip",
        Xml,
        "xmlparse(document {} strip whitespace)",
        None,
    ),
    special("xmlpi", Xml, "xmlpi(name a, {})", Some("xmlpi(name a, {})")),
    special("xmlpi-bare", Xml, "xmlpi(name select)", None),
    special(
        "xmlroot",
        Xml,
        "xmlroot({}, version {})",
        Some("xmlroot({}, version '1.0')"),
    ),
    special(
        "xmlroot-no-value",
        Xml,
        "xmlroot({}, version no value, standalone yes)",
        None,
    ),
    special(
        "xmlroot-standalone-no",
        Xml,
        "xmlroot({}, version {}, standalone no)",
        None,
    ),
    special(
        "xmlroot-standalone-no-value",
        Xml,
        "xmlroot({}, version '1', standalone no value)",
        None,
    ),
    special(
        "xmlserialize",
        Xml,
        "xmlserialize(content {} as text)",
        Some("xmlserialize(content {} as text)"),
    ),
    special(
        "xmlserialize-indent",
        Xml,
        "xmlserialize(document {} as varchar(3) indent)",
        None,
    ),
    special(
        "xmlserialize-typmods",
        Xml,
        "xmlserialize(content {} as t({}, {}) no indent)",
        None,
    ),
    special(
        "xmlexists",
        Xml,
        "xmlexists({} passing {})",
        Some("xmlexists('//a' passing {})"),
    ),
    special(
        "xmlexists-by-ref",
        Xml,
        "xmlexists('//a' passing by ref {} by value)",
        None,
    ),
];
