//! Indexes a code folder against a schema read from stdin (the JSON `dump_schema` prints):
//!
//! ```text
//! cargo run -q -p xdiagram --example dump_schema -- <url> | cargo run -q -p xdiagram-core --example code_index -- <folder> [--json]
//! ```

use std::io::Read;
use std::time::Instant;

use xdiagram_core::code::index_code;
use xdiagram_core::db::types::DatabaseSchema;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(folder) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: code_index <folder> [--json] [--cache <dir>] < schema.json");
        std::process::exit(2);
    };
    let cache = args.iter().position(|a| a == "--cache").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("schema JSON on stdin");
    let schema: DatabaseSchema = serde_json::from_str(&input).expect("a schema as dump_schema prints it");
    let started = Instant::now();
    let index = index_code(folder.as_ref(), &schema, cache.as_deref(), "example", &|| false).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let took = started.elapsed();
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string_pretty(&index).unwrap());
    } else {
        for u in &index.usages {
            let what = u.column.as_ref().map_or(u.table.clone(), |c| format!("{}.{c}", u.table));
            println!("{}:{}:{}  {what}  {:?}/{:?}/{:?}  {}", u.file, u.line, u.col, u.kind, u.via, u.confidence, u.snippet);
        }
    }
    eprintln!("{} files, {} usages, {} models in {took:.2?}{}", index.files_scanned, index.usages.len(), index.models.len(), if index.truncated { " (truncated)" } else { "" });
}
