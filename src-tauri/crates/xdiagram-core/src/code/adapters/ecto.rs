//! Ecto (Elixir): `schema "users" do field :email … end` in a module (`@schema_prefix` for the
//! schema), `belongs_to :user, User` (column `user_id`), `timestamps()`; then `Repo.get_by(User,
//! email: e)`, queries (`from u in User, where: u.email == ^e`, `User |> where([u], …)`,
//! `from(u in "users")`), `Repo.update_all`, changesets (`cast(attrs, [:email])`), and migrations
//! (`create table(:users) do add :email … end`, `alter table(:users)`, `create index(:users, …)`).

use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, closing, line_of};
use crate::code::lookup::SchemaNames;
use crate::code::{Confidence, UsageKind, Via};

static MODULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*defmodule\s+([\w.]+)\s+do\b").unwrap());
static SCHEMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^([ \t]*)schema\s*\(?\s*"([^"]+)"[^\n]*\bdo\s*$"#).unwrap());
static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"@schema_prefix\s+(?:"(\w+)"|:(\w+))"#).unwrap());
static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(field|belongs_to|timestamps)\b\s*\(?\s*(?::(\w+))?([^\n]*)").unwrap());
static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsource:\s*:(\w+)").unwrap());
static FOREIGN_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bforeign_key:\s*:(\w+)").unwrap());
static REPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bRepo\s*\.\s*(\w+[!?]?)\s*\(\s*([A-Z][\w.]*)?").unwrap());
static BINDING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\b([a-z_]\w*)\s+in\s+(?:([A-Z][\w.]*)|"(\w+)")"#).unwrap());
static PIPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)(?:^|[=(,]|\bdo\b)\s*([A-Z][\w.]*)\s*(?:\n\s*)?\|>").unwrap());
static PIPE_BINDING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\s*\[\s*([a-z_]\w*)").unwrap());
static STRUCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%([A-Z][\w.]*)\{").unwrap());
static KEYWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([a-z_]\w*):\s").unwrap());
static ATOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":([a-z_]\w*)").unwrap());
static CAST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:cast|change)\(\s*[\w%{}.]*\s*,\s*\[([^\]]*)\]").unwrap());
static MIGRATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b(create|create_if_not_exists|alter|drop|drop_if_exists|rename)\s*\(?\s*(table|index|unique_index)\(\s*:?"?(\w+)"?((?:[^()\n]|\([^()\n]*\))*)\)"#).unwrap()
});
static COLUMN_OP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:add|add_if_not_exists|modify|remove|remove_if_exists)\s*\(?\s*:(\w+)").unwrap());

/// The module's last segment: `MyApp.Accounts.User` → `User`, as aliased code names it.
fn short(module: &str) -> &str {
    module.rsplit('.').next().unwrap_or(module)
}

/// The end of a `do … end` block opened on the line that starts at `line_start`, with `indent`.
fn block_end(text: &str, from: usize, indent: &str) -> usize {
    let needle = format!("\n{indent}end");
    let mut at = from;
    while let Some(p) = text[at..].find(&needle) {
        let end = at + p + needle.len();
        if !text[end..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return at + p;
        }
        at = end;
    }
    text.len()
}

/// The text of the statement around `at`: up to a blank line (and at most 1,500 bytes).
fn statement(text: &str, at: usize) -> &str {
    let end = text[at..].find("\n\n").map_or(text.len(), |p| at + p).min(text.len().min(at + 1500));
    let end = (at..=end).rev().find(|&e| text.is_char_boundary(e)).unwrap_or(at);
    &text[at..end]
}

pub fn models(text: &str) -> Vec<RawModel> {
    if !text.contains("schema") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for s in SCHEMA.captures_iter(text) {
        let at = s.get(0).unwrap().start();
        let Some(module) = MODULE.captures_iter(&text[..at]).last() else { continue };
        let module_at = module.get(0).unwrap().start();
        let full = module.get(1).unwrap().as_str();
        let mut model = RawModel::new(Via::Ecto, Role::Declaration, line_of(text, module.get(1).unwrap().start()), short(full));
        model.explicit = true;
        model.table_line = Some(line_of(text, s.get(2).unwrap().start()));
        let table = &s[2];
        model.tables.push(match PREFIX.captures(&text[module_at..at]) {
            Some(p) => format!("{}.{table}", p.get(1).or(p.get(2)).unwrap().as_str()),
            None => table.to_string(),
        });
        if full != short(full) {
            model.aliases.push(full.to_string());
        }
        // The primary key Ecto adds, unless `@primary_key false` (or another key) says otherwise.
        if !text[module_at..at].contains("@primary_key") {
            model.fields.push(FieldMap { field: "id".into(), column: "id".into(), line: model.table_line.unwrap_or(model.line) });
        }
        let body_start = s.get(0).unwrap().end();
        let body_end = block_end(text, body_start, &s[1]);
        let body = &text[body_start..body_end];
        for f in FIELD.captures_iter(body) {
            let line = line_of(text, body_start + f.get(1).unwrap().start());
            let rest = f.get(3).map_or("", |r| r.as_str());
            let name = f.get(2).map(|n| n.as_str());
            match (&f[1], name) {
                ("timestamps", _) => {
                    for col in ["inserted_at", "updated_at"] {
                        model.fields.push(FieldMap { field: col.into(), column: col.into(), line });
                    }
                }
                ("field", Some(name)) => {
                    let column = SOURCE.captures(rest).map_or(name.to_string(), |c| c[1].to_string());
                    model.fields.push(FieldMap { field: name.into(), column, line });
                }
                ("belongs_to", Some(name)) => {
                    let column = FOREIGN_KEY.captures(rest).map_or(format!("{name}_id"), |c| c[1].to_string());
                    model.fields.push(FieldMap { field: name.into(), column: column.clone(), line });
                    model.fields.push(FieldMap { field: column.clone(), column, line });
                }
                _ => {}
            }
        }
        out.push(model);
    }
    out
}

pub fn uses(out: &mut Out, models: &ModelIndex, names: &SchemaNames) {
    let text = out.text;
    migrations(out, names);
    if !models.has(Via::Ecto) && !text.contains(" in \"") {
        return;
    }
    let model = |name: &str| models.class(Via::Ecto, short(name)).or_else(|| models.alias(Via::Ecto, name));
    let writes = |stmt: &str| ["update_all", "delete_all", "insert_all", "Repo.insert", "Repo.update", "Repo.delete"].iter().any(|w| stmt.contains(w));

    for r in REPO.captures_iter(text) {
        let Some(name) = r.get(2) else { continue };
        let Some(m) = model(name.as_str()) else { continue };
        let method = r[1].trim_end_matches(['!', '?']);
        let kind = if ["insert", "update", "delete", "insert_all", "update_all", "delete_all", "insert_or_update"].contains(&method) { UsageKind::Write } else { UsageKind::Read };
        out.at(name.start(), &m.table, None, kind, Via::Ecto, Confidence::Medium);
        // `Repo.get_by(User, email: e)`
        let open = r.get(0).unwrap().start() + r[0].find('(').unwrap_or(0);
        if let Some(close) = closing(text, open) {
            let args = &text[name.end()..close];
            let keys: Vec<(usize, &str)> = KEYWORD.captures_iter(args).map(|k| (name.end() + k.get(1).unwrap().start(), k.get(1).unwrap().as_str())).collect();
            out.fields(m, &keys, kind, Confidence::Medium);
        }
    }

    // `from u in User` / `join: o in Order` / `from(u in "users")`: the binding's fields are
    // `u.email` in the rest of the query.
    for b in BINDING.captures_iter(text) {
        let var = &b[1];
        let at = b.get(0).unwrap().start();
        let stmt = statement(text, at);
        let kind = if writes(stmt) { UsageKind::Write } else { UsageKind::Read };
        if let Some(table) = b.get(3) {
            if let Some(t) = names.table_only(&[table.as_str()]) {
                out.at(table.start(), t, None, kind, Via::Ecto, Confidence::High);
                // Schemaless: `u.email` names the column itself.
                if let Ok(re) = Regex::new(&format!(r"\b{}\.(\w+)", regex::escape(var))) {
                    for c in re.captures_iter(stmt) {
                        if let Some(col) = names.column(t, &c[1]) {
                            out.at(at + c.get(1).unwrap().start(), t, Some(col), UsageKind::Read, Via::Ecto, Confidence::High);
                        }
                    }
                }
            }
            continue;
        }
        let name = b.get(2).unwrap();
        let Some(m) = model(name.as_str()) else { continue };
        out.at(name.start(), &m.table, None, kind, Via::Ecto, Confidence::Medium);
        bound_fields(out, m, var, at, stmt);
    }

    // `User |> where([u], u.email == ^e) |> Repo.all()`
    for p in PIPE.captures_iter(text) {
        let name = p.get(1).unwrap();
        let Some(m) = model(name.as_str()) else { continue };
        let stmt = statement(text, name.start());
        let kind = if writes(stmt) { UsageKind::Write } else { UsageKind::Read };
        out.at(name.start(), &m.table, None, kind, Via::Ecto, Confidence::Medium);
        for v in PIPE_BINDING.captures_iter(stmt) {
            bound_fields(out, m, &v[1], name.start(), stmt);
        }
    }

    // `%User{email: e} |> Repo.insert()`
    for s in STRUCT.captures_iter(text) {
        let name = s.get(1).unwrap();
        let Some(m) = model(name.as_str()) else { continue };
        let stmt = statement(text, name.start());
        if !stmt.contains("Repo.insert") {
            continue;
        }
        out.at(name.start(), &m.table, None, UsageKind::Write, Via::Ecto, Confidence::Medium);
        let open = s.get(0).unwrap().end() - 1;
        if let Some(close) = closing(text, open) {
            let keys: Vec<(usize, &str)> = KEYWORD.captures_iter(&text[open..close]).map(|k| (open + k.get(1).unwrap().start(), k.get(1).unwrap().as_str())).collect();
            out.fields(m, &keys, UsageKind::Write, Confidence::Medium);
        }
    }

    // Changesets: `cast(attrs, [:email, :nick])` in the schema's module writes those fields.
    for c in CAST.captures_iter(text) {
        let at = c.get(0).unwrap().start();
        let Some(module) = MODULE.captures_iter(&text[..at]).last() else { continue };
        let Some(m) = model(&module[1]) else { continue };
        let list = c.get(1).unwrap();
        let atoms: Vec<(usize, &str)> = ATOM.captures_iter(list.as_str()).map(|a| (list.start() + a.get(1).unwrap().start(), a.get(1).unwrap().as_str())).collect();
        out.fields(m, &atoms, UsageKind::Write, Confidence::Medium);
    }
}

/// `var.field` in a query statement starting at `at`: read (filtered, selected), even in an
/// `update_all`, whose `set:` fields are the written ones.
fn bound_fields(out: &mut Out, m: &ModelMap, var: &str, at: usize, stmt: &str) {
    let Ok(re) = Regex::new(&format!(r"\b{}\.(\w+)", regex::escape(var))) else { return };
    let found: Vec<(usize, &str)> = re.captures_iter(stmt).map(|c| (at + c.get(1).unwrap().start(), c.get(1).unwrap().as_str())).collect();
    out.fields(m, &found, UsageKind::Read, Confidence::Medium);
    // `update_all(set: [nick: "x"])` writes those.
    if let Some(p) = stmt.find("set:") {
        let rest = &stmt[p + 4..];
        let end = rest.find(']').unwrap_or(rest.len());
        let keys: Vec<(usize, &str)> = KEYWORD.captures_iter(&rest[..end]).map(|k| (at + p + 4 + k.get(1).unwrap().start(), k.get(1).unwrap().as_str())).collect();
        out.fields(m, &keys, UsageKind::Write, Confidence::Medium);
    }
}

/// Ecto migrations: `create table(:users) do add :email … end`, `alter table(:users)`,
/// `create index(:users, [:email])`, `rename table(:users), :nick, to: :name`.
fn migrations(out: &mut Out, names: &SchemaNames) {
    let text = out.text;
    for m in MIGRATE.captures_iter(text) {
        let name = m.get(3).unwrap();
        let prefix = m.get(4).map_or("", |a| a.as_str());
        let qualified = PREFIX_ARG.captures(prefix).map(|p| p[1].to_string());
        let parts: Vec<&str> = match &qualified {
            Some(s) => vec![s.as_str(), name.as_str()],
            None => vec![name.as_str()],
        };
        let Some(table) = names.table_only(&parts).map(str::to_string) else { continue };
        out.at(name.start(), &table, None, UsageKind::Migration, Via::Ecto, Confidence::High);
        let end = m.get(0).unwrap().end();
        // An index's columns, or a rename's.
        let line_end = text[end..].find('\n').map_or(text.len(), |p| end + p);
        let tail = if &m[2] == "table" && &m[1] != "rename" { "" } else { &text[m.get(4).unwrap().start()..line_end] };
        let base = if tail.is_empty() { 0 } else { m.get(4).unwrap().start() };
        for a in ATOM.captures_iter(tail) {
            if let Some(c) = names.column(&table, &a[1]) {
                out.at(base + a.get(1).unwrap().start(), &table, Some(c), UsageKind::Migration, Via::Ecto, Confidence::High);
            }
        }
        // The columns of a `create`/`alter table(...) do … end` block.
        if &m[2] == "table" && text[end..line_end].trim_end().ends_with("do") {
            let line_start = text[..m.get(0).unwrap().start()].rfind('\n').map_or(0, |p| p + 1);
            let indent: String = text[line_start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let block = &text[line_end..block_end(text, line_end, &indent)];
            for c in COLUMN_OP.captures_iter(block) {
                if let Some(col) = names.column(&table, &c[1]) {
                    out.at(line_end + c.get(1).unwrap().start(), &table, Some(col), UsageKind::Migration, Via::Ecto, Confidence::High);
                }
            }
        }
    }
}

static PREFIX_ARG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bprefix:\s*:?"?(\w+)"#).unwrap());
