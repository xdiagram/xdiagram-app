//! Read-only data browsing: a page of rows from one table, filtered (see `filter.rs`) and sorted
//! by any number of columns, with the primary key as tie-breaker so pages never overlap. The
//! planners here are pure (see `run.rs` for running them on each engine). Identifiers are
//! checked against the catalog before being quoted into SQL; values are always bound parameters.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio_postgres::Client;

use super::catalog::{not_found, Catalog, TableMeta};
use super::filter::{combine, where_clause, FilterNode, Render, Scope};
use super::run::{Ran, Stmt};
use super::sql::{ColKind, Dialect};
use crate::error::AppError;

pub const MAX_LIMIT: u32 = 500;
/// Longer cell values are cut (with a marker) so one huge JSON/text value can't stall the UI.
pub const MAX_CELL_CHARS: usize = 4000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseFilter {
    pub column: String,
    /// `None` means `IS NULL`.
    pub value: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderBy {
    pub column: String,
    #[serde(default)]
    pub desc: bool,
}

/// One sort key (several make a multi-column sort).
pub type SortKey = OrderBy;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseRequest {
    pub schema: String,
    pub table: String,
    /// Equality filters (FK navigation); AND-ed with `filter`.
    #[serde(default)]
    pub filters: Vec<BrowseFilter>,
    /// The filter tree (see `filter.rs`).
    #[serde(default)]
    pub filter: Option<FilterNode>,
    /// Older single-column sort; `sort` wins when both are set.
    pub order_by: Option<OrderBy>,
    #[serde(default)]
    pub sort: Vec<SortKey>,
    pub limit: u32,
    #[serde(default)]
    pub offset: u64,
    /// Statement time limit in seconds (default 10).
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    /// The columns to return, in this order (empty: all of them).
    #[serde(default)]
    pub columns: Vec<String>,
}

/// A sort key as applied: `tie` marks primary-key columns added so that paging is stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSort {
    pub column: String,
    pub desc: bool,
    pub tie: bool,
}

impl BrowseRequest {
    pub fn timeout(&self) -> u32 {
        self.timeout_secs.unwrap_or(10).clamp(1, 600)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseColumn {
    pub name: String,
    /// The type as the engine's catalog names it.
    pub type_name: String,
    /// What the column holds (decides the filter operators and how values are compared).
    pub kind: ColKind,
    pub nullable: bool,
    /// The allowed values of an enum column, in their declared order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<String>>,
}

impl BrowseColumn {
    /// A column known only by name and type (tests, join previews): nullable, kind from the type.
    pub fn named(d: super::sql::Dialect, name: &str, type_name: &str) -> Self {
        BrowseColumn { name: name.into(), type_name: type_name.into(), kind: super::sql::classify(d, type_name), nullable: true, enum_values: None }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseResult {
    pub columns: Vec<BrowseColumn>,
    /// Values as text (`None` = SQL NULL), in column order.
    pub rows: Vec<Vec<Option<String>>>,
    pub has_more: bool,
    /// Planner estimate of the table's row count.
    pub row_estimate: f64,
    /// The order actually applied (requested columns, then the primary key).
    pub ordered_by: Vec<String>,
    pub sort: Vec<AppliedSort>,
    /// False when the table has neither a primary key nor a row id: pages may repeat rows.
    pub stable_order: bool,
    pub truncated_cells: u32,
    /// `[row, column]` of every value cut to `MAX_CELL_CHARS` (never usable as a filter value).
    pub truncated_at: Vec<[usize; 2]>,
    pub elapsed_ms: u64,
}

/// Cuts a value to `MAX_CELL_CHARS` characters, appending `…`; returns whether it was cut.
pub fn truncate_cell(value: String) -> (String, bool) {
    match value.char_indices().nth(MAX_CELL_CHARS) {
        Some((cut, _)) => (format!("{}…", &value[..cut]), true),
        None => (value, false),
    }
}

/// Keeps the first `limit` rows (queries ask for one more to learn whether there are more) and
/// shortens long values. Returns the rows, whether more exist, and how many values were cut.
pub fn cap_rows(rows: Vec<Vec<Option<String>>>, limit: usize) -> (Vec<Vec<Option<String>>>, bool, u32) {
    let (rows, has_more, cut) = cap_rows_at(rows, limit);
    (rows, has_more, cut.len() as u32)
}

/// Rows as text cells (`None`: NULL).
pub type TextRows = Vec<Vec<Option<String>>>;

/// `cap_rows`, with the `[row, column]` of each value that was cut.
pub fn cap_rows_at(rows: TextRows, limit: usize) -> (TextRows, bool, Vec<[usize; 2]>) {
    let has_more = rows.len() > limit;
    let mut cut_at = Vec::new();
    let rows = rows
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(ri, r)| {
            r.into_iter()
                .enumerate()
                .map(|(ci, v)| {
                    v.map(|s| {
                        let (s, cut) = truncate_cell(s);
                        if cut {
                            cut_at.push([ri, ci]);
                        }
                        s
                    })
                })
                .collect()
        })
        .collect();
    (rows, has_more, cut_at)
}

/// The alias of the browsed table in its statements.
pub const ALIAS: &str = "t0";
pub const MAX_SORT: usize = 8;

fn meta_of<'a>(cat: &'a Catalog, req: &BrowseRequest) -> Result<&'a TableMeta, AppError> {
    cat.get(&(req.schema.clone(), req.table.clone())).ok_or_else(|| not_found(&req.schema, &req.table))
}

/// The columns a page returns: the requested ones (checked, without repeats), else all.
fn projected<'a>(meta: &'a TableMeta, req: &BrowseRequest) -> Result<Vec<&'a BrowseColumn>, AppError> {
    if req.columns.is_empty() {
        return Ok(meta.columns.iter().collect());
    }
    let mut out: Vec<&BrowseColumn> = Vec::new();
    for name in &req.columns {
        let col = meta.column(name).ok_or_else(|| AppError::Invalid(format!("Unknown column {name}")))?;
        if !out.iter().any(|c| c.name == col.name) {
            out.push(col);
        }
    }
    Ok(out)
}

/// The ORDER BY of a page: the requested keys, then the primary key (else the row id) so that
/// pages never overlap. Also returns the applied keys and whether the order is stable.
pub fn page_order(d: Dialect, meta: &TableMeta, req: &BrowseRequest) -> Result<(String, Vec<AppliedSort>, bool), AppError> {
    let keys: Vec<SortKey> = if req.sort.is_empty() { req.order_by.iter().cloned().collect() } else { req.sort.clone() };
    if keys.len() > MAX_SORT {
        return Err(AppError::Invalid(format!("Rows can be sorted by {MAX_SORT} columns at most")));
    }
    let alias = d.quote(ALIAS);
    let column = |name: &str| format!("{alias}.{}", d.quote(name));
    let mut items = Vec::new();
    let mut applied: Vec<AppliedSort> = Vec::new();
    for k in keys {
        let col = meta.column(&k.column).ok_or_else(|| AppError::Invalid(format!("Unknown column {}", k.column)))?;
        if !d.sortable(col.kind, &col.type_name) {
            return Err(AppError::Invalid(format!("Rows cannot be sorted by “{}” ({})", col.name, col.type_name)));
        }
        if applied.iter().any(|a| a.column == col.name) {
            continue;
        }
        items.push(d.order_item(&column(&col.name), k.desc, col.nullable));
        applied.push(AppliedSort { column: col.name.clone(), desc: k.desc, tie: false });
    }
    let mut stable = true;
    if !meta.primary_key.is_empty() {
        for pk in &meta.primary_key {
            if applied.iter().any(|a| &a.column == pk) {
                continue;
            }
            let nullable = meta.column(pk).is_some_and(|c| c.nullable);
            items.push(d.order_item(&column(pk), false, nullable));
            applied.push(AppliedSort { column: pk.clone(), desc: false, tie: true });
        }
    } else if let Some(row_id) = &meta.row_id {
        items.push(format!("{alias}.{row_id}"));
    } else {
        stable = false;
    }
    Ok((items.join(", "), applied, stable))
}

/// The statement for one page of rows (`limit + 1` rows, to learn whether there are more).
pub fn plan_page(d: Dialect, cat: &Catalog, req: &BrowseRequest) -> Result<Stmt, AppError> {
    rows_stmt(d, cat, req, req.limit.clamp(1, MAX_LIMIT) + 1, req.offset)
}

/// `fetch` matching rows from `offset`, filtered and in page order, every value as text.
fn rows_stmt(d: Dialect, cat: &Catalog, req: &BrowseRequest, fetch: u32, offset: u64) -> Result<Stmt, AppError> {
    let meta = meta_of(cat, req)?;
    let mut r = Render::new(d);
    let filter = combine(req.filter.as_ref(), &req.filters);
    let cond = where_clause(&mut r, &Scope::new(meta, ALIAS).with_catalog(cat), filter.as_ref())?;
    let (order, _, _) = page_order(d, meta, req)?;
    let alias = d.quote(ALIAS);
    let select = projected(meta, req)?.iter().map(|c| d.select_text(&format!("{alias}.{}", d.quote(&c.name)), &c.type_name)).collect::<Vec<_>>().join(", ");
    let mut sql = format!("SELECT {select} FROM {} AS {alias}", meta.qualified);
    if let Some(c) = cond {
        sql.push_str(&format!(" WHERE {c}"));
    }
    sql.push_str(&d.paging(&order, fetch, offset));
    Ok(Stmt { sql, params: r.params, timeout_s: req.timeout(), optional: false })
}

/// Rows exported at most (more are reported, not written).
pub const MAX_EXPORT_ROWS: u32 = 50_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    /// Its filter, sort and columns; its page is ignored (export starts at the first row).
    pub request: BrowseRequest,
    #[serde(default)]
    pub max_rows: Option<u32>,
}

impl ExportRequest {
    pub fn max_rows(&self) -> u32 {
        self.max_rows.unwrap_or(MAX_EXPORT_ROWS).clamp(1, MAX_EXPORT_ROWS)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub columns: Vec<BrowseColumn>,
    /// Whole values (not shortened as in pages); `None` is NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// More rows match than `maxRows`: only the first ones are here.
    pub truncated: bool,
    pub elapsed_ms: u64,
}

/// The matching rows for an export: from the first, in page order, `max + 1` to tell there are more.
pub fn plan_export(d: Dialect, cat: &Catalog, req: &ExportRequest) -> Result<Stmt, AppError> {
    rows_stmt(d, cat, &req.request, req.max_rows() + 1, 0)
}

pub fn finish_export(cat: &Catalog, req: &ExportRequest, ran: Vec<Ran>, started: Instant) -> Result<ExportResult, AppError> {
    let meta = meta_of(cat, &req.request)?;
    let mut rows = match ran.into_iter().next() {
        Some(Ran::Rows(rows)) => rows,
        Some(Ran::Failed(e)) => return Err(e),
        _ => return Err(AppError::Invalid("The rows could not be read".into())),
    };
    let max = req.max_rows() as usize;
    let truncated = rows.len() > max;
    rows.truncate(max);
    Ok(ExportResult { columns: projected(meta, &req.request)?.into_iter().cloned().collect(), rows, truncated, elapsed_ms: started.elapsed().as_millis() as u64 })
}

/// The rows shown, as SQL to read or run elsewhere ("Copy as SQL"): the filter with its values
/// written in as escaped literals, the requested sort (not the tie-breaker), all columns (or
/// the projection), no paging.
pub fn plan_sql_text(d: Dialect, cat: &Catalog, req: &BrowseRequest) -> Result<String, AppError> {
    let meta = meta_of(cat, req)?;
    let mut r = Render::new(d);
    let filter = combine(req.filter.as_ref(), &req.filters);
    let cond = where_clause(&mut r, &Scope::new(meta, ALIAS).with_catalog(cat), filter.as_ref())?;
    let (_, applied, _) = page_order(d, meta, req)?;
    let alias = d.quote(ALIAS);
    let columns = if req.columns.is_empty() {
        "*".to_string()
    } else {
        projected(meta, req)?.iter().map(|c| format!("{alias}.{}", d.quote(&c.name))).collect::<Vec<_>>().join(", ")
    };
    let mut sql = format!("SELECT {columns}\nFROM {} AS {alias}", meta.qualified);
    if let Some(c) = cond {
        sql.push_str(&format!("\nWHERE {c}"));
    }
    let order: Vec<String> = applied
        .iter()
        .filter(|a| !a.tie)
        .map(|a| d.order_item(&format!("{alias}.{}", d.quote(&a.column)), a.desc, meta.column(&a.column).is_none_or(|c| c.nullable)))
        .collect();
    if !order.is_empty() {
        sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
    }
    Ok(d.inline_params(&sql, &r.params))
}

/// How many rows match a filter, counted up to `cap` (so a huge table answers quickly).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CountRequest {
    pub request: BrowseRequest,
    #[serde(default)]
    pub cap: Option<u64>,
}

pub const DEFAULT_COUNT_CAP: u64 = 100_000;
pub const MAX_COUNT_CAP: u64 = 10_000_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CountResult {
    pub count: u64,
    /// More rows match than `cap`; `count` is the cap.
    pub capped: bool,
    /// The count did not finish in time.
    pub timed_out: bool,
    pub elapsed_ms: u64,
    /// PostgreSQL plans to read the whole (large) table for this filter: no index serves it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan: Option<ScanNote>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanNote {
    pub table: String,
    /// The planner's estimate of the table's rows.
    pub rows: f64,
}

/// The planner's plan for the filter on `table` (aliased `t0`) reads all of it.
fn plans_full_scan(plan: &[Vec<Option<String>>]) -> bool {
    let alias = format!(" {ALIAS} ");
    plan.iter().flatten().flatten().any(|line| line.contains("Seq Scan on ") && (line.contains(&alias) || line.trim_end().ends_with(&format!(" {ALIAS}"))))
}

impl CountRequest {
    pub fn cap(&self) -> u64 {
        self.cap.unwrap_or(DEFAULT_COUNT_CAP).clamp(1, MAX_COUNT_CAP)
    }
}

/// Counts the matching rows up to `cap + 1` (so it can tell the cap was passed), optional:
/// a timeout is reported, not raised. On PostgreSQL, for a filter on a large table, also the
/// plan of the filter (`EXPLAIN`, nothing runs), to tell whether it reads the whole table.
pub fn plan_count(d: Dialect, cat: &Catalog, req: &CountRequest) -> Result<Vec<Stmt>, AppError> {
    let b = &req.request;
    let meta = meta_of(cat, b)?;
    let mut r = Render::new(d);
    let filter = combine(b.filter.as_ref(), &b.filters);
    let cond = where_clause(&mut r, &Scope::new(meta, ALIAS).with_catalog(cat), filter.as_ref())?;
    let alias = d.quote(ALIAS);
    let wher = cond.as_ref().map(|c| format!(" WHERE {c}")).unwrap_or_default();
    let n = req.cap() + 1;
    let sql = match d {
        Dialect::Mssql => format!("SELECT CONVERT(NVARCHAR(MAX), COUNT(*)) FROM (SELECT TOP ({n}) 1 AS x FROM {} AS {alias}{wher}) AS c", meta.qualified),
        Dialect::Postgres => format!("SELECT (count(*))::text FROM (SELECT 1 AS x FROM {} AS {alias}{wher} LIMIT {n}) AS c", meta.qualified),
        Dialect::Mysql | Dialect::Sqlite => format!("SELECT count(*) FROM (SELECT 1 AS x FROM {} AS {alias}{wher} LIMIT {n}) AS c", meta.qualified),
    };
    let mut out = vec![Stmt { sql, params: r.params.clone(), timeout_s: b.timeout(), optional: true }];
    if d == Dialect::Postgres && cond.is_some() && meta.row_estimate >= super::advisor::LARGE_TABLE_ROWS {
        let explain = format!("EXPLAIN SELECT 1 FROM {} AS {alias}{wher}", meta.qualified);
        out.push(Stmt { sql: explain, params: r.params, timeout_s: b.timeout().min(5), optional: true });
    }
    Ok(out)
}

pub fn finish_count(cat: &Catalog, req: &CountRequest, ran: Vec<Ran>, started: Instant) -> Result<CountResult, AppError> {
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mut ran = ran.into_iter();
    let mut out = match ran.next() {
        Some(Ran::Rows(rows)) => {
            let n: u64 = rows.first().and_then(|r| r.first()).cloned().flatten().and_then(|v| v.parse().ok()).unwrap_or(0);
            let cap = req.cap();
            CountResult { count: n.min(cap), capped: n > cap, timed_out: false, elapsed_ms, scan: None }
        }
        Some(Ran::Failed(e)) => return Err(e),
        _ => CountResult { count: 0, capped: false, timed_out: true, elapsed_ms, scan: None },
    };
    // The plan is a hint: when it could not be read, there is simply no note.
    if let Some(Ran::Rows(plan)) = ran.next()
        && plans_full_scan(&plan)
    {
        let meta = meta_of(cat, &req.request)?;
        out.scan = Some(ScanNote { table: meta.table.clone(), rows: meta.row_estimate });
    }
    Ok(out)
}

/// The page's rows and what was applied.
pub fn finish_page(d: Dialect, cat: &Catalog, req: &BrowseRequest, ran: Vec<Ran>, started: Instant) -> Result<BrowseResult, AppError> {
    let meta = meta_of(cat, req)?;
    let (_, sort, stable_order) = page_order(d, meta, req)?;
    let rows = match ran.into_iter().next() {
        Some(Ran::Rows(rows)) => rows,
        Some(Ran::Failed(e)) => return Err(e),
        _ => return Err(AppError::Invalid("The rows could not be read".into())),
    };
    let (rows, has_more, truncated_at) = cap_rows_at(rows, req.limit.clamp(1, MAX_LIMIT) as usize);
    Ok(BrowseResult {
        columns: projected(meta, req)?.into_iter().cloned().collect(),
        rows,
        has_more,
        row_estimate: meta.row_estimate,
        ordered_by: sort.iter().map(|s| s.column.clone()).collect(),
        sort,
        stable_order,
        truncated_cells: truncated_at.len() as u32,
        truncated_at,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// Columns of a table, view or foreign table, in attribute order (empty when it does not exist),
/// with the relation's kind (`r`, `p`, `v`, `m`, `f`). A domain is classified by its base type;
/// enums (also behind a domain) carry their labels.
pub async fn pg_columns_and_relkind(client: &Client, schema: &str, table: &str) -> Result<(Vec<BrowseColumn>, String), AppError> {
    let rows = client
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull,
                    bt.typtype::text, format_type(bt.oid, NULL), c.relkind::text,
                    CASE WHEN bt.typtype = 'e' THEN
                      (SELECT array_agg(e.enumlabel::text ORDER BY e.enumsortorder) FROM pg_enum e WHERE e.enumtypid = bt.oid)
                    END
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             JOIN pg_type t ON t.oid = a.atttypid
             JOIN pg_type bt ON bt.oid = CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.oid END
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
               AND a.attnum > 0 AND NOT a.attisdropped
             ORDER BY a.attnum",
            &[&schema, &table],
        )
        .await?;
    let relkind = rows.first().map(|r| r.get::<_, String>(5)).unwrap_or_default();
    let columns = rows
        .iter()
        .map(|r| {
            let enum_values: Option<Vec<String>> = r.get(6);
            let base: String = r.get(4);
            BrowseColumn {
                name: r.get(0),
                type_name: r.get(1),
                kind: if r.get::<_, String>(3) == "e" { ColKind::Enum } else { super::sql::classify(super::sql::Dialect::Postgres, &base) },
                nullable: !r.get::<_, bool>(2),
                enum_values,
            }
        })
        .collect();
    Ok((columns, relkind))
}

/// Columns of a table, view or foreign table, in attribute order (empty when it does not exist).
pub async fn pg_table_columns(client: &Client, schema: &str, table: &str) -> Result<Vec<BrowseColumn>, AppError> {
    Ok(pg_columns_and_relkind(client, schema, table).await?.0)
}

/// Primary-key columns in key order (empty without a primary key).
pub async fn pg_primary_key(client: &Client, schema: &str, table: &str) -> Result<Vec<String>, AppError> {
    Ok(client
        .query(
            "SELECT a.attname::text FROM pg_index ix
             JOIN pg_class c ON c.oid = ix.indrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             JOIN LATERAL unnest(ix.indkey) WITH ORDINALITY AS k(attnum, ord) ON TRUE
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum
             WHERE n.nspname = $1 AND c.relname = $2 AND ix.indisprimary ORDER BY k.ord",
            &[&schema, &table],
        )
        .await?
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect())
}

/// Planner estimate of a table's row count (0 when never analysed).
pub async fn pg_row_estimate(client: &Client, schema: &str, table: &str) -> Result<f64, AppError> {
    Ok(client
        .query_opt(
            "SELECT GREATEST(c.reltuples, 0)::float8 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .await?
        .map(|r| r.get(0))
        .unwrap_or(0.0))
}

/// Planner estimates of every table's row count, by `(schema, table)`: one query, for ordering
/// work over many tables.
pub async fn pg_row_estimates(client: &Client) -> Result<std::collections::HashMap<(String, String), f64>, AppError> {
    Ok(client
        .query(
            "SELECT n.nspname::text, c.relname::text, GREATEST(c.reltuples, 0)::float8 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE c.relkind IN ('r', 'p', 'm') AND n.nspname NOT IN ('pg_catalog', 'information_schema')",
            &[],
        )
        .await?
        .iter()
        .map(|r| ((r.get(0), r.get(1)), r.get(2)))
        .collect())
}

/// Runs one SELECT whose columns are all text, in a read-only transaction with a timeout.
pub async fn pg_fetch_text(client: &mut Client, sql: &str, params: &[String], timeout_s: u32) -> Result<Vec<Vec<Option<String>>>, AppError> {
    let values: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params.iter().map(|v| v as &(dyn tokio_postgres::types::ToSql + Sync)).collect();
    let tx = client.transaction().await?;
    tx.batch_execute(&format!("SET TRANSACTION READ ONLY; SET LOCAL statement_timeout = '{timeout_s}s'")).await?;
    let result = tx.query(sql, &values).await;
    tx.rollback().await?;
    Ok(result?.iter().map(|r| (0..r.len()).map(|i| r.get::<_, Option<String>>(i)).collect()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::filter::Op;
    use crate::db::sql::classify;

    fn catalog(d: Dialect, cols: &[(&str, &str, bool)], pk: &[&str], row_id: Option<&str>) -> Catalog {
        let meta = TableMeta {
            qualified: d.qualified("public", "users"),
            schema: "public".into(),
            table: "users".into(),
            columns: cols.iter().map(|(n, t, nullable)| BrowseColumn { name: n.to_string(), type_name: t.to_string(), kind: classify(d, t), nullable: *nullable, enum_values: None }).collect(),
            primary_key: pk.iter().map(|s| s.to_string()).collect(),
            row_id: row_id.map(str::to_string),
            ..Default::default()
        };
        Catalog::from([(("public".to_string(), "users".to_string()), meta)])
    }

    fn request() -> BrowseRequest {
        BrowseRequest { schema: "public".into(), table: "users".into(), limit: 100, offset: 200, ..Default::default() }
    }

    #[test]
    fn page_per_engine_with_filters_and_stable_order() {
        let mut req = request();
        req.filters = vec![BrowseFilter { column: "org_id".into(), value: Some("7".into()) }];
        req.filter = Some(FilterNode::Cond { id: "c".into(), column: "role".into(), op: Op::Contains, args: vec!["adm".into()], cs: false });
        req.sort = vec![SortKey { column: "role".into(), desc: true }];
        let pg = catalog(Dialect::Postgres, &[("id", "integer", false), ("org_id", "integer", true), ("role", "text", true)], &["id"], Some("ctid"));
        let st = plan_page(Dialect::Postgres, &pg, &req).unwrap();
        assert_eq!(
            st.sql,
            "SELECT (\"t0\".\"id\")::text, (\"t0\".\"org_id\")::text, (\"t0\".\"role\")::text FROM \"public\".\"users\" AS \"t0\" \
             WHERE (\"t0\".\"org_id\" = ($1::text)::integer AND \"t0\".\"role\" ILIKE $2 ESCAPE '!') \
             ORDER BY \"t0\".\"role\" DESC NULLS LAST, \"t0\".\"id\" LIMIT 101 OFFSET 200"
        );
        assert_eq!(st.params, vec!["7", "%adm%"]);
        let my = catalog(Dialect::Mysql, &[("id", "int(11)", false), ("org_id", "int(11)", true), ("role", "varchar(20)", true)], &["id"], None);
        assert_eq!(
            plan_page(Dialect::Mysql, &my, &req).unwrap().sql,
            "SELECT `t0`.`id`, `t0`.`org_id`, `t0`.`role` FROM `public`.`users` AS `t0` \
             WHERE (`t0`.`org_id` = CAST(? AS SIGNED) AND `t0`.`role` LIKE ? ESCAPE '!') \
             ORDER BY `t0`.`role` DESC, `t0`.`id` LIMIT 101 OFFSET 200"
        );
        let ms = catalog(Dialect::Mssql, &[("id", "int", false), ("org_id", "int", true), ("role", "nvarchar", true)], &["id"], None);
        assert_eq!(
            plan_page(Dialect::Mssql, &ms, &req).unwrap().sql,
            "SELECT CONVERT(NVARCHAR(MAX), [t0].[id]), CONVERT(NVARCHAR(MAX), [t0].[org_id]), CONVERT(NVARCHAR(MAX), [t0].[role]) FROM [public].[users] AS [t0] \
             WHERE ([t0].[org_id] = @P1 AND [t0].[role] LIKE @P2 ESCAPE '!') \
             ORDER BY [t0].[role] DESC, [t0].[id] OFFSET 200 ROWS FETCH NEXT 101 ROWS ONLY"
        );
        let lite = catalog(Dialect::Sqlite, &[("id", "integer", false), ("org_id", "integer", true), ("role", "text", true)], &[], Some("rowid"));
        req.sort = vec![SortKey { column: "org_id".into(), desc: false }];
        assert!(plan_page(Dialect::Sqlite, &lite, &req).unwrap().sql.ends_with("ORDER BY \"t0\".\"org_id\" ASC NULLS LAST, \"t0\".rowid LIMIT 101 OFFSET 200"));
    }

    #[test]
    fn sql_text_has_the_values_written_in() {
        let pg = catalog(Dialect::Postgres, &[("id", "integer", false), ("org_id", "integer", true), ("role", "text", true)], &["id"], None);
        let mut req = request();
        req.filter = Some(FilterNode::Group {
            id: "g".into(),
            op: crate::db::filter::BoolOp::And,
            not: false,
            items: vec![
                FilterNode::Cond { id: "a".into(), column: "role".into(), op: Op::Contains, args: vec!["o'k%".into()], cs: false },
                FilterNode::Cond { id: "b".into(), column: "org_id".into(), op: Op::In, args: vec!["1".into(), "2".into()], cs: false },
            ],
        });
        req.sort = vec![SortKey { column: "role".into(), desc: true }];
        assert_eq!(
            plan_sql_text(Dialect::Postgres, &pg, &req).unwrap(),
            "SELECT *\nFROM \"public\".\"users\" AS \"t0\"\nWHERE (\"t0\".\"role\" ILIKE '%o''k!%%' ESCAPE '!' AND \"t0\".\"org_id\" IN (('1'::text)::integer, ('2'::text)::integer))\nORDER BY \"t0\".\"role\" DESC NULLS LAST"
        );
        req.columns = vec!["id".into()];
        req.sort = vec![];
        req.filter = None;
        assert_eq!(plan_sql_text(Dialect::Postgres, &pg, &req).unwrap(), "SELECT \"t0\".\"id\"\nFROM \"public\".\"users\" AS \"t0\"");
    }

    /// The SQL text, run as it is, returns the rows the bound query returns.
    #[test]
    fn sql_text_runs_on_sqlite() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'O''Neil'), (2, 'a?b'), (3, '50%'), (4, NULL);").unwrap();
        let mut cat = Catalog::new();
        cat.insert(("main".into(), "t".into()), crate::db::catalog::sqlite_meta(&conn, "t").unwrap().unwrap());
        let mut req = BrowseRequest { schema: "main".into(), table: "t".into(), limit: 100, ..Default::default() };
        let ids = |sql: &str, params: &[String]| -> Vec<i64> {
            let mut st = conn.prepare(sql).unwrap();
            st.query_map(rusqlite::params_from_iter(params.iter()), |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        for (op, arg) in [(Op::Contains, "'"), (Op::Eq, "a?b"), (Op::Contains, "%"), (Op::StartsWith, "o'")] {
            req.filter = Some(FilterNode::Cond { id: "c".into(), column: "name".into(), op, args: vec![arg.into()], cs: false });
            let text = plan_sql_text(Dialect::Sqlite, &cat, &req).unwrap();
            let bound = plan_page(Dialect::Sqlite, &cat, &req).unwrap();
            let bound_ids = ids(&bound.sql.replace("SELECT \"t0\".\"id\", \"t0\".\"name\"", "SELECT \"t0\".\"id\""), &bound.params);
            assert_eq!(ids(&text.replace("SELECT *", "SELECT \"t0\".\"id\""), &[]), bound_ids, "{text}");
            assert!(!bound_ids.is_empty(), "{arg}");
        }
    }

    #[test]
    fn export_reads_from_the_first_row_without_page_limits() {
        let pg = catalog(Dialect::Postgres, &[("id", "integer", false), ("role", "text", true)], &["id"], None);
        let mut req = ExportRequest { request: request(), max_rows: Some(2) };
        req.request.filter = Some(FilterNode::Cond { id: "c".into(), column: "role".into(), op: Op::Eq, args: vec!["admin".into()], cs: false });
        let st = plan_export(Dialect::Postgres, &pg, &req).unwrap();
        assert!(st.sql.ends_with("WHERE \"t0\".\"role\" = ($1::text)::text ORDER BY \"t0\".\"id\" LIMIT 3 OFFSET 0"), "{}", st.sql);
        let long = "x".repeat(MAX_CELL_CHARS + 10);
        let rows = vec![vec![Some("1".into()), Some(long.clone())], vec![Some("2".into()), None], vec![Some("3".into()), None]];
        let out = finish_export(&pg, &req, vec![Ran::Rows(rows)], Instant::now()).unwrap();
        assert!(out.truncated);
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[0][1].as_deref(), Some(long.as_str()), "values are not shortened");
        req.max_rows = Some(10_000_000);
        assert_eq!(req.max_rows(), MAX_EXPORT_ROWS);
    }

    #[test]
    fn projection_returns_the_requested_columns_only() {
        let pg = catalog(Dialect::Postgres, &[("id", "integer", false), ("org_id", "integer", true), ("role", "text", true)], &["id"], None);
        let mut req = request();
        req.columns = vec!["role".into(), "id".into(), "role".into()];
        let st = plan_page(Dialect::Postgres, &pg, &req).unwrap();
        assert!(st.sql.starts_with("SELECT (\"t0\".\"role\")::text, (\"t0\".\"id\")::text FROM"), "{}", st.sql);
        let ran = vec![Ran::Rows(vec![vec![Some("admin".into()), Some("1".into())]])];
        let page = finish_page(Dialect::Postgres, &pg, &req, ran, Instant::now()).unwrap();
        assert_eq!(page.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["role", "id"]);
        req.columns = vec!["nope".into()];
        assert!(plan_page(Dialect::Postgres, &pg, &req).is_err());
    }

    #[test]
    fn sort_keys_tie_breakers_and_limits() {
        let pg = catalog(Dialect::Postgres, &[("a", "integer", false), ("b", "integer", false), ("doc", "json", true)], &["a", "b"], None);
        let mut req = request();
        req.sort = vec![SortKey { column: "b".into(), desc: true }];
        let (order, applied, stable) = page_order(Dialect::Postgres, &pg[&("public".to_string(), "users".to_string())], &req).unwrap();
        assert_eq!(order, "\"t0\".\"b\" DESC, \"t0\".\"a\"");
        assert_eq!(applied, vec![AppliedSort { column: "b".into(), desc: true, tie: false }, AppliedSort { column: "a".into(), desc: false, tie: true }]);
        assert!(stable);
        req.sort = vec![SortKey { column: "doc".into(), desc: false }];
        assert!(plan_page(Dialect::Postgres, &pg, &req).unwrap_err().to_string().contains("cannot be sorted"));
        req.sort = vec![SortKey { column: "nope".into(), desc: false }];
        assert!(plan_page(Dialect::Postgres, &pg, &req).is_err());
        req.sort = (0..=MAX_SORT).map(|_| SortKey { column: "a".into(), desc: false }).collect();
        assert!(plan_page(Dialect::Postgres, &pg, &req).is_err());
        // No key, no row id: SQL Server still needs an ORDER BY for paging, and the order is unstable.
        let ms = catalog(Dialect::Mssql, &[("x", "int", true)], &[], None);
        let req = request();
        assert!(plan_page(Dialect::Mssql, &ms, &req).unwrap().sql.ends_with("ORDER BY (SELECT NULL) OFFSET 200 ROWS FETCH NEXT 101 ROWS ONLY"));
        assert!(!page_order(Dialect::Mssql, &ms[&("public".to_string(), "users".to_string())], &req).unwrap().2);
    }

    #[test]
    fn capped_counts_per_engine() {
        let mut b = request();
        b.filter = Some(FilterNode::Cond { id: "c".into(), column: "id".into(), op: Op::Gt, args: vec!["5".into()], cs: false });
        let req = CountRequest { request: b, cap: Some(1000) };
        let pg = catalog(Dialect::Postgres, &[("id", "integer", false)], &["id"], None);
        let st = plan_count(Dialect::Postgres, &pg, &req).unwrap();
        assert_eq!(st.len(), 1, "a small table: no plan asked for");
        assert_eq!(st[0].sql, "SELECT (count(*))::text FROM (SELECT 1 AS x FROM \"public\".\"users\" AS \"t0\" WHERE \"t0\".\"id\" > ($1::text)::integer LIMIT 1001) AS c");
        assert!(st[0].optional);
        let ms = catalog(Dialect::Mssql, &[("id", "int", false)], &["id"], None);
        assert_eq!(
            plan_count(Dialect::Mssql, &ms, &req).unwrap()[0].sql,
            "SELECT CONVERT(NVARCHAR(MAX), COUNT(*)) FROM (SELECT TOP (1001) 1 AS x FROM [public].[users] AS [t0] WHERE [t0].[id] > @P1) AS c"
        );
        let started = Instant::now();
        let rows = |n: &str| vec![Ran::Rows(vec![vec![Some(n.to_string())]])];
        assert!(finish_count(&pg, &req, rows("1001"), started).unwrap().capped);
        assert_eq!(finish_count(&pg, &req, rows("1001"), started).unwrap().count, 1000);
        assert_eq!(finish_count(&pg, &req, rows("12"), started).unwrap(), CountResult { count: 12, capped: false, timed_out: false, elapsed_ms: 0, scan: None });
        assert!(finish_count(&pg, &req, vec![Ran::TimedOut], started).unwrap().timed_out);
    }

    #[test]
    fn a_full_scan_of_a_large_table_is_noted() {
        let mut b = request();
        b.filter = Some(FilterNode::Cond { id: "c".into(), column: "id".into(), op: Op::Gt, args: vec!["5".into()], cs: false });
        let req = CountRequest { request: b, cap: Some(1000) };
        let mut pg = catalog(Dialect::Postgres, &[("id", "integer", false)], &["id"], None);
        pg.get_mut(&("public".to_string(), "users".to_string())).unwrap().row_estimate = 1_200_000.0;
        let st = plan_count(Dialect::Postgres, &pg, &req).unwrap();
        assert_eq!(st[1].sql, "EXPLAIN SELECT 1 FROM \"public\".\"users\" AS \"t0\" WHERE \"t0\".\"id\" > ($1::text)::integer");
        assert_eq!(st[1].params, vec!["5"]);
        let started = Instant::now();
        let plan = |lines: &[&str]| Ran::Rows(lines.iter().map(|l| vec![Some(l.to_string())]).collect());
        let count = Ran::Rows(vec![vec![Some("7".into())]]);
        let seq = finish_count(&pg, &req, vec![count, plan(&["Seq Scan on users t0  (cost=0.00..20834.00 rows=400000 width=4)", "  Filter: (id > 5)"])], started).unwrap();
        assert_eq!(seq.scan, Some(ScanNote { table: "users".into(), rows: 1_200_000.0 }));
        let count = Ran::Rows(vec![vec![Some("7".into())]]);
        let idx = finish_count(&pg, &req, vec![count, plan(&["Index Only Scan using users_pkey on users t0  (cost=0.42..8.44 rows=1 width=4)", "  Index Cond: (id > 5)"])], started).unwrap();
        assert_eq!(idx.scan, None);
        // A related table read in full is not this table's scan.
        let count = Ran::Rows(vec![vec![Some("7".into())]]);
        let other = finish_count(&pg, &req, vec![count, plan(&["Hash Semi Join", "  ->  Index Scan using users_pkey on users t0", "  ->  Seq Scan on orders _r1"])], started).unwrap();
        assert_eq!(other.scan, None);
        // No filter: counting everything reads everything anyway, no plan asked.
        let all = CountRequest { request: request(), cap: Some(1000) };
        assert_eq!(plan_count(Dialect::Postgres, &pg, &all).unwrap().len(), 1);
    }

    #[test]
    fn truncation() {
        let (s, cut) = truncate_cell("x".repeat(MAX_CELL_CHARS + 10));
        assert!(cut);
        assert_eq!(s.chars().count(), MAX_CELL_CHARS + 1);
        let (s, cut) = truncate_cell("é".repeat(10));
        assert!(!cut);
        assert_eq!(s, "é".repeat(10));
        let (rows, more, at) = cap_rows_at(vec![vec![Some("a".into()), Some("x".repeat(MAX_CELL_CHARS + 1))], vec![None, None]], 1);
        assert_eq!((rows.len(), more, at), (1, true, vec![[0, 1]]));
    }
}
