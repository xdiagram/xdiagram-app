//! SQLAlchemy (and Flask-SQLAlchemy, SQLModel): `class User(Base): __tablename__ = "users"`,
//! used as `session.query(User).filter(User.email == x)`, `select(User)`, `update(User).values(…)`,
//! `session.add(User(…))`, `User.query.filter_by(…)`.

use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, call_chain, closing, line_of, method_kind, python_block, python_kwargs, snake};
use crate::code::{Confidence, UsageKind, Via};

static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*class\s+(\w+)\s*\(([^)]*)\)\s*:").unwrap());
static TABLENAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\b__tablename__\s*=\s*["']([^"']+)["']"#).unwrap());
static SCHEMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["']schema["']\s*:\s*["']([^"']+)["']"#).unwrap());
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^[ \t]+(\w+)\s*(?::[^=\n]+)?=\s*(?:\w+\.)?(?:Column|mapped_column|Field)\(\s*(?:["']([^"']+)["'])?"#).unwrap()
});
static READ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(query|select|get|scalars?|with_entities|exists|count)\(\s*(\w+)\s*[,)]").unwrap());
static WRITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(insert|update|delete)\(\s*(\w+)\s*\)").unwrap());
static ADD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.add(?:_all)?\(\s*\[?\s*(\w+)\s*\(").unwrap());
static CLASS_QUERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\.query\b").unwrap());
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\.(\w+)\b").unwrap());

pub fn models(text: &str) -> Vec<RawModel> {
    if !text.contains("sqlalchemy") && !text.contains("sqlmodel") && !text.contains("__tablename__") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for caps in CLASS.captures_iter(text) {
        let class = &caps[1];
        let bases = &caps[2];
        let (body_start, body_end) = python_block(text, caps.get(0).unwrap().start());
        let body = &text[body_start..body_end];
        let declared = TABLENAME.captures(body);
        let mapped = bases.contains("Base") || bases.contains("db.Model") || (bases.contains("SQLModel") && bases.contains("table=True"));
        if declared.is_none() && !mapped {
            continue;
        }
        if body.contains("__abstract__ = True") {
            continue;
        }
        let mut model = RawModel::new(Via::Sqlalchemy, Role::Declaration, line_of(text, caps.get(1).unwrap().start()), class);
        let schema = SCHEMA.captures(body).map(|c| c[1].to_string());
        let qualify = |n: String| schema.as_ref().map_or_else(|| n.clone(), |s| format!("{s}.{n}"));
        match declared {
            Some(t) => {
                model.explicit = true;
                model.table_line = Some(line_of(text, body_start + t.get(0).unwrap().start()));
                model.tables.push(qualify(t[1].to_string()));
            }
            // Flask-SQLAlchemy and SQLModel name the table after the class.
            None => model.tables.extend([qualify(snake(class)), qualify(class.to_lowercase())]),
        }
        for f in FIELD.captures_iter(body) {
            let name = f.get(1).unwrap();
            let column = f.get(2).map_or(name.as_str(), |c| c.as_str());
            model.fields.push(FieldMap { field: name.as_str().to_string(), column: column.to_string(), line: line_of(text, body_start + name.start()) });
        }
        out.push(model);
    }
    out
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    let model = |class: &str| models.class(Via::Sqlalchemy, class);
    let chained = |out: &mut Out, m: &ModelMap, after: usize| {
        for (method, at, args) in call_chain(text, after) {
            let kind = if matches!(method, "values" | "update") { UsageKind::Write } else { UsageKind::Read };
            out.fields(m, &python_kwargs(args, at), kind, Confidence::Medium);
        }
    };
    for c in READ.captures_iter(text) {
        if let Some(m) = model(&c[2]) {
            out.at(c.get(2).unwrap().start(), &m.table, None, UsageKind::Read, Via::Sqlalchemy, Confidence::Medium);
        }
    }
    for c in WRITE.captures_iter(text) {
        if let Some(m) = model(&c[2]) {
            out.at(c.get(2).unwrap().start(), &m.table, None, UsageKind::Write, Via::Sqlalchemy, Confidence::Medium);
            chained(out, m, c.get(0).unwrap().end());
        }
    }
    for c in ADD.captures_iter(text) {
        let class = c.get(1).unwrap();
        if let Some(m) = model(class.as_str()) {
            out.at(class.start(), &m.table, None, UsageKind::Write, Via::Sqlalchemy, Confidence::Medium);
            let open = c.get(0).unwrap().end() - 1;
            if let Some(close) = closing(text, open) {
                out.fields(m, &python_kwargs(&text[open + 1..close], open + 1), UsageKind::Write, Confidence::Medium);
            }
        }
    }
    // Flask-SQLAlchemy: `User.query.filter_by(email=x).first()`.
    for c in CLASS_QUERY.captures_iter(text) {
        let class = c.get(1).unwrap();
        if let Some(m) = model(class.as_str()) {
            let chain = call_chain(text, c.get(0).unwrap().end());
            let kind = if chain.iter().any(|(m, _, _)| method_kind(m) == Some(UsageKind::Write)) { UsageKind::Write } else { UsageKind::Read };
            out.at(class.start(), &m.table, None, kind, Via::Sqlalchemy, Confidence::Medium);
            chained(out, m, c.get(0).unwrap().end());
        }
    }
    // `User.email` in filters, orderings and selects.
    for c in ATTRIBUTE.captures_iter(text) {
        if let Some(m) = model(&c[1]) {
            let attr = c.get(2).unwrap();
            out.fields(m, &[(attr.start(), attr.as_str())], UsageKind::Read, Confidence::Medium);
        }
    }
}
