//! Repository-wide negative lexer corpus, kept out of the standalone crate.

#[test]
fn rejects_negative_literal_corpus_without_panicking() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/negative/lexer");
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .expect("negative corpus exists")
        .map(|entry| entry.expect("corpus entry").path())
        .collect();
    paths.sort();
    assert!(paths.len() >= 40, "the full negative corpus must run");
    for path in paths {
        let sql = std::fs::read_to_string(&path).expect("UTF8 SQL");
        assert!(
            pg_query::scan(&sql).is_err(),
            "oracle accepted {}: {sql:?}",
            path.display()
        );
        assert!(
            pg_parser::scan(&sql).is_err(),
            "accepted {}: {sql:?}",
            path.display()
        );
    }
}
