use pg_parser_oracle::diff_deparse;

#[test]
fn raw_shapes_roundtrip_before_parse_analysis() {
    for sql in [
        "SELECT $0, $2147483648, $4294967295",
        "VALUES (1), (2, 3)",
        "VALUES (1) FOR UPDATE",
        "SELECT 1 UNION SELECT 2 FOR UPDATE",
        "SELECT 1 ORDER BY 1 FETCH FIRST 1 ROW WITH TIES FOR UPDATE",
        "SELECT a FROM x ORDER BY a LIMIT ALL",
        "SELECT a FROM x ORDER BY a OFFSET 0",
        "SELECT a AS \"group\", a AS \"from\" FROM x",
        "SELECT (a AND (b AND c)), (a OR (b OR c)), ((a = 1) IS FALSE) FROM x",
    ] {
        diff_deparse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    }
}
