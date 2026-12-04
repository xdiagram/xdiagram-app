//! "Find a value in all tables": for one table, the statement that counts the rows holding a
//! text, and in which columns. The conditions are the row filter's own (`filter.rs`): text-like
//! columns by content (or equality, for an exact search), numbers, dates and UUIDs by equality
//! when the text is one. Pure, so the SQL is unit-tested without a server; `dispatch::find_value`
//! runs it table after table on one connection.

use serde::{Deserialize, Serialize};

use super::catalog::TableMeta;
use super::filter::{FilterNode, Op, Render, Scope, MAX_VALUE_CHARS};
use super::run::{Ran, Stmt};
use super::sql::{ColKind, Dialect};
use crate::error::AppError;

const ALIAS: &str = "t0";
/// Columns one statement searches (each is a filter node and a parameter; MySQL binds it twice).
const CHUNK: usize = 150;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindTable {
    #[serde(default)]
    pub schema: String,
    pub table: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindRequest {
    pub text: String,
    /// The whole value (`=`) instead of text that contains it.
    #[serde(default)]
    pub exact: bool,
    /// Case-sensitive (contains only; equality follows the column's collation).
    #[serde(default)]
    pub cs: bool,
    pub tables: Vec<FindTable>,
    /// Time limit per table.
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

impl FindRequest {
    /// The request can run: there is a text to look for, of a length a parameter can take.
    pub fn check(&self) -> Result<(), AppError> {
        if self.text.trim().is_empty() {
            return Err(AppError::Invalid("Type the value to look for".into()));
        }
        if self.text.chars().count() > MAX_VALUE_CHARS {
            return Err(AppError::Invalid(format!("Values are limited to {MAX_VALUE_CHARS} characters")));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HitStatus {
    /// Some rows hold the value.
    Matched,
    /// Searched: no row holds it.
    None,
    /// No column could hold the value (nothing ran).
    Skipped,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnHit {
    pub name: String,
    /// Rows whose value in this column matches.
    pub count: u64,
    /// Matched as the whole value (`=`), not as text containing it.
    pub equal: bool,
}

/// What searching one table found. Schema and table are the request's, so the caller can match
/// it to what it asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableHit {
    pub schema: String,
    pub table: String,
    pub status: HitStatus,
    /// Rows matching in any column.
    pub rows: u64,
    pub columns: Vec<ColumnHit>,
    /// Why the table was not searched (timed out, failed).
    pub message: Option<String>,
    pub elapsed_ms: u64,
}

impl TableHit {
    pub fn new(t: &FindTable, status: HitStatus, message: Option<String>, elapsed_ms: u64) -> Self {
        TableHit { schema: t.schema.clone(), table: t.table.clone(), status, rows: 0, columns: Vec::new(), message, elapsed_ms }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindSummary {
    pub tables: usize,
    pub matched: usize,
    pub elapsed_ms: u64,
}

/// One statement of a table's search and the columns its counts are for, in order (after the
/// first cell, the rows matching in any of them).
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub stmt: Stmt,
    /// `(name, compared with =)`.
    pub columns: Vec<(String, bool)>,
}

/// The statements that search `meta` (several only for very wide tables); none when no column
/// could hold the text.
pub fn plan_table(d: Dialect, meta: &TableMeta, req: &FindRequest, timeout_s: u32) -> Vec<Planned> {
    // A "true" would match half of every boolean column: not what looking for a value means.
    let candidates: Vec<&str> = meta.columns.iter().filter(|c| !matches!(c.kind, ColKind::Binary | ColKind::Bool)).map(|c| c.name.as_str()).collect();
    let scope = Scope::new(meta, ALIAS);
    let mut out = Vec::new();
    for chunk in candidates.chunks(CHUNK) {
        let mut r = Render::new(d);
        let mut conds: Vec<(String, bool, String)> = Vec::new();
        for name in chunk {
            let kind = meta.column(name).map(|c| c.kind);
            let text_like = matches!(kind, Some(ColKind::Text | ColKind::Enum | ColKind::Json | ColKind::Other));
            let node = if req.exact && text_like {
                FilterNode::Cond { id: String::new(), column: name.to_string(), op: Op::Eq, args: vec![req.text.clone()], cs: false }
            } else {
                FilterNode::Search { id: String::new(), text: req.text.clone(), columns: vec![name.to_string()], cs: req.cs }
            };
            let bound = r.params.len();
            // Enums, JSON, arrays and other types without a kind of their own: equal as text
            // (the value is rarely one of the type's literals, so it cannot be converted to it).
            let rendered = match meta.column(name) {
                Some(c) if req.exact && matches!(c.kind, ColKind::Enum | ColKind::Json | ColKind::Other) => {
                    let expr = d.text_expr(&format!("{}.{}", d.quote(ALIAS), d.quote(name)), c.kind, &c.type_name);
                    Some(format!("{expr} = {}", r.bind(req.text.clone())))
                }
                _ => r.render(&scope, &node),
            };
            match rendered {
                // A value the column cannot hold (not a number, not one of the enum's labels).
                Some(sql) if r.issues.is_empty() && sql != "1 = 0" => conds.push((name.to_string(), req.exact || !text_like, sql)),
                _ => {
                    r.issues.clear();
                    r.params.truncate(bound);
                }
            }
        }
        if conds.is_empty() {
            continue;
        }
        let as_text = |expr: String| match d {
            Dialect::Postgres => format!("({expr})::text"),
            Dialect::Mssql => format!("CONVERT(NVARCHAR(MAX), {expr})"),
            Dialect::Mysql | Dialect::Sqlite => expr,
        };
        let mut select = vec![as_text("count(*)".into())];
        select.extend(conds.iter().map(|(_, _, c)| as_text(format!("sum(CASE WHEN {c} THEN 1 ELSE 0 END)"))));
        let any = conds.iter().map(|(_, _, c)| c.as_str()).collect::<Vec<_>>().join(" OR ");
        let sql = format!("SELECT {} FROM {} AS {} WHERE {any}", select.join(", "), meta.qualified, d.quote(ALIAS));
        // Numbered placeholders are used twice (counts, then WHERE); MySQL's `?` are bound twice.
        let params = if d == Dialect::Mysql { [r.params.clone(), r.params].concat() } else { r.params };
        out.push(Planned { stmt: Stmt { sql, params, timeout_s, optional: true }, columns: conds.into_iter().map(|(n, eq, _)| (n, eq)).collect() });
    }
    out
}

/// The outcome for a table from its statements' results (in `plan`'s order).
pub fn finish_table(t: &FindTable, plan: &[Planned], ran: Vec<Ran>, elapsed_ms: u64) -> TableHit {
    if plan.is_empty() {
        return TableHit::new(t, HitStatus::Skipped, None, elapsed_ms);
    }
    let mut hit = TableHit::new(t, HitStatus::None, None, elapsed_ms);
    for (p, ran) in plan.iter().zip(ran) {
        match ran {
            Ran::Rows(rows) => {
                let cells = rows.into_iter().next().unwrap_or_default();
                // No row at all: every sum is NULL.
                let n = |i: usize| cells.get(i).cloned().flatten().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0) as u64;
                // Rows of a very wide table may match in several statements: the largest count
                // is the one known for sure.
                hit.rows = hit.rows.max(n(0));
                hit.columns.extend(p.columns.iter().enumerate().map(|(i, (name, equal))| ColumnHit { name: name.clone(), count: n(i + 1), equal: *equal }).filter(|c| c.count > 0));
            }
            Ran::TimedOut => return TableHit::new(t, HitStatus::TimedOut, Some(format!("Took longer than {} s", p.stmt.timeout_s)), elapsed_ms),
            Ran::Failed(e) => return TableHit::new(t, HitStatus::Failed, Some(e.to_string()), elapsed_ms),
            Ran::Skipped => return TableHit::new(t, HitStatus::Failed, Some("Skipped after a timeout".into()), elapsed_ms),
        }
    }
    if hit.rows > 0 {
        hit.status = HitStatus::Matched;
    }
    hit
}

/// The tables in the order to search them: smallest first by `estimate` (so the first results
/// come quickly), unknown sizes last, otherwise as given.
pub fn order_tables(tables: Vec<FindTable>, estimate: impl Fn(&FindTable) -> Option<f64>) -> Vec<FindTable> {
    let mut keyed: Vec<(f64, FindTable)> = tables.into_iter().map(|t| (estimate(&t).unwrap_or(f64::MAX), t)).collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    keyed.into_iter().map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::browse::BrowseColumn;
    use crate::db::sql::classify;

    fn meta(d: Dialect, cols: &[(&str, &str)]) -> TableMeta {
        TableMeta {
            qualified: d.qualified("public", "t"),
            schema: "public".into(),
            table: "t".into(),
            columns: cols.iter().map(|(n, t)| BrowseColumn { name: n.to_string(), type_name: t.to_string(), kind: classify(d, t), nullable: true, enum_values: None }).collect(),
            ..Default::default()
        }
    }

    fn req(text: &str, exact: bool, cs: bool) -> FindRequest {
        FindRequest { text: text.into(), exact, cs, tables: Vec::new(), timeout_secs: None }
    }

    const COLS: &[(&str, &str)] = &[("id", "bigint"), ("email", "text"), ("active", "boolean"), ("raw", "bytea")];

    #[test]
    fn one_statement_counts_rows_and_columns() {
        let d = Dialect::Postgres;
        let plan = plan_table(d, &meta(d, COLS), &req("42", false, false), 7);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].columns, [("id".to_string(), true), ("email".to_string(), false)], "booleans and binary columns are left out");
        assert_eq!(
            plan[0].stmt.sql,
            "SELECT (count(*))::text, (sum(CASE WHEN \"t0\".\"id\" = ($1::text)::bigint THEN 1 ELSE 0 END))::text, \
             (sum(CASE WHEN \"t0\".\"email\" ILIKE $2 ESCAPE '!' THEN 1 ELSE 0 END))::text \
             FROM \"public\".\"t\" AS \"t0\" WHERE \"t0\".\"id\" = ($1::text)::bigint OR \"t0\".\"email\" ILIKE $2 ESCAPE '!'"
        );
        assert_eq!(plan[0].stmt.params, ["42", "%42%"]);
        assert_eq!((plan[0].stmt.timeout_s, plan[0].stmt.optional), (7, true));
    }

    #[test]
    fn columns_that_cannot_hold_the_value_are_dropped() {
        let d = Dialect::Postgres;
        let plan = plan_table(d, &meta(d, COLS), &req("ann", false, false), 5);
        assert_eq!(plan[0].columns, [("email".to_string(), false)]);
        assert_eq!(plan[0].stmt.params, ["%ann%"], "the number column's value is not bound");
        assert!(plan_table(d, &meta(d, &[("id", "bigint"), ("on", "boolean")]), &req("ann", false, false), 5).is_empty());
    }

    #[test]
    fn exact_and_case_sensitive() {
        let d = Dialect::Postgres;
        let exact = plan_table(d, &meta(d, COLS), &req("ann", true, false), 5);
        assert!(exact[0].stmt.sql.ends_with("WHERE \"t0\".\"email\" = ($1::text)::text"), "{}", exact[0].stmt.sql);
        assert_eq!(exact[0].stmt.params, ["ann"]);
        assert!(exact[0].columns[0].1);
        let other = plan_table(d, &meta(d, &[("tags", "text[]"), ("doc", "jsonb")]), &req("7", true, false), 5);
        assert!(other[0].stmt.sql.ends_with("WHERE (\"t0\".\"tags\")::text = $1 OR (\"t0\".\"doc\")::text = $2"), "{}", other[0].stmt.sql);
        let cs = plan_table(d, &meta(d, COLS), &req("ann", false, true), 5);
        assert!(cs[0].stmt.sql.ends_with("WHERE \"t0\".\"email\" LIKE $1 ESCAPE '!'"), "{}", cs[0].stmt.sql);
    }

    #[test]
    fn mysql_binds_twice_and_sql_server_returns_text() {
        let d = Dialect::Mysql;
        let plan = plan_table(d, &meta(d, &[("id", "int"), ("email", "varchar(90)")]), &req("42", false, false), 5);
        assert_eq!(plan[0].stmt.params, ["42", "%42%", "42", "%42%"]);
        assert_eq!(plan[0].stmt.sql.matches('?').count(), 4);
        let d = Dialect::Mssql;
        let plan = plan_table(d, &meta(d, &[("email", "nvarchar(90)")]), &req("ann", false, false), 5);
        assert!(plan[0].stmt.sql.starts_with("SELECT CONVERT(NVARCHAR(MAX), count(*)), CONVERT(NVARCHAR(MAX), sum(CASE WHEN "), "{}", plan[0].stmt.sql);
        assert_eq!(plan[0].stmt.params.len(), 1);
    }

    #[test]
    fn wide_tables_take_several_statements() {
        let d = Dialect::Postgres;
        let names: Vec<String> = (0..400).map(|i| format!("c{i}")).collect();
        let wide = meta(d, &names.iter().map(|n| (n.as_str(), "text")).collect::<Vec<_>>());
        let plan = plan_table(d, &wide, &req("x", false, false), 5);
        assert_eq!(plan.iter().map(|p| p.columns.len()).collect::<Vec<_>>(), [150, 150, 100]);
        assert_eq!(plan[2].stmt.params.len(), 100);
    }

    #[test]
    fn results_become_hits() {
        let t = FindTable { schema: "public".into(), table: "t".into() };
        let d = Dialect::Postgres;
        let plan = plan_table(d, &meta(d, COLS), &req("42", false, false), 5);
        let cell = |v: &str| Some(v.to_string());
        let hit = finish_table(&t, &plan, vec![Ran::Rows(vec![vec![cell("3"), cell("1"), cell("2")]])], 9);
        assert_eq!((hit.status, hit.rows, hit.elapsed_ms), (HitStatus::Matched, 3, 9));
        assert_eq!(hit.columns, [ColumnHit { name: "id".into(), count: 1, equal: true }, ColumnHit { name: "email".into(), count: 2, equal: false }]);
        let none = finish_table(&t, &plan, vec![Ran::Rows(vec![vec![cell("0"), None, None]])], 1);
        assert_eq!((none.status, none.rows, none.columns.len()), (HitStatus::None, 0, 0));
        assert_eq!(finish_table(&t, &plan, vec![Ran::TimedOut], 1).status, HitStatus::TimedOut);
        assert_eq!(finish_table(&t, &plan, vec![Ran::Failed(AppError::Invalid("no".into()))], 1).message.as_deref(), Some("no"));
        assert_eq!(finish_table(&t, &[], vec![], 0).status, HitStatus::Skipped);
    }

    #[test]
    fn smallest_tables_first() {
        let t = |n: &str| FindTable { schema: String::new(), table: n.into() };
        let ordered = order_tables(vec![t("big"), t("unknown"), t("small"), t("mid")], |t| match t.table.as_str() {
            "big" => Some(1e6),
            "mid" => Some(500.0),
            "small" => Some(0.0),
            _ => None,
        });
        assert_eq!(ordered.iter().map(|t| t.table.as_str()).collect::<Vec<_>>(), ["small", "mid", "big", "unknown"]);
    }

    #[test]
    fn checks_the_text() {
        assert!(req("  ", false, false).check().is_err());
        assert!(req(&"x".repeat(MAX_VALUE_CHARS + 1), false, false).check().is_err());
        assert!(req("x", false, false).check().is_ok());
    }

    /// The statement against real rows, on SQLite (the engine the tests can run).
    #[test]
    fn finds_the_value_on_sqlite() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, ref TEXT, note TEXT, total REAL, paid BOOLEAN, blob BLOB);
             INSERT INTO orders VALUES (1, 'ORD-77', 'see ord-77 again', 10, 1, x'00'), (2, 'ORD-78', NULL, 77, 0, NULL), (77, 'x', 'y', 1, 1, NULL);
             CREATE TABLE empty (id INTEGER PRIMARY KEY, name TEXT);",
        )
        .unwrap();
        let find = |table: &str, r: &FindRequest| {
            let t = FindTable { schema: String::new(), table: table.into() };
            let m = crate::db::catalog::sqlite_meta(&conn, table).unwrap().unwrap();
            let plan = plan_table(Dialect::Sqlite, &m, r, 5);
            let ran = plan.iter().map(|p| Ran::Rows(crate::db::sqlite::fetch_text(&conn, &p.stmt.sql, &p.stmt.params).unwrap())).collect();
            finish_table(&t, &plan, ran, 0)
        };
        let counts = |h: &TableHit| h.columns.iter().map(|c| (c.name.clone(), c.count)).collect::<Vec<_>>();
        let hit = find("orders", &req("ord-77", false, false));
        assert_eq!((hit.status, hit.rows), (HitStatus::Matched, 1));
        assert_eq!(counts(&hit), [("ref".to_string(), 1), ("note".to_string(), 1)]);
        let hit = find("orders", &req("77", false, false));
        assert_eq!(hit.rows, 3, "the id 77, the total 77 and the texts holding 77");
        assert_eq!(counts(&hit), [("id".to_string(), 1), ("ref".to_string(), 1), ("note".to_string(), 1), ("total".to_string(), 1)]);
        let exact = find("orders", &req("ORD-77", true, false));
        assert_eq!(counts(&exact), [("ref".to_string(), 1)], "the note only contains it");
        assert_eq!(find("orders", &req("ord-77", false, true)).columns.len(), 1, "case-sensitive: only the note");
        assert_eq!(find("orders", &req("nowhere", false, false)).status, HitStatus::None);
        assert_eq!(find("empty", &req("ann", false, false)).status, HitStatus::None, "sums over no rows are NULL");
    }
}
