//! Lane M2e-9, parser/xml.rs: the XML functions.

use super::{special, Lane::Xml, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special("xmlconcat", Xml, "xmlconcat({})", Some("xmlconcat({})")),
    special(
        "xmlelement",
        Xml,
        "xmlelement(name a, {})",
        Some("xmlelement(name a, {})"),
    ),
    special(
        "xmlelement-attributes",
        Xml,
        "xmlelement(name a, xmlattributes({} AS b))",
        None,
    ),
    special("xmlforest", Xml, "xmlforest({} AS b)", None),
    special("xmlparse", Xml, "xmlparse(document {})", None),
    special("xmlpi", Xml, "xmlpi(name a, {})", None),
    special("xmlroot", Xml, "xmlroot({}, version '1.0')", None),
    special(
        "xmlserialize",
        Xml,
        "xmlserialize(content {} as text)",
        None,
    ),
    special("xmlexists", Xml, "xmlexists('//a' passing {})", None),
];
