//! Paired wall-clock benchmarks of the public Rust APIs.

use std::fmt::Display;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use pg_parser::NodeRef;
use pg_query::protobuf::node::Node as OracleNode;
use pg_query::protobuf::Token;

use crate::fuzz::{Check, Mode};

const DEFAULT_ITERATIONS: usize = 10;
const DEFAULT_WARMUP: usize = 2;
const MIN_CALLS_PER_ROUND: usize = 256;

pub const HELP: &str = "Usage: pg-parser-oracle bench [OPTIONS] [<file-or-dir> ...]

  --iterations <N>  Measured rounds (default 10, minimum 1)
  --warmup <W>      Warmup rounds (default 2, minimum 0)
  --mode <MODE>     all, scan, split, parse, plpgsql, or deparse (default all)
  -h, --help        Show this help

Directories are searched recursively for .sql files. Default path: corpus/
(corpus/plpgsql/ in plpgsql mode). Run from the repository root for defaults.
In all mode, PL/pgSQL only runs on files under a plpgsql directory.
Use --mode plpgsql to select PL/pgSQL workloads at other paths.";

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    iterations: usize,
    warmup: usize,
    mode: Mode,
    paths: Vec<PathBuf>,
}

/// Parse the arguments following `bench`. `None` requests help.
pub fn parse_args(args: &[String]) -> Result<Option<Options>, String> {
    let mut options = Options {
        iterations: DEFAULT_ITERATIONS,
        warmup: DEFAULT_WARMUP,
        mode: Mode::All,
        paths: Vec::new(),
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--" => {
                options.paths.extend(args.map(PathBuf::from));
                break;
            }
            "--iterations" | "--warmup" | "--mode" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                if arg == "--mode" {
                    options.mode =
                        Mode::from_name(value).ok_or_else(|| format!("unknown mode: {value}"))?;
                } else {
                    let rounds = value
                        .parse::<usize>()
                        .map_err(|_| format!("{arg} expects a nonnegative integer"))?;
                    if arg == "--warmup" {
                        options.warmup = rounds;
                    } else if rounds > 0 {
                        options.iterations = rounds;
                    } else {
                        return Err("--iterations must be at least 1".into());
                    }
                }
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option: {flag}")),
            _ => options.paths.push(arg.into()),
        }
    }
    if options.paths.is_empty() {
        let path = if options.mode == Mode::Plpgsql {
            "corpus/plpgsql"
        } else {
            "corpus"
        };
        options.paths.push(path.into());
    }
    Ok(Some(options))
}

struct SqlFile {
    path: PathBuf,
    sql: String,
}

fn collect_files(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if path.is_file() {
        files.push(path.to_path_buf());
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(&child, files)?;
        } else if kind.is_file() && child.extension().is_some_and(|ext| ext == "sql") {
            files.push(child);
        }
    }
    Ok(())
}

/// Load the input, preflight both APIs, and render a Markdown report.
pub fn run(options: &Options) -> Result<String, String> {
    let mut paths = Vec::new();
    for path in &options.paths {
        collect_files(path, &mut paths).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    paths.sort();
    paths.dedup();

    let mut files = Vec::new();
    let mut non_utf8 = 0;
    for path in paths {
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        match String::from_utf8(bytes) {
            Ok(sql) => files.push(SqlFile { path, sql }),
            Err(_) => non_utf8 += 1,
        }
    }
    if files.is_empty() {
        return Err(format!(
            "no UTF-8 SQL files found ({non_utf8} non-UTF-8 files)"
        ));
    }
    crate::on_parse_stack(|| run_loaded(options, &files, non_utf8), Err)
}

struct Work<I> {
    input: I,
    bytes: usize,
    statements: usize,
}

impl<'a> Work<&'a str> {
    fn sql(input: &'a str, statements: usize) -> Self {
        Self {
            input,
            bytes: input.len(),
            statements,
        }
    }
}

struct Report<'a> {
    options: &'a Options,
    rows: String,
}

impl Report<'_> {
    fn measure<I, P, C, PE: Display, CE: Display>(
        &mut self,
        name: &str,
        candidates: usize,
        work: &[Work<I>],
        pure: impl Fn(&I) -> Result<P, PE>,
        oracle: impl Fn(&I) -> Result<C, CE>,
    ) -> Result<(), String> {
        if work.is_empty() {
            self.rows.push_str(&format!(
                "| {name} | 0/{candidates} | 0 | 0 | — | — | — | — | — | — | — | — | — |\n"
            ));
            return Ok(());
        }
        let repeats = MIN_CALLS_PER_ROUND.div_ceil(work.len());
        let bytes = work.iter().map(|unit| unit.bytes).sum::<usize>();
        let statements = work.iter().map(|unit| unit.statements).sum::<usize>();
        let pure_round =
            || time_round(work, repeats, &pure).map_err(|e| format!("{name}: pg-parser: {e}"));
        let oracle_round =
            || time_round(work, repeats, &oracle).map_err(|e| format!("{name}: pg_query: {e}"));
        let mut pure_times = Vec::new();
        let mut oracle_times = Vec::new();
        let mut pure_first = true;
        for measured in [false, true] {
            let rounds = if measured {
                self.options.iterations
            } else {
                self.options.warmup
            };
            for _ in 0..rounds {
                let (p, c) = if pure_first {
                    (pure_round()?, oracle_round()?)
                } else {
                    let c = oracle_round()?;
                    (pure_round()?, c)
                };
                pure_first = !pure_first;
                if measured {
                    pure_times.push(p);
                    oracle_times.push(c);
                }
            }
        }
        let p = Stats::from_samples(&mut pure_times);
        let c = Stats::from_samples(&mut oracle_times);
        if p.median == 0.0 || c.median == 0.0 {
            return Err(format!("{name}: round is below the clock resolution"));
        }
        self.rows.push_str(&format!(
            "| {name} | {}/{candidates} | {statements} | {bytes} | {:.4} | {:.4} | {:.4} | {:.4} | {:.2} | {:.2} | {:.0} | {:.0} | {:.4} |\n",
            work.len(), p.median * 1000.0, c.median * 1000.0, p.p95 * 1000.0, c.p95 * 1000.0,
            bytes as f64 / p.median / 1e6, bytes as f64 / c.median / 1e6,
            statements as f64 / p.median, statements as f64 / c.median, c.median / p.median,
        ));
        Ok(())
    }
}

fn time_round<I, T, E>(
    work: &[Work<I>],
    repeats: usize,
    call: impl Fn(&I) -> Result<T, E>,
) -> Result<f64, E> {
    let start = Instant::now();
    for _ in 0..repeats {
        for unit in work {
            // Include destruction of the result on both sides.
            drop(black_box(call(black_box(&unit.input))?));
        }
    }
    Ok(start.elapsed().as_secs_f64() / repeats as f64)
}

struct Stats {
    median: f64,
    p95: f64,
}

impl Stats {
    fn from_samples(samples: &mut [f64]) -> Self {
        samples.sort_unstable_by(f64::total_cmp);
        let len = samples.len();
        Self {
            median: (samples[(len - 1) / 2] + samples[len / 2]) / 2.0,
            p95: samples[len - len / 20 - 1],
        }
    }
}

fn run_loaded(options: &Options, files: &[SqlFile], non_utf8: usize) -> Result<String, String> {
    let mut report = Report {
        options,
        rows: String::new(),
    };
    let checks = options.mode.checks();
    if checks.contains(&Check::Scan) {
        let work: Vec<_> = files
            .iter()
            .filter_map(|file| {
                let sql = file.sql.as_str();
                if pg_parser::scan(sql).is_err() || pg_query::scan(sql).is_err() {
                    return None;
                }
                let statements = pg_query::split_with_scanner(sql).map_or(0, |units| units.len());
                Some(Work::sql(sql, statements))
            })
            .collect();
        report.measure(
            "`scan`",
            files.len(),
            &work,
            |sql| pg_parser::scan(sql),
            |sql| pg_query::scan(sql),
        )?;
    }
    if checks.contains(&Check::SplitScanner) {
        benchmark_split(
            &mut report,
            "`split_with_scanner`",
            files,
            pg_parser::split_with_scanner,
            pg_query::split_with_scanner,
        )?;
        benchmark_split(
            &mut report,
            "`split_with_parser`",
            files,
            pg_parser::split_with_parser,
            pg_query::split_with_parser,
        )?;
    }
    let unsplit = benchmark_statements(&mut report, files)?;

    let compiler = command_output("rustc", &["--version"])
        .unwrap_or_else(|| "rustc unavailable on PATH".into());
    let cpu = cpu_model().unwrap_or_else(|| "CPU model unavailable".into());
    let threads =
        std::thread::available_parallelism().map_or_else(|_| "unknown".into(), |n| n.to_string());
    Ok(format!(
        "Machine: {cpu}, {threads} available logical CPUs, {}/{}. Compiler on PATH: `{compiler}`.\n\n\
         Rounds: {} measured, {} warmup. Files: {} UTF-8, {non_utf8} skipped non-UTF-8, {unsplit} could not be split for statement modes.\n\n\
         R = pg-parser, C = pg_query 6.1.1. Latencies are per corpus pass. Ratio = C median / R median.\n\n\
         | Operation | Timed / candidate units | Statements | Input bytes | R median ms | C median ms | R p95 ms | C p95 ms | R MB/s | C MB/s | R stmts/s | C stmts/s | R/C throughput |\n\
         | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n{}",
        std::env::consts::OS, std::env::consts::ARCH, options.iterations, options.warmup, files.len(), report.rows,
    ))
}

fn benchmark_split<PE: Display, CE: Display>(
    report: &mut Report<'_>,
    name: &str,
    files: &[SqlFile],
    pure: impl for<'a> Fn(&'a str) -> Result<Vec<&'a str>, PE>,
    oracle: impl for<'a> Fn(&'a str) -> Result<Vec<&'a str>, CE>,
) -> Result<(), String> {
    let work: Vec<_> = files
        .iter()
        .filter_map(|file| {
            let sql = file.sql.as_str();
            let p = pure(sql).ok()?;
            let c = oracle(sql).ok()?;
            (p == c).then(|| Work::sql(sql, c.len()))
        })
        .collect();
    report.measure(name, files.len(), &work, |sql| pure(sql), |sql| oracle(sql))
}

struct Trees {
    pure: pg_parser::protobuf::ParseResult,
    oracle: pg_query::protobuf::ParseResult,
}

fn benchmark_statements(report: &mut Report<'_>, files: &[SqlFile]) -> Result<usize, String> {
    let mode = report.options.mode;
    let checks = mode.checks();
    let parse = checks.contains(&Check::Parse);
    let deparse = checks.contains(&Check::Deparse);
    let mut parse_work = Vec::new();
    let mut categories = [
        ("`parse` SELECT/DML", Vec::new()),
        ("`parse` DDL", Vec::new()),
        ("`parse` complex queries", Vec::new()),
    ];
    let (mut parse_candidates, mut deparse_candidates, mut plpgsql_candidates) = (0, 0, 0);
    let mut plpgsql_work = Vec::new();
    let mut deparse_work = Vec::new();
    let mut unsplit = 0;
    for file in files {
        let plpgsql = mode == Mode::Plpgsql
            || (mode == Mode::All
                && file
                    .path
                    .components()
                    .any(|part| part.as_os_str() == "plpgsql"));
        if !(parse || deparse || plpgsql) {
            continue;
        }
        let units = pg_query::split_with_parser(&file.sql)
            .or_else(|_| pg_query::split_with_scanner(&file.sql));
        let Ok(units) = units else {
            unsplit += 1;
            continue;
        };
        for sql in units {
            parse_candidates += 1;
            let Ok(oracle) = pg_query::parse(sql) else {
                continue;
            };
            let oracle = oracle.protobuf;
            // A fallback lexer slice is eligible only if it contains one statement.
            let [raw] = oracle.stmts.as_slice() else {
                continue;
            };
            let Some(root) = raw.stmt.as_deref().and_then(|node| node.node.as_ref()) else {
                continue;
            };
            if parse {
                if let Some(pure) = pg_parser::parse(sql)
                    .ok()
                    .filter(|pure| crate::convert::from_oracle(&oracle) == pure.protobuf)
                {
                    parse_work.push(Work::sql(sql, 1));
                    if let Some(category) = parse_category(sql, &pure.protobuf) {
                        categories[category as usize].1.push(Work::sql(sql, 1));
                    }
                }
            }
            if plpgsql {
                if let Some(has_source) = routine_has_source(root) {
                    plpgsql_candidates += 1;
                    if has_source
                        && pg_parser::parse_plpgsql_json(sql).is_ok_and(|json| json != "[]")
                        && pg_query::parse_plpgsql(sql)
                            .is_ok_and(|json| json.as_array().is_some_and(|a| !a.is_empty()))
                    {
                        plpgsql_work.push(Work::sql(sql, 1));
                    }
                }
            }
            if deparse
                && matches!(
                    root,
                    OracleNode::SelectStmt(_)
                        | OracleNode::InsertStmt(_)
                        | OracleNode::UpdateStmt(_)
                        | OracleNode::DeleteStmt(_)
                        | OracleNode::MergeStmt(_)
                )
            {
                deparse_candidates += 1;
                let pure = crate::convert::from_oracle(&oracle);
                if pg_parser::deparse(&pure).is_ok() && pg_query::deparse(&oracle).is_ok() {
                    deparse_work.push(Work {
                        input: Trees { pure, oracle },
                        bytes: sql.len(),
                        statements: 1,
                    });
                }
            }
        }
    }
    if parse {
        let pure = |sql: &&str| pg_parser::parse(sql);
        let oracle = |sql: &&str| pg_query::parse(sql);
        report.measure(
            "`parse` full corpus",
            parse_candidates,
            &parse_work,
            pure,
            oracle,
        )?;
        for (name, work) in categories {
            report.measure(name, work.len(), &work, pure, oracle)?;
        }
    }
    if checks.contains(&Check::Plpgsql) {
        report.measure(
            "`parse_plpgsql`",
            plpgsql_candidates,
            &plpgsql_work,
            |sql| pg_parser::parse_plpgsql_json(sql),
            |sql| pg_query::parse_plpgsql(sql),
        )?;
    }
    if deparse {
        report.measure(
            "`deparse` SELECT/DML",
            deparse_candidates,
            &deparse_work,
            |trees| pg_parser::deparse(&trees.pure),
            |trees| pg_query::deparse(&trees.oracle),
        )?;
    }
    Ok(unsplit)
}

/// The C PL/pgSQL API asserts that a routine has a source string.
fn routine_has_source(root: &OracleNode) -> Option<bool> {
    let options = match root {
        OracleNode::CreateFunctionStmt(function) => &function.options,
        OracleNode::DoStmt(block) => &block.args,
        _ => return None,
    };
    Some(options.iter().any(
        |option| matches!(&option.node, Some(OracleNode::DefElem(def)) if def.defname == "as"),
    ))
}

enum Category {
    Query,
    Ddl,
    Complex,
}

fn parse_category(sql: &str, tree: &pg_parser::protobuf::ParseResult) -> Option<Category> {
    let [raw] = tree.stmts.as_slice() else {
        return None;
    };
    let root = raw.stmt.as_deref()?.node.as_ref()?.to_ref();
    match root {
        NodeRef::MergeStmt(_) => Some(Category::Complex),
        NodeRef::SelectStmt(_)
        | NodeRef::InsertStmt(_)
        | NodeRef::UpdateStmt(_)
        | NodeRef::DeleteStmt(_) => {
            let mut nodes = vec![root];
            while let Some(node) = nodes.pop() {
                match node {
                    NodeRef::SelectStmt(select)
                        if select.larg.is_some() || select.rarg.is_some() =>
                    {
                        return Some(Category::Complex)
                    }
                    NodeRef::WithClause(_)
                    | NodeRef::JoinExpr(_)
                    | NodeRef::SubLink(_)
                    | NodeRef::RangeSubselect(_)
                    | NodeRef::WindowDef(_) => return Some(Category::Complex),
                    _ => pg_parser::push_children(node, &mut nodes),
                }
            }
            Some(Category::Query)
        }
        _ => {
            let scan = pg_query::scan(sql).ok()?;
            let first = scan
                .tokens
                .iter()
                .map(|token| token.token())
                .find(|token| !matches!(token, Token::CComment | Token::SqlComment))?;
            matches!(
                first,
                Token::Create
                    | Token::Alter
                    | Token::Drop
                    | Token::Comment
                    | Token::Grant
                    | Token::Revoke
                    | Token::Truncate
            )
            .then_some(Category::Ddl)
        }
    }
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8(output.stdout).ok()?;
    let output = output.trim();
    (!output.is_empty()).then(|| output.to_owned())
}

fn cpu_model() -> Option<String> {
    match std::env::consts::OS {
        "macos" => command_output("sysctl", &["-n", "machdep.cpu.brand_string"]),
        "linux" => fs::read_to_string("/proc/cpuinfo")
            .ok()?
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                matches!(key.trim(), "model name" | "Hardware").then(|| value.trim().to_owned())
            }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Result<Option<Options>, String> {
        parse_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_benchmark_options() {
        let defaults = args(&[]).unwrap().unwrap();
        assert_eq!(defaults.iterations, 10);
        assert_eq!(defaults.warmup, 2);
        assert_eq!(defaults.mode, Mode::All);
        assert_eq!(defaults.paths, [PathBuf::from("corpus")]);
        assert_eq!(args(&["--help"]).unwrap(), None);
        assert_eq!(
            args(&["--mode", "plpgsql"]).unwrap().unwrap().paths,
            [PathBuf::from("corpus/plpgsql")]
        );
        let explicit = args(&[
            "--iterations",
            "3",
            "a.sql",
            "--warmup",
            "0",
            "--mode",
            "split",
            "--",
            "-b.sql",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(explicit.iterations, 3);
        assert_eq!(explicit.warmup, 0);
        assert_eq!(explicit.mode, Mode::Split);
        assert_eq!(
            explicit.paths,
            [PathBuf::from("a.sql"), PathBuf::from("-b.sql")]
        );
        for bad in [
            &["--iterations", "0"][..],
            &["--warmup", "-1"],
            &["--mode", "other"],
            &["--mode"],
            &["--other"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn smoke_times_only_shared_successes() {
        let sql = "SELECT 1; CREATE TABLE t (id int); WITH q AS (SELECT 1) SELECT * FROM q; SELECT 1 1; DO $$ BEGIN NULL; END $$;";
        let files = [SqlFile {
            path: "plpgsql/smoke.sql".into(),
            sql: sql.into(),
        }];
        let options = args(&["--iterations", "1", "--warmup", "0"])
            .unwrap()
            .unwrap();
        let report = run_loaded(&options, &files, 0).expect("benchmark fixture");
        for row in [
            "| `scan` | 1/1 | 5 |",
            "| `split_with_scanner` | 1/1 | 5 |",
            "| `split_with_parser` | 0/1 | 0 |",
            "| `parse` full corpus | 4/5 | 4 |",
            "| `parse` SELECT/DML | 1/1 | 1 |",
            "| `parse` DDL | 1/1 | 1 |",
            "| `parse` complex queries | 1/1 | 1 |",
            "| `parse_plpgsql` | 1/1 | 1 |",
            "| `deparse` SELECT/DML | 2/2 | 2 |",
        ] {
            assert!(report.contains(row), "missing {row}\n{report}");
        }
    }

    #[test]
    fn plpgsql_skips_routines_without_source_strings() {
        let files = [SqlFile {
            path: "routine.sql".into(),
            sql: "CREATE FUNCTION f() RETURNS int LANGUAGE SQL RETURN 1; DO LANGUAGE plpgsql; DO $$ BEGIN NULL; END $$;".into(),
        }];
        let options = args(&["--iterations", "1", "--warmup", "0", "--mode", "plpgsql"])
            .unwrap()
            .unwrap();
        let report = run_loaded(&options, &files, 0).expect("benchmark fixture");
        assert!(report.contains("| `parse_plpgsql` | 1/3 | 1 |"), "{report}");
    }

    #[test]
    fn uses_middle_pair_and_nearest_rank() {
        let mut samples: Vec<_> = (1..=20).rev().map(f64::from).collect();
        let stats = Stats::from_samples(&mut samples);
        assert_eq!(stats.median, 10.5);
        assert_eq!(stats.p95, 19.0);
    }
}
