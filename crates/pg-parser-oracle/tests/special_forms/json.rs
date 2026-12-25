//! Lane M2e-10, M2e-11 and M2e-12, parser/json.rs: the SQL/JSON
//! constructors, functions and aggregates, and the `IS JSON` predicate.

use super::{special, Lane::Json, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special(
        "json-object",
        Json,
        "json_object('k' : {})",
        Some("json_object('k' : {})"),
    ),
    special("json-array", Json, "json_array({})", Some("json_array({})")),
    special("json-scalar", Json, "json_scalar({})", None),
    special("json-parse", Json, "json({})", None),
    special("json-serialize", Json, "json_serialize({})", None),
    special("json-value", Json, "json_value({}, '$')", None),
    special("json-query", Json, "json_query({}, '$')", None),
    special("json-exists", Json, "json_exists({}, '$')", None),
    special("json-arrayagg", Json, "json_arrayagg({})", None),
    special("is-json", Json, "{} IS JSON", None),
];
