//! JPA / Hibernate (Java and Kotlin): `@Entity @Table(name = "users") class User`, fields with
//! `@Column(name = …)` / `@JoinColumn(name = …)`, Spring Data repositories
//! (`interface UserRepository extends JpaRepository<User, Long>`) and their callers, derived
//! queries (`findByEmailAndNick`), `em.find(User.class, id)`. JPQL in strings is read as SQL, with
//! entity names standing for their tables.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, closing, line_of, method_kind, plural, snake};
use crate::code::{Confidence, UsageKind, Via};

static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@Entity\b").unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bclass\s+(\w+)").unwrap());
static TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@Table\s*\(([^)]*)\)").unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bname\s*=\s*"([^"]+)""#).unwrap());
static SCHEMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bschema\s*=\s*"([^"]+)""#).unwrap());
static JAVA_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"((?:@[\w.]+(?:\s*\([^)]*\))?\s*)*)((?:(?:private|protected|public|final|transient|static)\s+)*)[\w<>,?\[\]. ]+?\s+(\w+)\s*(?:=[^;]*)?;").unwrap()
});
static KOTLIN_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"((?:@[\w.:]+(?:\s*\([^)]*\))?\s*)*)(?:(?:private|protected|public|internal|override|open|lateinit)\s+)*(?:val|var)\s+(\w+)\s*:").unwrap()
});
static COLUMN_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"@(?:Column|JoinColumn)\s*\([^)]*\bname\s*=\s*"([^"]+)""#).unwrap());
static REPOSITORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\binterface\s+(\w+)\s*(?:<[^>]*>)?\s*(?:extends|:)[^{]*?\b(?:JpaRepository|CrudRepository|PagingAndSortingRepository|ListCrudRepository|ListPagingAndSortingRepository|JpaSpecificationExecutor|CoroutineCrudRepository|ReactiveCrudRepository|Repository)\s*<\s*(\w+)").unwrap()
});
static TYPED_VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s+(\w+)\s*[;,=)]|\b(\w+)\s*:\s*(\w+)\b").unwrap());
static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s*\.\s*(\w+)\s*\(").unwrap());
static DECLARED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s*\(").unwrap());
static EM_FIND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.\s*(?:find|getReference)\s*\(\s*(\w+)(?:\.class|::class\.java)").unwrap());
static DERIVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:find|read|get|query|search|stream|count|exists|delete|remove)\w*?By(\w+)$").unwrap());

/// Blanks out what is inside nested braces, so only a class's own members remain (same byte
/// offsets: a blanked character becomes as many spaces as it had bytes).
fn top_level(body: &str) -> String {
    let mut depth = 0;
    let mut out = String::with_capacity(body.len());
    for c in body.chars() {
        let blank = match c {
            '{' => {
                depth += 1;
                true
            }
            '}' => {
                depth -= 1;
                true
            }
            '\n' => false,
            _ => depth > 0,
        };
        if blank {
            out.extend(std::iter::repeat_n(' ', c.len_utf8()));
        } else {
            out.push(c);
        }
    }
    out
}

/// The fields a derived query method names: `findByEmailAndNickIgnoreCase` → `email`, `nick`.
fn derived_fields(method: &str) -> Vec<String> {
    const SUFFIXES: [&str; 22] = [
        "IgnoreCase", "AllIgnoreCase", "Containing", "Contains", "StartingWith", "EndingWith", "Like", "NotLike", "IsNull", "IsNotNull", "NotNull", "Null", "Between", "LessThanEqual",
        "LessThan", "GreaterThanEqual", "GreaterThan", "Before", "After", "NotIn", "In", "Not",
    ];
    let Some(c) = DERIVED.captures(method) else { return Vec::new() };
    let criteria = c[1].split("OrderBy").next().unwrap_or_default();
    criteria
        .split("And")
        .flat_map(|p| p.split("Or"))
        .filter_map(|p| {
            let mut p = p.trim_start_matches("Is");
            for s in SUFFIXES {
                p = p.strip_suffix(s).unwrap_or(p);
            }
            let mut chars = p.chars();
            chars.next().map(|f| f.to_lowercase().chain(chars).collect())
        })
        .collect()
}

pub fn models(text: &str) -> Vec<RawModel> {
    let mut out = Vec::new();
    for c in REPOSITORY.captures_iter(text) {
        let mut m = RawModel::new(Via::Jpa, Role::Repository, line_of(text, c.get(0).unwrap().start()), &c[2]);
        m.weak = true;
        m.aliases.push(c[1].to_string());
        out.push(m);
    }
    for e in ENTITY.find_iter(text) {
        let Some(class) = CLASS.captures(&text[e.end()..]) else { continue };
        let name = class.get(1).unwrap();
        let header = &text[e.end()..e.end() + class.get(0).unwrap().start()];
        // Another annotation's class, much further on, is not this one.
        if header.contains(';') || header.contains('{') {
            continue;
        }
        let at = e.end() + name.start();
        let mut m = RawModel::new(Via::Jpa, Role::Declaration, line_of(text, at), name.as_str());
        let table = TABLE.captures(header);
        let table_name = table.as_ref().and_then(|t| NAME.captures(&t[1])).map(|n| n[1].to_string());
        let schema = table.as_ref().and_then(|t| SCHEMA.captures(&t[1])).map(|s| s[1].to_string());
        let qualify = |n: String| schema.as_ref().map_or_else(|| n.clone(), |s| format!("{s}.{n}"));
        m.explicit = table_name.is_some();
        if let Some(t) = table.as_ref().filter(|_| m.explicit) {
            m.table_line = Some(line_of(text, e.end() + t.get(0).unwrap().start()));
        }
        match table_name {
            Some(n) => m.tables.push(qualify(n)),
            // Hibernate's default is the class name; Spring Boot's naming strategy snake-cases it.
            None => m.tables.extend([qualify(name.as_str().to_string()), qualify(snake(name.as_str())), qualify(plural(&snake(name.as_str())))]),
        }
        let after = e.end() + class.get(0).unwrap().end();
        let kotlin = text[after..].trim_start().starts_with('(');
        let mut regions: Vec<(usize, String)> = Vec::new();
        let mut cursor = after;
        if kotlin {
            let open = after + text[after..].find('(').unwrap();
            if let Some(close) = closing(text, open) {
                regions.push((open + 1, text[open + 1..close].to_string()));
                cursor = close + 1;
            }
        }
        if let Some(open) = text[cursor..].find('{').map(|p| cursor + p).filter(|&o| text[cursor..o].trim().chars().all(|c| c != ';'))
            && let Some(close) = closing(text, open)
        {
            regions.push((open + 1, top_level(&text[open + 1..close])));
        }
        for (start, region) in regions {
            let fields: Vec<(String, usize, String)> = if kotlin {
                KOTLIN_FIELD.captures_iter(&region).map(|f| (f[1].to_string(), f.get(2).unwrap().start(), f[2].to_string())).collect()
            } else {
                JAVA_FIELD.captures_iter(&region).filter(|f| !f[2].contains("static")).map(|f| (f[1].to_string(), f.get(3).unwrap().start(), f[3].to_string())).collect()
            };
            for (annotations, offset, field) in fields {
                let relation = annotations.contains("@OneToMany") || annotations.contains("@ManyToMany") || ((annotations.contains("@ManyToOne") || annotations.contains("@OneToOne")) && !annotations.contains("@JoinColumn"));
                if annotations.contains("@Transient") || relation {
                    continue;
                }
                let column = COLUMN_NAME.captures(&annotations).map_or_else(|| field.clone(), |c| c[1].to_string());
                m.fields.push(FieldMap { field, column, line: line_of(text, start + offset) });
            }
        }
        out.push(m);
    }
    out
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    // Variables and fields typed with a repository: `UserRepository users;`, `users: UserRepository`.
    let mut repos: HashMap<&str, &ModelMap> = HashMap::new();
    for c in TYPED_VAR.captures_iter(text) {
        let (ty, var) = match (c.get(1), c.get(2), c.get(3), c.get(4)) {
            (Some(t), Some(v), _, _) => (t.as_str(), v.as_str()),
            (_, _, Some(v), Some(t)) => (t.as_str(), v.as_str()),
            _ => continue,
        };
        if let Some(m) = models.alias(Via::Jpa, ty) {
            repos.insert(var, m);
        }
    }
    let derived = |out: &mut Out, m: &ModelMap, method: &str, at: usize| {
        let kind = if method.starts_with("delete") || method.starts_with("remove") { UsageKind::Write } else { UsageKind::Read };
        for field in derived_fields(method) {
            out.fields(m, &[(at, field.as_str())], kind, Confidence::Medium);
        }
    };
    for c in CALL.captures_iter(text) {
        let var = c.get(1).unwrap();
        let Some(m) = repos.get(var.as_str()) else { continue };
        let method = c.get(2).unwrap();
        out.at(var.start(), &m.table, None, method_kind(method.as_str()).unwrap_or(UsageKind::Read), Via::Jpa, Confidence::Medium);
        derived(out, m, method.as_str(), method.start());
    }
    // Derived queries declared in a repository interface of this file.
    for c in REPOSITORY.captures_iter(text) {
        let Some(m) = models.alias(Via::Jpa, &c[1]) else { continue };
        let open = c.get(0).unwrap().end() + text[c.get(0).unwrap().end()..].find('{').unwrap_or(0);
        let Some(close) = closing(text, open) else { continue };
        for d in DECLARED.captures_iter(&text[open..close]) {
            let name = d.get(1).unwrap();
            derived(out, m, name.as_str(), open + name.start());
        }
    }
    for c in EM_FIND.captures_iter(text) {
        if let Some(m) = models.class(Via::Jpa, &c[1]) {
            out.at(c.get(1).unwrap().start(), &m.table, None, UsageKind::Read, Via::Jpa, Confidence::Medium);
        }
    }
}
