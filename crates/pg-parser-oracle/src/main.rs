//! CLI runner for differential parity checks and PostgreSQL 17 oracle inspection.
//!
//! Usage:
//!   pg-parser-oracle dump-scan <sql>
//!   pg-parser-oracle dump-ast <sql>
//!   pg-parser-oracle dump-plpgsql <sql>
//!   pg-parser-oracle check --mode <scan|split|parse|plpgsql|deparse> [--baseline <file>] <file-or-dir> [...]
//!   pg-parser-oracle fuzz --seconds <N> [--seed <u64>] [--mode all|parse|scan|split|plpgsql|deparse|normalize|fingerprint]
//!   pg-parser-oracle bench [--iterations N] [--warmup W] [--mode <all|scan|split|parse|plpgsql|deparse>] [<file-or-dir> ...]
//!
//! `--mode parse` sorts every unit into a bucket (see
//! `pg_parser_oracle::classify`) and, with `--baseline`, requires the
//! unsupported count to equal the one integer in that file.
//!
//! `fuzz` runs the differential fuzzer (`pg_parser_oracle::fuzz`) for N
//! seconds and exits 1 on the first panic, mismatch or fail-open.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

/// Appends every `.sql` / `.slt` file under `path` to `out`.
///
/// A path that is neither a file nor a readable directory is an error, as is
/// any directory below it that cannot be read: a silently skipped path would
/// shrink the N/N count without failing the run.
fn collect_sql_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    let entries = fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut children = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", path.display()))?;
        children.push(entry.path());
    }
    children.sort();
    for child in children {
        if child.is_dir() {
            collect_sql_files(&child, out)?;
        } else if child
            .extension()
            .is_some_and(|ext| ext == "sql" || ext == "slt")
        {
            out.push(child);
        }
    }
    Ok(())
}

/// The one integer in a `--baseline` file (surrounding whitespace allowed).
fn read_baseline(path: &Path) -> Result<usize, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.trim()
        .parse()
        .map_err(|e| format!("{}: not one integer ({e}): {text:?}", path.display()))
}

/// The `--mode parse` counts, one per bucket of
/// [`pg_parser_oracle::Outcome`].
#[derive(Default)]
struct ParseBuckets {
    equal: usize,
    unsupported: usize,
    mismatch: usize,
    fail_open: usize,
    depth: usize,
    oracle_error: usize,
}

impl ParseBuckets {
    /// Count `outcome`; print an ERR line for each failing bucket.
    fn add(&mut self, outcome: &pg_parser_oracle::Outcome, location: &str, unit: usize) {
        use pg_parser_oracle::Outcome as O;
        let (count, failure) = match outcome {
            O::Equal => (&mut self.equal, None),
            O::Unsupported => (&mut self.unsupported, None),
            O::Depth => (&mut self.depth, None),
            O::Mismatch(d) => (&mut self.mismatch, Some(("mismatch", d))),
            O::FailOpen(d) => (&mut self.fail_open, Some(("fail-open", d))),
            O::OracleError(d) => (&mut self.oracle_error, Some(("oracle-error", d))),
        };
        *count += 1;
        if let Some((bucket, detail)) = failure {
            eprintln!("ERR [parse] {bucket} {location} unit {unit}: {detail}");
        }
    }

    fn units(&self) -> usize {
        self.equal
            + self.unsupported
            + self.mismatch
            + self.fail_open
            + self.depth
            + self.oracle_error
    }
}

fn usage() -> ! {
    eprintln!(
        "Usage:\n  pg-parser-oracle dump-scan <sql>\n  pg-parser-oracle dump-ast <sql>\n  pg-parser-oracle dump-plpgsql <sql>\n  pg-parser-oracle check --mode <scan|split|parse|plpgsql|deparse> [--baseline <file>] <file-or-dir> [...]\n  pg-parser-oracle {}\n  pg-parser-oracle bench --help",
        pg_parser_oracle::fuzz::USAGE,
    );
    process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }

    match args[0].as_str() {
        "dump-scan" => {
            let sql = args.get(1).unwrap_or_else(|| usage());
            match pg_parser_oracle::dump_scan(sql) {
                Ok(out) => println!("{out}"),
                Err(e) => {
                    eprintln!("oracle error: {e}");
                    process::exit(1);
                }
            }
        }
        "dump-ast" => {
            let sql = args.get(1).unwrap_or_else(|| usage());
            match pg_parser_oracle::dump_ast(sql) {
                Ok(out) => println!("{out}"),
                Err(e) => {
                    eprintln!("oracle error: {e}");
                    process::exit(1);
                }
            }
        }
        "dump-plpgsql" => {
            let sql = args.get(1).unwrap_or_else(|| usage());
            match pg_parser_oracle::dump_plpgsql(sql) {
                Ok(out) => println!("{out}"),
                Err(e) => {
                    eprintln!("oracle error: {e}");
                    process::exit(1);
                }
            }
        }
        "check" => {
            let mut mode = "split".to_string();
            let mut baseline_path = None;
            let mut paths = Vec::new();
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--mode" {
                    i += 1;
                    mode = args.get(i).cloned().unwrap_or_else(|| usage());
                } else if args[i] == "--baseline" {
                    i += 1;
                    baseline_path = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                } else {
                    paths.push(PathBuf::from(&args[i]));
                }
                i += 1;
            }
            if paths.is_empty() {
                usage();
            }
            if baseline_path.is_some() && mode != "parse" {
                eprintln!("--baseline is only for --mode parse");
                usage();
            }
            // Read before the run, so a bad baseline fails fast.
            let baseline = match &baseline_path {
                None => None,
                Some(p) => match read_baseline(p) {
                    Ok(b) => Some((p, b)),
                    Err(e) => {
                        eprintln!("ERR baseline {e}");
                        process::exit(1);
                    }
                },
            };
            let mut files = Vec::new();
            let mut path_failed = false;
            for p in &paths {
                let before = files.len();
                match collect_sql_files(p, &mut files) {
                    Ok(()) if files.len() == before => {
                        eprintln!("ERR path {}: no .sql or .slt files found", p.display());
                        path_failed = true;
                    }
                    Ok(()) => {}
                    Err(e) => {
                        eprintln!("ERR path {e}");
                        path_failed = true;
                    }
                }
            }
            let mut passed = 0usize;
            let mut total = 0usize;
            let mut skipped = 0usize;
            let mut read_failed = false;
            let mut buckets = ParseBuckets::default();
            for file in &files {
                let text = match fs::read_to_string(file) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("ERR read {}: {e}", file.display());
                        read_failed = true;
                        continue;
                    }
                };
                let is_slt = file.extension().is_some_and(|ext| ext == "slt");
                let blocks = if is_slt {
                    let (blocks, file_skipped) =
                        pg_parser_oracle::slt::extract_slt_with_skipped(&text);
                    skipped += file_skipped;
                    blocks
                } else {
                    vec![pg_parser_oracle::slt::SltBlock { line: 1, sql: text }]
                };
                for block in blocks {
                    total += 1;
                    let sql = &block.sql;
                    let location = if is_slt {
                        format!("{}:{}", file.display(), block.line)
                    } else {
                        file.display().to_string()
                    };
                    let ok = match mode.as_str() {
                        "scan" => match pg_parser_oracle::diff_scan(sql) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("DIFF [scan] {location}: {e}");
                                false
                            }
                        },
                        "split" => {
                            let d = pg_parser_oracle::diff_split(sql);
                            if !d.matched {
                                eprintln!("DIFF [split] {location}: {:?}", d.detail);
                            }
                            d.matched
                        }
                        "parse" => {
                            let outcomes = pg_parser_oracle::check_parse_block(sql);
                            for (unit, outcome) in outcomes.iter().enumerate() {
                                buckets.add(outcome, &location, unit);
                            }
                            outcomes.iter().all(|o| !o.is_failure())
                        }
                        "plpgsql" => match pg_parser_oracle::diff_plpgsql(sql) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("DIFF [plpgsql] {location}: {e}");
                                false
                            }
                        },
                        "deparse" => match pg_parser_oracle::diff_deparse(sql) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("DIFF [deparse] {location}: {e}");
                                false
                            }
                        },
                        other => {
                            eprintln!("unknown mode: {other}");
                            usage();
                        }
                    };
                    if ok {
                        passed += 1;
                    }
                }
            }
            let mut baseline_failed = false;
            if mode == "parse" {
                let b = &buckets;
                println!(
                    "oracle[parse]: equal={} unsupported={} mismatch={} fail-open={} depth={} oracle-error={} ({} units, {} files, {skipped} skipped records)",
                    b.equal, b.unsupported, b.mismatch, b.fail_open, b.depth, b.oracle_error,
                    b.units(),
                    files.len()
                );
                if let Some((path, expected)) = baseline {
                    if b.unsupported != expected {
                        eprintln!(
                            "ERR baseline: unsupported={} but baseline={expected}: update {}",
                            b.unsupported,
                            path.display()
                        );
                        baseline_failed = true;
                    }
                }
            } else {
                println!(
                    "oracle[{mode}]: {passed}/{total} blocks passed ({} files, {skipped} skipped records)",
                    files.len()
                );
            }
            if total == 0 {
                eprintln!("ERR check: 0 blocks collected, nothing was compared");
            }
            if path_failed || read_failed || baseline_failed || total == 0 || passed != total {
                process::exit(1);
            }
        }
        "bench" => {
            use pg_parser_oracle::bench;

            match bench::parse_args(&args[1..]) {
                Ok(None) => println!("{}", bench::HELP),
                Ok(Some(options)) => match bench::run(&options) {
                    Ok(report) => print!("{report}"),
                    Err(e) => {
                        eprintln!("ERR bench: {e}");
                        process::exit(1);
                    }
                },
                Err(e) => {
                    eprintln!("ERR bench: {e}\n\n{}", bench::HELP);
                    process::exit(2);
                }
            }
        }
        "fuzz" => {
            let options = match pg_parser_oracle::fuzz::parse_args(&args[1..]) {
                Ok(options) => options,
                Err(e) => {
                    eprintln!("ERR fuzz: {e}");
                    usage();
                }
            };
            if let Err(e) = pg_parser_oracle::fuzz::run(&options) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        _ => usage(),
    }
}
