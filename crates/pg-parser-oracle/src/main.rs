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

fn collect_sql_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        out.push(path.to_path_buf());
        return;
    }
    if let Ok(entries) = fs::read_dir(path) {
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        for child in children {
            if child.is_dir() {
                collect_sql_files(&child, out);
            } else if child.extension().is_some_and(|ext| ext == "sql") {
                out.push(child);
            }
        }
    }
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
            for p in &paths {
                collect_sql_files(p, &mut files);
            }
            let mut passed = 0usize;
            for file in &files {
                let sql = match fs::read_to_string(file) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("ERR read {}: {e}", file.display());
                        continue;
                    }
                };
                let ok = match mode.as_str() {
                    "scan" => match pg_parser_oracle::diff_scan(&sql) {
                        Ok(()) => true,
                        Err(e) => {
                            eprintln!("DIFF [scan] {}: {e}", file.display());
                            false
                        }
                    },
                    "split" => {
                        let d = pg_parser_oracle::diff_split(&sql);
                        if !d.matched {
                            eprintln!("DIFF [split] {}: {:?}", file.display(), d.detail);
                        }
                        d.matched
                    }
                    "parse" => {
                        let d = pg_parser_oracle::diff_parse(&sql);
                        if !d.matched {
                            eprintln!("DIFF [parse] {}: {:?}", file.display(), d.detail);
                        }
                        d.matched
                    }
                    "plpgsql" => match pg_parser_oracle::diff_plpgsql(&sql) {
                        Ok(()) => true,
                        Err(e) => {
                            eprintln!("DIFF [plpgsql] {}: {e}", file.display());
                            false
                        }
                    },
                    "deparse" => match pg_parser_oracle::diff_deparse(&sql) {
                        Ok(()) => true,
                        Err(e) => {
                            eprintln!("DIFF [deparse] {}: {e}", file.display());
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
            println!("oracle[{mode}]: {passed}/{} files passed", files.len());
            if passed != files.len() {
                process::exit(1);
            }
        }
        _ => usage(),
    }
}
