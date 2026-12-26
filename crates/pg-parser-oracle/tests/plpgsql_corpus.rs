//! Public smoke corpus and an opt-in, read-only sweep of local checkouts.
//!
//! Run the private sweep with:
//! `cargo test -p pg-parser-oracle --test plpgsql_corpus -- --ignored --nocapture`
//! Defaults to `$HOME/Sites`; override with `PG_PARSER_CORPUS_ROOT`, or override
//! individual checkouts with `PG_PARSER_EVERYDB_ROOT`,
//! `PG_PARSER_EVERYSCHEMA_ROOT`, and `PG_PARSER_JSML_ROOT`.
//! The private sweep reads only tracked SQL, SLT, and SQL fences in JSML.
//! No private text, paths, JSON, or parser errors are printed or saved.

use pg_query::{protobuf::Node, NodeEnum};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PRIVATE_CHILD: &str = "PG_PARSER_PLPGSQL_PRIVATE_CHILD";

#[derive(Default, Debug)]
struct Counts {
    accepted: usize,
    equal: usize,
    rejected: usize,
    mismatch: usize,
    fail_open: usize,
    oracle_error: usize,
    crashed: usize,
}

impl Counts {
    fn add(&mut self, result: &str) {
        match result {
            "equal" => {
                self.accepted += 1;
                self.equal += 1;
            }
            "mismatch" => {
                self.accepted += 1;
                self.mismatch += 1;
            }
            "rejected" => self.rejected += 1,
            "reject-mismatch" => self.mismatch += 1,
            "fail-open" => {
                self.rejected += 1;
                self.fail_open += 1;
            }
            "oracle-error" => self.oracle_error += 1,
            _ => self.crashed += 1,
        }
    }

    fn report(&self, source: &str) {
        eprintln!(
            "plpgsql[{source}]: accepted={} equal={} rejected={} mismatch={} fail-open={} oracle-error={} crashed={}",
            self.accepted, self.equal, self.rejected, self.mismatch, self.fail_open, self.oracle_error, self.crashed
        );
    }

    fn clean(&self) -> bool {
        self.mismatch + self.fail_open + self.oracle_error + self.crashed == 0
    }
}

/// Compare both public entry points independently of `diff_plpgsql`.
/// `serde_json::Value` equality includes every field, list order and value.
fn classify(sql: &str) -> &'static str {
    let oracle = pg_query::parse_plpgsql(sql);
    if matches!(&oracle, Err(error) if !matches!(error, pg_query::Error::Parse(_))) {
        // Decoder or FFI failures are not PostgreSQL syntax rejections.
        return "oracle-error";
    }
    let pure = pg_parser::parse_plpgsql(sql);
    let json: pg_parser::Result<String> = pg_parser::parse_plpgsql_json(sql);
    match (oracle, pure, json) {
        (Ok(expected), Ok(functions), Ok(json)) => {
            match serde_json::from_str::<serde_json::Value>(&json) {
                Ok(actual)
                    if actual == expected
                        && expected
                            .as_array()
                            .is_some_and(|items| items.len() == functions.len()) =>
                {
                    "equal"
                }
                _ => "mismatch",
            }
        }
        (Ok(_), _, _) => "mismatch",
        (Err(_), Ok(_), _) | (Err(_), _, Ok(_)) => "fail-open",
        (Err(_), Err(pg_parser::Error::Unsupported { .. }), _)
        | (Err(_), _, Err(pg_parser::Error::Unsupported { .. })) => "reject-mismatch",
        (Err(_), Err(_), Err(_)) => "rejected",
    }
}

#[test]
fn public_authored_corpus_is_nonempty_and_equal() {
    let mut counts = Counts::default();
    for sql in [
        "DO $$ BEGIN NULL; END $$;",
        "CREATE FUNCTION f(x integer) RETURNS integer LANGUAGE plpgsql AS $$ BEGIN RETURN x + 1; END $$;",
        "CREATE FUNCTION f() RETURNS SETOF integer LANGUAGE plpgsql AS $$ BEGIN RETURN NEXT 1; RETURN QUERY SELECT 2; END $$;",
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM 1 +; END $$;",
    ] {
        counts.add(classify(sql));
    }
    counts.report("public-authored");
    assert_eq!(
        counts.accepted, 3,
        "positive fixtures must reach the oracle"
    );
    assert_eq!(counts.rejected, 1, "negative fixture must reach the oracle");
    assert!(counts.clean(), "public PL/pgSQL parity failed: {counts:?}");
}

#[test]
fn public_repository_corpus_is_nonempty_and_equal() {
    let mut directories = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/plpgsql")];
    let mut counts = Counts::default();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).expect("public corpus directory") {
            let entry = entry.expect("public corpus entry");
            let kind = entry.file_type().expect("public corpus entry type");
            let path = entry.path();
            if kind.is_dir() {
                directories.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let blocks = match path.extension().and_then(|ext| ext.to_str()) {
                Some("sql") => vec![std::fs::read_to_string(path).expect("public SQL fixture")],
                Some("slt") => {
                    let text = std::fs::read_to_string(path).expect("public SLT fixture");
                    pg_parser_oracle::slt::extract_slt(&text)
                        .into_iter()
                        .map(|block| block.sql)
                        .collect()
                }
                _ => continue,
            };
            for block in blocks {
                for sql in envelopes(&block) {
                    counts.add(classify(sql));
                }
            }
        }
    }
    counts.report("public-repository");
    assert!(counts.accepted > 0, "expected public corpus is empty");
    assert!(
        counts.clean(),
        "public repository parity failed: {counts:?}"
    );
}

#[test]
fn public_repository_corpus_works_without_git() {
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "public_repository_corpus_is_nonempty_and_equal",
            "--nocapture",
        ])
        .env("PATH", "")
        .env("GIT_DIR", "missing-git-directory")
        .output()
        .expect("run the public corpus check without Git");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stderr.contains("plpgsql[public-repository]"),
        "{stdout}\n{stderr}"
    );
}

fn language(options: &[Node]) -> Option<&str> {
    options
        .iter()
        .rev()
        .find_map(|option| match option.node.as_ref() {
            Some(NodeEnum::DefElem(def)) if def.defname == "language" => {
                match def.arg.as_deref().and_then(|arg| arg.node.as_ref()) {
                    Some(NodeEnum::String(name)) => Some(name.sval.as_str()),
                    _ => None,
                }
            }
            _ => None,
        })
}

/// Use the reference's outer SQL tree, never keyword matches inside literals.
fn is_plpgsql_envelope(sql: &str) -> bool {
    let Ok(tree) = pg_query::parse(sql) else {
        return false;
    };
    let [stmt] = tree.protobuf.stmts.as_slice() else {
        return false;
    };
    match stmt.stmt.as_ref().and_then(|stmt| stmt.node.as_ref()) {
        Some(NodeEnum::CreateFunctionStmt(function)) => {
            // The vendored C wrapper defaults to plpgsql, compares the name
            // case-sensitively, and lets the final LANGUAGE option win.
            function.options.iter().any(|option| {
                matches!(option.node.as_ref(),
                Some(NodeEnum::DefElem(def)) if def.defname == "as")
            }) && language(&function.options).is_none_or(|name| name == "plpgsql")
        }
        Some(NodeEnum::DoStmt(block)) => language(&block.args).is_none_or(|name| name == "plpgsql"),
        _ => false,
    }
}

fn envelopes(block: &str) -> Vec<&str> {
    // A syntax error in one body does not poison its neighboring envelopes:
    // the outer SQL parser treats dollar-quoted bodies as opaque strings.
    let units = pg_query::split_with_parser(block)
        .or_else(|_| pg_query::split_with_scanner(block))
        .unwrap_or_default();
    units
        .into_iter()
        .filter(|sql| is_plpgsql_envelope(sql))
        .collect()
}

/// JSML keeps SQL examples in .jmd documents (README links to docs/data.jmd).
/// Read only explicitly SQL-tagged fences; retain their original SQL bytes.
fn markdown_sql(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut active: Option<(&str, usize, bool)> = None;
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim();
        if let Some((fence, start, sql)) = active {
            if line.starts_with(fence) && line.chars().all(|c| c == fence.as_bytes()[0] as char) {
                if sql {
                    blocks.push(&text[start..offset]);
                }
                active = None;
            }
        } else {
            let marker = line.chars().next().unwrap_or(' ');
            let marker_len = line.chars().take_while(|c| *c == marker).count();
            if matches!(marker, '`' | '~') && marker_len >= 3 {
                let (fence, tag) = line.split_at(marker_len);
                let sql = matches!(tag.trim(), "sql" | "postgresql" | "postgres" | "plpgsql");
                active = Some((fence, offset + raw.len(), sql));
            }
        }
        offset += raw.len();
    }
    blocks
}

fn safe_relative(path: &Path, markdown: bool) -> bool {
    let allowed_extension = matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("sql" | "slt")
    ) || (markdown
        && matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("md" | "jmd" | "jsml")
        ));
    allowed_extension
        && path.components().all(|component| {
            let Component::Normal(part) = component else {
                return false;
            };
            let name = part.to_string_lossy().to_ascii_lowercase();
            !name.starts_with('.')
                && !matches!(
                    name.as_str(),
                    "node_modules" | "target" | "target.noindex" | "secrets" | "credentials"
                )
                && !name.contains("secret")
                && !name.contains("credential")
                && !name.ends_with(".key")
                && !name.ends_with(".pem")
        })
}

fn tracked_files(root: &Path, markdown: bool) -> Vec<PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--cached"])
        .output()
        .expect("list tracked corpus files");
    assert!(output.status.success(), "source must be a git checkout");
    let canonical = root.canonicalize().expect("resolve corpus checkout");
    let mut files = Vec::new();
    for name in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        let relative = Path::new(name);
        if !safe_relative(relative, markdown) {
            continue;
        }
        let path = root.join(relative);
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.file_type().is_file())
            && path.canonicalize().is_ok_and(|path| {
                path.strip_prefix(&canonical)
                    .is_ok_and(|relative| safe_relative(relative, markdown))
            })
        {
            files.push(path);
        }
    }
    files.sort();
    files.dedup();
    files
}

/// SQL travels only through an anonymous pipe, never argv, env, or a disk file.
/// Catch process aborts and suppress all child diagnostics from private SQL.
fn isolated(sql: &str) -> String {
    let Ok(mut child) = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "private_corpus_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(PRIVATE_CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return "crashed".into();
    };
    let written = child
        .stdin
        .take()
        .expect("child input")
        .write_all(sql.as_bytes());
    if written.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return "crashed".into();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return "crashed".into();
            }
        }
    }
    let Ok(output) = child.wait_with_output() else {
        return "crashed".into();
    };
    if !output.status.success() {
        return "crashed".into();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.split_once("PLPGSQL_RESULT ").map(|(_, result)| result))
        .unwrap_or("crashed")
        .to_owned()
}

#[test]
fn private_corpus_child() {
    if std::env::var_os(PRIVATE_CHILD).is_none() {
        return;
    }
    let mut sql = String::new();
    std::io::stdin()
        .read_to_string(&mut sql)
        .expect("read anonymous input");
    let result = classify(&sql);
    println!("PLPGSQL_RESULT {result}");
}

#[test]
#[ignore = "reads private tracked local checkouts in place; prints counts only"]
fn private_checkouts_have_exact_plpgsql_parity() {
    let base = std::env::var_os("PG_PARSER_CORPUS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME")).join("Sites"));
    let mut failures = Vec::new();
    for (source, variable, markdown) in [
        ("everydb", "PG_PARSER_EVERYDB_ROOT", false),
        ("everyschema", "PG_PARSER_EVERYSCHEMA_ROOT", false),
        ("jsml", "PG_PARSER_JSML_ROOT", true),
    ] {
        let root = std::env::var_os(variable)
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join(source));
        if !root.is_dir() {
            failures.push(format!("{source}: expected checkout is missing"));
            Counts::default().report(source);
            continue;
        }
        let mut files = tracked_files(&root, markdown);
        match source {
            "everydb" => files.retain(|path| {
                path.starts_with(root.join("crates/everydb-core/tests/slt"))
                    && path.extension().is_some_and(|ext| ext == "slt")
            }),
            "everyschema" => files.retain(|path| *path == root.join("src/model.sql")),
            _ => {}
        }
        let mut counts = Counts::default();
        let mut non_utf8 = 0;
        for file in &files {
            let bytes = match std::fs::read(file) {
                Ok(bytes) => bytes,
                Err(_) => {
                    failures.push(format!("{source}: cannot read a tracked source"));
                    continue;
                }
            };
            let Ok(text) = String::from_utf8(bytes) else {
                // PG regression tests include other server encodings. Neither
                // public Rust parser accepts bytes outside UTF-8 (&str input).
                non_utf8 += 1;
                continue;
            };
            let blocks: Vec<String> = match file.extension().and_then(|s| s.to_str()) {
                Some("slt") => pg_parser_oracle::slt::extract_slt(&text)
                    .into_iter()
                    .map(|block| block.sql)
                    .collect(),
                Some("md" | "jmd" | "jsml") => {
                    markdown_sql(&text).into_iter().map(str::to_owned).collect()
                }
                _ => vec![text],
            };
            for block in blocks {
                for sql in envelopes(&block) {
                    let outcome = isolated(sql);
                    if !matches!(outcome.as_str(), "equal" | "rejected") {
                        eprintln!(
                            "plpgsql[{source}] unit {}: {outcome}",
                            counts.accepted
                                + counts.rejected
                                + counts.fail_open
                                + counts.oracle_error
                                + counts.crashed
                                + 1
                        );
                    }
                    counts.add(&outcome);
                }
            }
        }
        counts.report(source);
        eprintln!(
            "plpgsql[{source}]: files={} non-utf8={non_utf8}",
            files.len()
        );
        if files.is_empty() || counts.accepted + counts.rejected == 0 {
            failures.push(format!(
                "{source}: expected source has no PL/pgSQL envelopes"
            ));
        }
        if !counts.clean() {
            failures.push(format!("{source}: parity failed"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn extraction_keeps_only_complete_plpgsql_envelopes() {
    let input = "SELECT 'DO $$ BEGIN END $$'; CREATE FUNCTION s() RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$; DO $$ BEGIN PERFORM 1; END $$; CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM 1 +; END $$; DO LANGUAGE sql $$ SELECT 1 $$;";
    let units = envelopes(input);
    assert_eq!(units.len(), 2);
    assert!(pg_query::parse_plpgsql(units[0]).is_ok());
    assert!(pg_query::parse_plpgsql(units[1]).is_err());
    let slt = "statement ok\nDO $$ BEGIN NULL; END $$;\n\nquery T\nSELECT 'CREATE FUNCTION f()';\n----\nDO $$ BEGIN NULL; END $$;\n";
    let blocks = pg_parser_oracle::slt::extract_slt(slt);
    assert_eq!(blocks.iter().flat_map(|b| envelopes(&b.sql)).count(), 1);
    let defaults = "CREATE FUNCTION f() RETURNS void AS $$ BEGIN NULL; END $$; CREATE FUNCTION f() RETURNS void LANGUAGE \"PLPGSQL\" AS $$ BEGIN NULL; END $$; CREATE FUNCTION f() RETURNS void LANGUAGE sql LANGUAGE plpgsql AS $$ BEGIN NULL; END $$;";
    assert_eq!(
        envelopes(defaults).len(),
        2,
        "follow vendored LANGUAGE handling"
    );
}

#[test]
fn markdown_and_safe_paths_do_not_read_non_sql_or_secrets() {
    let text = "```text\nDO $$ BEGIN END $$;\n```\n```sql\nDO $$ BEGIN NULL; END $$;\n```\n~~~postgresql\nSELECT 1;\n~~~\n";
    let blocks = markdown_sql(text);
    assert_eq!(blocks, ["DO $$ BEGIN NULL; END $$;\n", "SELECT 1;\n"]);
    let nested = "````markdown\n```sql\nDO $$ BEGIN NULL; END $$;\n```\n````\n";
    assert!(
        markdown_sql(nested).is_empty(),
        "non-SQL outer fences stay opaque"
    );
    for path in [
        ".env",
        ".env.sql",
        "secrets/private.sql",
        "sql/credentials.slt",
        "../outside.sql",
        "/absolute.sql",
        "sql/key.pem",
        ".git/config.sql",
    ] {
        assert!(!safe_relative(Path::new(path), true), "unsafe test path");
    }
    for path in [
        "sql/function.sql",
        "tests/cases.slt",
        "content/docs/setup.jmd",
    ] {
        assert!(safe_relative(Path::new(path), true));
    }
}
