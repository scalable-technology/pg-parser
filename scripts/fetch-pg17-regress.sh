#!/usr/bin/env bash
# Fetch the PostgreSQL REL_17_4 regression SQL suite and sweep pg-parser
# against the pg-parser-oracle (libpg_query 17-6.1.0, PostgreSQL 17.4).
#
# Usage:
#   scripts/fetch-pg17-regress.sh [fetch] [<dest-dir>]
#       Download the REL_17_4 tarball, check it, and extract
#       src/test/regress/sql/*.sql into <dest-dir>
#       (default .cache/pg17-regress/REL_17_4/src/test/regress/sql).
#   scripts/fetch-pg17-regress.sh strip <src-dir> <dest-dir>
#       Write a psql-stripped copy of every .sql file under <src-dir>,
#       same relative paths (the filter is strip_psql below).
#   scripts/fetch-pg17-regress.sh sweep [<raw-dir>]
#       fetch, strip, build the oracle in release mode, and run
#       `pg-parser-oracle check` in every mode on the raw and stripped files.
#       Logs go to .cache/pg17-regress/logs/<pass>-<mode>.log.
#   scripts/fetch-pg17-regress.sh inventory <dir> [--private]
#       Build a small throwaway helper (in .cache, never committed) that
#       runs parse, plpgsql and deparse on every statement and prints one
#       TSV row per (statement, mode): bucket, oracle verdict, statement
#       head, and pg-parser's Unsupported context. A file the oracle cannot
#       split also gets its pg_query::split_with_scanner pieces. --private
#       prints only aggregate counts of categories built from keywords and
#       token kinds, for corpora whose SQL must not leak.
#
# Nothing fetched or built here is committed: .cache/ is gitignored.
# Run from the repository root.
set -euo pipefail

TAG=REL_17_4
# `git ls-remote https://github.com/postgres/postgres.git refs/tags/REL_17_4`
# (a lightweight tag: it names the commit itself).
COMMIT=f8554dee417ffc4540c94cf357f7bf7d4b6e5d80
URL="https://github.com/postgres/postgres/archive/refs/tags/${TAG}.tar.gz"
# GitHub builds the tarball on demand, so its own bytes may change over
# time. What must not change is the commit it embeds and the SQL inside it:
SQL_FILES=223
# sha256 of the sorted `shasum -a 256 *.sql` listing of the extracted files.
SQL_MANIFEST=ba8c449ca94df9dbd6f55a576e8b31caea1ab8f0ec13c8be0157898c87275944

CACHE=.cache/pg17-regress
DEFAULT_DEST="$CACHE/$TAG/src/test/regress/sql"

die() { echo "fetch-pg17-regress: $*" >&2; exit 1; }

[ -f Cargo.toml ] && [ -d crates/pg-parser-oracle ] || die "run from the repository root"

manifest() { (export LC_ALL=C; cd "$1" && shasum -a 256 -- *.sql) | shasum -a 256 | cut -d' ' -f1; }

fetch() {
    local dest=${1:-$DEFAULT_DEST}
    local tarball="$CACHE/$TAG.tar.gz"
    mkdir -p "$CACHE"
    if [ ! -f "$tarball" ]; then
        curl -fsSL --retry 3 -o "$tarball.part" "$URL"
        mv "$tarball.part" "$tarball"
    fi
    local embedded
    # git reads only the first header, so gzip may die of SIGPIPE: check git.
    embedded=$(set +o pipefail; gzip -cd "$tarball" | git get-tar-commit-id) ||
        die "$tarball: no commit id"
    [ "$embedded" = "$COMMIT" ] || die "$tarball embeds commit $embedded, want $COMMIT"
    local tmp
    tmp=$(mktemp -d "$CACHE/extract.XXXXXX")
    tar -xzf "$tarball" -C "$tmp" "postgres-$TAG/src/test/regress/sql"
    rm -rf "$dest"
    mkdir -p "$(dirname "$dest")"
    mv "$tmp/postgres-$TAG/src/test/regress/sql" "$dest"
    rm -rf "$tmp"
    local count sum
    count=$(find "$dest" -maxdepth 1 -name '*.sql' | wc -l | tr -d ' ')
    [ "$count" = "$SQL_FILES" ] || die "$dest: $count .sql files, want $SQL_FILES"
    sum=$(manifest "$dest")
    [ "$sum" = "$SQL_MANIFEST" ] || die "$dest: manifest $sum, want $SQL_MANIFEST"
    echo "fetched $TAG ($COMMIT): $count files into $dest (manifest $sum)"
}

# strip_psql: the deterministic psql filter, one file on stdin to stdout.
# It removes what psql consumes itself and never sends to the server:
#   1. A line whose first non-blank character is `\` (a psql metacommand:
#      \set, \d, \if/\else/\endif, \copy, ...) is dropped. Both branches of
#      an \if therefore stay in the output as SQL.
#   2. `\;` (psql's "send together" separator) becomes `;`.
#   3. A trailing query-buffer metacommand on a SQL line (whitespace, then
#      \g \gx \gset \gexec \gdesc \crosstabview \watch \bind \bind_named
#      \parse \close, to the end of the line) becomes `;`, which is where
#      psql ends that statement.
#   4. COPY data. Each `FROM stdin` (any case) on a line that is not a `--`
#      comment opens one data block, read after the statement ends (a line
#      ending in `;`, not `\;`, with an optional `--` comment; a `\copy`
#      line ends at once). The block is every later line up to and
#      including the next line that is exactly `\.`, but only if that line
#      comes before the next `FROM stdin`. Otherwise the COPY failed in the
#      test, psql read no data, and nothing is dropped.
# psql variables (:var, :'var', :"var") are left as they are.
strip_psql() {
    LC_ALL=C awk '
    function comment(s) { return s ~ /^[ \t]*--/ }
    function stdins(s,   t) {
        if (comment(s)) return 0
        t = tolower(s)
        return gsub(/from[ \t]+stdin/, "", t)
    }
    function data_end(i,   j) {
        for (j = i + 1; j <= n; j++) {
            if (L[j] == "\\.") return j
            if (stdins(L[j]) > 0) return 0
        }
        return 0
    }
    { L[++n] = $0 }
    END {
        pending = 0
        for (i = 1; i <= n; i++) {
            line = L[i]
            if (comment(line)) { print line; continue }
            k = stdins(line)
            ended = 0
            if (line ~ /^[ \t]*\\/) {
                if (k > 0 && line ~ /^[ \t]*\\copy/) { pending += k; ended = 1 }
            } else {
                pending += k
                if (line ~ /(^|[^\\]);[ \t]*(--.*)?$/) ended = 1
                gsub(/[\\];/, ";", line)
                if (match(line, /[ \t]\\(g|gx|gset|gexec|gdesc|crosstabview|watch|bind|bind_named|parse|close)([ \t].*)?$/)) {
                    line = substr(line, 1, RSTART) ";"
                    ended = 1
                }
                print line
            }
            if (ended && pending > 0) {
                for (; pending > 0; pending--) {
                    j = data_end(i)
                    if (j == 0) break
                    i = j
                }
                pending = 0
            }
        }
    }'
}

strip_dir() {
    local src=$1 dst=$2
    [ -d "$src" ] || die "$src: not a directory"
    rm -rf "$dst"
    mkdir -p "$dst"
    local f rel
    while IFS= read -r f; do
        rel=${f#"$src"/}
        mkdir -p "$dst/$(dirname "$rel")"
        strip_psql < "$f" > "$dst/$rel"
    done < <(find "$src" -name '*.sql' | LC_ALL=C sort)
    echo "stripped $(find "$dst" -name '*.sql' | wc -l | tr -d ' ') files into $dst"
}

oracle_bin() {
    (unset CARGO_TARGET_DIR; cargo build --release -q -p pg-parser-oracle) >&2
    echo target.noindex/release/pg-parser-oracle
}

sweep() {
    local raw=${1:-$DEFAULT_DEST}
    local stripped="$CACHE/$TAG/stripped"
    [ -d "$raw" ] || fetch "$raw"
    strip_dir "$raw" "$stripped"
    local bin
    bin=$(oracle_bin)
    mkdir -p "$CACHE/logs"
    local pass dir mode log
    for pass in raw stripped; do
        if [ "$pass" = raw ]; then dir=$raw; else dir=$stripped; fi
        for mode in scan split parse deparse; do
            log="$CACHE/logs/$pass-$mode.log"
            # The run exits 1 on any failure; the summary line is the result.
            "$bin" check --mode "$mode" "$dir" > "$log" 2>&1 || true
            printf '%-9s %s\n' "$pass" "$(grep '^oracle\[' "$log")"
        done
        # libpg_query's PL/pgSQL entry point aborts the process on some
        # input (an assert in pg_query_parse_plpgsql.c), so this mode runs
        # one file per process and counts the aborts.
        log="$CACHE/logs/$pass-plpgsql.log"
        : > "$log"
        local f status ok=0 bad=0 aborted=0
        for f in "$dir"/*.sql; do
            status=0
            "$bin" check --mode plpgsql "$f" >> "$log" 2>&1 || status=$?
            case $status in
                0) ok=$((ok + 1)) ;;
                1) bad=$((bad + 1)) ;;
                *) aborted=$((aborted + 1)); echo "ABORT [plpgsql] $f: exit $status" >> "$log" ;;
            esac
        done
        printf '%-9s oracle[plpgsql]: passed=%d failed=%d oracle-aborted=%d (one process per file)\n' \
            "$pass" "$ok" "$bad" "$aborted"
    done
}

inventory() {
    local dir=${1:?inventory <dir> [--private]} private=${2:-}
    local tool="$CACHE/inventory"
    mkdir -p "$tool/src"
    local root
    root=$(pwd)
    cat > "$tool/Cargo.toml" <<EOF
[package]
name = "pg17-regress-inventory"
version = "0.0.0"
edition = "2021"
publish = false

[workspace]

[dependencies]
pg-parser = { path = "$root/crates/pg-parser" }
pg-parser-oracle = { path = "$root/crates/pg-parser-oracle" }
pg_query = "=6.1.1"
prost = { version = "=0.13.5", default-features = false, features = ["no-recursion-limit"] }
EOF
    cp Cargo.lock "$tool/Cargo.lock"
    cat > "$tool/src/main.rs" <<'EOF'
//! One TSV row per (parse unit, mode) of every .sql file under a directory:
//! file, unit, mode/split, bucket, oracle verdict, head, context, detail, unit SQL.
//! Units are the oracle's split_with_parser statements, as in
//! pg_parser_oracle::check_parse_block. Modes:
//!   parse    pg_parser_oracle::classify on the unit.
//!   plpgsql  pg_parser_oracle::diff_plpgsql on the unit. libpg_query asserts
//!            (aborting the process) on a CREATE FUNCTION with no AS
//!            option, so such units are `oracle-abort` and not run.
//!   deparse  pg_parser_oracle::diff_deparse on units the oracle accepts.
//! With --private only aggregate counts of (mode, bucket, verdict, head,
//! context) print, each built from keywords, token kinds and pg-parser's
//! own fixed messages, never from the corpus text.
use pg_query::protobuf::{node::Node as N, KeywordKind, Token};
use std::collections::BTreeMap;
use std::{env, fs, path::PathBuf};

/// A token as a category word: a keyword upper-cased, anything else its kind.
fn word(unit: &str, t: &pg_query::protobuf::ScanToken) -> String {
    if t.keyword_kind != KeywordKind::NoKeyword as i32 {
        unit[t.start as usize..t.end as usize].to_ascii_uppercase()
    } else {
        Token::try_from(t.token).map_or("?".into(), |k| k.as_str_name().to_string())
    }
}

/// The leading keywords of a unit (at most 4), e.g. `CREATE TABLE`.
fn head(unit: &str) -> String {
    let Ok(scan) = pg_query::scan(unit) else { return "<unscannable>".into() };
    let words: Vec<String> = scan
        .tokens
        .iter()
        .filter(|t| t.token != Token::SqlComment as i32 && t.token != Token::CComment as i32)
        .take_while(|t| t.keyword_kind != KeywordKind::NoKeyword as i32)
        .take(4)
        .map(|t| word(unit, t))
        .collect();
    if words.is_empty() { "<no keyword>".into() } else { words.join(" ") }
}

/// A pg-parser error as a category: an Unsupported context with its token
/// replaced by a category word, or the error kind alone.
fn context(unit: &str, e: &pg_parser::Error) -> String {
    match e {
        pg_parser::Error::Unsupported { feature, offset } => {
            let base = feature.split(" starting with '").next().unwrap_or(feature);
            let at = pg_query::scan(unit).ok().and_then(|s| {
                s.tokens.iter().find(|t| t.start as usize == *offset).map(|t| word(unit, t))
            });
            match at {
                Some(w) => format!("{base} @ {w}"),
                None => base.to_string(),
            }
        }
        pg_parser::Error::Syntax { .. } => "syntax".into(),
        pg_parser::Error::RecursionLimit { .. } => "recursion-limit".into(),
        pg_parser::Error::PlPgSql { .. } => "plpgsql".into(),
        _ => "other".into(),
    }
}

/// True if libpg_query's PL/pgSQL entry point would abort on this tree:
/// a top-level CREATE FUNCTION/PROCEDURE with no `as` option
/// (pg_query_parse_plpgsql.c: assert(proc_source != NULL)).
fn plpgsql_aborts(tree: &pg_query::protobuf::ParseResult) -> bool {
    tree.stmts.iter().any(|raw| match raw.stmt.as_ref().and_then(|s| s.node.as_ref()) {
        Some(N::CreateFunctionStmt(f)) => !f.options.iter().any(|o| {
            matches!(o.node.as_ref(), Some(N::DefElem(d)) if d.defname == "as")
        }),
        _ => false,
    })
}

fn routine(tree: &pg_query::protobuf::ParseResult) -> bool {
    tree.stmts.iter().any(|raw| {
        matches!(
            raw.stmt.as_ref().and_then(|s| s.node.as_ref()),
            Some(N::CreateFunctionStmt(_) | N::DoStmt(_))
        )
    })
}

fn files(dir: &PathBuf, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> =
        fs::read_dir(dir).expect("read dir").map(|e| e.expect("entry").path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|e| e == "sql") {
            out.push(p);
        }
    }
}

struct Row<'a> {
    mode: &'static str,
    bucket: &'static str,
    verdict: &'static str,
    ctx: String,
    detail: String,
    unit: &'a str,
}

fn rows(unit: &str) -> Vec<Row<'_>> {
    let oracle = pg_query::parse(unit).map(|r| r.protobuf);
    let pure = pg_parser::parse(unit).map(|r| r.protobuf);
    let verdict = if oracle.is_ok() { "accept" } else { "reject" };
    let mut out = Vec::new();
    use pg_parser_oracle::Outcome as O;
    let (bucket, detail) = match pg_parser_oracle::classify(unit, &oracle, &pure) {
        O::Equal => ("equal", String::new()),
        O::Unsupported => ("unsupported", String::new()),
        O::Depth => ("depth", String::new()),
        O::Mismatch(d) => ("mismatch", d),
        O::FailOpen(d) => ("fail-open", d),
        O::OracleError(d) => ("oracle-error", d),
    };
    let ctx = pure.as_ref().err().map(|e| context(unit, e)).unwrap_or_default();
    out.push(Row { mode: "parse", bucket, verdict, ctx, detail, unit });

    // plpgsql: every unit, except those that would abort the oracle.
    let is_routine = oracle.as_ref().is_ok_and(routine);
    let row = if oracle.as_ref().is_ok_and(plpgsql_aborts) {
        // No reference verdict; record what pg-parser itself returns.
        let ctx = match pg_parser::parse_plpgsql_json(unit) {
            Ok(json) => format!("pg-parser ok: {json}"),
            Err(e) => format!("pg-parser {}", context(unit, &e)),
        };
        let ctx = if ctx.starts_with("pg-parser ok") && ctx != "pg-parser ok: []" {
            "pg-parser ok: non-empty".to_string()
        } else {
            ctx
        };
        Row { mode: "plpgsql", bucket: "oracle-abort", verdict, ctx, detail: String::new(), unit }
    } else {
        let (bucket, detail) = match pg_parser_oracle::diff_plpgsql(unit) {
            Ok(()) => ("equal", String::new()),
            Err(d) if d.starts_with("FAIL-OPEN") => ("fail-open", d),
            Err(d) if d.contains("pg_parser did not validate it") => ("unsupported", d),
            Err(d) if d.contains("pg_parser rejected: unsupported") => ("unsupported", d),
            Err(d) if d.starts_with("PL/pgSQL oracle failed") => ("oracle-error", d),
            Err(d) => ("mismatch", d),
        };
        let ctx = pg_parser::parse_plpgsql_json(unit).err().map(|e| context(unit, &e)).unwrap_or_default();
        Row { mode: if is_routine { "plpgsql" } else { "plpgsql-other" }, bucket, verdict, ctx, detail, unit }
    };
    out.push(row);

    if oracle.is_ok() {
        let (bucket, detail) = match pg_parser_oracle::diff_deparse(unit) {
            Ok(()) => ("equal", String::new()),
            Err(d) if d.starts_with("pg_parser::deparse failed: unsupported") => ("unsupported", d),
            Err(d) if d.starts_with("pg_parser::deparse failed") => ("error", d),
            Err(d) if d.starts_with("deparsed SQL rejected") => ("rejected-roundtrip", d),
            Err(d) => ("mismatch", d),
        };
        // Deparse messages are pg-parser's own fixed strings after the prefix.
        let ctx = if bucket == "unsupported" {
            d_feature(&detail)
        } else {
            String::new()
        };
        out.push(Row { mode: "deparse", bucket, verdict, ctx, detail, unit });
    }
    out
}

/// The feature in `pg_parser::deparse failed: unsupported PostgreSQL syntax
/// at byte N: <feature>`.
fn d_feature(detail: &str) -> String {
    detail.rsplit(": ").next().unwrap_or(detail).to_string()
}

fn run() {
    let args: Vec<String> = env::args().skip(1).collect();
    let private = args.iter().any(|a| a == "--private");
    let dir = PathBuf::from(args.iter().find(|a| *a != "--private").expect("dir"));
    let mut all = Vec::new();
    files(&dir, &mut all);
    let mut counts: BTreeMap<(String, String, String, String, String), usize> = BTreeMap::new();
    for file in &all {
        let Ok(text) = fs::read_to_string(file) else {
            eprintln!("skip (not UTF-8): {}", file.display());
            continue;
        };
        // As check_parse_block: the parser's statements, else the whole
        // file as one unit ("file"). A file the parser cannot split is also
        // cut by pg_query::split_with_scanner ("scanner"), so its statements
        // are compared one by one too. CLI-equivalent counts: parser + file.
        let mut units: Vec<(&str, &str)> = match pg_query::split_with_parser(&text) {
            Ok(s) if !s.is_empty() => s.into_iter().map(|u| ("parser", u)).collect(),
            _ => vec![("file", text.as_str())],
        };
        if units[0].0 == "file" {
            if let Ok(s) = pg_query::split_with_scanner(&text) {
                units.extend(s.into_iter().map(|u| ("scanner", u)));
            }
        }
        for (i, (split, unit)) in units.iter().enumerate() {
            let h = head(unit);
            for r in rows(unit) {
                if private {
                    let mode = format!("{}/{split}", r.mode);
                    let key = (mode, r.bucket.into(), r.verdict.into(), h.clone(), r.ctx);
                    *counts.entry(key).or_default() += 1;
                } else {
                    let one_line = |s: &str| s.replace(['\t', '\n', '\r'], " ");
                    println!(
                        "{}\t{i}\t{}/{split}\t{}\t{}\t{h}\t{}\t{}\t{}",
                        file.strip_prefix(&dir).unwrap_or(file).display(),
                        r.mode,
                        r.bucket,
                        r.verdict,
                        r.ctx,
                        one_line(&r.detail),
                        one_line(r.unit.trim()),
                    );
                }
            }
        }
    }
    for ((mode, bucket, verdict, h, ctx), n) in counts {
        println!("{n}\t{mode}\t{bucket}\t{verdict}\t{h}\t{ctx}");
    }
}

fn main() {
    // Deep trees need a big stack, as in pg_parser_oracle::check_parse_block.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(run)
        .expect("spawn")
        .join()
        .expect("join");
}
EOF
    (unset CARGO_TARGET_DIR; cargo build --release -q --manifest-path "$tool/Cargo.toml" \
        --target-dir "$tool/target.noindex") >&2
    "$tool/target.noindex/release/pg17-regress-inventory" "$dir" ${private:+"$private"}
}

case ${1:-fetch} in
    fetch) fetch "${2:-}" ;;
    strip) strip_dir "${2:?strip <src-dir> <dest-dir>}" "${3:?strip <src-dir> <dest-dir>}" ;;
    sweep) sweep "${2:-}" ;;
    inventory) inventory "${2:-}" "${3:-}" ;;
    -h|--help) sed -n '2,27p' "$0" ;;
    *) fetch "$1" ;;
esac
