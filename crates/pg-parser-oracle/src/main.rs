//! CLI runner for differential parity checks and PostgreSQL 17 oracle inspection.
//!
//! Usage:
//!   pg-parser-oracle dump-scan <sql>
//!   pg-parser-oracle dump-ast <sql>
//!   pg-parser-oracle dump-plpgsql <sql>
//!   pg-parser-oracle check --mode <scan|split|parse|plpgsql|deparse> <file-or-dir> [...]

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

fn usage() -> ! {
    eprintln!(
        "Usage:\n  pg-parser-oracle dump-scan <sql>\n  pg-parser-oracle dump-ast <sql>\n  pg-parser-oracle dump-plpgsql <sql>\n  pg-parser-oracle check --mode <scan|split|parse|plpgsql|deparse> <file-or-dir> [...]"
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
            let mut paths = Vec::new();
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--mode" {
                    i += 1;
                    mode = args.get(i).cloned().unwrap_or_else(|| usage());
                } else {
                    paths.push(PathBuf::from(&args[i]));
                }
                i += 1;
            }
            if paths.is_empty() {
                usage();
            }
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
                            let d = pg_parser_oracle::diff_parse(sql);
                            if !d.matched {
                                eprintln!("DIFF [parse] {location}: {:?}", d.detail);
                            }
                            d.matched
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
            println!(
                "oracle[{mode}]: {passed}/{total} blocks passed ({} files, {skipped} skipped records)",
                files.len()
            );
            if total == 0 {
                eprintln!("ERR check: 0 blocks collected, nothing was compared");
            }
            if path_failed || read_failed || total == 0 || passed != total {
                process::exit(1);
            }
        }
        _ => usage(),
    }
}
