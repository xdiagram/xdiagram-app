//! Prisma: `model User { … @@map("users") }` in `schema.prisma`, used as
//! `prisma.user.findMany({ where: { email } })`.

use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, Out, RawModel, Role, closing, line_of, lower_camel, method_kind, object_keys};
use crate::code::{Confidence, UsageKind, Via};

static MODEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*model[ \t]+(\w+)[ \t]*\{").unwrap());
static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\w+)\s+(\w+)(\[\])?\??(.*)$").unwrap());
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]+)""#).unwrap());
static MAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"@map\(\s*(?:name\s*:\s*)?"([^"]+)""#).unwrap());
static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b\w+\s*\.\s*(\w+)\s*\.\s*(findMany|findFirst|findUnique|findFirstOrThrow|findUniqueOrThrow|count|aggregate|groupBy|createMany|createManyAndReturn|create|updateMany|updateManyAndReturn|update|upsert|deleteMany|delete)\s*\(").unwrap()
});

pub fn models(text: &str) -> Vec<RawModel> {
    let classes: Vec<&str> = MODEL.captures_iter(text).map(|c| c.get(1).unwrap().as_str()).collect();
    let mut out = Vec::new();
    for caps in MODEL.captures_iter(text) {
        let whole = caps.get(0).unwrap();
        let class = &caps[1];
        let Some(end) = closing(text, whole.end() - 1) else { continue };
        let mut model = RawModel::new(Via::Prisma, Role::Declaration, line_of(text, whole.start()), class);
        model.aliases.push(lower_camel(class));
        let (mut table, mut schema) = (None, None);
        for (line, raw) in (model.line..).zip(text[whole.end()..end].split('\n')) {
            let t = raw.trim();
            if let Some(rest) = t.strip_prefix("@@map(") {
                table = QUOTED.captures(rest).map(|c| c[1].to_string());
                model.table_line = Some(line);
            } else if let Some(rest) = t.strip_prefix("@@schema(") {
                schema = QUOTED.captures(rest).map(|c| c[1].to_string());
            } else if !t.starts_with("//") && !t.starts_with('@')
                && let Some(f) = FIELD.captures(t)
                // A list or another model's type is a relation, not a column.
                && f.get(3).is_none()
                && !classes.contains(&&f[2])
            {
                let column = MAP.captures(&f[4]).map_or_else(|| f[1].to_string(), |m| m[1].to_string());
                model.fields.push(FieldMap { field: f[1].to_string(), column, line });
            }
        }
        model.explicit = table.is_some();
        let name = table.unwrap_or_else(|| class.to_string());
        model.tables.push(schema.map_or_else(|| name.clone(), |s| format!("{s}.{name}")));
        out.push(model);
    }
    out
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    for caps in CALL.captures_iter(text) {
        let delegate = caps.get(1).unwrap();
        let Some(model) = models.alias(Via::Prisma, delegate.as_str()) else { continue };
        let kind = method_kind(&caps[2]).unwrap_or(UsageKind::Read);
        out.at(delegate.start(), &model.table, None, kind, Via::Prisma, Confidence::Medium);
        let open = caps.get(0).unwrap().end() - 1;
        let Some(close) = closing(text, open) else { continue };
        for (offset, key, path) in object_keys(&text[open + 1..close], open + 1) {
            let written = kind == UsageKind::Write && path.iter().any(|p| matches!(*p, "data" | "create" | "update"));
            out.fields(model, &[(offset, key)], if written { UsageKind::Write } else { UsageKind::Read }, Confidence::Medium);
        }
    }
}
