//! Linked code tools: which files of the code folder linked to a connection read or write its
//! tables and columns. The folder is the one the user chose in xdiagram (connection → Linked
//! code); it is only read, and the index is shared with the app (`<app data>/code-index/`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use xdiagram_core::code::lookup::SchemaNames;
use xdiagram_core::code::flows::{self, NewFlow};
use xdiagram_core::code::{CodeIndex, CodeUsage, Confidence, UsageKind, folders, index_code};
use xdiagram_core::profiles::database_key;

use crate::access::Conn;
use crate::server::{MAX_REPLY_LEN, ToolResult, XdiagramServer, text};

/// The files that write, read, and model or migrate one table.
type TableFiles<'a> = (BTreeSet<&'a str>, BTreeSet<&'a str>, BTreeSet<&'a str>);

/// Files listed per table in the code map (the rest are counted).
const MAP_FILES: usize = 8;
/// The files that touch the most tables, in the code map.
const HUBS: usize = 15;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CodeMapArgs {
    /// The saved connection: its name as list_connections shows it, or its id.
    pub connection: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CodeUsagesArgs {
    /// The saved connection: its name as list_connections shows it, or its id.
    pub connection: String,
    /// The table (`schema.table` or `table`).
    pub table: String,
    /// Only the places that name this column.
    #[serde(default)]
    pub column: Option<String>,
    /// Also short or common table names found alone in a string (low confidence). Default false.
    #[serde(default)]
    pub include_weak: bool,
    /// A long answer comes in parts: 1 (default), 2, …
    #[serde(default)]
    pub part: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FlowArgs {
    /// The saved connection: its name as list_connections shows it, or its id.
    pub connection: String,
    /// The flow's name, as list_flows gives it.
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveFlowArgs {
    /// The saved connection: its name as list_connections shows it, or its id.
    pub connection: String,
    /// Short name, becomes the file name: `place-order` → docs/flows/place-order.md.
    pub name: String,
    /// What the action is, for people: "Place an order".
    pub title: String,
    /// The diagram in Mermaid, without ``` fences: a sequenceDiagram (preferred for an action's life
    /// cycle: actor, API, services, each table read or written in order) or a flowchart.
    pub mermaid: String,
    /// The tables the action reads or writes, as list_tables names them.
    pub tables: Vec<String>,
    /// A paragraph or two: what triggers the action, what it changes, where the code is (file:line).
    #[serde(default)]
    pub summary: String,
    /// Overwrite a flow of the same name. Default false.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Serialize)]
struct Use<'a> {
    line: u32,
    kind: UsageKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<&'a str>,
    via: xdiagram_core::code::Via,
    confidence: Confidence,
    code: &'a str,
}

#[derive(Serialize)]
struct FileUses<'a> {
    file: &'a str,
    uses: Vec<Use<'a>>,
}

fn kind_name(kind: UsageKind) -> &'static str {
    match kind {
        UsageKind::Read => "read",
        UsageKind::Write => "write",
        UsageKind::Model => "model",
        UsageKind::Migration => "migration",
        UsageKind::Reference => "reference",
    }
}

impl XdiagramServer {
    /// The connection's linked folder, checked against the folders the user chose in the app.
    fn code_folder(&self, conn: &Conn) -> Result<PathBuf, String> {
        if conn.profile.code_path.trim().is_empty() {
            return Err(format!(
                "No code folder is linked to \"{}\". The user can link one in xdiagram: Connect → edit the connection → Linked code.",
                conn.name()
            ));
        }
        folders::allowed(self.access().data_dir(), &conn.profile.code_path).map_err(|e| e.to_string())
    }

    /// The linked folder for flows: reading needs MCP access only, writing the connection's
    /// "save flows" permission too.
    fn flows_folder(&self, conn: &Conn, write: bool) -> Result<PathBuf, String> {
        let root = self.code_folder(conn)?;
        if write && !conn.profile.mcp.write_flows {
            return Err(format!(
                "Saving flows is off for \"{}\". The user can allow it in xdiagram: Connect → edit the connection → AI agents → \"Agents may save action flows\". Until then, show the flow to the user instead.",
                conn.name()
            ));
        }
        Ok(root)
    }

    /// Indexes the connection's linked folder (unchanged files come from the shared cache).
    pub(crate) async fn code_index(&self, conn: &Conn, ct: &CancellationToken) -> Result<(Arc<xdiagram_core::db::DatabaseSchema>, CodeIndex), String> {
        let root = self.code_folder(conn)?;
        let schema = self.cache.get(conn, false, ct).await?;
        let cache = self.access().data_dir().join("code-index");
        let key = database_key(&conn.profile);
        let for_index = schema.clone();
        let stop = ct.clone();
        let index = tokio::task::spawn_blocking(move || index_code(&root, &for_index, Some(&cache), &key, &|| stop.is_cancelled()))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok((schema, index))
    }
}

#[tool_router(router = code_router, vis = "pub(crate)")]
impl XdiagramServer {
    #[tool(
        name = "get_code_map",
        description = "How the code folder the user linked to this database uses its tables: ORM models and the tables they map, which files write and read each table, the files that touch the most tables (where the logic lives: start reading there), and tables no code names. Start here to work out what happens to the data when a user does something; then find_code_usages on the tables involved, and read those files.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_code_map(&self, Parameters(args): Parameters<CodeMapArgs>, ct: CancellationToken) -> ToolResult {
        let conn = self.conn(&args.connection)?;
        let (schema, index) = self.code_index(&conn, &ct).await?;
        let strong: Vec<&CodeUsage> = index.usages.iter().filter(|u| u.confidence != Confidence::Low).collect();

        let mut per_table: BTreeMap<&str, TableFiles> = BTreeMap::new();
        let mut per_file: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for u in &strong {
            let (writers, readers, others) = per_table.entry(&u.table).or_default();
            match u.kind {
                UsageKind::Write => writers.insert(&u.file),
                UsageKind::Read => readers.insert(&u.file),
                _ => others.insert(&u.file),
            };
            if matches!(u.kind, UsageKind::Read | UsageKind::Write) {
                per_file.entry(&u.file).or_default().insert(&u.table);
            }
        }
        let cap = |files: &BTreeSet<&str>| {
            let mut list: Vec<String> = files.iter().take(MAP_FILES).map(|f| f.to_string()).collect();
            if files.len() > MAP_FILES {
                list.push(format!("… {} more", files.len() - MAP_FILES));
            }
            list
        };
        let tables: Vec<_> = per_table
            .iter()
            .map(|(table, (w, r, o))| json!({ "table": table, "writtenIn": cap(w), "readIn": cap(r), "modelsAndMigrations": cap(o) }))
            .collect();
        let mut hubs: Vec<(&str, &BTreeSet<&str>)> = per_file.iter().map(|(f, t)| (*f, t)).collect();
        hubs.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
        let hubs: Vec<_> = hubs.iter().take(HUBS).map(|(f, t)| json!({ "file": f, "tables": t })).collect();
        let names = SchemaNames::new(&schema);
        let unreferenced: Vec<&str> = names.tables().filter(|t| !per_table.contains_key(t)).collect::<BTreeSet<_>>().into_iter().collect();
        let models: Vec<_> = index
            .models
            .iter()
            .map(|m| json!({ "class": m.class, "table": m.table, "file": format!("{}:{}", m.file, m.line), "via": m.via, "fields": m.fields.len() }))
            .collect();
        let mut reply = json!({
            "folder": index.root,
            "filesScanned": index.files_scanned,
            "partlyRead": index.truncated,
            "models": models,
            "tables": tables,
            "busiestFiles": hubs,
            "notInCode": unreferenced,
            "note": "Found by reading SQL in strings and .sql files and ORM models (Prisma, TypeORM, Django, SQLAlchemy, EF Core, JPA, Doctrine, Ecto); code that builds names at run time is not seen. Paths are relative to the folder.",
        });
        if reply.to_string().len() > MAX_REPLY_LEN {
            reply["tables"] = json!(per_table.iter().map(|(t, (w, r, _))| json!({ "table": t, "writers": w.len(), "readers": r.len() })).collect::<Vec<_>>());
            reply["note"] = json!("Many tables: only counts per table here; find_code_usages gives a table's files.");
        }
        if reply.to_string().len() > MAX_REPLY_LEN {
            reply["models"] = json!(format!("{} models; find_code_usages lists a table's model as kind \"model\"", index.models.len()));
            reply["notInCode"] = json!(format!("{} tables", unreferenced.len()));
        }
        text(reply.to_string())
    }

    #[tool(
        name = "find_code_usages",
        description = "The places in the linked code folder that use a table (or one column): file, line, what the code does there (read, write, model, migration, reference), how it was found and the line of code. Writes come first. Read the files it points to for the details of what happens.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn find_code_usages(&self, Parameters(args): Parameters<CodeUsagesArgs>, ct: CancellationToken) -> ToolResult {
        let conn = self.conn(&args.connection)?;
        let (schema, index) = self.code_index(&conn, &ct).await?;
        let names = SchemaNames::new(&schema);
        let parts: Vec<&str> = args.table.split('.').collect();
        let Some(table) = names.table(&parts).map(str::to_string) else {
            return Err(format!("\"{}\" is not a table of {}; list_tables shows them.", args.table, conn.name()));
        };
        let column = match &args.column {
            Some(c) => Some(names.column(&table, c).ok_or_else(|| format!("{table} has no column \"{c}\"; describe_table shows its columns."))?.to_string()),
            None => None,
        };
        let hits: Vec<&CodeUsage> = index
            .usages
            .iter()
            .filter(|u| u.table == table && (args.include_weak || u.confidence != Confidence::Low) && column.as_ref().is_none_or(|c| u.column.as_ref() == Some(c)))
            .collect();
        let what = column.as_ref().map_or(table.clone(), |c| format!("{table}.{c}"));
        if hits.is_empty() {
            return text(json!({ "table": what, "files": [], "note": "No code in the folder names it (code that builds names at run time is not seen)." }).to_string());
        }
        // Files that write first, then read, then the rest.
        let mut files: BTreeMap<&str, Vec<&CodeUsage>> = BTreeMap::new();
        for u in &hits {
            files.entry(&u.file).or_default().push(u);
        }
        let order = |k: UsageKind| match k {
            UsageKind::Write => 0,
            UsageKind::Read => 1,
            UsageKind::Model => 2,
            UsageKind::Migration => 3,
            UsageKind::Reference => 4,
        };
        let rank = |list: &Vec<&CodeUsage>| list.iter().map(|u| order(u.kind)).min().unwrap_or(9);
        let mut ordered: Vec<(&str, Vec<&CodeUsage>)> = files.into_iter().collect();
        ordered.sort_by(|a, b| rank(&a.1).cmp(&rank(&b.1)).then(a.0.cmp(b.0)));
        let kinds: BTreeMap<&str, usize> = hits.iter().fold(BTreeMap::new(), |mut m, u| {
            *m.entry(kind_name(u.kind)).or_insert(0) += 1;
            m
        });

        // Split into parts by file, each under the reply limit.
        let budget = MAX_REPLY_LEN - 1_000;
        let mut pages: Vec<Vec<FileUses>> = vec![Vec::new()];
        let mut size = 0;
        for (file, list) in &ordered {
            let entry = FileUses {
                file,
                uses: list.iter().map(|u| Use { line: u.line, kind: u.kind, column: u.column.as_deref(), via: u.via, confidence: u.confidence, code: &u.snippet }).collect(),
            };
            let len = serde_json::to_string(&entry).map_or(0, |s| s.len());
            if size + len > budget && !pages.last().unwrap().is_empty() {
                pages.push(Vec::new());
                size = 0;
            }
            size += len;
            pages.last_mut().unwrap().push(entry);
        }
        let n = args.part.unwrap_or(1);
        let total = pages.len();
        let Some(page) = n.checked_sub(1).and_then(|i| pages.into_iter().nth(i)) else {
            return Err(format!("There are {total} part(s); `part` goes from 1 to {total}."));
        };
        let mut reply = json!({ "table": what, "files": ordered.len(), "uses": kinds, "byFile": page });
        if total > 1 {
            reply["part"] = json!(if n < total { format!("{n} of {total}: call again with part {} for more files", n + 1) } else { format!("{n} of {total}, the last") });
        }
        text(reply.to_string())
    }

    #[tool(
        name = "list_flows",
        description = "The action flows saved in the linked code folder (docs/flows/*.md): name, title, the tables each touches, and its summary. Check here before working out a flow that may already exist.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_flows(&self, Parameters(args): Parameters<CodeMapArgs>) -> ToolResult {
        let conn = self.conn(&args.connection)?;
        let root = self.flows_folder(&conn, false)?;
        let list = flows::list(&root).map_err(|e| e.to_string())?;
        let mut reply = json!({ "flows": list, "canSave": conn.profile.mcp.write_flows });
        if reply.to_string().len() > MAX_REPLY_LEN {
            reply["flows"] = json!(list.iter().map(|f| json!({ "name": f.name, "title": f.title })).collect::<Vec<_>>());
        }
        text(reply.to_string())
    }

    #[tool(
        name = "get_flow",
        description = "One saved action flow: its title, tables, summary and Mermaid diagram.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_flow(&self, Parameters(args): Parameters<FlowArgs>) -> ToolResult {
        let conn = self.conn(&args.connection)?;
        let root = self.flows_folder(&conn, false)?;
        let flow = flows::read(&root, &args.name).map_err(|e| e.to_string())?;
        crate::server::json_text(&flow)
    }

    #[tool(
        name = "save_flow",
        description = "Saves the life cycle of an action (what happens to the data when a user does something) as a Mermaid diagram in the linked code folder, docs/flows/<name>.md, where xdiagram draws it over the schema. Work it out first: get_code_map, find_code_usages on the tables involved, then read the code. Only when the user allowed saving flows for the connection; this is the server's only write, and only to that folder.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn save_flow(&self, Parameters(args): Parameters<SaveFlowArgs>, ct: CancellationToken) -> ToolResult {
        let conn = self.conn(&args.connection)?;
        let root = self.flows_folder(&conn, true)?;
        flows::check_mermaid(&args.mermaid)?;
        let schema = self.cache.get(&conn, false, &ct).await?;
        let names = SchemaNames::new(&schema);
        let mut tables = Vec::new();
        let mut unknown = Vec::new();
        for t in &args.tables {
            match names.table(&t.split('.').collect::<Vec<_>>()) {
                Some(key) if !tables.iter().any(|k: &String| k == key) => tables.push(key.to_string()),
                Some(_) => {}
                None => unknown.push(t.as_str()),
            }
        }
        if !unknown.is_empty() {
            return Err(format!("Not tables of {}: {}; list_tables shows them.", conn.name(), unknown.join(", ")));
        }
        let flow = NewFlow { name: &args.name, title: &args.title, mermaid: &args.mermaid, tables: &tables, summary: &args.summary };
        let saved = flows::save(&root, &flow, args.replace, &format!("xdiagram-mcp, {}", flows::today())).map_err(|e| e.to_string())?;
        text(json!({ "saved": saved.file, "name": saved.name, "tables": saved.tables, "note": "The user sees it in xdiagram's Flows tab." }).to_string())
    }
}
