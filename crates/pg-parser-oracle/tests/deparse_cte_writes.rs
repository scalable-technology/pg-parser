use pg_parser_oracle::diff_deparse;

#[test]
fn select_with_write_ctes_roundtrips() {
    for sql in [
        "WITH w AS (DELETE FROM ONLY demo AS d WHERE CURRENT OF c RETURNING d.id) SELECT * FROM w",
        "WITH w AS (UPDATE demo AS d SET (a, b) = (SELECT x, y FROM src), c = DEFAULT FROM src WHERE d.id = src.id RETURNING d.*) SELECT * FROM w",
        "WITH w AS (INSERT INTO demo AS d (id, value) OVERRIDING SYSTEM VALUE VALUES (1, 2) ON CONFLICT (id) WHERE id > 0 DO UPDATE SET value = excluded.value WHERE d.value <> excluded.value RETURNING d.*) SELECT * FROM w",
        "WITH w AS (MERGE INTO demo AS d USING src AS s ON d.id = s.id WHEN MATCHED THEN UPDATE SET value = s.val WHEN NOT MATCHED THEN INSERT (id, value) VALUES (s.id, s.val) WHEN NOT MATCHED BY SOURCE THEN DELETE RETURNING d.id) SELECT * FROM w",
    ] {
        diff_deparse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    }
}
