//! SQL block extraction from sqllogictest scripts.

/// One SQL block and the 1-based line where its SQL starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SltBlock {
    pub line: usize,
    pub sql: String,
}

/// Extract statement and query SQL without result rows or expected errors.
pub fn extract_slt(text: &str) -> Vec<SltBlock> {
    extract_slt_with_skipped(text).0
}

/// Extract SQL and count non-SQL directives that were skipped.
///
/// Single-line controls and conditions do not hide the following SQL record.
/// Other unsupported records (including `system`) extend to the next blank line.
/// Controls are not executed: includes are not loaded and halt does not stop
/// extraction. Comments and blank lines between records do not count as skips.
pub fn extract_slt_with_skipped(text: &str) -> (Vec<SltBlock>, usize) {
    let mut lines = text.split_inclusive('\n').enumerate().peekable();
    let mut blocks = Vec::new();
    let mut skipped = 0;

    while let Some((number, raw)) = lines.next() {
        let line = without_line_ending(raw);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let directive = line.split_whitespace().next().unwrap_or("");
        if matches!(directive, "statement" | "query") {
            let mut sql = String::new();
            while let Some((_, raw)) = lines.peek() {
                let line = without_line_ending(raw);
                if line.trim().is_empty() || line == "----" {
                    break;
                }
                sql.push_str(raw);
                lines.next();
            }
            // Remove only the final line ending, preserving every other SQL byte.
            sql.truncate(without_line_ending(&sql).len());
            blocks.push(SltBlock {
                line: number + 2,
                sql,
            });
            if lines
                .peek()
                .is_some_and(|(_, raw)| without_line_ending(raw) == "----")
            {
                lines.next();
                for (_, raw) in lines.by_ref() {
                    if without_line_ending(raw).trim().is_empty() {
                        break;
                    }
                }
            }
        } else {
            skipped += 1;
            if !matches!(
                directive,
                "hash-threshold"
                    | "halt"
                    | "skipif"
                    | "onlyif"
                    | "control"
                    | "include"
                    | "sleep"
                    | "subtest"
                    | "connection"
            ) {
                for (_, raw) in lines.by_ref() {
                    if without_line_ending(raw).trim().is_empty() {
                        break;
                    }
                }
            }
        }
    }
    (blocks, skipped)
}

fn without_line_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../tests/fixtures/sample.slt");

    fn blocks(cases: &[(usize, &str)]) -> Vec<SltBlock> {
        cases
            .iter()
            .map(|&(line, sql)| SltBlock {
                line,
                sql: sql.to_owned(),
            })
            .collect()
    }

    #[test]
    fn slt_fixture_extracts_every_sql_block_with_start_lines() {
        let expected = blocks(&[
            (3, "CREATE TABLE slt_probe (value integer);"),
            (6, "SELECT absent_value FROM slt_missing;"),
            (9, "SELECT 9 / 0;"),
            (12, "SELECT other_value FROM slt_missing_again;"),
            (18, "INSERT INTO slt_probe VALUES (7);"),
            (21, "SELECT value, 'blue' FROM slt_probe;"),
            (29, "  SELECT\n\t'café',\n    9;"),
            (36, "SELECT 42;"),
        ]);
        assert_eq!(extract_slt(SAMPLE), expected);
        assert_eq!(extract_slt_with_skipped(SAMPLE), (expected, 1));
    }

    #[test]
    fn slt_single_line_directives_do_not_swallow_following_sql() {
        for directive in [
            "hash-threshold 5",
            "halt",
            "skipif sqlite",
            "onlyif postgresql",
            "control sortmode rowsort",
            "include other.slt",
            "sleep 1ms",
            "subtest probe",
            "connection secondary",
        ] {
            let text = format!("{directive}\nstatement ok\nSELECT 51;\n");
            assert_eq!(
                extract_slt_with_skipped(&text),
                (blocks(&[(3, "SELECT 51;")]), 1),
                "directive: {directive}"
            );
        }
    }

    #[test]
    fn slt_skips_unknown_record_bodies_and_system_output() {
        let text = "custom-directive option\nnot SQL\n----\nquery I\n\n\
                    system ok\nstatement ok\n----\nquery IT\n\n\
                    statement ok\nSELECT 52;";
        assert_eq!(
            extract_slt_with_skipped(text),
            (blocks(&[(12, "SELECT 52;")]), 2)
        );
    }

    #[test]
    fn slt_preserves_whitespace_unicode_and_internal_crlf() {
        let text =
            "# header\r\nquery T valuesort label\r\n  SELECT\r\n\t'雪' ;  \r\n----\r\n雪\r\n\r\n";
        assert_eq!(extract_slt(text), blocks(&[(3, "  SELECT\r\n\t'雪' ;  ")]));
    }

    #[test]
    fn slt_only_exact_separator_lines_end_sql() {
        let text = "statement ok\nSELECT 53\n---- still SQL comment\n;\n\n\
                    query I\nSELECT 54;\n----\nstatement ok\nSELECT 999;";
        assert_eq!(
            extract_slt(text),
            blocks(&[
                (2, "SELECT 53\n---- still SQL comment\n;"),
                (7, "SELECT 54;"),
            ])
        );
    }

    #[test]
    fn slt_keeps_record_like_text_inside_sql() {
        let text = "statement ok\nSELECT $body$\n# not a record comment\nquery I\nstatement ok\n$body$;\n\n";
        assert_eq!(
            extract_slt(text),
            blocks(&[(
                2,
                "SELECT $body$\n# not a record comment\nquery I\nstatement ok\n$body$;"
            )])
        );
    }

    #[test]
    fn slt_handles_eof_without_a_blank_line_or_final_newline() {
        for ending in ["", "\n", "\n\n"] {
            assert_eq!(
                extract_slt(&format!("statement ok\nSELECT 55;{ending}")),
                blocks(&[(2, "SELECT 55;")])
            );
        }
        assert_eq!(extract_slt("statement ok"), blocks(&[(2, "")]));
        assert_eq!(extract_slt_with_skipped("# comment\n\n"), (vec![], 0));
    }
}
