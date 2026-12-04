//! Tables and columns named in SQL text: a `.sql` file, or a string literal that holds a query.
//!
//! Not a parser: a tokenizer, then the words after `FROM` / `JOIN` (reads), `INSERT INTO`,
//! `UPDATE`, `DELETE FROM`, `MERGE INTO`, `TRUNCATE` (writes) and the tables of `CREATE`, `ALTER`,
//! `DROP` statements (migrations). Columns are found as `alias.column` / `table.column`, in INSERT
//! column lists and SET clauses, and unqualified where only one of the statement's tables has a
//! column of that name. Only names of the schema count, so prose that happens to say "from" finds
//! nothing unless it names a real table.

use std::collections::HashSet;

use super::lookup::SchemaNames;
use super::{Confidence, UsageKind};

/// A table or column named in SQL, at a byte offset of the text given to [`extract`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlHit {
    pub offset: usize,
    pub table: String,
    pub column: Option<String>,
    pub kind: UsageKind,
    pub confidence: Confidence,
}

/// Words that start a statement or a fragment of one: a string literal starting with one of them is
/// read as SQL.
const STARTS: [&str; 18] = [
    "select", "insert", "update", "delete", "with", "merge", "create", "alter", "drop", "truncate", "from", "join", "left", "inner", "where", "replace", "upsert", "comment",
];

/// Whether a string literal looks like SQL (or a piece of a query built in several strings).
pub fn looks_like_sql(text: &str) -> bool {
    let t = text.trim_start();
    let word: String = t.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    if !STARTS.contains(&word.as_str()) {
        return false;
    }
    // A word alone ("update", "select") is not a query.
    t[word.len()..].starts_with(|c: char| c.is_whitespace() || c == '(' || c == '*')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum K {
    Word,
    /// `"name"`, `` `name` ``, `[name]`: the text is the name without its quotes.
    Quoted,
    Dot,
    Comma,
    Open,
    Close,
    Semi,
    Eq,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Tok<'a> {
    k: K,
    text: &'a str,
    at: usize,
}

impl Tok<'_> {
    fn is(&self, kw: &str) -> bool {
        self.k == K::Word && self.text.eq_ignore_ascii_case(kw)
    }
    fn ident(&self) -> bool {
        self.k == K::Quoted || (self.k == K::Word && !reserved(self.text))
    }
}

/// Words that are never a table, alias or column here.
fn reserved(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "all", "alter", "and", "any", "as", "asc", "between", "by", "case", "column", "conflict", "constraint", "create", "cross", "default", "delete", "desc", "distinct", "do", "drop",
        "else", "end", "except", "exists", "fetch", "for", "foreign", "from", "full", "group", "having", "if", "ignore", "in", "index", "inner", "insert", "intersect", "into", "is", "join",
        "key", "lateral", "left", "like", "limit", "merge", "natural", "not", "null", "offset", "on", "only", "or", "order", "outer", "output", "over", "partition", "primary", "references",
        "replace", "returning", "right", "select", "set", "straight_join", "table", "then", "to", "top", "truncate", "union", "unique", "update", "using", "values", "when", "where",
        "window", "with", "matched", "recursive", "true", "false", "add", "rename", "check", "temporary", "temp", "unlogged", "view", "materialized", "concurrently", "cascade", "restrict",
    ];
    WORDS.iter().any(|w| w.eq_ignore_ascii_case(word))
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn tokenize<'a>(s: &'a str) -> Vec<Tok<'a>> {
    let b = s.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    let push = |out: &mut Vec<Tok<'a>>, k, start: usize, end: usize| out.push(Tok { k, text: s.get(start..end).unwrap_or(""), at: start });
    while i < n {
        let c = b[i];
        match c {
            _ if c.is_ascii_whitespace() => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => i = b[i..].iter().position(|&x| x == b'\n').map_or(n, |p| i + p),
            b'/' if b.get(i + 1) == Some(&b'*') => i = b[i + 2..].windows(2).position(|w| w == b"*/").map_or(n, |p| i + 2 + p + 2),
            // An escaped quote in the host language's string (`\"users\"`): read the quote itself.
            b'\\' if matches!(b.get(i + 1), Some(b'"' | b'\'' | b'`')) => i += 1,
            b'\'' => {
                let mut j = i + 1;
                while j < n {
                    if b[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    if b[j] == b'\'' {
                        if b.get(j + 1) == Some(&b'\'') {
                            j += 2;
                            continue;
                        }
                        break;
                    }
                    j += 1;
                }
                push(&mut out, K::Other, i, i + 1);
                i = (j + 1).min(n);
            }
            b'"' | b'`' | b'[' => {
                let close = if c == b'[' { b']' } else { c };
                let start = i + 1;
                let end = b[start..].iter().position(|&x| x == close || x == b'\n').map_or(n, |p| start + p);
                let mut inner_end = end;
                if inner_end > start && b[inner_end - 1] == b'\\' {
                    inner_end -= 1;
                }
                push(&mut out, K::Quoted, start, inner_end);
                out.last_mut().unwrap().at = start;
                i = (end + 1).min(n);
            }
            b'$' | b'#' if b.get(i + 1) == Some(&b'{') => {
                // A template interpolation: `${…}` (JavaScript, Kotlin), `#{…}` (MyBatis, Ruby).
                let mut depth = 0;
                let mut j = i + 1;
                while j < n {
                    if b[j] == b'{' {
                        depth += 1;
                    } else if b[j] == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                push(&mut out, K::Other, i, i + 1);
                i = (j + 1).min(n);
            }
            b'$' => {
                // Dollar quoting: `$$…$$`, `$tag$…$tag$`.
                let tag_end = b[i + 1..].iter().position(|&x| !(x.is_ascii_alphanumeric() || x == b'_')).map(|p| i + 1 + p);
                if let Some(te) = tag_end.filter(|&te| b[te] == b'$' && !b[i + 1].is_ascii_digit()) {
                    let tag = &b[i..=te];
                    let body = te + 1;
                    let end = b[body..].windows(tag.len()).position(|w| w == tag).map_or(n, |p| body + p + tag.len());
                    push(&mut out, K::Other, i, i + 1);
                    i = end;
                    continue;
                }
                let mut j = i + 1;
                while j < n && word_byte(b[j]) {
                    j += 1;
                }
                push(&mut out, K::Other, i, i + 1);
                i = j;
            }
            _ if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                let mut j = i + 1;
                while j < n && word_byte(b[j]) {
                    j += 1;
                }
                push(&mut out, K::Word, i, j);
                i = j;
            }
            _ if c.is_ascii_digit() => {
                let mut j = i + 1;
                while j < n && (word_byte(b[j]) || b[j] == b'.') {
                    j += 1;
                }
                push(&mut out, K::Other, i, i + 1);
                i = j;
            }
            b'.' => {
                push(&mut out, K::Dot, i, i + 1);
                i += 1;
            }
            b',' => {
                push(&mut out, K::Comma, i, i + 1);
                i += 1;
            }
            b'(' => {
                push(&mut out, K::Open, i, i + 1);
                i += 1;
            }
            b')' => {
                push(&mut out, K::Close, i, i + 1);
                i += 1;
            }
            b';' => {
                push(&mut out, K::Semi, i, i + 1);
                i += 1;
            }
            b'=' => {
                let compound = i > 0 && matches!(b[i - 1], b'<' | b'>' | b'!' | b'=' | b':') || b.get(i + 1) == Some(&b'=');
                push(&mut out, if compound { K::Other } else { K::Eq }, i, i + 1);
                i += if b.get(i + 1) == Some(&b'=') { 2 } else { 1 };
            }
            // Bind parameters (`:id`, `@id`, `?`) and operators.
            b':' | b'@' if b.get(i + 1).is_some_and(|&x| x.is_ascii_alphabetic() || x == b'_') => {
                let mut j = i + 1;
                while j < n && word_byte(b[j]) {
                    j += 1;
                }
                push(&mut out, K::Other, i, i + 1);
                i = j;
            }
            _ => {
                push(&mut out, K::Other, i, i + 1);
                i += 1;
            }
        }
    }
    out
}

/// The tables and columns a piece of SQL names.
pub fn extract(sql: &str, names: &SchemaNames) -> Vec<SqlHit> {
    let toks = tokenize(sql);
    let mut out = Vec::new();
    for stmt in toks.split(|t| t.k == K::Semi) {
        if !stmt.is_empty() {
            Statement::new(stmt, names).read(&mut out);
        }
    }
    out
}

/// A table the statement names, with its alias.
struct TableRef {
    key: String,
    alias: Option<String>,
    /// The name as written (last part), lower-case.
    name: String,
    kind: UsageKind,
}

struct Statement<'a, 't> {
    t: &'a [Tok<'t>],
    names: &'a SchemaNames,
    /// The statement's verb (`select`, `insert`, `create`…), lower-case.
    verb: String,
    ddl: bool,
    ctes: HashSet<String>,
    refs: Vec<TableRef>,
    /// Tokens already read as a table, alias or written column.
    used: HashSet<usize>,
}

const VERBS: [&str; 13] = ["select", "insert", "update", "delete", "merge", "create", "alter", "drop", "truncate", "comment", "replace", "upsert", "with"];

impl<'a, 't> Statement<'a, 't> {
    fn new(t: &'a [Tok<'t>], names: &'a SchemaNames) -> Self {
        let mut depth = 0i32;
        let mut verb = String::new();
        for tok in t {
            match tok.k {
                K::Open => depth += 1,
                K::Close => depth -= 1,
                K::Word if depth == 0 && VERBS.iter().any(|v| tok.is(v)) && !tok.is("with") => {
                    verb = tok.text.to_ascii_lowercase();
                    break;
                }
                _ => {}
            }
        }
        let ddl = matches!(verb.as_str(), "create" | "alter" | "drop" | "comment");
        // `WITH name AS (` and `, name AS (`: names of the statement's own, not tables.
        let mut ctes = HashSet::new();
        for i in 0..t.len().saturating_sub(2) {
            let after_with = i > 0 && (t[i - 1].is("with") || t[i - 1].is("recursive") || t[i - 1].k == K::Comma);
            if after_with && t[i].ident() && t[i + 1].is("as") && t[i + 2].k == K::Open {
                ctes.insert(t[i].text.to_lowercase());
            }
        }
        Statement { t, names, verb, ddl, ctes, refs: Vec::new(), used: HashSet::new() }
    }

    fn kind(&self, kind: UsageKind) -> UsageKind {
        if self.ddl { UsageKind::Migration } else { kind }
    }

    /// The dotted name starting at `i`: indices of its parts, and the index after it.
    fn name_at(&self, i: usize) -> Option<(Vec<usize>, usize)> {
        let t = self.t;
        if !t.get(i)?.ident() {
            return None;
        }
        let mut parts = vec![i];
        let mut j = i + 1;
        while j + 1 < t.len() && t[j].k == K::Dot && matches!(t[j + 1].k, K::Word | K::Quoted) {
            parts.push(j + 1);
            j += 2;
        }
        Some((parts, j))
    }

    /// Reads a table name (and alias) at `i`; returns the index after it.
    fn table_at(&mut self, mut i: usize, kind: UsageKind, out: &mut Vec<SqlHit>) -> Option<usize> {
        while self.t.get(i).is_some_and(|x| x.is("only") || x.is("if") || x.is("not") || x.is("exists")) {
            i += 1;
        }
        let (parts, mut j) = self.name_at(i)?;
        let written: Vec<&str> = parts.iter().map(|&p| self.t[p].text).collect();
        let last = written.last().copied().unwrap_or_default().to_lowercase();
        self.used.extend(parts.iter().copied());
        let key = if parts.len() == 1 && self.ctes.contains(&last) { None } else { self.names.table(&written).map(str::to_string) };
        // `name AS alias` or `name alias`.
        let mut alias = None;
        if self.t.get(j).is_some_and(|x| x.is("as")) && self.t.get(j + 1).is_some_and(Tok::ident) {
            alias = Some(j + 1);
            j += 2;
        } else if self.t.get(j).is_some_and(|x| x.k == K::Word && !reserved(x.text)) {
            alias = Some(j);
            j += 1;
        }
        if let Some(a) = alias {
            self.used.insert(a);
        }
        if let Some(key) = key {
            let kind = self.kind(kind);
            out.push(SqlHit { offset: self.t[*parts.last().unwrap()].at, table: key.clone(), column: None, kind, confidence: Confidence::High });
            self.refs.push(TableRef { key, alias: alias.map(|a| self.t[a].text.to_lowercase()), name: last, kind });
        }
        Some(j)
    }

    /// Reads a comma-separated list of tables at `i`.
    fn tables_at(&mut self, mut i: usize, kind: UsageKind, out: &mut Vec<SqlHit>) -> usize {
        while let Some(j) = self.table_at(i, kind, out) {
            i = j;
            if self.t.get(i).is_some_and(|x| x.k == K::Comma) {
                i += 1;
            } else {
                break;
            }
        }
        i
    }

    /// The written columns of an INSERT column list `(a, b)` at `i` (the open parenthesis).
    fn column_list(&mut self, i: usize, table: usize, out: &mut Vec<SqlHit>) {
        let mut j = i + 1;
        while let Some(tok) = self.t.get(j) {
            if tok.k == K::Close {
                break;
            }
            if tok.ident() {
                self.column_hit(j, table, UsageKind::Write, Confidence::High, out);
            } else if tok.k != K::Comma {
                // Not a plain column list (`INSERT INTO t SELECT (…)`).
                break;
            }
            j += 1;
        }
    }

    /// SET assignments from `i`: `col = …, alias.col = …` until WHERE / FROM / RETURNING.
    fn assignments(&mut self, mut i: usize, table: usize, out: &mut Vec<SqlHit>) {
        let t = self.t;
        while i < t.len() {
            if let Some((parts, j)) = self.name_at(i)
                && t.get(j).is_some_and(|x| x.k == K::Eq)
            {
                self.used.extend(parts.iter().copied());
                self.column_hit(*parts.last().unwrap(), table, UsageKind::Write, Confidence::High, out);
            }
            let mut depth = 0;
            loop {
                let Some(tok) = t.get(i) else { return };
                match tok.k {
                    K::Open => depth += 1,
                    K::Close if depth == 0 => return,
                    K::Close => depth -= 1,
                    K::Comma if depth == 0 => {
                        i += 1;
                        break;
                    }
                    K::Word if depth == 0 && ["where", "from", "returning", "output", "on"].iter().any(|w| tok.is(w)) => return,
                    _ => {}
                }
                i += 1;
            }
        }
    }

    fn column_hit(&mut self, tok: usize, table: usize, kind: UsageKind, confidence: Confidence, out: &mut Vec<SqlHit>) {
        let r = &self.refs[table];
        if let Some(col) = self.names.column(&r.key, self.t[tok].text) {
            out.push(SqlHit { offset: self.t[tok].at, table: r.key.clone(), column: Some(col.to_string()), kind: self.kind(kind), confidence });
        }
        self.used.insert(tok);
    }

    fn read(mut self, out: &mut Vec<SqlHit>) {
        let t = self.t;
        let mut delete_from = self.verb == "delete";
        let has_index = t.iter().any(|x| x.is("index"));
        let mut i = 0;
        while i < t.len() {
            let tok = t[i];
            if tok.k != K::Word {
                i += 1;
                continue;
            }
            let prev_words: Vec<&Tok> = t[..i].iter().rev().take(3).collect();
            let next = i + 1;
            let w = tok.text.to_ascii_lowercase();
            match w.as_str() {
                "from" => {
                    let kind = if std::mem::take(&mut delete_from) { UsageKind::Write } else { UsageKind::Read };
                    i = self.tables_at(next, kind, out);
                    continue;
                }
                "join" | "straight_join" => {
                    if let Some(j) = self.table_at(next, UsageKind::Read, out) {
                        i = j;
                        continue;
                    }
                }
                "using" if self.verb == "merge" => {
                    if let Some(j) = self.table_at(next, UsageKind::Read, out) {
                        i = j;
                        continue;
                    }
                }
                "into" if prev_words.iter().any(|p| p.is("insert") || p.is("replace") || p.is("merge") || p.is("ignore") || p.k == K::Close) => {
                    let before = self.refs.len();
                    if let Some(j) = self.table_at(next, UsageKind::Write, out) {
                        if self.refs.len() > before && t.get(j).is_some_and(|x| x.k == K::Open) {
                            self.column_list(j, before, out);
                        }
                        i = j;
                        continue;
                    }
                }
                "update" => {
                    // `ON DUPLICATE KEY UPDATE col = …` (MySQL) assigns columns of the INSERT.
                    if prev_words.first().is_some_and(|p| p.is("key")) {
                        if let Some(target) = self.refs.iter().rposition(|r| r.kind != UsageKind::Read) {
                            self.assignments(next, target, out);
                        }
                    } else if !t.get(next).is_some_and(|x| x.is("set"))
                        && let Some(j) = self.table_at(next, UsageKind::Write, out)
                    {
                        i = j;
                        continue;
                    }
                }
                "set" => {
                    if let Some(target) = self.refs.iter().rposition(|r| r.kind != UsageKind::Read) {
                        self.assignments(next, target, out);
                    }
                }
                "truncate" => {
                    let start = if t.get(next).is_some_and(|x| x.is("table")) { next + 1 } else { next };
                    i = self.tables_at(start, UsageKind::Write, out);
                    continue;
                }
                "table" if self.ddl => {
                    i = self.tables_at(next, UsageKind::Migration, out);
                    continue;
                }
                "on" if self.ddl && has_index => {
                    if let Some(j) = self.table_at(next, UsageKind::Migration, out) {
                        i = j;
                        continue;
                    }
                }
                "references" => {
                    if let Some(j) = self.table_at(next, UsageKind::Migration, out) {
                        i = j;
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        self.columns(out);
    }

    /// Column references: `q.col` where `q` is a table or alias of the statement, and bare names
    /// that are a column of exactly one of its tables.
    fn columns(&mut self, out: &mut Vec<SqlHit>) {
        if self.refs.is_empty() {
            return;
        }
        let t = self.t;
        let mut i = 0;
        while i < t.len() {
            if self.used.contains(&i) || !matches!(t[i].k, K::Word | K::Quoted) || (i > 0 && t[i - 1].k == K::Dot) {
                i += 1;
                continue;
            }
            let Some((parts, j)) = self.name_at(i).or_else(|| (t[i].k == K::Word).then(|| (vec![i], i + 1))) else {
                i += 1;
                continue;
            };
            if parts.len() >= 2 {
                let q = t[parts[parts.len() - 2]].text.to_lowercase();
                let col = *parts.last().unwrap();
                let table = self.refs.iter().position(|r| r.alias.as_deref() == Some(q.as_str())).or_else(|| self.refs.iter().position(|r| r.alias.is_none() && r.name == q));
                if let Some(table) = table {
                    let kind = self.refs[table].kind;
                    self.column_hit(col, table, if kind == UsageKind::Migration { kind } else { UsageKind::Read }, Confidence::High, out);
                }
            } else if t[i].ident() && !t.get(j).is_some_and(|x| x.k == K::Open) {
                let word = t[i].text;
                let mut owners = self.refs.iter().enumerate().filter(|(_, r)| self.names.column(&r.key, word).is_some()).map(|(n, r)| (n, r.key.as_str()));
                if let Some((n, key)) = owners.next()
                    && owners.all(|(_, k)| k == key)
                {
                    let kind = if self.refs[n].kind == UsageKind::Migration { UsageKind::Migration } else { UsageKind::Read };
                    self.column_hit(i, n, kind, Confidence::Medium, out);
                }
            }
            i = j;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::types::DatabaseSchema;

    pub(crate) fn names() -> SchemaNames {
        let schema: DatabaseSchema = serde_json::from_value(crate::code::tests::schema_json(&[
            ("public", "users", &["id", "email", "nick", "created_at"]),
            ("public", "orders", &["id", "user_id", "total", "status"]),
            ("public", "order_items", &["order_id", "sku", "qty"]),
            ("auth", "users", &["id", "password_hash"]),
        ]))
        .unwrap();
        SchemaNames::new(&schema)
    }

    fn hits(sql: &str) -> Vec<String> {
        let names = names();
        extract(sql, &names)
            .into_iter()
            .map(|h| {
                let kind = format!("{:?}", h.kind).to_lowercase();
                let what = h.column.map_or(h.table.clone(), |c| format!("{}.{c}", h.table));
                format!("{what} {kind}{}", if h.confidence == Confidence::Medium { "?" } else { "" })
            })
            .collect()
    }

    #[test]
    fn select_with_aliases_and_joins() {
        assert_eq!(
            hits("SELECT u.email, o.total, status FROM users u JOIN orders AS o ON o.user_id = u.id WHERE u.nick = $1"),
            [
                "public.users read",
                "public.orders read",
                "public.users.email read",
                "public.orders.total read",
                "public.orders.status read?",
                "public.orders.user_id read",
                "public.users.id read",
                "public.users.nick read",
            ]
        );
        // `id` is a column of both tables: left out.
        assert_eq!(hits("select id from users, orders"), ["public.users read", "public.orders read"]);
    }

    #[test]
    fn writes() {
        assert_eq!(
            hits("INSERT INTO orders (user_id, total) VALUES (:uid, 10) ON CONFLICT (id) DO UPDATE SET status = 'x'"),
            ["public.orders write", "public.orders.user_id write", "public.orders.total write", "public.orders.status write", "public.orders.id read?"]
        );
        assert_eq!(hits("UPDATE users SET nick = ?, email = lower(?) WHERE id = ?"), ["public.users write", "public.users.nick write", "public.users.email write", "public.users.id read?"]);
        assert_eq!(hits("DELETE FROM order_items WHERE qty = 0"), ["public.order_items write", "public.order_items.qty read?"]);
        assert_eq!(hits("TRUNCATE TABLE orders, order_items"), ["public.orders write", "public.order_items write"]);
    }

    #[test]
    fn schemas_quotes_and_ctes() {
        assert_eq!(hits(r#"select "password_hash" from "auth"."users""#), ["auth.users read", "auth.users.password_hash read?"]);
        // An unknown schema is not the default one.
        assert!(hits("select * from billing.users").is_empty());
        // A CTE named like a table is not the table.
        assert_eq!(hits("WITH users AS (SELECT * FROM orders) SELECT * FROM users"), ["public.orders read"]);
        // Escaped quotes inside a host-language string.
        assert_eq!(hits(r#"SELECT * FROM \"orders\""#), ["public.orders read"]);
        // String values and comments are not names.
        assert!(hits("SELECT 'from users' -- from orders\n").is_empty());
    }

    #[test]
    fn ddl_is_migration() {
        assert_eq!(hits("ALTER TABLE users DROP COLUMN nick"), ["public.users migration", "public.users.nick migration?"]);
        assert_eq!(hits("CREATE INDEX ix ON orders (status)"), ["public.orders migration", "public.orders.status migration?"]);
        assert_eq!(
            hits("CREATE TABLE IF NOT EXISTS order_items (order_id int REFERENCES orders(id), qty int)"),
            ["public.order_items migration", "public.orders migration", "public.order_items.order_id migration?", "public.orders.id migration?", "public.order_items.qty migration?"]
        );
    }

    #[test]
    fn sql_detection() {
        assert!(looks_like_sql("\n  SELECT id FROM users"));
        assert!(looks_like_sql(" FROM orders o"));
        assert!(!looks_like_sql("update"));
        assert!(!looks_like_sql("Updated the user"));
        assert!(!looks_like_sql("users"));
    }
}
