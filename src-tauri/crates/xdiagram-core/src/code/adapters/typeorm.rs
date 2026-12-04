//! TypeORM: `@Entity("users") class User { @Column({ name: "email" }) email: string }`, used
//! through repositories (`getRepository(User)`, `@InjectRepository(User) repo: Repository<User>`)
//! and the entity manager (`manager.find(User, …)`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::{FieldMap, ModelIndex, ModelMap, Out, RawModel, Role, closing, line_of, method_kind, object_keys, plural, snake, top_args};
use crate::code::{Confidence, UsageKind, Via};

static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@(?:Entity|ViewEntity)\s*\(([^)]*)\)\s*(?:@\w+\s*(?:\([^)]*\))?\s*)*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+(\w+)[^{]*\{").unwrap()
});
static FIRST_STRING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*["'`]([^"'`]+)["'`]"#).unwrap());
static NAME_OPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bname\s*:\s*["'`]([^"'`]+)["'`]"#).unwrap());
static SCHEMA_OPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bschema\s*:\s*["'`]([^"'`]+)["'`]"#).unwrap());
static COLUMN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(Column|PrimaryGeneratedColumn|PrimaryColumn|CreateDateColumn|UpdateDateColumn|DeleteDateColumn|VersionColumn|ObjectIdColumn|JoinColumn)\s*\(").unwrap());
static PROPERTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:@\w+\s*(?:\([^)]*\))?\s*)*(?:(?:public|private|protected|readonly|declare)\s+)*(\w+)\s*[?!]?\s*:").unwrap()
});
static REPO_TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\w+)\s*[?!]?\s*:\s*(?:Repository|MongoRepository|TreeRepository)\s*<\s*(\w+)\s*>").unwrap());
static REPO_GET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\w+)\s*=\s*(?:await\s+)?[\w.]*getRepository\s*\(\s*(\w+)\s*\)").unwrap());
static REPO_INJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@InjectRepository\s*\(\s*(\w+)\s*\)\s*(?:(?:private|public|protected|readonly)\s+)*(\w+)").unwrap());
static REPO_DIRECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"getRepository\s*\(\s*(\w+)\s*\)\s*\.\s*(\w+)\s*\(").unwrap());
static MANAGER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.\s*(\w+)\s*\(\s*(\w+)\s*[,)]").unwrap());
static VAR_CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\w+)\s*\.\s*(\w+)\s*\(").unwrap());

pub fn models(text: &str) -> Vec<RawModel> {
    if !text.contains("@Entity") && !text.contains("@ViewEntity") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for caps in ENTITY.captures_iter(text) {
        let whole = caps.get(0).unwrap();
        let class = &caps[2];
        let options = &caps[1];
        let mut model = RawModel::new(Via::Typeorm, Role::Declaration, line_of(text, caps.get(2).unwrap().start()), class);
        let name = FIRST_STRING.captures(options).or_else(|| NAME_OPT.captures(options)).map(|c| c[1].to_string());
        let schema = SCHEMA_OPT.captures(options).map(|c| c[1].to_string());
        let qualify = |n: String| schema.as_ref().map_or_else(|| n.clone(), |s| format!("{s}.{n}"));
        model.explicit = name.is_some();
        if model.explicit {
            model.table_line = Some(line_of(text, whole.start()));
        }
        match name {
            Some(n) => model.tables.push(qualify(n)),
            // TypeORM's default naming: the class name in snake case.
            None => model.tables.extend([qualify(snake(class)), qualify(class.to_string()), qualify(plural(&snake(class)))]),
        }
        let open = whole.end() - 1;
        let end = closing(text, open).unwrap_or(text.len());
        let body = &text[open..end];
        for col in COLUMN.captures_iter(body) {
            let paren = open + col.get(0).unwrap().end() - 1;
            let Some(close) = closing(text, paren) else { continue };
            let args = &text[paren + 1..close];
            let Some(prop) = PROPERTY.captures(&text[close + 1..end]) else { continue };
            let field = prop.get(1).unwrap();
            // `@Column("int")`: a first string is the type; the name is only ever `{ name }`.
            let explicit = NAME_OPT.captures(args).map(|c| c[1].to_string());
            // A join column without a name: TypeORM's default is `<property>Id`.
            let column = explicit.unwrap_or_else(|| if &col[1] == "JoinColumn" { format!("{}Id", field.as_str()) } else { field.as_str().to_string() });
            model.fields.push(FieldMap { field: field.as_str().to_string(), column, line: line_of(text, close + 1 + field.start()) });
        }
        out.push(model);
    }
    out
}

pub fn uses(out: &mut Out, models: &ModelIndex) {
    let text = out.text;
    let model = |class: &str| models.class(Via::Typeorm, class);
    // Repository variables of this file.
    let mut repos: HashMap<&str, &ModelMap> = HashMap::new();
    for re in [&*REPO_TYPE, &*REPO_GET] {
        for c in re.captures_iter(text) {
            if let Some(m) = model(c.get(2).unwrap().as_str()) {
                repos.insert(c.get(1).unwrap().as_str(), m);
            }
        }
    }
    for c in REPO_INJECT.captures_iter(text) {
        if let Some(m) = model(c.get(1).unwrap().as_str()) {
            repos.insert(c.get(2).unwrap().as_str(), m);
        }
    }
    let call = |out: &mut Out, m: &ModelMap, at: usize, method: &str, open: usize| {
        let kind = method_kind(method).unwrap_or(UsageKind::Read);
        out.at(at, &m.table, None, kind, Via::Typeorm, Confidence::Medium);
        let Some(close) = closing(text, open) else { return };
        // `update(criteria, values)`: the first object says which rows; `delete(criteria)` only that.
        let lower = method.to_ascii_lowercase();
        let deletes = ["delete", "remove", "softdelete", "softremove", "restore"].iter().any(|d| lower.starts_with(d));
        let mut objects = 0;
        for (start, arg) in top_args(&text[open + 1..close], open + 1) {
            if !arg.trim_start().starts_with('{') {
                continue;
            }
            objects += 1;
            let criteria_arg = deletes || (lower.starts_with("update") && objects == 1);
            for (offset, key, path) in object_keys(arg, start) {
                let criteria = criteria_arg || path.iter().any(|p| matches!(*p, "where" | "select" | "order" | "relations"));
                out.fields(m, &[(offset, key)], if kind == UsageKind::Write && !criteria { UsageKind::Write } else { UsageKind::Read }, Confidence::Medium);
            }
        }
    };
    for c in VAR_CALL.captures_iter(text) {
        let var = c.get(1).unwrap();
        if let Some(m) = repos.get(var.as_str()) {
            call(out, m, var.start(), &c[2], c.get(0).unwrap().end() - 1);
        }
    }
    for c in REPO_DIRECT.captures_iter(text) {
        if let Some(m) = model(&c[1]) {
            call(out, m, c.get(1).unwrap().start(), &c[2], c.get(0).unwrap().end() - 1);
        }
    }
    // `manager.find(User, …)`, `dataSource.manager.save(User, …)`.
    for c in MANAGER.captures_iter(text) {
        let method = &c[1];
        if method == "getRepository" || method_kind(method).is_none() {
            continue;
        }
        if let Some(m) = model(&c[2]) {
            let open = c.get(0).unwrap().start() + c.get(0).unwrap().as_str().find('(').unwrap();
            call(out, m, c.get(2).unwrap().start(), method, open);
        }
    }
}
