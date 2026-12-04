//! A string literal that is exactly a table's name: `knex('order_items')`, `.from("orders")`,
//! `tableName: 'users'`, EF migrations' `table: "Users"`. A weaker sign than SQL or an ORM model,
//! so it is a `reference`, and a short or common name only a low-confidence one.

use super::Confidence;
use super::lookup::SchemaNames;

/// Names too common to mean their table when they appear alone in a string.
const COMMON: &[&str] = &[
    "account", "accounts", "data", "event", "events", "file", "files", "group", "groups", "id", "item", "items", "key", "keys", "log", "logs", "message", "messages", "name", "order",
    "orders", "page", "pages", "role", "roles", "session", "sessions", "setting", "settings", "status", "tag", "tags", "type", "types", "user", "users", "value", "values",
];

fn is_name(s: &str) -> bool {
    let mut parts = s.split('.');
    parts.clone().count() <= 3
        && parts.all(|p| p.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && p.chars().all(|c| c.is_alphanumeric() || c == '_'))
}

/// The table a literal names, with how sure that is; `None` for anything else.
pub fn literal_table<'n>(content: &str, names: &'n SchemaNames) -> Option<(&'n str, Confidence)> {
    let text = content.trim();
    if text.is_empty() || text.len() > 128 || !is_name(text) {
        return None;
    }
    let parts: Vec<&str> = text.split('.').collect();
    let key = names.table_only(&parts)?;
    let distinctive = parts.len() > 1 || text.contains('_') || (text.chars().count() >= 6 && !COMMON.iter().any(|c| c.eq_ignore_ascii_case(text)));
    Some((key, if distinctive { Confidence::Medium } else { Confidence::Low }))
}
