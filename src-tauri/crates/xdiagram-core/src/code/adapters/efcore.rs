//! Entity Framework Core: entity classes (`[Table("users")]`, `[Column("email")]`), the
//! `DbContext`'s `DbSet<User> Users` and `modelBuilder.Entity<User>().ToTable("users")`, used as
//! `_context.Users.Where(u => u.Email == x)`, `db.Users.Add(…)`, `db.Set<User>()`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, closing, line_of, method_kind, plural, snake};
use crate::code::{Confidence, UsageKind, Via};

static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:class|record)\s+(\w+)\b[^{;]*\{").unwrap());
static TABLE_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[\s*Table\s*\(\s*"([^"]+)"(?:\s*,\s*Schema\s*=\s*"([^"]+)")?"#).unwrap());
static PROPERTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*public\s+(?:(?:virtual|required|override|new)\s+)*([\w<>?,\[\]. ]+?)\s+(\w+)\s*\{\s*(?:get|init)").unwrap()
});
static COLUMN_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[\s*Column\s*\(\s*(?:name\s*:\s*)?"([^"]+)""#).unwrap());
static NOT_MAPPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\s*NotMapped\b").unwrap());
static DBSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bDbSet\s*<\s*(\w+)\s*>\s+(\w+)\s*(?:\{|=>)").unwrap());
static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bEntity\s*<\s*(\w+)\s*>").unwrap());
static TO_TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\.ToTable\s*\(\s*"([^"]+)"(?:\s*,\s*"([^"]+)")?"#).unwrap());
static HAS_COLUMN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\.Property\s*\(\s*\w+\s*=>\s*\w+\.(\w+)\s*\)\s*\.HasColumnName\s*\(\s*"([^"]+)""#).unwrap());
static CONTEXT_MEMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b_?\w*(?:context|ctx|db)\w*\s*\.\s*(\w+)\b").unwrap());
static SET_OF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.Set\s*<\s*(\w+)\s*>\s*\(\s*\)").unwrap());
static CALLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.\s*(\w+)\s*(?:<[^>]*>)?\s*\(").unwrap());
static LAMBDA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s*=>").unwrap());
static MEMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\.(\w+)\b").unwrap());
static SET_PROPERTY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"SetProperty\s*\(\s*\w+\s*=>\s*\w+\.(\w+)").unwrap());

pub fn models(text: &str) -> Vec<RawModel> {
    let mut out = Vec::new();
    for c in DBSET.captures_iter(text) {
        let mut m = RawModel::new(Via::Efcore, Role::Mapping, line_of(text, c.get(0).unwrap().start()), &c[1]);
        m.tables.push(c[2].to_string());
        m.aliases.push(c[2].to_string());
        out.push(m);
    }
    // Fluent mappings: the `Entity<T>` a `ToTable` / `HasColumnName` follows.
    let entities: Vec<(usize, &str)> = ENTITY.captures_iter(text).map(|c| (c.get(0).unwrap().start(), c.get(1).unwrap().as_str())).collect();
    let owner = |at: usize| entities.iter().rev().find(|(start, _)| *start < at).map(|(_, class)| *class);
    for c in TO_TABLE.captures_iter(text) {
        let at = c.get(0).unwrap().start();
        let Some(class) = owner(at) else { continue };
        let mut m = RawModel::new(Via::Efcore, Role::Mapping, line_of(text, at), class);
        m.explicit = true;
        m.tables.push(c.get(2).map_or_else(|| c[1].to_string(), |s| format!("{}.{}", s.as_str(), &c[1])));
        out.push(m);
    }
    for c in HAS_COLUMN.captures_iter(text) {
        let at = c.get(0).unwrap().start();
        let Some(class) = owner(at) else { continue };
        let mut m = RawModel::new(Via::Efcore, Role::Mapping, line_of(text, at), class);
        m.weak = true;
        m.fields.push(FieldMap { field: c[1].to_string(), column: c[2].to_string(), line: line_of(text, at) });
        out.push(m);
    }
    // Entity classes: weak unless `[Table]` maps them (a plain class is an entity only once a
    // DbSet or Entity<T> names it).
    for c in CLASS.captures_iter(text) {
        let whole = c.get(0).unwrap();
        let class = &c[1];
        let header_start = text[..whole.start()].rfind(['}', ';', '{']).map_or(0, |p| p + 1);
        let header = &text[header_start..whole.start()];
        let open = whole.end() - 1;
        let Some(close) = closing(text, open) else { continue };
        let mut m = RawModel::new(Via::Efcore, Role::Declaration, line_of(text, c.get(1).unwrap().start()), class);
        match TABLE_ATTR.captures(header) {
            Some(t) => {
                m.explicit = true;
                m.table_line = Some(line_of(text, header_start + t.get(0).unwrap().start()));
                m.tables.push(t.get(2).map_or_else(|| t[1].to_string(), |s| format!("{}.{}", s.as_str(), &t[1])));
            }
            None => {
                m.weak = true;
                m.tables.extend([class.to_string(), plural(class), snake(&plural(class))]);
            }
        }
        let mut pending: Option<String> = None;
        let mut skip = false;
        let mut line = line_of(text, open);
        for raw in text[open + 1..close].split('\n') {
            line += 1;
            if let Some(col) = COLUMN_ATTR.captures(raw) {
                pending = Some(col[1].to_string());
            }
            skip |= NOT_MAPPED.is_match(raw);
            if let Some(p) = PROPERTY.captures(raw) {
                let ty = p[1].trim();
                let navigation = ty.contains("ICollection") || ty.contains("List<") || ty.contains("IEnumerable");
                if !skip && !navigation {
                    let name = p[2].to_string();
                    m.fields.push(FieldMap { column: pending.take().unwrap_or_else(|| name.clone()), field: name, line: line - 1 });
                }
                pending = None;
                skip = false;
            }
        }
        if !m.fields.is_empty() || m.explicit {
            out.push(m);
        }
    }
    out
}

/// The end of the C# statement that starts at `at`.
fn statement_end(text: &str, at: usize) -> usize {
    text[at..].find(';').map_or(text.len(), |p| at + p)
}

/// Columns named in the lambdas of a statement: `u => u.Email == x` reads `Email`;
/// `SetProperty(u => u.Nick, …)` writes `Nick`.
fn lambda_fields(out: &mut Out, m: &ModelMap, from: usize, to: usize) {
    let text = out.text;
    let stmt = &text[from..to];
    let params: HashSet<&str> = LAMBDA.captures_iter(stmt).map(|c| c.get(1).unwrap().as_str()).collect();
    let written: HashSet<usize> = SET_PROPERTY.captures_iter(stmt).map(|c| from + c.get(1).unwrap().start()).collect();
    for c in MEMBER.captures_iter(stmt) {
        if params.contains(&c[1]) {
            let field = c.get(2).unwrap();
            let at = from + field.start();
            let kind = if written.contains(&at) { UsageKind::Write } else { UsageKind::Read };
            out.fields(m, &[(at, field.as_str())], kind, Confidence::Medium);
        }
    }
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    let found = |out: &mut Out, m: &ModelMap, at: usize, after: usize| {
        // A write anywhere in the statement makes it one: `.Where(…).ExecuteUpdate(…)`.
        let end = statement_end(text, at);
        let writes = CALLED.captures_iter(&text[after..end.max(after)]).any(|c| method_kind(&c[1]) == Some(UsageKind::Write));
        let kind = if writes { UsageKind::Write } else { UsageKind::Read };
        out.at(at, &m.table, None, kind, Via::Efcore, Confidence::Medium);
        lambda_fields(out, m, at, end);
    };
    for c in CONTEXT_MEMBER.captures_iter(text) {
        let member = c.get(1).unwrap();
        if let Some(m) = models.alias(Via::Efcore, member.as_str()) {
            found(out, m, member.start(), member.end());
        }
    }
    for c in SET_OF.captures_iter(text) {
        if let Some(m) = models.class(Via::Efcore, &c[1]) {
            found(out, m, c.get(1).unwrap().start(), c.get(0).unwrap().end());
        }
    }
}
