//! ORM adapters: model classes mapped to tables, and the code that uses those models.
//!
//! Pass 1 ([`models`]) reads each file alone and finds model declarations and mappings as
//! written. [`ModelIndex`] then matches them to the schema, across files: an entity declared in one
//! file, its `DbSet` or `ToTable` in another. Pass 2 ([`uses`]) finds, in each file, the code that
//! queries or changes those models.

mod django;
mod doctrine;
mod ecto;
mod efcore;
mod jpa;
mod prisma;
mod sqlalchemy;
mod typeorm;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::lookup::SchemaNames;
use super::text::{Lang, Lines, snippet};
use super::{CodeUsage, Confidence, ModelMap, UsageKind, Via};
use crate::drafts::fnv1a64;

/// What a model mention is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The class itself (entity, model).
    Declaration,
    /// Where the class is tied to a table elsewhere: `DbSet<User> Users`, `ToTable("users")`.
    Mapping,
    /// A repository interface for the class (Spring Data).
    Repository,
}

/// A model mention as an adapter found it, before it is matched to the schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawModel {
    pub line: u32,
    pub class: String,
    /// Table names, as written (`explicit`) or as the framework would derive them; across the
    /// mentions of a class, explicit names come first, and the first the schema has wins.
    pub tables: Vec<String>,
    pub explicit: bool,
    pub fields: Vec<FieldMap>,
    /// Names the code uses for the model: Prisma delegates, `DbSet` properties, repositories.
    pub aliases: Vec<String>,
    pub via: Via,
    pub role: Role,
    /// Only a model if another mention maps it (a C# class is an entity once a `DbSet` names it).
    pub weak: bool,
    /// The line that writes the table's name, when it is not the mention's own line
    /// (`__tablename__ = "users"`, `@@map("users")`).
    #[serde(default)]
    pub table_line: Option<u32>,
}

impl RawModel {
    fn new(via: Via, role: Role, line: u32, class: &str) -> Self {
        RawModel { line, class: class.to_string(), tables: Vec::new(), explicit: false, fields: Vec::new(), aliases: Vec::new(), via, role, weak: false, table_line: None }
    }
}

/// A model field and the column it maps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldMap {
    pub field: String,
    pub column: String,
    pub line: u32,
}

/// A mention of a model in one file, matched to the schema.
struct Mention {
    line: u32,
    table_line: Option<u32>,
    model: usize,
    role: Role,
    fields: Vec<FieldMap>,
}

/// The models of the whole folder that map to a table of the schema.
pub struct ModelIndex {
    pub models: Vec<ModelMap>,
    pub fingerprint: u64,
    by_class: HashMap<(Via, String), usize>,
    by_alias: HashMap<(Via, String), usize>,
    mentions: HashMap<String, Vec<Mention>>,
}

impl ModelIndex {
    pub fn new<'a>(found: impl Iterator<Item = (&'a str, &'a [RawModel])>, names: &SchemaNames) -> Self {
        let mut groups: BTreeMap<(Via, String), Vec<(&str, &RawModel)>> = BTreeMap::new();
        for (file, raws) in found {
            for raw in raws {
                groups.entry((raw.via, raw.class.clone())).or_default().push((file, raw));
            }
        }
        let mut index = ModelIndex { models: Vec::new(), fingerprint: 0, by_class: HashMap::new(), by_alias: HashMap::new(), mentions: HashMap::new() };
        let mut print = BTreeSet::new();
        for ((via, class), raws) in groups {
            if raws.iter().all(|(_, r)| r.weak) {
                continue;
            }
            let mut ranked: Vec<&RawModel> = raws.iter().map(|(_, r)| *r).collect();
            ranked.sort_by_key(|r| (!r.explicit, r.role != Role::Mapping));
            let Some(table) = ranked.iter().flat_map(|r| &r.tables).find_map(|t| names.table(&t.split('.').collect::<Vec<_>>())) else { continue };
            let resolve = |fields: &[FieldMap]| -> Vec<FieldMap> {
                fields
                    .iter()
                    .filter_map(|f| {
                        let column = names.column(table, &f.column).or_else(|| names.column(table, &snake(&f.column)))?;
                        Some(FieldMap { field: f.field.clone(), column: column.to_string(), line: f.line })
                    })
                    .collect()
            };
            let decl = raws.iter().find(|(_, r)| r.role == Role::Declaration && !r.weak).or_else(|| raws.iter().find(|(_, r)| r.role == Role::Declaration)).unwrap_or(&raws[0]);
            let mut fields: Vec<FieldMap> = Vec::new();
            for (_, r) in &raws {
                for f in resolve(&r.fields) {
                    if !fields.iter().any(|x| x.field == f.field) {
                        fields.push(f);
                    }
                }
            }
            let model = index.models.len();
            print.insert(format!("{via:?}\u{1}{class}\u{1}{table}\u{1}{fields:?}"));
            for (file, r) in &raws {
                for alias in &r.aliases {
                    index.by_alias.insert((via, alias.clone()), model);
                    print.insert(format!("{via:?}\u{1}{class}\u{1}{alias}"));
                }
                // A field mapped elsewhere (`HasColumnName`) still shows on its declaration's line.
                let mentioned = r.fields.iter().filter_map(|f| fields.iter().find(|x| x.field == f.field).map(|x| FieldMap { line: f.line, ..x.clone() })).collect();
                index.mentions.entry(file.to_string()).or_default().push(Mention { line: r.line, table_line: r.table_line, model, role: r.role, fields: mentioned });
            }
            index.by_class.insert((via, class.clone()), model);
            index.models.push(ModelMap { file: decl.0.to_string(), line: decl.1.line, class, table: table.to_string(), fields, via });
        }
        index.fingerprint = fnv1a64(&print.into_iter().collect::<Vec<_>>().join("\n"));
        index
    }

    fn class(&self, via: Via, class: &str) -> Option<&ModelMap> {
        self.by_class.get(&(via, class.to_string())).map(|&i| &self.models[i])
    }

    fn alias(&self, via: Via, alias: &str) -> Option<&ModelMap> {
        self.by_alias.get(&(via, alias.to_string())).map(|&i| &self.models[i])
    }

    fn has(&self, via: Via) -> bool {
        self.models.iter().any(|m| m.via == via)
    }
}

/// The model mentions a file holds.
pub fn models(rel: &str, text: &str, lang: Lang) -> Vec<RawModel> {
    match lang {
        Lang::Prisma => prisma::models(text),
        Lang::Js => typeorm::models(text),
        Lang::Python => {
            let mut out = django::models(rel, text);
            out.extend(sqlalchemy::models(text));
            out
        }
        Lang::CSharp => efcore::models(text),
        Lang::Java => jpa::models(text),
        Lang::Php => doctrine::models(text),
        Lang::Elixir => ecto::models(text),
        Lang::Sql | Lang::Xml => Vec::new(),
    }
}

/// Usages of models in a file: their declarations and mappings, and the code that reads or
/// writes them.
pub fn uses(rel: &str, text: &str, lang: Lang, lines: &Lines, models: &ModelIndex, names: &SchemaNames) -> Vec<CodeUsage> {
    let mut out = Out { rel, text, lines, list: Vec::new() };
    for m in models.mentions.get(rel).into_iter().flatten() {
        let model = &models.models[m.model];
        let (kind, confidence) = if m.role == Role::Repository { (UsageKind::Reference, Confidence::Medium) } else { (UsageKind::Model, Confidence::High) };
        out.line(m.line, &model.table, None, kind, model.via, confidence);
        if let Some(line) = m.table_line {
            out.line(line, &model.table, None, UsageKind::Model, model.via, Confidence::High);
        }
        for f in &m.fields {
            out.line(f.line, &model.table, Some(&f.column), UsageKind::Model, model.via, Confidence::High);
        }
    }
    match lang {
        Lang::Js => {
            if models.has(Via::Prisma) {
                prisma::uses(&mut out, models);
            }
            if models.has(Via::Typeorm) {
                typeorm::uses(&mut out, models);
            }
        }
        Lang::Python => {
            if models.has(Via::Django) {
                django::uses(&mut out, models);
            }
            if models.has(Via::Sqlalchemy) {
                sqlalchemy::uses(&mut out, models);
            }
        }
        Lang::CSharp if models.has(Via::Efcore) => efcore::uses(&mut out, models),
        Lang::Java if models.has(Via::Jpa) => jpa::uses(&mut out, models),
        Lang::Php if models.has(Via::Doctrine) => doctrine::uses(&mut out, models),
        Lang::Elixir => ecto::uses(&mut out, models, names),
        _ => {}
    }
    out.list
}

/// Collects the usages of one file.
struct Out<'a> {
    rel: &'a str,
    text: &'a str,
    lines: &'a Lines,
    list: Vec<CodeUsage>,
}

impl Out<'_> {
    /// A usage at a byte offset of the file.
    fn at(&mut self, offset: usize, table: &str, column: Option<&str>, kind: UsageKind, via: Via, confidence: Confidence) {
        let (line, col) = self.lines.pos(self.text, offset);
        self.push(line, col, table, column, kind, via, confidence);
    }

    /// A usage on a line, at its first non-blank character.
    fn line(&mut self, line: u32, table: &str, column: Option<&str>, kind: UsageKind, via: Via, confidence: Confidence) {
        let text = self.lines.line(self.text, line);
        let col = text.chars().take_while(|c| c.is_whitespace()).count() as u32 + 1;
        self.push(line, col, table, column, kind, via, confidence);
    }

    #[allow(clippy::too_many_arguments)]
    fn push(&mut self, line: u32, col: u32, table: &str, column: Option<&str>, kind: UsageKind, via: Via, confidence: Confidence) {
        self.list.push(CodeUsage {
            file: self.rel.to_string(),
            line,
            col,
            table: table.to_string(),
            column: column.map(str::to_string),
            kind,
            via,
            confidence,
            snippet: snippet(self.lines.line(self.text, line)),
        });
    }

    /// The model's columns named by `fields` (field names as the code writes them), each at its
    /// offset.
    fn fields(&mut self, model: &ModelMap, fields: &[(usize, &str)], kind: UsageKind, confidence: Confidence) {
        for (offset, name) in fields {
            if let Some(f) = model.fields.iter().find(|f| f.field == *name) {
                self.at(*offset, &model.table, Some(&f.column), kind, model.via, confidence);
            }
        }
    }
}

/// 1-based line of a byte offset.
fn line_of(text: &str, offset: usize) -> u32 {
    text.as_bytes()[..offset.min(text.len())].iter().filter(|&&b| b == b'\n').count() as u32 + 1
}

/// `OrderItem` → `order_item`, `HTTPLog` → `http_log`, `createdAt` → `created_at`.
pub fn snake(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1);
            let boundary = prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) || (prev.is_some_and(char::is_uppercase) && next.is_some_and(|n| n.is_lowercase()));
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// English plural of a table-ish name: `user` → `users`, `category` → `categories`.
pub fn plural(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if lower.ends_with('y') && !lower.ends_with("ay") && !lower.ends_with("ey") && !lower.ends_with("oy") && !lower.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"].iter().any(|e| lower.ends_with(e)) {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

/// `OrderItem` → `orderItem`.
fn lower_camel(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_lowercase().chain(c).collect())
}

/// Whether a method (any language's spelling) reads or writes.
fn method_kind(method: &str) -> Option<UsageKind> {
    let m: String = method.chars().filter(|c| *c != '_').collect::<String>().to_ascii_lowercase();
    const WRITE: [&str; 22] = [
        "create", "insert", "save", "update", "upsert", "delete", "remove", "destroy", "add", "persist", "merge", "increment", "decrement", "executeupdate", "executedelete", "softdelete",
        "softremove", "restore", "bulkcreate", "bulkupdate", "attach", "truncate",
    ];
    const READ: [&str; 33] = [
        "find", "get", "filter", "exclude", "where", "select", "query", "count", "exist", "all", "first", "last", "single", "any", "aggregate", "group", "order", "values", "include",
        "asnotracking", "tolist", "load", "fetch", "search", "list", "paginate", "read", "sum", "avg", "min", "max", "distinct", "annotate",
    ];
    if m.contains("orcreate") || m.contains("orupdate") {
        return Some(UsageKind::Write);
    }
    if WRITE.iter().any(|w| m.starts_with(w)) {
        return Some(UsageKind::Write);
    }
    READ.iter().any(|r| m.starts_with(r)).then_some(UsageKind::Read)
}

/// The index of the bracket closing the one at `open` (`(`, `{` or `[`), strings skipped.
fn closing(text: &str, open: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The keys of the object literals in `args` (JavaScript call arguments), with their offsets and
/// the keys of the objects that hold them: `{ where: { email }, data: { nick: 1 } }` gives
/// `email` under `where` (shorthand too) and `nick` under `data`.
fn object_keys(args: &str, base: usize) -> Vec<(usize, &str, Vec<&str>)> {
    let b = args.as_bytes();
    let mut out = Vec::new();
    let mut path: Vec<&str> = Vec::new();
    let mut last_key: Option<&str> = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' => {
                path.push(last_key.take().unwrap_or(""));
                i += 1;
            }
            b'}' => {
                path.pop();
                i += 1;
            }
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            c if (c.is_ascii_alphabetic() || c == b'_') && !path.is_empty() => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                    i += 1;
                }
                let mut j = i;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                let before = args[..start].trim_end().as_bytes().last().copied();
                if j < b.len() && b[j] == b':' && b.get(j + 1) != Some(&b':') && !matches!(before, Some(b'.' | b'?')) {
                    out.push((base + start, &args[start..i], path.clone()));
                    last_key = Some(&args[start..i]);
                    i = j + 1;
                } else if matches!(before, Some(b'{' | b',')) && j < b.len() && matches!(b[j], b',' | b'}') {
                    // A shorthand property: `{ email, nick }`.
                    out.push((base + start, &args[start..i], path.clone()));
                    last_key = None;
                } else {
                    last_key = None;
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// The arguments of a call (the text between its parentheses), split at top-level commas: each
/// with its offset.
fn top_args(args: &str, base: usize) -> Vec<(usize, &str)> {
    let b = args.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b',' if depth == 0 => {
                out.push((base + start, &args[start..i]));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < args.len() {
        out.push((base + start, &args[start..]));
    }
    out
}

/// Keyword arguments at the top level of Python call arguments: `email=x, nick__icontains=y`
/// gives `email` and `nick` (lookups after `__` dropped).
fn python_kwargs(args: &str, base: usize) -> Vec<(usize, &str)> {
    let b = args.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0;
    let mut i = 0;
    let mut at_start = true;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                at_start = true;
                i += 1;
                continue;
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            c if at_start && depth == 0 && (c.is_ascii_alphabetic() || c == b'_') => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let mut j = i;
                while j < b.len() && b[j] == b' ' {
                    j += 1;
                }
                if j < b.len() && b[j] == b'=' && b.get(j + 1) != Some(&b'=') {
                    let name = &args[start..i];
                    out.push((base + start, name.split("__").next().unwrap_or(name)));
                }
                at_start = false;
                continue;
            }
            c if !c.is_ascii_whitespace() => at_start = false,
            _ => {}
        }
        i += 1;
    }
    out
}

/// String arguments at the top level of call arguments: `order_by('-created', 'nick')`.
fn string_args(args: &str, base: usize) -> Vec<(usize, &str)> {
    let b = args.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            q @ (b'"' | b'\'') => {
                let start = i + 1;
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                if depth == 0 {
                    let s = &args[start..i.min(args.len())];
                    let trimmed = s.trim_start_matches(['-', '+']);
                    out.push((base + start + (s.len() - trimmed.len()), trimmed.split("__").next().unwrap_or(trimmed)));
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// A chain of calls after `start`: `.filter(…).exclude(…).update(…)` (or PHP's `->`), each as
/// (method, offset of its arguments, arguments).
fn call_chain(text: &str, start: usize) -> Vec<(&str, usize, &str)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = start;
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'\\') {
            i += 1;
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
        } else if b[i..].starts_with(b"->") {
            i += 2;
        } else {
            break;
        }
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        let name = &text[name_start..i];
        if name.is_empty() {
            break;
        }
        if b.get(i) != Some(&b'(') {
            // An attribute in the chain (`.objects`, `.query`): keep going.
            continue;
        }
        let Some(close) = closing(text, i) else { break };
        out.push((name, i + 1, &text[i + 1..close]));
        i = close + 1;
    }
    out
}

/// The body of a Python class whose `class` line starts at `start`: (start, end) offsets.
fn python_block(text: &str, start: usize) -> (usize, usize) {
    let indent = text[start..].chars().take_while(|c| *c == ' ' || *c == '\t').count();
    let body = text[start..].find('\n').map_or(text.len(), |n| start + n + 1);
    let mut end = body;
    for line in text[body..].split_inclusive('\n') {
        let t = line.trim();
        let ind = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        if !t.is_empty() && !t.starts_with('#') && ind <= indent {
            break;
        }
        end += line.len();
    }
    (body, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_helpers() {
        assert_eq!(snake("OrderItem"), "order_item");
        assert_eq!(snake("HTTPLog"), "http_log");
        assert_eq!(snake("createdAt"), "created_at");
        assert_eq!(snake("users"), "users");
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural("day"), "days");
        assert_eq!(plural("address"), "addresses");
        assert_eq!(lower_camel("OrderItem"), "orderItem");
        assert_eq!(method_kind("findMany"), Some(UsageKind::Read));
        assert_eq!(method_kind("get_or_create"), Some(UsageKind::Write));
        assert_eq!(method_kind("SaveChangesAsync"), Some(UsageKind::Write));
        assert_eq!(method_kind("toString"), None);
    }

    #[test]
    fn argument_readers() {
        let args = "{ where: { id, email: x }, data: { nick: 'a:b' } }";
        let keys: Vec<String> = object_keys(args, 0).into_iter().map(|(_, k, p)| format!("{}/{k}", p.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("."))).collect();
        assert_eq!(keys, ["/where", "where/id", "where/email", "/data", "data/nick"]);
        let kw: Vec<&str> = python_kwargs("email=x, nick__icontains=f(a=1), n == 2", 0).into_iter().map(|(_, k)| k).collect();
        assert_eq!(kw, ["email", "nick"]);
        let s: Vec<&str> = string_args("'-created_at', \"nick\", f('x')", 0).into_iter().map(|(_, k)| k).collect();
        assert_eq!(s, ["created_at", "nick"]);
        let text = "User.objects.filter(a=1)\n    .exclude(b=2).count()";
        let chain: Vec<&str> = call_chain(text, 4).into_iter().map(|(m, _, _)| m).collect();
        assert_eq!(chain, ["filter", "exclude", "count"]);
    }
}
