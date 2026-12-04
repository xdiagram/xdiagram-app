//! The tables and columns to look for in code, from the schema the app read.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::db::types::DatabaseSchema;
use crate::dbml::table_key;
use crate::drafts::fnv1a64;

/// Schemas a bare name means first when several schemas have a table of that name.
const DEFAULT_SCHEMAS: [&str; 3] = ["public", "dbo", "main"];

/// Case-insensitive lookup of the schema's tables (views included) and columns.
pub struct SchemaNames {
    /// Lower-case bare name → table keys, the default schema's first.
    bare: HashMap<String, Vec<String>>,
    /// Lower-case `schema.table` → table key.
    qualified: HashMap<String, String>,
    schemas: HashSet<String>,
    /// Table key → lower-case column name → column name.
    columns: HashMap<String, HashMap<String, String>>,
    /// Model class (lower-case) → table key: JPQL and HQL name entities, not tables.
    entities: HashMap<String, String>,
    /// Table key → lower-case model field → column.
    entity_fields: HashMap<String, HashMap<String, String>>,
    /// Changes when a table or column is added, removed or renamed.
    pub fingerprint: u64,
}

impl SchemaNames {
    pub fn new(schema: &DatabaseSchema) -> Self {
        let mut bare: HashMap<String, Vec<String>> = HashMap::new();
        let mut qualified = HashMap::new();
        let mut schemas = HashSet::new();
        let mut columns: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut print = BTreeSet::new();
        for t in &schema.tables {
            let key = table_key(&t.schema_name, &t.name);
            bare.entry(t.name.to_lowercase()).or_default().push(key.clone());
            if !t.schema_name.is_empty() {
                schemas.insert(t.schema_name.to_lowercase());
                qualified.insert(format!("{}.{}", t.schema_name, t.name).to_lowercase(), key.clone());
            }
            let cols = columns.entry(key.clone()).or_default();
            for f in schema.fields.get(&key).into_iter().flatten() {
                cols.insert(f.name.to_lowercase(), f.name.clone());
                print.insert(format!("{key}\u{1}{}", f.name));
            }
            print.insert(key);
        }
        for keys in bare.values_mut() {
            let rank = |k: &String| DEFAULT_SCHEMAS.iter().position(|s| k.split_once('.').is_some_and(|(schema, _)| schema == *s)).unwrap_or(DEFAULT_SCHEMAS.len());
            keys.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
        }
        let fingerprint = fnv1a64(&print.into_iter().collect::<Vec<_>>().join("\n"));
        SchemaNames { bare, qualified, schemas, columns, entities: HashMap::new(), entity_fields: HashMap::new(), fingerprint }
    }

    /// The table a written name means: `table`, `schema.table` or `db.schema.table`. A name
    /// qualified with a schema the database does not have means nothing, except where tables have
    /// no schema (MySQL, SQLite: the qualifier is the database).
    pub fn table(&self, parts: &[&str]) -> Option<&str> {
        self.table_only(parts).or_else(|| match parts {
            [name] => self.entities.get(&name.to_lowercase()).map(String::as_str),
            _ => None,
        })
    }

    /// Like [`table`](Self::table), without the model classes' names: for a bare string, which
    /// names a table, never an entity.
    pub fn table_only(&self, parts: &[&str]) -> Option<&str> {
        let (name, qualifier) = match parts {
            [] => return None,
            [name] => (*name, None),
            [.., q, name] => (*name, Some(*q)),
        };
        let lower = name.to_lowercase();
        if let Some(q) = qualifier {
            let q = q.to_lowercase();
            if self.schemas.contains(&q) {
                return self.qualified.get(&format!("{q}.{lower}")).map(String::as_str);
            }
            if !self.schemas.is_empty() {
                return None;
            }
        }
        self.bare.get(&lower).and_then(|keys| keys.first()).map(String::as_str)
    }

    /// Also resolves the model classes' names to their tables, and their fields to columns.
    pub fn with_models(mut self, models: &[super::ModelMap]) -> Self {
        for m in models {
            self.entities.entry(m.class.to_lowercase()).or_insert_with(|| m.table.clone());
            let fields = self.entity_fields.entry(m.table.clone()).or_default();
            for f in &m.fields {
                fields.entry(f.field.to_lowercase()).or_insert_with(|| f.column.clone());
            }
        }
        self
    }

    /// The column of a table a written name means.
    pub fn column(&self, table: &str, name: &str) -> Option<&str> {
        let lower = name.to_lowercase();
        self.columns.get(table)?.get(&lower).or_else(|| self.entity_fields.get(table)?.get(&lower)).map(String::as_str)
    }

    pub fn has_tables(&self) -> bool {
        !self.columns.is_empty()
    }

    /// Every table key.
    pub fn tables(&self) -> impl Iterator<Item = &str> {
        self.columns.keys().map(String::as_str)
    }
}
