//! Doctrine ORM (PHP): entities mapped with attributes (`#[ORM\Entity]`, `#[ORM\Table(name:
//! 'users')]`, `#[ORM\Column(name: 'full_name')]`) or docblock annotations (`@ORM\Table(name=
//! "users")`); repositories (`class UserRepository extends ServiceEntityRepository`, or
//! `getRepository(User::class)`) and their `find*` calls, `persist`/`remove` of entities, setters,
//! and the query builder's `from(User::class)`. DQL in strings is read as SQL, with entity names
//! standing for their tables.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, call_chain, closing, line_of, lower_camel, method_kind, plural, snake};
use crate::code::{Confidence, UsageKind, Via};

static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:#\[|@)(?:ORM\\)?Entity\b(\s*\([^)]*\))?").unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bclass\s+(\w+)").unwrap());
static TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:#\[|@)(?:ORM\\)?Table\s*\(([^)]*)\)").unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bname\s*[:=]\s*["']([^"']+)["']"#).unwrap());
static SCHEMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bschema\s*[:=]\s*["']([^"']+)["']"#).unwrap());
static REPO_CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\brepositoryClass\s*[:=]\s*(?:[\w\\]*\\)?(\w+)(?:::class)?").unwrap());
static PROPERTY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:(?:public|protected|private|readonly)\s+)+(?:\??[\w\\|]+\s+)?\$(\w+)").unwrap());
static MAPPING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:#\[|@)(?:ORM\\)?(Column|JoinColumn|Id|ManyToOne|OneToOne|OneToMany|ManyToMany)\b(\s*\([^)]*\))?").unwrap());
static REPOSITORY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bclass\s+(\w+)\s+extends\s+(?:ServiceEntityRepository|EntityRepository)\b").unwrap());
static CLASS_CONST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:[\w\\]*\\)?(\w+)::class").unwrap());
static TYPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:[\w\\]*\\)?(\w+)\s+\$(\w+)").unwrap());
static NEW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(\w+)\s*=\s*new\s+(?:[\w\\]*\\)?(\w+)\s*\(").unwrap());
static GET_REPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\$(\w+)\s*=\s*)?[\w$>-]*->getRepository\s*\(\s*(?:[\w\\]*\\)?(\w+)::class\s*\)").unwrap());
static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(?:this->)?(\w+)\s*->\s*(\w+)\s*\(").unwrap());
static BUILDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"->\s*(find|getReference|from|update|delete|join|innerJoin|leftJoin)\s*\(\s*(?:[\w\\]*\\)?(\w+)::class").unwrap());
static ARRAY_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["'](\w+)["']\s*=>"#).unwrap());
static VAR_ARG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\$(\w+)\s*$").unwrap());

pub fn models(text: &str) -> Vec<RawModel> {
    if !text.contains("Entity") && !text.contains("Repository") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entity in ENTITY.captures_iter(text) {
        let after = entity.get(0).unwrap().end();
        let Some(class) = CLASS.captures(&text[after..]) else { continue };
        let name = class.get(1).unwrap();
        let class_at = after + name.start();
        // The entity's own attributes: between it and the class.
        let head = &text[entity.get(0).unwrap().start()..class_at];
        let mut model = RawModel::new(Via::Doctrine, Role::Declaration, line_of(text, class_at), name.as_str());
        if let Some(t) = TABLE.captures(head)
            && let Some(n) = NAME.captures(&t[1])
        {
            model.explicit = true;
            model.table_line = Some(line_of(text, entity.get(0).unwrap().start() + t.get(0).unwrap().start()));
            model.tables.push(match SCHEMA.captures(&t[1]) {
                Some(s) => format!("{}.{}", &s[1], &n[1]),
                None => n[1].to_string(),
            });
        } else {
            // The underscore naming strategy (Symfony's default), then Doctrine's own (the class name).
            let s = snake(name.as_str());
            model.tables.extend([s.clone(), name.as_str().to_string(), plural(&s)]);
        }
        if let Some(r) = entity.get(1).and_then(|args| REPO_CLASS.captures(args.as_str())) {
            model.aliases.push(r[1].to_string());
        }
        let Some(open) = text[class_at..].find('{').map(|p| class_at + p) else { continue };
        let close = closing(text, open).unwrap_or(text.len());
        model.fields = fields(text, open + 1, close);
        out.push(model);
    }
    // `class UserRepository extends ServiceEntityRepository` with `parent::__construct($registry, User::class)`.
    for repo in REPOSITORY.captures_iter(text) {
        let at = repo.get(0).unwrap().end();
        let body_end = text[at..].find('{').and_then(|p| closing(text, at + p)).unwrap_or(text.len());
        let body = &text[at..body_end];
        let Some(entity) = body.find("__construct").and_then(|p| CLASS_CONST.captures(&body[p..])) else { continue };
        let mut model = RawModel::new(Via::Doctrine, Role::Repository, line_of(text, repo.get(1).unwrap().start()), &entity[1]);
        model.aliases.push(repo[1].to_string());
        model.weak = true;
        out.push(model);
    }
    out
}

/// The mapped properties of a class body: a column unless it is a collection.
fn fields(text: &str, start: usize, end: usize) -> Vec<FieldMap> {
    let mut out = Vec::new();
    let mut from = start;
    for p in PROPERTY.captures_iter(&text[start..end]) {
        let name = p.get(1).unwrap();
        let at = start + p.get(0).unwrap().start();
        let attrs = &text[from..at];
        from = start + p.get(0).unwrap().end();
        let mut column: Option<String> = None;
        let mut mapped = false;
        let mut relation = false;
        for m in MAPPING.captures_iter(attrs) {
            let args = m.get(2).map_or("", |a| a.as_str());
            match &m[1] {
                "Column" | "JoinColumn" => {
                    mapped = true;
                    if let Some(n) = NAME.captures(args) {
                        column = Some(n[1].to_string());
                    }
                }
                "Id" => mapped = true,
                "ManyToOne" | "OneToOne" => {
                    mapped = true;
                    relation = true;
                }
                _ => {
                    mapped = false;
                    break;
                }
            }
        }
        if !mapped {
            continue;
        }
        let field = name.as_str();
        let column = column.unwrap_or_else(|| if relation { format!("{}_id", snake(field)) } else { field.to_string() });
        out.push(FieldMap { field: field.to_string(), column, line: line_of(text, start + name.start()) });
    }
    out
}

/// The `'key' =>` of PHP arrays in call arguments: the criteria of `findBy(['email' => $e])`.
fn array_keys(args: &str, base: usize) -> Vec<(usize, &str)> {
    ARRAY_KEY.captures_iter(args).map(|c| (base + c.get(1).unwrap().start(), c.get(1).unwrap().as_str())).collect()
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    let model_of = |class: &str| models.class(Via::Doctrine, class).or_else(|| models.alias(Via::Doctrine, class));
    // What the variables and properties of the file hold: entities, or repositories (of an entity).
    let mut entities: HashMap<&str, &ModelMap> = HashMap::new();
    let mut repos: HashMap<&str, &ModelMap> = HashMap::new();
    for t in TYPED.captures_iter(text) {
        let (ty, var) = (t.get(1).unwrap().as_str(), t.get(2).unwrap().as_str());
        if let Some(m) = models.class(Via::Doctrine, ty) {
            entities.insert(var, m);
        } else if let Some(m) = models.alias(Via::Doctrine, ty) {
            repos.insert(var, m);
        }
    }
    for n in NEW.captures_iter(text) {
        if let Some(m) = models.class(Via::Doctrine, &n[2]) {
            entities.insert(n.get(1).unwrap().as_str(), m);
        }
    }
    for g in GET_REPO.captures_iter(text) {
        let Some(m) = model_of(&g[2]) else { continue };
        if let Some(var) = g.get(1) {
            repos.insert(var.as_str(), m);
        }
        // `->getRepository(User::class)->findOneBy([...])`
        let chain = call_chain(text, g.get(0).unwrap().end());
        let kind = chain.iter().map(|(name, _, _)| method_kind(name).unwrap_or(UsageKind::Read)).max_by_key(|k| *k == UsageKind::Write).unwrap_or(UsageKind::Read);
        out.at(g.get(2).unwrap().start(), &m.table, None, kind, Via::Doctrine, Confidence::Medium);
        for (_, at, args) in &chain {
            out.fields(m, &array_keys(args, *at), kind, Confidence::Medium);
        }
    }
    for c in CALL.captures_iter(text) {
        let (var, method) = (c.get(1).unwrap(), c.get(2).unwrap().as_str());
        let open = c.get(0).unwrap().end() - 1;
        let Some(close) = closing(text, open) else { continue };
        let args = &text[open + 1..close];
        if let Some(m) = repos.get(var.as_str()) {
            let kind = method_kind(method).unwrap_or(UsageKind::Read);
            out.at(var.start(), &m.table, None, kind, Via::Doctrine, Confidence::Medium);
            out.fields(m, &array_keys(args, open + 1), kind, Confidence::Medium);
        } else if let Some(m) = entities.get(var.as_str()) {
            // `$user->setEmail($e)` changes the column (written at the next flush).
            if let Some(prop) = method.strip_prefix("set").filter(|p| p.starts_with(|c: char| c.is_ascii_uppercase())) {
                out.fields(m, &[(var.start(), lower_camel(prop).as_str())], UsageKind::Write, Confidence::Medium);
            }
        } else if matches!(method, "persist" | "remove" | "merge" | "refresh")
            && let Some(arg) = VAR_ARG.captures(args)
            && let Some(m) = entities.get(arg.get(1).unwrap().as_str())
        {
            let kind = if method == "refresh" { UsageKind::Read } else { UsageKind::Write };
            out.at(var.start(), &m.table, None, kind, Via::Doctrine, Confidence::Medium);
        }
    }
    for b in BUILDER.captures_iter(text) {
        let Some(m) = models.class(Via::Doctrine, &b[2]) else { continue };
        let kind = if matches!(&b[1], "update" | "delete") { UsageKind::Write } else { UsageKind::Read };
        out.at(b.get(2).unwrap().start(), &m.table, None, kind, Via::Doctrine, Confidence::Medium);
    }
}
