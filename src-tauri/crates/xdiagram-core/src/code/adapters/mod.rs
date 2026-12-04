//! ORM adapters: model classes mapped to tables, and the code that uses those models.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::lookup::SchemaNames;
use super::text::{Lang, Lines};
use super::{CodeUsage, ModelMap, Via};
use crate::drafts::fnv1a64;

/// A model class as an adapter found it, before it is matched to the schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawModel {
    pub line: u32,
    pub class: String,
    /// The table it maps to, as written or as the framework would derive it: the first one the
    /// schema has wins.
    pub tables: Vec<String>,
    pub fields: Vec<FieldMap>,
    pub via: Via,
}

/// A model field and the column it maps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldMap {
    pub field: String,
    pub column: String,
}

/// The models of the whole folder that map to a table of the schema.
pub struct ModelIndex {
    pub models: Vec<ModelMap>,
    pub fingerprint: u64,
}

impl ModelIndex {
    pub fn new<'a>(found: impl Iterator<Item = (&'a str, &'a [RawModel])>, names: &SchemaNames) -> Self {
        let mut models = Vec::new();
        for (file, raws) in found {
            for raw in raws {
                let Some(table) = raw.tables.iter().find_map(|t| names.table(&t.split('.').collect::<Vec<_>>())) else { continue };
                let fields = raw.fields.iter().filter_map(|f| names.column(table, &f.column).map(|c| FieldMap { field: f.field.clone(), column: c.to_string() })).collect();
                models.push(ModelMap { file: file.to_string(), line: raw.line, class: raw.class.clone(), table: table.to_string(), fields, via: raw.via });
            }
        }
        let print: BTreeSet<String> = models.iter().map(|m| format!("{:?}\u{1}{}\u{1}{}\u{1}{:?}", m.via, m.class, m.table, m.fields)).collect();
        let fingerprint = fnv1a64(&print.into_iter().collect::<Vec<_>>().join("\n"));
        ModelIndex { models, fingerprint }
    }
}

/// The model classes a file declares.
pub fn models(_rel: &str, _text: &str, _lang: Lang) -> Vec<RawModel> {
    Vec::new()
}

/// The usages of models in a file: declarations, reads and writes.
pub fn uses(_rel: &str, _text: &str, _lang: Lang, _lines: &Lines, _models: &ModelIndex, _names: &SchemaNames) -> Vec<CodeUsage> {
    Vec::new()
}
