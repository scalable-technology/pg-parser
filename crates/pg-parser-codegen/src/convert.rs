//! The oracle's converters between pg-parser's and pg_query's protobuf types.
//!
//! Each field is converted as `name: Trait::method(name)`, with `name` from
//! one schema field, so the two sides cannot be paired by a mapping that
//! could be wrong. See the fixed part in `convert.rs.in`.

use crate::emit::{snake_name, type_name};
use crate::schema::{Message, Schema};
use std::fmt::Write;

/// One direction: the trait, its method, its associated type, and the
/// module paths of the source and target types.
struct Direction {
    method: &'static str,
    associated: &'static str,
    trait_name: &'static str,
    from: &'static str,
    to: &'static str,
}

const DIRECTIONS: [Direction; 2] = [
    Direction {
        trait_name: "ToOracle",
        method: "to_oracle",
        associated: "Oracle",
        from: "ours",
        to: "oracle",
    },
    Direction {
        trait_name: "ToNative",
        method: "to_native",
        associated: "Native",
        from: "oracle",
        to: "ours",
    },
];

pub fn converters(schema: &Schema) -> String {
    include_str!("convert.rs.in").replace("__IMPLS__", &impls(schema))
}

/// The generated part: one impl per message, oneof and direction.
fn impls(schema: &Schema) -> String {
    let mut out = String::new();
    for message in &schema.messages {
        for direction in &DIRECTIONS {
            render_message(&mut out, message, direction);
            render_oneofs(&mut out, message, direction);
        }
    }
    out
}

fn render_message(out: &mut String, message: &Message, d: &Direction) {
    let name = type_name(&message.name);
    let fields: Vec<String> = message
        .fields
        .iter()
        .map(|f| &f.name)
        .chain(message.oneofs.iter().map(|o| &o.name))
        .map(|name| snake_name(name))
        .collect();
    let Direction {
        trait_name,
        method,
        associated,
        from,
        to,
    } = d;
    writeln!(
        out,
        "\nimpl {trait_name} for {from}::{name} {{\n    type {associated} = {to}::{name};\n    fn {method}(&self) -> {to}::{name} {{"
    )
    .unwrap();
    if fields.is_empty() {
        writeln!(
            out,
            "        let {from}::{name} {{}} = self;\n        {to}::{name} {{}}"
        )
        .unwrap();
    } else {
        writeln!(out, "        let {from}::{name} {{").unwrap();
        for field in &fields {
            writeln!(out, "            {field},").unwrap();
        }
        writeln!(out, "        }} = self;\n        {to}::{name} {{").unwrap();
        for field in &fields {
            writeln!(out, "            {field}: {trait_name}::{method}({field}),").unwrap();
        }
        out.push_str("        }\n");
    }
    out.push_str("    }\n}\n");
}

fn render_oneofs(out: &mut String, message: &Message, d: &Direction) {
    let module = snake_name(&message.name);
    let Direction {
        trait_name,
        method,
        associated,
        from,
        to,
    } = d;
    for oneof in &message.oneofs {
        let name = format!("{module}::{}", type_name(&oneof.name));
        writeln!(
            out,
            "\nimpl {trait_name} for {from}::{name} {{\n    type {associated} = {to}::{name};\n    fn {method}(&self) -> {to}::{name} {{\n        match self {{"
        )
        .unwrap();
        for field in &oneof.fields {
            let variant = type_name(&field.name);
            writeln!(
                out,
                "            {from}::{name}::{variant}(value) => {{\n                {to}::{name}::{variant}({trait_name}::{method}(value))\n            }}"
            )
            .unwrap();
        }
        out.push_str("        }\n    }\n}\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pinned() -> String {
        let schema = Schema::parse(include_str!(
            "../../../third_party/libpg_query/pg_query.proto"
        ))
        .unwrap();
        impls(&schema)
    }

    #[test]
    fn converts_every_field_under_its_own_name() {
        let out = pinned();
        let to = "\nimpl ToOracle for ours::AExpr {\n    type Oracle = oracle::AExpr;\n    fn to_oracle(&self) -> oracle::AExpr {\n        let ours::AExpr {\n            kind,\n            name,\n            lexpr,\n            rexpr,\n            location,\n        } = self;\n        oracle::AExpr {\n            kind: ToOracle::to_oracle(kind),\n            name: ToOracle::to_oracle(name),\n            lexpr: ToOracle::to_oracle(lexpr),\n            rexpr: ToOracle::to_oracle(rexpr),\n            location: ToOracle::to_oracle(location),\n        }\n    }\n}\n";
        assert!(out.contains(to), "missing AExpr ToOracle");
        assert!(
            out.contains("\nimpl ToNative for oracle::AExpr {\n    type Native = ours::AExpr;\n")
        );
        assert!(out.contains("            lexpr: ToNative::to_native(lexpr),\n"));
        assert!(out.contains("            r#type: ToOracle::to_oracle(r#type),\n"));
        assert!(out.contains("        let ours::AConst {\n            isnull,\n            location,\n            val,\n        } = self;\n"));
        assert!(
            !out.contains(".."),
            "a rest pattern would hide a missing field"
        );
        assert!(
            !out.contains(" _ =>"),
            "a wildcard arm would hide a variant"
        );
    }

    #[test]
    fn covers_every_message_and_oneof_variant_both_ways() {
        let out = pinned();
        assert_eq!(out.matches("\nimpl ToOracle for ours::").count(), 272 + 2);
        assert_eq!(out.matches("\nimpl ToNative for oracle::").count(), 272 + 2);
        assert_eq!(out.matches("\n            ours::node::Node::").count(), 268);
        assert_eq!(
            out.matches("\n            oracle::node::Node::").count(),
            268
        );
        assert!(out.contains(
            "            ours::a_const::Val::Sval(value) => {\n                oracle::a_const::Val::Sval(ToOracle::to_oracle(value))\n            }\n"
        ));
        assert!(out.contains("        let ours::Node {\n            node,\n        } = self;\n"));
    }
}
