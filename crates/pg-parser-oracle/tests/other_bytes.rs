#[test]
fn other_bytes_match() {
    let mut cases = 0;
    let mut differences = Vec::new();

    for byte in 1..=127u8 {
        let character = char::from(byte);
        for prefix in ["", "1", "x", "'a'", "\"a\"", "$1", "+", "U&'a'"] {
            let sql = format!("{prefix}{character}");
            cases += 1;
            if let Err(detail) = pg_parser_oracle::diff_scan(&sql) {
                differences.push(format!("scan {sql:?}: {detail}"));
            }
        }

        let sql = format!("SELECT 1; {character} SELECT 2");
        cases += 1;
        let split = pg_parser_oracle::diff_split(&sql);
        if !split.matched {
            differences.push(format!("split {sql:?}: {:?}", split.detail));
        }
    }

    eprintln!(
        "other_bytes_match: {cases} cases, {} differing",
        differences.len()
    );
    assert_eq!(cases, 1_143);
    assert!(
        differences.is_empty(),
        "{} differing cases; first: {:?}",
        differences.len(),
        differences.first()
    );
}
