//! Dev-only generator. Run `cargo run -p pg-parser-codegen` from the repo root.
//! Reads the entire pinned proto; emits every enum and the two scan messages.
//! No protoc, C, build script, network, or runtime protobuf library is used.

#![forbid(unsafe_code)]

mod emit;
mod schema;

use std::{fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = fs::read_to_string(root.join("third_party/libpg_query/pg_query.proto"))?;
    let schema = schema::Schema::parse(&source)?;
    // Render both before writing, so unsupported constructs leave output alone.
    let protobuf = emit::protobuf(&schema)?;
    let tests = emit::oracle_tests(&schema);
    fs::write(root.join("crates/pg-parser/src/protobuf.rs"), protobuf)?;
    fs::write(
        root.join("crates/pg-parser-oracle/tests/protobuf_enums.rs"),
        tests,
    )?;
    eprintln!(
        "Parsed {} messages and {} enums; emitted all enums, ScanResult, ScanToken, and oracle tests.",
        schema.messages.len(), schema.enums.len()
    );
    Ok(())
}
