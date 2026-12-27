//! libFuzzer target: `pg_parser_oracle::fuzz::check` with both splitters,
//! `Check::SplitScanner` and `Check::SplitParser`.
//! Any panic, mismatch or fail-open aborts with the failure and the input.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pg_parser_oracle::fuzz::{check_bytes, Check, MAX_INPUT_BYTES};

fuzz_target!(|data: &[u8]| {
    // Longer input can abort the C reference itself (report oj01zo).
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    for which in [Check::SplitScanner, Check::SplitParser] {
        if let Err(failure) = check_bytes(which, data) {
            panic!("{failure}");
        }
    }
});
