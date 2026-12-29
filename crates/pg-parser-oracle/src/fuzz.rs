//! Stable-Rust, deterministic differential fuzzing, with no extra dependencies.
//!
//! One engine serves three front ends: `pg-parser-oracle fuzz` (a timed soak),
//! `tests/fuzz_diff.rs` (a fixed-seed run in `cargo test`) and the libFuzzer
//! targets under `fuzz/`. Each input is checked by [`check`] against the
//! PostgreSQL 17 reference with the crate's exact helpers.
//!
//! Invalid UTF-8 is rejected at the byte adapter: all parser APIs take `&str`.
//! Never manufacture an invalid Rust string or silently replace invalid bytes.
//! Deep pure-parser probes belong in child processes; unwinding cannot catch
//! a stack overflow. Oracle inputs are bounded to protect the C reference too.

use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::Outcome;

pub const DEFAULT_SEED: u64 = 0x7067_3137_6675_7a7a;

/// The longest input sent to the oracle. At most 2,048 binary `+` terms, far
/// below the ~4,000 terms that abort the C reference (report oj01zo).
pub const MAX_INPUT_BYTES: usize = 4096;

/// What one input is compared on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Check {
    Scan,
    SplitScanner,
    SplitParser,
    Parse,
    Plpgsql,
    Deparse,
    Normalize,
    Fingerprint,
}

impl Check {
    pub const ALL: [Self; 8] = [
        Self::Scan,
        Self::SplitScanner,
        Self::SplitParser,
        Self::Parse,
        Self::Plpgsql,
        Self::Deparse,
        Self::Normalize,
        Self::Fingerprint,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Scan => "scan",
            Self::SplitScanner => "split-scanner",
            Self::SplitParser => "split-parser",
            Self::Parse => "parse",
            Self::Plpgsql => "plpgsql",
            Self::Deparse => "deparse",
            Self::Normalize => "normalize",
            Self::Fingerprint => "fingerprint",
        }
    }
}

/// The `--mode` of the CLI: which checks a run cycles through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    All,
    Scan,
    Split,
    Parse,
    Plpgsql,
    Deparse,
    Normalize,
    Fingerprint,
}

impl Mode {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "all" => Self::All,
            "scan" => Self::Scan,
            "split" => Self::Split,
            "parse" => Self::Parse,
            "plpgsql" => Self::Plpgsql,
            "deparse" => Self::Deparse,
            "normalize" => Self::Normalize,
            "fingerprint" => Self::Fingerprint,
            _ => return None,
        })
    }

    pub fn checks(self) -> &'static [Check] {
        match self {
            Self::All => &Check::ALL,
            Self::Scan => &[Check::Scan],
            Self::Split => &[Check::SplitScanner, Check::SplitParser],
            Self::Parse => &[Check::Parse],
            Self::Plpgsql => &[Check::Plpgsql],
            Self::Deparse => &[Check::Deparse],
            Self::Normalize => &[Check::Normalize],
            Self::Fingerprint => &[Check::Fingerprint],
        }
    }
}

/// Where one checked input lands. The last four are failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Bucket {
    /// Both accept, with the same tokens, statements, tree or JSON.
    Equal,
    /// Both reject. Kept apart from `Equal`, so a run whose accepted
    /// comparisons turn into mutual rejections shows it.
    Rejected,
    /// Parse, split-parser, PL/pgSQL, normalize and fingerprint: pg-parser
    /// returned `Unsupported`, a grammar gap (rule 2 of [`crate::classify`]).
    Unsupported,
    /// Parse and the checks built on it: pg-parser hit `max_depth` on proven
    /// deep input, or (see [`depth_evidence`]) both reject and pg-parser,
    /// unbounded, rejects too.
    Depth,
    /// Parse and the checks built on it: the one known parity gap, report
    /// jtlkpl. The oracle accepts
    /// a shallow tree, pg-parser hits `max_depth`, pg-parser unbounded
    /// returns exactly the oracle's tree, and the input has the known shape:
    /// a run of more than `max_depth` prefix signs on a numeric constant
    /// ([`sign_run`]), `- - ... - 1`. gram.y folds each minus into the
    /// constant. Any other premature depth limit is a `Mismatch`.
    KnownGap,
    /// Deparse only: the oracle rejects the input or it holds a statement
    /// other than SELECT, INSERT, UPDATE, DELETE or MERGE, so there is no
    /// tree in the deparser's scope.
    NotCandidate,
    /// PL/pgSQL only: the input would abort the C reference (see
    /// [`aborts_oracle_plpgsql`]), so pg-parser is only checked for panics.
    OracleAbort,
    /// Byte adapter only: the bytes are not UTF-8, so no `&str` API is reached.
    InvalidUtf8,
    Mismatch,
    FailOpen,
    OracleError,
    Panic,
}

impl Bucket {
    pub const COUNT: usize = 12;
    pub const NAMES: [&'static str; Self::COUNT] = [
        "equal",
        "rejected",
        "unsupported",
        "depth",
        "known-gap",
        "not-candidate",
        "oracle-abort",
        "invalid-utf8",
        "mismatch",
        "fail-open",
        "oracle-error",
        "panic",
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// A failing input, with what it failed on.
#[derive(Clone, Debug)]
pub struct Failure {
    pub check: Check,
    pub bucket: Bucket,
    pub detail: String,
    pub sql: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: {}\nSQL (Rust escaped, exact UTF-8 bytes): {:?}",
            self.check.name(),
            self.bucket.name(),
            self.detail,
            self.sql
        )
    }
}

impl std::error::Error for Failure {}

fn failure(check: Check, sql: &str, bucket: Bucket, detail: String) -> Failure {
    Failure {
        check,
        bucket,
        detail,
        sql: sql.to_owned(),
    }
}

/// Compare one input. Every mismatch is a failure, false rejects included.
/// The non-failure buckets other than `Equal` apply only where [`Bucket`]
/// says. A panic in either crate is caught and returned as a
/// [`Bucket::Panic`] failure.
///
/// Callers must enforce [`MAX_INPUT_BYTES`] before sending arbitrary bytes.
pub fn check(which: Check, sql: &str) -> Result<Bucket, Failure> {
    let result = std::panic::catch_unwind(|| match which {
        Check::Parse
        | Check::SplitParser
        | Check::Plpgsql
        | Check::Deparse
        | Check::Normalize
        | Check::Fingerprint => crate::on_parse_stack(
            || check_inner(which, sql),
            |error| Err(failure(which, sql, Bucket::OracleError, error)),
        ),
        Check::Scan | Check::SplitScanner => check_inner(which, sql),
    });
    result.unwrap_or_else(|payload| {
        let detail = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_else(|| "non-string panic payload".to_owned());
        Err(failure(which, sql, Bucket::Panic, detail))
    })
}

/// `Equal` when both accepted, `Rejected` when both rejected. Only called
/// once the two verdicts are known to agree.
fn agreed(accepted: bool) -> Bucket {
    if accepted {
        Bucket::Equal
    } else {
        Bucket::Rejected
    }
}

fn check_inner(which: Check, sql: &str) -> Result<Bucket, Failure> {
    let detail = match which {
        Check::Scan => match crate::diff_scan(sql) {
            Ok(()) => return Ok(agreed(pg_parser::scan(sql).is_ok())),
            Err(detail) => Some(detail),
        },
        Check::SplitScanner => match crate::diff_split(sql).detail {
            None => return Ok(agreed(pg_parser::split_with_scanner(sql).is_ok())),
            detail => detail,
        },
        Check::SplitParser => return check_split_parser(sql),
        Check::Normalize => {
            return check_compat(which, sql, pg_query::normalize, pg_parser::normalize);
        }
        Check::Fingerprint => {
            let oracle = |sql: &str| pg_query::fingerprint(sql).map(|fp| (fp.value, fp.hex));
            let pure = |sql: &str| pg_parser::fingerprint(sql).map(|fp| (fp.value, fp.hex));
            return check_compat(which, sql, oracle, pure);
        }
        Check::Parse => {
            let oracle = oracle_parse(sql).map(|tree| tree.protobuf);
            let pure = pg_parser::parse(sql).map(|tree| tree.protobuf);
            return match crate::classify(sql, &oracle, &pure) {
                Outcome::Mismatch(detail)
                    if matches!(pure, Err(pg_parser::Error::RecursionLimit { .. })) =>
                {
                    depth_evidence(sql, &oracle, detail)
                }
                Outcome::Equal => Ok(agreed(pure.is_ok())),
                Outcome::Unsupported => Ok(Bucket::Unsupported),
                Outcome::Depth => Ok(Bucket::Depth),
                Outcome::Mismatch(detail) => Err(failure(which, sql, Bucket::Mismatch, detail)),
                Outcome::FailOpen(detail) => Err(failure(which, sql, Bucket::FailOpen, detail)),
                Outcome::OracleError(detail) => {
                    Err(failure(which, sql, Bucket::OracleError, detail))
                }
            };
        }
        Check::Plpgsql => {
            if aborts_oracle_plpgsql(sql) {
                let _ = pg_parser::parse_plpgsql_json(sql);
                return Ok(Bucket::OracleAbort);
            }
            // Parse's rule 2 (see `classify`): an `Unsupported` from pg-parser
            // is a grammar gap, a rejection that is counted, never a pass. An
            // oracle failure without a verdict still comes first.
            let pure = pg_parser::parse_plpgsql_json(sql);
            if let Err(pg_parser::Error::Unsupported { .. }) = pure {
                return match pg_query::parse_plpgsql(sql) {
                    Ok(_) | Err(pg_query::Error::Parse(_) | pg_query::Error::Conversion(_)) => {
                        Ok(Bucket::Unsupported)
                    }
                    Err(e) => Err(failure(which, sql, Bucket::OracleError, e.to_string())),
                };
            }
            // The outer SQL is parsed first: a depth limit that parse's own
            // check proves (`Depth`, or the known gap) is that bucket here.
            // A depth limit inside a PL/pgSQL body gets no such pass.
            if let Err(pg_parser::Error::RecursionLimit { .. }) = pure {
                if let Ok(bucket @ (Bucket::Depth | Bucket::KnownGap)) =
                    check_inner(Check::Parse, sql)
                {
                    return Ok(bucket);
                }
            }
            match crate::diff_plpgsql(sql) {
                Ok(()) => return Ok(agreed(pure.is_ok())),
                Err(detail) if detail.starts_with("FAIL-OPEN") => {
                    return Err(failure(which, sql, Bucket::FailOpen, detail));
                }
                Err(detail) if detail.starts_with("PL/pgSQL oracle failed") => {
                    return Err(failure(which, sql, Bucket::OracleError, detail));
                }
                Err(detail) => Some(detail),
            }
        }
        Check::Deparse => {
            let tree = match oracle_parse(sql) {
                Ok(tree) => tree.protobuf,
                Err(pg_query::Error::Parse(_)) => return Ok(Bucket::NotCandidate),
                Err(e) => {
                    return Err(failure(which, sql, Bucket::OracleError, e.to_string()));
                }
            };
            use pg_query::protobuf::node::Node;
            let in_scope = tree.stmts.iter().all(|raw| {
                matches!(
                    raw.stmt.as_ref().and_then(|stmt| stmt.node.as_ref()),
                    Some(
                        Node::SelectStmt(_)
                            | Node::InsertStmt(_)
                            | Node::UpdateStmt(_)
                            | Node::DeleteStmt(_)
                            | Node::MergeStmt(_)
                    )
                )
            });
            if tree.stmts.is_empty() || !in_scope {
                return Ok(Bucket::NotCandidate);
            }
            crate::diff_deparse_tree(&tree).err()
        }
    };
    match detail {
        Some(detail) => Err(failure(which, sql, Bucket::Mismatch, detail)),
        None => Ok(Bucket::Equal),
    }
}

/// `normalize` and `fingerprint`: exact `Ok` equality, and parse's rules for
/// the rest. The reference's verdict is its parse error or its refusal of a
/// NUL byte; any other oracle error has no verdict. `Unsupported` is a counted
/// gap, never a pass. A depth limit is no verdict of its own: parse of the
/// same input must prove it (`Depth`, the known gap) or find a counted gap.
///
/// A NUL byte never reaches the oracle: C cannot take it, and
/// `pg_query::normalize` 6.1.1 panics on it (`CString::new(..).unwrap()`)
/// instead of returning its conversion error.
fn check_compat<T: PartialEq + fmt::Debug>(
    which: Check,
    sql: &str,
    oracle: impl FnOnce(&str) -> Result<T, pg_query::Error>,
    pure: impl FnOnce(&str) -> pg_parser::Result<T>,
) -> Result<Bucket, Failure> {
    use pg_parser::Error as E;
    let fail = |bucket, detail| Err(failure(which, sql, bucket, detail));
    let oracle = if sql.contains('\0') {
        Err("NUL byte rejected".to_owned())
    } else {
        match oracle(sql) {
            Ok(value) => Ok(value),
            Err(pg_query::Error::Parse(e)) => Err(e),
            Err(e) => {
                return fail(
                    Bucket::OracleError,
                    format!("oracle failed without a verdict: {e}"),
                );
            }
        }
    };
    match (oracle, pure(sql)) {
        (_, Err(E::Unsupported { .. })) => Ok(Bucket::Unsupported),
        (oracle, Err(pe @ E::RecursionLimit { .. })) => match check_inner(Check::Parse, sql) {
            Ok(bucket @ (Bucket::Depth | Bucket::KnownGap | Bucket::Unsupported)) => Ok(bucket),
            Ok(bucket) => fail(
                Bucket::Mismatch,
                format!(
                    "oracle {}, pg_parser hit {pe}, parse says {}",
                    if oracle.is_ok() {
                        "accepted"
                    } else {
                        "rejected"
                    },
                    bucket.name()
                ),
            ),
            Err(found) => fail(found.bucket, format!("parse: {}", found.detail)),
        },
        (Ok(oracle), Ok(pure)) if oracle == pure => Ok(Bucket::Equal),
        (Ok(oracle), Ok(pure)) => fail(
            Bucket::Mismatch,
            format!("{}: oracle={oracle:?}, pure={pure:?}", which.name()),
        ),
        (Ok(_), Err(pe)) => fail(
            Bucket::Mismatch,
            format!("oracle accepted, pg_parser rejected: {pe}"),
        ),
        (Err(oe), Ok(pure)) => fail(
            Bucket::FailOpen,
            format!("FAIL-OPEN: oracle rejected ({oe}), pg_parser returned {pure:?}"),
        ),
        (Err(_), Err(_)) => Ok(Bucket::Rejected),
    }
}

/// `split_with_parser`. The reference's verdict is `Error::Split` (the error
/// of its raw parse) or its refusal of a NUL byte; any other oracle error has
/// no verdict and is an `OracleError`. A mutual rejection is `Rejected` only
/// when pg-parser gives a verdict too (`Syntax`, lexer `Unterminated`).
fn check_split_parser(sql: &str) -> Result<Bucket, Failure> {
    use pg_parser::Error as E;
    let which = Check::SplitParser;
    let fail = |bucket, detail| Err(failure(which, sql, bucket, detail));
    let oracle = match pg_query::split_with_parser(sql) {
        Err(pg_query::Error::Conversion(e)) if sql.contains('\0') => {
            Err(pg_query::Error::Split(format!("NUL byte rejected: {e}")))
        }
        Ok(statements) => Ok(statements),
        Err(e @ pg_query::Error::Split(_)) => Err(e),
        Err(e) => {
            return fail(
                Bucket::OracleError,
                format!("oracle failed without a verdict: {e}"),
            );
        }
    };
    match (oracle, pg_parser::split_with_parser(sql)) {
        (Ok(oracle), Ok(pure)) if oracle == pure => Ok(Bucket::Equal),
        (Ok(oracle), Ok(pure)) => fail(
            Bucket::Mismatch,
            format!("parser slices: oracle={oracle:?}, pure={pure:?}"),
        ),
        (Err(e), Ok(pure)) => fail(
            Bucket::FailOpen,
            format!("FAIL-OPEN: oracle rejected ({e}), pure split {pure:?}"),
        ),
        (Err(_), Err(E::Syntax { .. } | E::Unterminated { .. })) => Ok(Bucket::Rejected),
        // Parse's rule 2: a grammar gap is counted, never a matched rejection.
        (Err(_), Err(E::Unsupported { .. })) => Ok(Bucket::Unsupported),
        // A depth limit is no verdict of its own: parse of the whole input
        // must prove it deep (`Depth`) or find a counted gap (`Unsupported`).
        (Err(oe), Err(pe @ E::RecursionLimit { .. })) => match check_inner(Check::Parse, sql) {
            Ok(bucket @ (Bucket::Depth | Bucket::Unsupported)) => Ok(bucket),
            Ok(bucket) => fail(
                Bucket::Mismatch,
                format!(
                    "oracle rejected ({oe}), pg_parser hit {pe}, parse says {}",
                    bucket.name()
                ),
            ),
            Err(found) => fail(found.bucket, format!("parse: {}", found.detail)),
        },
        (Err(oe), Err(pe)) => fail(
            Bucket::Mismatch,
            format!("oracle rejected ({oe}), pg_parser rejected without a SQL verdict: {pe}"),
        ),
        // pg-parser rejects what the oracle splits: parse's buckets decide,
        // statement by statement, whether that is allowed (`Unsupported`,
        // proven `Depth`, the known gap) or a failure.
        (Ok(statements), Err(pe)) => {
            let mut allowed = None;
            for statement in statements {
                match check_inner(Check::Parse, statement) {
                    Ok(Bucket::Equal | Bucket::Rejected) => {}
                    Ok(bucket) => allowed = Some(bucket),
                    Err(found) => {
                        let detail = format!("statement {statement:?}: {}", found.detail);
                        return fail(found.bucket, detail);
                    }
                }
            }
            match allowed {
                Some(bucket) => Ok(bucket),
                None => fail(
                    Bucket::Mismatch,
                    format!("oracle split, pg_parser rejected: {pe}"),
                ),
            }
        }
    }
}

/// A `RecursionLimit` that [`crate::classify`] calls a mismatch: neither the
/// oracle's tree nor the brackets prove the input deeper than `max_depth`.
/// Brackets undercount (each `(SELECT` or binary `+` also costs a level), so
/// get pg-parser's own verdict with the bound lifted past the input's length,
/// where it can never fire:
///
/// - both reject: the bound fired first, on input that is invalid anyway.
///   [`Bucket::Depth`].
/// - the oracle rejects and unbounded pg-parser accepts: a fail-open that the
///   bound was hiding.
/// - the oracle accepts and unbounded pg-parser returns its exact tree:
///   [`Bucket::KnownGap`] only when [`sign_run`] finds the known shape.
///   Without it, the bound fired too early: a mismatch. Any other result
///   stays a mismatch.
fn depth_evidence(
    sql: &str,
    oracle: &Result<pg_query::protobuf::ParseResult, pg_query::Error>,
    detail: String,
) -> Result<Bucket, Failure> {
    use pg_parser::Error as E;
    let unbounded = pg_parser::ParserOptions {
        max_depth: MAX_INPUT_BYTES.max(sql.len()) + 1,
    };
    let unbounded = pg_parser::parser::parse_with_options(sql, unbounded).map(|tree| tree.protobuf);
    let fail = |bucket, why: String| {
        Err(failure(
            Check::Parse,
            sql,
            bucket,
            format!("{detail}; {why}"),
        ))
    };
    match (oracle, unbounded) {
        (Err(_), Err(E::Unsupported { .. })) => Ok(Bucket::Unsupported),
        (Err(_), Err(e @ E::RecursionLimit { .. })) => {
            fail(Bucket::Mismatch, format!("unbounded: {e}"))
        }
        (Err(_), Err(_)) => Ok(Bucket::Depth),
        (Err(_), Ok(_)) => fail(
            Bucket::FailOpen,
            "FAIL-OPEN: unbounded, pg_parser accepts".to_owned(),
        ),
        (Ok(tree), Ok(pure)) => match crate::compare_trees(&pure, tree) {
            Ok(()) => {
                let max = pg_parser::ParserOptions::default().max_depth;
                let run = sign_run(sql);
                if run > max {
                    Ok(Bucket::KnownGap)
                } else {
                    fail(
                        Bucket::Mismatch,
                        format!(
                            "premature depth limit: unbounded, pg_parser returns the oracle's tree, and the longest prefix sign run on a constant is {run} (not past {max}, so not jtlkpl)"
                        ),
                    )
                }
            }
            Err(e) => fail(Bucket::Mismatch, format!("unbounded tree differs: {e}")),
        },
        (Ok(_), Err(e)) => fail(Bucket::Mismatch, format!("unbounded: {e}")),
    }
}

/// The longest run of prefix `-`/`+` tokens that ends on a numeric constant,
/// in the oracle's tokens: the shape of the known gap (jtlkpl), `- - - 1`.
/// When the token before a run can end an operand (`1 - - 1`), the run's
/// first sign is binary and is not counted. Unscannable input has no run.
fn sign_run(sql: &str) -> usize {
    use pg_query::protobuf::{KeywordKind, ScanToken, Token};
    let Ok(scanned) = pg_query::scan(sql) else {
        return 0;
    };
    let is = |token: &ScanToken, kinds: &[Token]| kinds.iter().any(|k| token.token == *k as i32);
    let sign = |token: &ScanToken| is(token, &[Token::Ascii45, Token::Ascii43]);
    // Constants, names, `)`, `]`, any keyword that can be a name, and the
    // reserved keywords that are values.
    let ends_operand = |token: &ScanToken| {
        is(
            token,
            &[
                Token::Iconst,
                Token::Fconst,
                Token::Sconst,
                Token::Usconst,
                Token::Bconst,
                Token::Xconst,
                Token::Ident,
                Token::Uident,
                Token::Param,
                Token::Ascii41,
                Token::Ascii93,
                Token::NullP,
                Token::TrueP,
                Token::FalseP,
                Token::EndP,
                Token::CurrentCatalog,
                Token::CurrentDate,
                Token::CurrentRole,
                Token::CurrentTime,
                Token::CurrentTimestamp,
                Token::CurrentUser,
                Token::Localtime,
                Token::Localtimestamp,
                Token::SessionUser,
                Token::User,
            ],
        ) || !matches!(
            token.keyword_kind(),
            KeywordKind::NoKeyword | KeywordKind::ReservedKeyword
        )
    };
    let tokens: Vec<_> = scanned
        .tokens
        .iter()
        .filter(|token| !is(token, &[Token::SqlComment, Token::CComment]))
        .collect();
    let mut longest = 0;
    let mut i = 0;
    while i < tokens.len() {
        if !sign(tokens[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while tokens.get(i).is_some_and(|token| sign(token)) {
            i += 1;
        }
        let binary = start > 0 && ends_operand(tokens[start - 1]);
        if tokens
            .get(i)
            .is_some_and(|token| is(token, &[Token::Iconst, Token::Fconst]))
        {
            longest = longest.max(i - start - usize::from(binary));
        }
    }
    longest
}

/// Whether `pg_query::parse_plpgsql(sql)` would abort the process. The
/// reference compiles every `CREATE FUNCTION`, `CREATE PROCEDURE` and `DO`, of
/// any language, and asserts it has an `AS` string (`proc_source != NULL` in
/// `pg_query_parse_plpgsql.c`, in both `compile_create_function_stmt` and
/// `compile_do_stmt`). A SQL-standard body (`RETURN 1`, `BEGIN ATOMIC ...
/// END`), a `DO` with only `LANGUAGE`, or no body at all fails that assertion.
/// Decided on the oracle's own parse tree, so it matches exactly the
/// statements that reach the assertion.
pub fn aborts_oracle_plpgsql(sql: &str) -> bool {
    !oracle_plpgsql_aborts(sql).is_empty()
}

/// The byte range of each statement that fails the reference's `AS`
/// assertion (see [`aborts_oracle_plpgsql`]), from the oracle's
/// `stmt_location` and `stmt_len` (0: to the end of the text).
pub fn oracle_plpgsql_aborts(sql: &str) -> Vec<std::ops::Range<usize>> {
    use pg_query::protobuf::node::Node;
    let Ok(tree) = pg_query::parse(sql) else {
        return Vec::new();
    };
    let offset = |n: i32| usize::try_from(n).unwrap_or(0).min(sql.len());
    tree.protobuf
        .stmts
        .iter()
        .filter(|raw| {
            let options = match raw.stmt.as_ref().and_then(|stmt| stmt.node.as_ref()) {
                Some(Node::CreateFunctionStmt(create)) => &create.options,
                Some(Node::DoStmt(block)) => &block.args,
                _ => return false,
            };
            !options.iter().any(
                |option| matches!(&option.node, Some(Node::DefElem(def)) if def.defname == "as"),
            )
        })
        .map(|raw| {
            let start = offset(raw.stmt_location);
            match raw.stmt_len {
                0 => start..sql.len(),
                len => start..offset(raw.stmt_location.saturating_add(len)),
            }
        })
        .collect()
}

/// `pg_query::parse`, with its refusal of a NUL byte (a conversion error,
/// before PostgreSQL sees the text) given as the rejection it is.
fn oracle_parse(sql: &str) -> Result<pg_query::ParseResult, pg_query::Error> {
    match pg_query::parse(sql) {
        Err(pg_query::Error::Conversion(e)) if sql.contains('\0') => {
            Err(pg_query::Error::Parse(format!("NUL byte rejected: {e}")))
        }
        result => result,
    }
}

/// libFuzzer byte adapter. Invalid UTF-8 cannot cross the safe `&str` API.
/// Oversized cases must be limited by the caller, never truncated invisibly.
pub fn check_bytes(which: Check, bytes: &[u8]) -> Result<Bucket, Failure> {
    match std::str::from_utf8(bytes) {
        Ok(sql) => check(which, sql),
        Err(_) => Ok(Bucket::InvalidUtf8),
    }
}

/// xoshiro256** with its four words initialized by SplitMix64. All arithmetic
/// explicitly wraps so debug and release runs produce the same sequence.
pub struct Rng([u64; 4]);

impl Rng {
    pub fn new(mut seed: u64) -> Self {
        let mut state = [0; 4];
        for word in &mut state {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            *word = z ^ (z >> 31);
        }
        Self(state)
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.0[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.0[1] << 17;
        self.0[2] ^= self.0[0];
        self.0[3] ^= self.0[1];
        self.0[1] ^= self.0[2];
        self.0[0] ^= self.0[3];
        self.0[2] ^= t;
        self.0[3] = self.0[3].rotate_left(45);
        result
    }

    /// A value in `0..len`. `len` must be positive.
    pub fn index(&mut self, len: usize) -> usize {
        (self.next_u64() % len as u64) as usize
    }
}

/// One generated input and the check it is for.
pub struct Case {
    pub check: Check,
    pub sql: String,
}

/// Mutates real corpus seeds and builds adversarial shapes, deterministically
/// from one seed.
pub struct Generator {
    rng: Rng,
    seeds: Vec<String>,
    plpgsql: Vec<String>,
    iteration: usize,
}

/// Append every `.sql` file under `path`, in sorted order: the whole file,
/// capped, and each statement the oracle's scanner cuts it into.
fn collect(path: &Path, seeds: &mut Vec<String>) -> Result<(), String> {
    let mut paths = std::fs::read_dir(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect(&path, seeds)?;
        } else if path.extension().is_some_and(|ext| ext == "sql") {
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if let Ok(statements) = pg_query::split_with_scanner(&text) {
                if statements.len() > 1 {
                    seeds.extend(statements.into_iter().map(|s| capped(s.to_owned())));
                }
            }
            seeds.push(capped(text));
        }
    }
    Ok(())
}

/// Cut `sql` to at most [`MAX_INPUT_BYTES`], on a character boundary.
fn capped(mut sql: String) -> String {
    let mut end = sql.len().min(MAX_INPUT_BYTES);
    while !sql.is_char_boundary(end) {
        end -= 1;
    }
    sql.truncate(end);
    sql
}

impl Generator {
    /// Read all four real corpus families in sorted order. A missing or empty
    /// family is an error, rather than a silently smaller campaign.
    pub fn from_corpus(root: &Path, seed: u64) -> Result<Self, String> {
        let mut seeds = Vec::new();
        let mut plpgsql = Vec::new();
        for family in ["lexer", "sql", "plpgsql", "negative"] {
            let start = seeds.len();
            collect(&root.join(family), &mut seeds)?;
            if seeds.len() == start {
                return Err(format!("empty corpus family {family}"));
            }
            if family == "plpgsql" {
                plpgsql.extend_from_slice(&seeds[start..]);
            }
        }
        Ok(Self {
            rng: Rng::new(seed),
            seeds,
            plpgsql,
            iteration: 0,
        })
    }

    /// The corpus in the repo: `corpus/` at the workspace root.
    pub fn from_repo_corpus(seed: u64) -> Result<Self, String> {
        Self::from_corpus(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus"),
            seed,
        )
    }

    pub fn seed_count(&self) -> usize {
        self.seeds.len()
    }

    /// The next case. The checks of `mode` take turns, so each gets an equal
    /// share of the run.
    pub fn next_case(&mut self, mode: Mode) -> Case {
        let checks = mode.checks();
        let which = checks[self.iteration % checks.len()];
        self.iteration += 1;
        let mut sql = match which {
            // The deparser's scope is raw SELECT and DML: half the cases are
            // those shapes, half mutated seeds the oracle may or may not accept.
            Check::Deparse if self.rng.index(2) == 0 => self.statement(),
            // Constants in every statement shape, for the parameters and
            // literals that normalize and fingerprint treat specially.
            Check::Normalize | Check::Fingerprint if self.rng.index(3) == 0 => self.statement(),
            Check::Plpgsql if self.rng.index(3) != 0 => self.procedure(),
            Check::Plpgsql => self.plpgsql[self.rng.index(self.plpgsql.len())].clone(),
            _ if self.rng.index(3) == 0 => self.structured(which),
            _ => self.seeds[self.rng.index(self.seeds.len())].clone(),
        };
        self.mutate(&mut sql);
        Case {
            check: which,
            sql: capped(sql),
        }
    }

    /// A SELECT or a DML shape, in equal shares.
    fn statement(&mut self) -> String {
        if self.rng.index(2) == 0 {
            self.select()
        } else {
            self.dml()
        }
    }

    fn dml(&mut self) -> String {
        let a = self.rng.index(1000);
        let b = self.rng.index(1000) + 1;
        match self.rng.index(12) {
            0 => format!("INSERT INTO t (a, b) VALUES ({a}, 'x'), ({b}, NULL) RETURNING a"),
            1 => format!(
                "INSERT INTO t SELECT {a} ON CONFLICT (a) DO UPDATE SET b = excluded.b + {b} WHERE t.a > 0"
            ),
            2 => format!("INSERT INTO t OVERRIDING SYSTEM VALUE VALUES ($1, {a}) ON CONFLICT DO NOTHING"),
            3 => format!(
                "UPDATE t SET a = a + {a}, b = DEFAULT FROM u WHERE t.id = u.id AND u.x < {b} RETURNING *"
            ),
            4 => format!("UPDATE ONLY t AS x SET (a, b) = (SELECT {a}, {b}) WHERE x.c = 'é'"),
            5 => format!("UPDATE t SET a = $2 WHERE b = {a} AND c = 'x'::text AND d = -{b}.5"),
            6 => format!(
                "DELETE FROM ONLY t AS x USING u WHERE x.id = u.id AND u.v IN ({a}, {b}) RETURNING x.id"
            ),
            7 => format!("DELETE FROM t WHERE a = ANY(ARRAY[{a}, {b}]) AND d > DATE '2020-01-01'"),
            8 => format!(
                "WITH d AS (DELETE FROM t WHERE a = {a} RETURNING *) INSERT INTO log SELECT *, {b} FROM d"
            ),
            9 => format!(
                "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED AND s.v > {a} THEN UPDATE SET v = s.v WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, {b})"
            ),
            10 => format!(
                "MERGE INTO t USING (SELECT {a} AS id) s ON t.id = s.id WHEN MATCHED THEN DELETE WHEN NOT MATCHED BY SOURCE THEN DO NOTHING RETURNING merge_action(), t.*"
            ),
            _ => format!(
                "WITH s AS (SELECT {a} AS id) MERGE INTO t USING s ON t.id = s.id WHEN NOT MATCHED BY TARGET THEN INSERT DEFAULT VALUES WHEN MATCHED THEN UPDATE SET v = {b}"
            ),
        }
    }

    fn select(&mut self) -> String {
        let a = self.rng.index(1000);
        let b = self.rng.index(1000) + 1;
        match self.rng.index(12) {
            0 => format!("SELECT {a} + {b} * 2 AS n"),
            1 => format!("SELECT ({a}::int)::bigint"),
            2 => format!("SELECT CASE WHEN {a} < {b} THEN 'é' ELSE '🦀' END"),
            3 => format!("SELECT ARRAY[{a}, {b}], ROW({a}, {b})"),
            4 => format!("WITH q AS (SELECT {a} AS x) SELECT x FROM q WHERE x > {b}"),
            5 => format!("SELECT (SELECT {a}) + {b}"),
            6 => "SELECT E'a\\n', U&'d\\0061t', $q$é;q$q$".to_owned(),
            7 => format!("SELECT /* /* nested */ */ {a} -- tail\n"),
            8 => format!("SELECT {a} BETWEEN 0 AND {b}, NOT false, coalesce(NULL, {a})"),
            9 => format!("SELECT x FROM t WHERE x = {a} ORDER BY x LIMIT {b}"),
            10 => format!("SELECT a, count(*) FROM t GROUP BY a HAVING count(*) > {b}"),
            _ => format!("SELECT {a} UNION ALL SELECT {b} ORDER BY 1"),
        }
    }

    /// Deep and adversarial shapes. Parse, and the checks that parse first,
    /// nest past `max_depth`; the other checks stay shallow, as they recurse
    /// in neither crate.
    fn structured(&mut self, which: Check) -> String {
        let deep = matches!(which, Check::Parse | Check::Normalize | Check::Fingerprint);
        let n = 1 + self.rng.index(if deep { 384 } else { 12 });
        match self.rng.index(12) {
            0 => format!("SELECT {}1{}", "(".repeat(n), ")".repeat(n)),
            1 => format!("SELECT {}1{}", "CAST(".repeat(n), " AS int)".repeat(n)),
            2 => format!("SELECT {}1{}", "(SELECT ".repeat(n), ")".repeat(n)),
            3 => {
                let n = n.min(32);
                format!(
                    "{}SELECT 1{}",
                    "WITH q AS (".repeat(n),
                    ") SELECT * FROM q".repeat(n)
                )
            }
            4 => format!("SELECT a{}", " + a".repeat(n)),
            5 => format!("SELECT {}1", "- ".repeat(n)),
            6 => format!("SELECT {}true", "NOT ".repeat(n)),
            7 => format!("SELECT {}1{}", "ARRAY[".repeat(n), "]".repeat(n)),
            8 => format!("SELECT {}1{}", "f(".repeat(n), ")".repeat(n)),
            9 => "SELECT U&'d!0061t' UESCAPE '!', E'\\u00e9', $$🦀$$".to_owned(),
            10 => "SELECT 1; /* /* */ */ SELECT 'é;'; -- tail".to_owned(),
            _ => self.select(),
        }
    }

    fn procedure(&mut self) -> String {
        let n = 1 + self.rng.index(5);
        match self.rng.index(3) {
            0 => format!(
                "DO $$ BEGIN {}NULL; {}END $$;",
                "BEGIN ".repeat(n),
                "EXCEPTION WHEN OTHERS THEN NULL; END; ".repeat(n)
            ),
            1 => format!(
                "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ DECLARE x int := {}; BEGIN x := x + 1; RETURN x; END $$;",
                self.rng.index(1000)
            ),
            _ => format!(
                "DO $b$ BEGIN {}NULL; {}END $b$;",
                "IF true THEN ".repeat(n),
                "END IF; ".repeat(n)
            ),
        }
    }

    /// One mutation, cut at token-ish boundaries. Quotes may intentionally be
    /// broken; every cut respects UTF-8 boundaries.
    fn mutate(&mut self, sql: &mut String) {
        let mut slots: Vec<usize> = sql
            .char_indices()
            .filter_map(|(i, c)| (c.is_whitespace() || !c.is_alphanumeric()).then_some(i))
            .chain([0, sql.len()])
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let a = slots[self.rng.index(slots.len())];
        let b = slots[self.rng.index(slots.len())];
        let (lo, hi) = (a.min(b), a.max(b));
        match self.rng.index(12) {
            0 => {}
            1 => sql.truncate(a),
            2 => {
                let copy = sql[lo..hi].to_owned();
                sql.insert_str(a, &copy);
            }
            3 => sql.replace_range(lo..hi, ""),
            4 => {
                let other = &self.seeds[self.rng.index(self.seeds.len())];
                let token = other
                    .split_whitespace()
                    .nth(self.rng.index(8))
                    .unwrap_or("SELECT");
                sql.replace_range(lo..hi, token);
            }
            5 => {
                let words = [
                    "SELECT", "WHERE", "AND", "OR", "NULL", "UESCAPE", "+", "::", "!=", "=>", "@>",
                    "(", ")", ",", ";", "BEGIN", "END", "$1", ".*",
                ];
                sql.replace_range(lo..hi, words[self.rng.index(words.len())]);
            }
            6 => {
                let comments = ["/* /* */ */", "--", "+-/*", "/*", "*/", "--\né", "/**/"];
                sql.insert_str(a, comments[self.rng.index(comments.len())]);
            }
            7 => {
                let literals = [
                    "E'\\x80'",
                    "U&'!0061' UESCAPE '!'",
                    "U&\"d\\0061t\"",
                    "$$🦀$$",
                    "'",
                    "\"",
                    "E'\\",
                    "$x$",
                    "B'102'",
                    "X'G'",
                    "0x_1",
                    "1e",
                ];
                sql.insert_str(a, literals[self.rng.index(literals.len())]);
            }
            8 => sql.insert(a, '\0'),
            9 => {
                let c =
                    char::from_u32((self.rng.next_u64() % 0x11_0000) as u32).unwrap_or('\u{fffd}');
                sql.insert(a, c);
            }
            10 => sql.insert_str(a, "é中🦀\u{0080}\u{2028}"),
            _ => sql.push_str("; SELECT 1;"),
        }
    }
}

/// Bounded deletion reduction. Keeps the failing check and bucket; callers
/// report the original input too. When the budget runs out, the second value
/// is false and the result must not be called minimal.
pub fn minimize(original: &Failure) -> (Failure, bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut best = original.clone();
    let mut chunk = best.sql.chars().count().max(1);
    let mut attempts = 0;
    while chunk > 0 {
        let boundaries: Vec<usize> = best
            .sql
            .char_indices()
            .map(|(i, _)| i)
            .chain([best.sql.len()])
            .collect();
        let mut changed = false;
        for start in (0..boundaries.len() - 1).step_by(chunk) {
            if attempts >= 256 || Instant::now() >= deadline {
                return (best, false);
            }
            let end = (start + chunk).min(boundaries.len() - 1);
            let candidate = format!(
                "{}{}",
                &best.sql[..boundaries[start]],
                &best.sql[boundaries[end]..]
            );
            attempts += 1;
            if let Err(found) = check(best.check, &candidate) {
                if found.bucket == best.bucket {
                    best = found;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            chunk /= 2;
        }
    }
    (best, true)
}

/// Inputs by check and bucket.
#[derive(Default)]
pub struct Stats {
    pub inputs: u64,
    pub buckets: [[u64; Bucket::COUNT]; Check::ALL.len()],
}

impl Stats {
    pub fn record(&mut self, check: Check, bucket: Bucket) {
        self.inputs += 1;
        self.buckets[check as usize][bucket as usize] += 1;
    }

    /// One line: the total and the throughput.
    pub fn line(&self, elapsed: Duration) -> String {
        format!(
            "fuzz total={} elapsed={:.3}s execs/s={:.1}",
            self.inputs,
            elapsed.as_secs_f64(),
            self.inputs as f64 / elapsed.as_secs_f64().max(0.000_001)
        )
    }

    /// The total line, then one line per check with each bucket's count.
    pub fn table(&self, elapsed: Duration) -> String {
        let mut out = self.line(elapsed);
        for check in Check::ALL {
            let row = &self.buckets[check as usize];
            out.push_str(&format!(
                "\n  {} total={}",
                check.name(),
                row.iter().sum::<u64>()
            ));
            for (name, count) in Bucket::NAMES.iter().zip(row) {
                out.push_str(&format!(" {name}={count}"));
            }
        }
        out
    }
}

/// The CLI's options: `--seconds N [--seed u64] [--mode ...]`.
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub seconds: u64,
    pub seed: u64,
    pub mode: Mode,
}

pub const USAGE: &str = "fuzz --seconds <N> [--seed <u64>] [--mode all|parse|scan|split|plpgsql|deparse|normalize|fingerprint]";

/// Parse the arguments after `fuzz`. Each option at most once.
pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut seconds = None;
    let mut seed = None;
    let mut mode = None;
    let (pairs, rest) = args.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(format!("expected option pairs: {USAGE}"));
    }
    for [name, value] in pairs {
        let (name, value) = (name.as_str(), value.as_str());
        let duplicate = match name {
            "--seconds" => seconds
                .replace(
                    value
                        .parse::<u64>()
                        .map_err(|e| format!("invalid --seconds: {e}"))?,
                )
                .is_some(),
            "--seed" => seed
                .replace(
                    value
                        .parse::<u64>()
                        .map_err(|e| format!("invalid --seed: {e}"))?,
                )
                .is_some(),
            "--mode" => mode
                .replace(Mode::from_name(value).ok_or(format!("unknown --mode {value}"))?)
                .is_some(),
            other => return Err(format!("unknown option {other}: {USAGE}")),
        };
        if duplicate {
            return Err(format!("duplicate option {name}"));
        }
    }
    Ok(Options {
        seconds: seconds
            .filter(|n| *n > 0)
            .ok_or("--seconds must be a positive integer")?,
        seed: seed.unwrap_or(DEFAULT_SEED),
        mode: mode.unwrap_or(Mode::All),
    })
}

/// Distinct failures, keyed by check, bucket and the detail with its digits
/// removed, so one bug at many offsets is listed once. The first input seen
/// for a key is kept, with its iteration.
#[derive(Default)]
pub struct Findings {
    pub total: u64,
    pub distinct: Vec<(u64, Failure)>,
}

impl Findings {
    /// At most this many distinct failures are kept; the rest are counted.
    pub const KEEP: usize = 32;

    fn key(failure: &Failure) -> (Check, Bucket, String) {
        let detail: String = failure
            .detail
            .chars()
            .filter(|c| !c.is_ascii_digit())
            .take(120)
            .collect();
        (failure.check, failure.bucket, detail)
    }

    pub fn add(&mut self, iteration: u64, failure: Failure) {
        self.total += 1;
        let key = Self::key(&failure);
        if self.distinct.len() < Self::KEEP
            && !self.distinct.iter().any(|(_, f)| Self::key(f) == key)
        {
            self.distinct.push((iteration, failure));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Every distinct failure: its seed and iteration, the original input and
    /// its deletion-reduced form.
    pub fn report(&self, seed: u64) -> String {
        let mut out = format!(
            "{} failing inputs, {} distinct (seed={seed})",
            self.total,
            self.distinct.len()
        );
        for (n, (iteration, found)) in self.distinct.iter().enumerate() {
            let (reduced, complete) = minimize(found);
            out.push_str(&format!(
                "\n\n#{n} FAIL seed={seed} iteration={iteration}\noriginal: {found}\nreduced (deletion reduction complete={complete}): {reduced}"
            ));
        }
        out
    }
}

/// Check generated cases until `done` says stop. Every failure is recorded;
/// none stops the campaign.
pub fn campaign(
    generator: &mut Generator,
    mode: Mode,
    mut done: impl FnMut(&Stats) -> bool,
) -> (Stats, Findings) {
    let mut stats = Stats::default();
    let mut findings = Findings::default();
    while !done(&stats) {
        let case = generator.next_case(mode);
        let iteration = stats.inputs;
        match check(case.check, &case.sql) {
            Ok(bucket) => stats.record(case.check, bucket),
            Err(found) => {
                stats.record(case.check, found.bucket);
                findings.add(iteration, found);
            }
        }
    }
    (stats, findings)
}

/// Run a timed soak. Prints one progress line a second to stderr and the final
/// table to stdout. Any failure fails the run, after it ends: the error lists
/// each distinct failure with its seed, iteration, input and reduced input.
pub fn run(options: &Options) -> Result<Stats, String> {
    let Options {
        seconds,
        seed,
        mode,
    } = *options;
    let mut generator = Generator::from_repo_corpus(seed)?;
    eprintln!(
        "fuzz seed={seed} mode={mode:?} seeds={} input-cap={MAX_INPUT_BYTES} bytes",
        generator.seed_count()
    );
    let start = Instant::now();
    let mut last_report = start;
    let limit = Duration::from_secs(seconds);
    let (stats, findings) = campaign(&mut generator, mode, |stats| {
        if last_report.elapsed() >= Duration::from_secs(1) {
            eprintln!("{}", stats.line(start.elapsed()));
            last_report = Instant::now();
        }
        start.elapsed() >= limit
    });
    println!("{}", stats.table(start.elapsed()));
    if findings.is_empty() {
        Ok(stats)
    } else {
        Err(findings.report(seed))
    }
}
