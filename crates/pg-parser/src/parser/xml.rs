//! XML functions: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) `XMLCONCAT` (line 15867),
//! `XMLELEMENT` (lines 15871 to 15883; `xml_attributes`,
//! `xml_attribute_list`, lines 16121 and 16124), `XMLEXISTS` (line 15887;
//! `xmlexists_argument`, `xml_passing_mech`, lines 16161 and 16180),
//! `XMLFOREST` (line 15896), `XMLPARSE` (line 15900;
//! `document_or_content`, `xml_whitespace_option`, lines 16146 and 16155),
//! `XMLPI` (lines 15910 and 15914), `XMLROOT` (line 15918;
//! `xml_root_version`, `opt_xml_root_standalone`, lines 16105 and 16111)
//! and `XMLSERIALIZE` (line 15923; `xml_indent_option`, line 16150).
//!
//! Lane: M2e-9. Not built yet (M2e-0 is the skeleton). parser/expr.rs
//! routes each start here ([`Parser::parse_c_expr`]).

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The XML function at the cursor: `XMLCONCAT`, `XMLELEMENT`,
    /// `XMLEXISTS`, `XMLFOREST`, `XMLPARSE`, `XMLPI`, `XMLROOT` or
    /// `XMLSERIALIZE`, before `(`.
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_xml_expr(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
