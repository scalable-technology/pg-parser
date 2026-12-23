//! CLI runner for differential parity checks against `.sql` corpus files.
//!
//! Usage: `cargo run -p pg-parser-oracle -- <file.sql> [...]`

use std::env;
use std::fs;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: pg-parser-oracle <file.sql> [...]");
        process::exit(2);
    }

    let mut files = 0usize;
    let mut split_pass = 0usize;
    let mut scan_pass = 0usize;

    for path in &args {
        let sql = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ERR read {path}: {e}");
                continue;
            }
        };
        files += 1;
        let split_diff = pg_parser_oracle::diff_split(&sql);
        if split_diff.matched {
            split_pass += 1;
        } else {
            eprintln!("SPLIT DIFF {path}: {:?}", split_diff.detail);
        }
        match pg_parser_oracle::diff_scan(&sql) {
            Ok(()) => scan_pass += 1,
            Err(e) => eprintln!("SCAN DIFF {path}: {e}"),
        }
    }

    println!("oracle summary: files={files} split_pass={split_pass}/{files} scan_pass={scan_pass}/{files}");
    if split_pass != files || scan_pass != files {
        process::exit(1);
    }
}
