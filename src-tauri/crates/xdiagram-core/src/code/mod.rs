//! Linked code: which files and lines of a local code folder read or write which tables and
//! columns of a database.
//!
//! The folder is only read, never sent anywhere. Every usage says how it was found (`via`) and how
//! sure that is (`confidence`): SQL that names a table is certain, a model method call likely, a
//! string equal to a table's name only a hint.
//!
//! Two passes: model classes first (an entity declared in one file is used in others), then each
//! file's usages. Both are cached per file ([`cache`]), so indexing again only reads what changed.

mod adapters;
mod cache;
pub mod flows;
pub mod folders;
pub mod lookup;
mod migrations;
mod names;
pub mod sql;
pub mod text;
mod walk;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};

pub use adapters::FieldMap;
use adapters::ModelIndex;
use lookup::SchemaNames;
use text::{Lang, Lines, literals, snippet, strip_tags};

use crate::db::types::DatabaseSchema;
use crate::drafts::fnv1a64;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageKind {
    Read,
    Write,
    /// A model class that maps to the table.
    Model,
    Migration,
    /// The table's name, without telling what the code does with it.
    Reference,
}

/// How a usage was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Sql,
    Prisma,
    Typeorm,
    Django,
    Sqlalchemy,
    Efcore,
    Jpa,
    Doctrine,
    Ecto,
    /// A string equal to the table's name.
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

/// A place in the code that uses a table, or one of its columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeUsage {
    /// Relative to the linked folder, `/`-separated.
    pub file: String,
    /// 1-based.
    pub line: u32,
    /// 1-based, in characters.
    pub col: u32,
    /// The table's key in the schema (`schema.table`, or the bare name without schemas).
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    pub kind: UsageKind,
    pub via: Via,
    pub confidence: Confidence,
    /// The line, trimmed, at most 160 characters.
    pub snippet: String,
}

/// A model class mapped to a table of the schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMap {
    pub file: String,
    pub line: u32,
    pub class: String,
    pub table: String,
    pub fields: Vec<FieldMap>,
    pub via: Via,
}

/// What a linked folder does with a database's tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeIndex {
    pub root: String,
    pub files_scanned: usize,
    /// The folder has more source files than are read.
    pub truncated: bool,
    /// Sorted by file and line.
    pub usages: Vec<CodeUsage>,
    pub models: Vec<ModelMap>,
    /// Milliseconds since the epoch.
    pub built_at: u64,
}

/// Indexes the folder `root` against `schema`. With `cache_dir`, unchanged files are taken from
/// the cache of `key` (the database's key) and the result is saved there. `stop` is asked between
/// files; when it says yes, indexing ends with [`AppError::Cancelled`].
pub fn index_code(root: &Path, schema: &DatabaseSchema, cache_dir: Option<&Path>, key: &str, stop: &(dyn Fn() -> bool + Sync)) -> Result<CodeIndex, AppError> {
    index_names(root, SchemaNames::new(schema), cache_dir, key, stop)
}

/// [`index_code`] against tables given by name (the app sends the tables it shows).
pub fn index_names(root: &Path, names: SchemaNames, cache_dir: Option<&Path>, key: &str, stop: &(dyn Fn() -> bool + Sync)) -> Result<CodeIndex, AppError> {
    let root = root.canonicalize().map_err(|e| AppError::Invalid(format!("The code folder {} cannot be opened: {e}", root.display())))?;
    if !root.is_dir() {
        return Err(AppError::Invalid(format!("{} is not a folder", root.display())));
    }
    let root_text = root.to_string_lossy().into_owned();
    let (files, truncated) = walk::walk(&root, stop)?;
    let cache_file = cache_dir.map(|d| cache::path(d, key, &root_text));
    let old = cache_file.as_deref().map(|p| cache::Cache::load(p, &root_text)).unwrap_or_default();

    // Pass 1: the models each file declares.
    let mut unchanged: HashSet<&str> = HashSet::new();
    let found = par_map(&files, stop, |f| match old.files.get(&f.rel).filter(|e| e.size == f.size && e.mtime == f.mtime) {
        Some(e) => (e.clone(), true),
        None => {
            let models = walk::read(&f.abs).map(|text| adapters::models(&f.rel, &text, f.lang)).unwrap_or_default();
            (cache::Entry { size: f.size, mtime: f.mtime, models, usages: Vec::new() }, false)
        }
    })?;
    let mut entries: HashMap<String, cache::Entry> = HashMap::new();
    for (f, (entry, same)) in files.iter().zip(found) {
        if same {
            unchanged.insert(&f.rel);
        }
        entries.insert(f.rel.clone(), entry);
    }
    let models = ModelIndex::new(files.iter().map(|f| (f.rel.as_str(), entries[&f.rel].models.as_slice())), &names);
    let fingerprint = fnv1a64(&format!("{}:{}:{}", cache::VERSION, names.fingerprint, models.fingerprint));
    let same = old.fingerprint == fingerprint;
    let names = names.with_models(&models.models);

    // Pass 2: each file's usages.
    let todo: Vec<&walk::SourceFile> = files.iter().filter(|f| !(same && unchanged.contains(f.rel.as_str()))).collect();
    let scanned = par_map(&todo, stop, |f| walk::read(&f.abs).map(|text| scan_file(&f.rel, &text, f.lang, &names, &models)).unwrap_or_default())?;
    for (f, usages) in todo.iter().zip(scanned) {
        entries.get_mut(&f.rel).expect("every file has an entry").usages = usages;
    }

    let mut usages: Vec<CodeUsage> = files.iter().flat_map(|f| entries[&f.rel].usages.iter().cloned()).collect();
    usages.sort_by(|a, b| (&a.file, a.line, a.col).cmp(&(&b.file, b.line, b.col)));
    let index = CodeIndex {
        root: root_text.clone(),
        files_scanned: files.len(),
        truncated,
        usages,
        models: models.models,
        built_at: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
    };
    if let Some(path) = cache_file {
        let cache = cache::Cache { version: cache::VERSION, root: root_text, fingerprint, files: entries };
        // A cache that cannot be written only makes the next run slower.
        let _ = cache.save(&path);
    }
    Ok(index)
}

/// `f` over the items on every core, results in order. Ends with `Cancelled` once `stop` says so.
fn par_map<T: Sync, R: Send>(items: &[T], stop: &(dyn Fn() -> bool + Sync), f: impl Fn(&T) -> R + Sync) -> Result<Vec<R>, AppError> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16).min(items.len().max(1));
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= items.len() || cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        if stop() {
                            cancelled.store(true, Ordering::Relaxed);
                            break;
                        }
                        out.push((i, f(&items[i])));
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("an indexing thread panicked")).collect()
    });
    if cancelled.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }
    results.sort_by_key(|(i, _)| *i);
    Ok(results.into_iter().map(|(_, r)| r).collect())
}

/// Records a usage at a byte offset of the file.
type Push<'a> = dyn FnMut(usize, &str, Option<String>, UsageKind, Via, Confidence) + 'a;

/// The usages in one file.
fn scan_file(rel: &str, text: &str, lang: Lang, names: &SchemaNames, models: &ModelIndex) -> Vec<CodeUsage> {
    let lines = Lines::new(text);
    let migration = migrations::is_migration(rel);
    let mut out = Vec::new();
    let mut push = |offset: usize, table: &str, column: Option<String>, kind: UsageKind, via: Via, confidence: Confidence| {
        let (line, col) = lines.pos(text, offset);
        let kind = if migration && kind != UsageKind::Model { UsageKind::Migration } else { kind };
        out.push(CodeUsage { file: rel.to_string(), line, col, table: table.to_string(), column, kind, via, confidence, snippet: snippet(lines.line(text, line)) });
    };
    let sql_at = |base: usize, sql: &str, push: &mut Push| {
        for h in sql::extract(sql, names) {
            push(base + h.offset, &h.table, h.column, h.kind, Via::Sql, h.confidence);
        }
    };
    match lang {
        Lang::Sql => sql_at(0, text, &mut push),
        Lang::Xml => {
            sql_at(0, &strip_tags(text), &mut push);
            // Liquibase and friends: `tableName="users"`.
            for lit in literals(text, Lang::Xml) {
                let quote = lit.start.saturating_sub(1);
                let before = (quote.saturating_sub(40)..quote).find_map(|from| text.get(from..quote)).unwrap_or("");
                let attr = before.trim_end().trim_end_matches('=').trim_end();
                if attr.to_ascii_lowercase().ends_with("tablename")
                    && let Some((table, confidence)) = names::literal_table(&text[lit.start..lit.end], names)
                {
                    push(lit.start, table, None, UsageKind::Reference, Via::Name, confidence.max(Confidence::Medium));
                }
            }
        }
        Lang::Prisma => {}
        _ => {
            for lit in literals(text, lang) {
                let content = &text[lit.start..lit.end];
                // DQL names entities with their namespace: `App\Entity\User` reads as `User`.
                let unqualified = (lang == Lang::Php && content.contains('\\')).then(|| unqualify(content));
                let content = unqualified.as_deref().unwrap_or(content);
                if sql::looks_like_sql(content) {
                    sql_at(lit.start, content, &mut push);
                } else if let Some((table, confidence)) = names::literal_table(content, names) {
                    let lead = content.len() - content.trim_start().len();
                    let confidence = if migration { Confidence::Medium } else { confidence };
                    push(lit.start + lead, table, None, UsageKind::Reference, Via::Name, confidence);
                }
            }
        }
    }
    out.extend(adapters::uses(rel, text, lang, &lines, models, names).into_iter().map(|mut u| {
        if migration && u.kind != UsageKind::Model {
            u.kind = UsageKind::Migration;
        }
        u
    }));
    dedup(out)
}

/// `App\Entity\User` → `           User` (same length, so offsets hold).
fn unqualify(text: &str) -> String {
    static NAMESPACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\w+\\+)+").unwrap());
    NAMESPACED.replace_all(text, |c: &regex::Captures| " ".repeat(c[0].len())).into_owned()
}

/// One usage per line, table, column and kind: the surest one. A table's name on a line that
/// already uses the table otherwise (its model, its SQL) adds nothing.
fn dedup(mut usages: Vec<CodeUsage>) -> Vec<CodeUsage> {
    let named: HashSet<(u32, String)> = usages.iter().filter(|u| u.kind != UsageKind::Reference && u.via != Via::Name).map(|u| (u.line, u.table.clone())).collect();
    usages.retain(|u| u.via != Via::Name || !named.contains(&(u.line, u.table.clone())));
    usages.sort_by(|a, b| (a.line, &a.table, &a.column, a.kind, std::cmp::Reverse(a.confidence), a.col).cmp(&(b.line, &b.table, &b.column, b.kind, std::cmp::Reverse(b.confidence), b.col)));
    usages.dedup_by(|b, a| a.line == b.line && a.table == b.table && a.column == b.column && a.kind == b.kind);
    usages.sort_by_key(|u| (u.line, u.col));
    usages
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::{Value, json};

    /// Schema JSON for tests: (schema, table, columns).
    pub fn schema_json(tables: &[(&str, &str, &[&str])]) -> Value {
        let mut fields = serde_json::Map::new();
        for (s, t, cols) in tables {
            let key = if s.is_empty() { t.to_string() } else { format!("{s}.{t}") };
            let list: Vec<Value> = cols
                .iter()
                .map(|c| json!({"name": c, "type": {"type_name": "int4", "schemaName": null}, "dbdefault": null, "not_null": false, "increment": false, "note": {"value": ""}}))
                .collect();
            fields.insert(key, Value::Array(list));
        }
        json!({
            "tables": tables.iter().map(|(s, t, _)| json!({"name": t, "schemaName": s, "note": {"value": ""}})).collect::<Vec<_>>(),
            "fields": fields, "enums": [], "tableConstraints": {}, "refs": [], "indexes": {}, "checks": {},
        })
    }
}
