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
    special("json-scalar", Json, "json_scalar({})", Some("json_scalar({})")),
    special("json-parse", Json, "json({})", None),
    special("json-serialize", Json, "json_serialize({})", None),
    special("json-value", Json, "json_value({}, '$')", None),
    special("json-query", Json, "json_query({}, '$')", None),
    special("json-exists", Json, "json_exists({}, '$')", None),
    special("json-arrayagg", Json, "json_arrayagg({})", Some("json_arrayagg({})")),
    // M2e-10: every constructor and aggregate form and clause.
    special("json-object-value", Json, "json_object({} VALUE {})", None),
    special(
        "json-object-clauses",
        Json,
        "json_object('k' : {} FORMAT JSON ENCODING utf8 ABSENT ON NULL WITH UNIQUE KEYS RETURNING text FORMAT JSON)",
        None,
    ),
    special("json-object-legacy", Json, "json_object({}, {})", Some("json_object({})")),
    special("json-object-empty", Json, "json_object(RETURNING t({}))", None),
    special(
        "json-array-clauses",
        Json,
        "json_array({}, {} FORMAT JSON NULL ON NULL RETURNING jsonb)",
        None,
    ),
    special(
        "json-array-query",
        Json,
        "json_array(SELECT {})",
        Some("json_array(SELECT {})"),
    ),
    special(
        "json-array-query-clauses",
        Json,
        "json_array(SELECT {} FORMAT JSON RETURNING text)",
        None,
    ),
    special("json-array-empty", Json, "json_array(RETURNING json)", None),
    special("json-objectagg", Json, "json_objectagg({} : {})", Some("json_objectagg(k : {})")),
    special(
        "json-objectagg-clauses",
        Json,
        "json_objectagg({} VALUE {} NULL ON NULL WITHOUT UNIQUE RETURNING text) FILTER (WHERE {})",
        None,
    ),
    special(
        "json-arrayagg-clauses",
        Json,
        "json_arrayagg({} ORDER BY {} ABSENT ON NULL RETURNING text) FILTER (WHERE {})",
        None,
    ),
    special("json-parse-unique", Json, "json({} FORMAT JSON WITH UNIQUE)", None),
    special("json-serialize-returning", Json, "json_serialize({} RETURNING bytea)", None),
    special("is-json", Json, "{} IS JSON", None),
];
