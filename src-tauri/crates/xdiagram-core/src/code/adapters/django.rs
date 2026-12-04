//! Django: `class User(models.Model)` in an app's `models.py` (table `<app>_user`, or
//! `Meta.db_table`), used as `User.objects.filter(email=…).update(nick=…)`.

use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, Out, RawModel, Role, call_chain, line_of, method_kind, python_block, python_kwargs, string_args};
use crate::code::{Confidence, UsageKind, Via};

static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*class\s+(\w+)\s*\(([^)]*)\)\s*:").unwrap());
static DB_TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bdb_table\s*=\s*["']([^"']+)["']"#).unwrap());
static ABSTRACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\babstract\s*=\s*True").unwrap());
static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+(\w+)\s*=\s*(?:models\.)?(\w+)\((.*)$").unwrap());
static DB_COLUMN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bdb_column\s*=\s*["']([^"']+)["']"#).unwrap());
static MANAGER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s*\.\s*(?:objects|_default_manager|_base_manager)\b").unwrap());

/// The app label Django gives models in `app/models.py` or `app/models/x.py`.
fn app_label(rel: &str) -> Option<&str> {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        [.., app, "models", _] => Some(app),
        [.., app, "models.py"] => Some(app),
        _ => None,
    }
}

pub fn models(rel: &str, text: &str) -> Vec<RawModel> {
    if !text.contains("django") && !text.contains("models.Model") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for caps in CLASS.captures_iter(text) {
        let bases = &caps[2];
        if !bases.contains("Model") && !bases.contains("AbstractUser") {
            continue;
        }
        let class = &caps[1];
        let (body_start, body_end) = python_block(text, caps.get(0).unwrap().start());
        let body = &text[body_start..body_end];
        if ABSTRACT.is_match(body) || body.contains("__tablename__") {
            continue;
        }
        let mut model = RawModel::new(Via::Django, Role::Declaration, line_of(text, caps.get(1).unwrap().start()), class);
        match DB_TABLE.captures(body) {
            Some(t) => {
                model.explicit = true;
                model.table_line = Some(line_of(text, body_start + t.get(0).unwrap().start()));
                model.tables.push(t[1].to_string());
            }
            None => {
                let lower = class.to_lowercase();
                if let Some(app) = app_label(rel) {
                    model.tables.push(format!("{app}_{lower}"));
                }
                model.tables.push(lower);
            }
        }
        for f in FIELD.captures_iter(body) {
            let kind = &f[2];
            if !(kind.ends_with("Field") || kind == "ForeignKey") || kind == "ManyToManyField" {
                continue;
            }
            let name = &f[1];
            let column = match DB_COLUMN.captures(&f[3]) {
                Some(c) => c[1].to_string(),
                None if kind == "ForeignKey" || kind == "OneToOneField" => format!("{name}_id"),
                None => name.to_string(),
            };
            model.fields.push(FieldMap { field: name.to_string(), column, line: line_of(text, body_start + f.get(1).unwrap().start()) });
            if kind == "ForeignKey" || kind == "OneToOneField" {
                // `filter(user_id=…)` names the column through the attname too.
                model.fields.push(FieldMap { field: format!("{name}_id"), column: format!("{name}_id"), line: line_of(text, body_start + f.get(1).unwrap().start()) });
            }
        }
        out.push(model);
    }
    out
}

/// Methods whose string arguments are field names.
const FIELD_STRINGS: [&str; 7] = ["order_by", "values", "values_list", "only", "defer", "distinct", "select_related"];

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    for caps in MANAGER.captures_iter(text) {
        let class = caps.get(1).unwrap();
        let Some(model) = models.class(Via::Django, class.as_str()) else { continue };
        let chain = call_chain(text, class.end());
        let kinds: Vec<UsageKind> = chain.iter().map(|(m, _, _)| method_kind(m).unwrap_or(UsageKind::Read)).collect();
        let kind = if kinds.contains(&UsageKind::Write) { UsageKind::Write } else { UsageKind::Read };
        out.at(class.start(), &model.table, None, kind, Via::Django, Confidence::Medium);
        for ((method, at, args), kind) in chain.iter().zip(kinds) {
            out.fields(model, &python_kwargs(args, *at), kind, Confidence::Medium);
            if FIELD_STRINGS.contains(method) {
                out.fields(model, &string_args(args, *at), UsageKind::Read, Confidence::Medium);
            }
        }
    }
}
