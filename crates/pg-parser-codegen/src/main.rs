//! Dev-only generator. Run `cargo run -p pg-parser-codegen` from the repo root.
//! Reads the pinned proto and kwlist; emits every message, oneof and enum, and
//! the keyword table, and the node walkers.
//! No protoc, C, build script, network, or runtime protobuf library is used.

#![forbid(unsafe_code)]

mod convert;
mod emit;
mod keywords;
mod schema;
mod walk;

use std::{fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = fs::read_to_string(root.join("third_party/libpg_query/pg_query.proto"))?;
    let schema = schema::Schema::parse(&source)?;
    let kwlist = fs::read_to_string(root.join("third_party/libpg_query/kwlist.h"))?;
    // Render everything before writing, so unsupported input leaves output alone.
    let protobuf = emit::protobuf(&schema)?;
    let tests = emit::oracle_tests(&schema);
    let converters = convert::converters(&schema);
    let keywords = keywords::generate(&kwlist, &schema)?;
    let nodes = walk::nodes(&schema)?;
    fs::write(root.join("crates/pg-parser/src/protobuf.rs"), protobuf)?;
    fs::write(
        root.join("crates/pg-parser-oracle/tests/protobuf_enums.rs"),
        tests,
    )?;
    fs::write(root.join("crates/pg-parser/src/keywords.rs"), keywords)?;
    fs::write(root.join("crates/pg-parser/src/nodes.rs"), nodes)?;
    fs::write(
        root.join("crates/pg-parser-oracle/src/convert.rs"),
        converters,
    )?;
    eprintln!(
        "Emitted {} messages, {} oneofs and {} enums, keywords, node walkers, oracle tests and converters.",
        schema.messages.len(),
        schema
            .messages
            .iter()
            .map(|m| m.oneofs.len())
            .sum::<usize>(),
        schema.enums.len()
    );
    Ok(())
}
