//! The server as an MCP client sees it: the real binary over stdio, against a data folder of its
//! own (never the app's) with SQLite copies of the sample schema, so no database server is needed.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::{Value, json};

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    /// A data folder with `sample.db` (scripts/sample-schema.sqlite.sql) and these profiles.
    fn new(name: &str, profiles: impl FnOnce(&str) -> Value) -> Self {
        let dir = std::env::temp_dir().join(format!("xd-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("sample.db");
        let sql = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/sample-schema.sqlite.sql")).unwrap();
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(&sql).unwrap();
        drop(conn);
        let profiles = profiles(&db.to_string_lossy());
        std::fs::write(dir.join("connections.json"), json!({ "profiles": profiles }).to_string()).unwrap();
        Fixture { dir }
    }

    fn client(&self) -> Client {
        Client::start(&self.dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sqlite(id: &str, name: &str, path: &str, mcp: Value) -> Value {
    json!({ "id": id, "name": name, "engine": "sqlite", "path": path, "mcp": mcp })
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl Client {
    fn start(data_dir: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_xdiagram-mcp"))
            .arg("--data-dir")
            .arg(data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start xdiagram-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut client = Client { child, stdin, lines, next_id: 1 };
        let init = client.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "stdio-test", "version": "1" } }),
        );
        assert_eq!(init["serverInfo"]["name"], "xdiagram");
        client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        client
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(60)).expect("a reply within 60 s");
            let message: Value = serde_json::from_str(&line).expect("stdout carries JSON-RPC only");
            if message["id"] == json!(id) {
                assert!(message.get("error").is_none(), "{method}: {message}");
                return message["result"].clone();
            }
        }
    }

    /// A tool's text and whether it is an error result.
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let result = self.request("tools/call", json!({ "name": tool, "arguments": arguments }));
        let text = result["content"][0]["text"].as_str().unwrap_or_default().to_string();
        (text, result["isError"].as_bool().unwrap_or(false))
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> String {
        let (text, is_error) = self.call(tool, arguments);
        assert!(!is_error, "{tool} failed: {text}");
        text
    }

    fn ok_json(&mut self, tool: &str, arguments: Value) -> Value {
        let text = self.ok(tool, arguments);
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{tool}: not JSON ({e}): {text}"))
    }

    fn err(&mut self, tool: &str, arguments: Value) -> String {
        let (text, is_error) = self.call(tool, arguments);
        assert!(is_error, "{tool} should fail, got: {text}");
        text
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn lists_only_connections_open_to_agents() {
    let fx = Fixture::new("list", |db| {
        json!([
            sqlite("lite", "Sample", db, json!({ "enabled": true, "data": "masked" })),
            sqlite("off", "Hidden", db, json!({ "enabled": false })),
            { "id": "old", "name": "Legacy", "host": "localhost" }
        ])
    });
    let mut c = fx.client();
    let tools = c.request("tools/list", json!({}));
    let names: Vec<&str> = tools["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"list_connections") && names.contains(&"list_schemas"), "{names:?}");
    // The one write: a flow file in the linked code folder, when the user allows it.
    for tool in tools["tools"].as_array().unwrap() {
        assert_eq!(tool["annotations"]["readOnlyHint"], tool["name"] != "save_flow", "{} is read-only", tool["name"]);
    }

    let list = c.ok_json("list_connections", json!({}));
    let conns = list["connections"].as_array().unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!((conns[0]["name"].as_str(), conns[0]["data"].as_str()), (Some("Sample"), Some("masked")));
    assert!(list["note"].as_str().unwrap().contains("2 more"));

    assert_eq!(c.ok_json("list_schemas", json!({ "connection": "sample" }))["schemas"], json!(["main"]));
    assert!(c.err("list_schemas", json!({ "connection": "Hidden" })).contains("does not allow AI agents"));
    assert!(c.err("list_schemas", json!({ "connection": "off" })).contains("does not allow AI agents"));
    assert!(c.err("list_schemas", json!({ "connection": "Nope" })).contains("\"Sample\""));
}

#[test]
fn says_how_to_turn_agents_on_when_nothing_is_shared() {
    let fx = Fixture::new("none", |db| json!([sqlite("off", "Hidden", db, json!({ "enabled": false }))]));
    let mut c = fx.client();
    let list = c.ok_json("list_connections", json!({}));
    assert_eq!(list["connections"], json!([]));
    assert!(list["note"].as_str().unwrap().contains("turn on \"AI agents\""));
}

#[test]
fn reads_the_schema_as_dbml() {
    let fx = Fixture::new("schema", |db| json!([sqlite("lite", "Sample", db, json!({ "enabled": true, "data": "schema" }))]));
    let mut c = fx.client();

    let list = c.ok_json("list_tables", json!({ "connection": "Sample" }));
    assert_eq!(list["count"], 4);
    let memberships = list["tables"].as_array().unwrap().iter().find(|t| t["table"] == "memberships").unwrap();
    assert_eq!(memberships["references"], json!(["organizations", "users"]));
    assert_eq!(memberships["referencedBy"], json!(["project_members"]));
    assert_eq!(c.ok_json("list_tables", json!({ "connection": "Sample", "match": "MEMBER" }))["count"], 2);

    let all = c.ok("get_schema_dbml", json!({ "connection": "Sample" }));
    assert!(all.contains("Table \"users\" {") && all.contains("Ref "), "{all}");
    let part = c.ok("get_schema_dbml", json!({ "connection": "Sample", "tables": ["users"] }));
    assert!(part.contains("Table \"users\"") && !part.contains("Table \"memberships\"") && !part.contains("Ref "), "{part}");
    let near = c.ok("get_schema_dbml", json!({ "connection": "Sample", "tables": ["users"], "include_related": true }));
    assert!(near.contains("Table \"memberships\"") && near.contains("Ref ") && !near.contains("Table \"project_members\""), "{near}");
    assert!(c.err("get_schema_dbml", json!({ "connection": "Sample", "tables": ["user"] })).contains("Did you mean \"users\""));

    // Reads no rows, so a schema-only connection may describe tables.
    let users = c.ok_json("describe_table", json!({ "connection": "Sample", "table": "USERS" }));
    assert_eq!(users["table"], "users");
    assert_eq!(users["primaryKey"], json!(["id"]));
    let email = users["columns"].as_array().unwrap().iter().find(|col| col["name"] == "email").unwrap();
    assert_eq!((email["kind"].as_str(), email["nullable"].as_bool()), (Some("text"), Some(false)));
    assert!(users["dbml"].as_str().unwrap().starts_with("Table \"users\""));
    assert_eq!(users["relationships"].as_array().unwrap().len(), 1, "memberships.user_id → users.id");
}

#[test]
fn reads_the_dbml_the_user_keeps_in_the_app() {
    let fx = Fixture::new("draft", |db| json!([sqlite("lite", "Sample", db, json!({ "enabled": true }))]));
    let mut c = fx.client();
    assert!(c.err("get_saved_dbml", json!({ "connection": "Sample" })).contains("no saved DBML"));

    // As the app stores it (DraftService): under the database's key, `dbml` null when unedited.
    let profile = xdiagram_core::profiles::load_profiles(&fx.dir).unwrap().remove(0);
    let drafts = xdiagram_core::drafts::Drafts::new(Some(fx.dir.join("drafts")));
    let key = xdiagram_core::profiles::database_key(&profile);
    let stored = json!({ "v": 1, "baseline": "Table a { id int }", "dbml": "Table a { id int [note: 'mine'] }\nTableGroup g { a }", "savedAt": "2026-11-17T10:00:00.000Z" });
    drafts.save(&key, &stored.to_string()).unwrap();
    let text = c.ok("get_saved_dbml", json!({ "connection": "Sample" }));
    assert!(text.contains("with the user's edits") && text.contains("TableGroup g") && text.contains("2026-11-17"), "{text}");
    drafts.save(&key, &json!({ "v": 1, "baseline": "Table a { id int }", "dbml": null, "savedAt": "x" }).to_string()).unwrap();
    assert!(c.ok("get_saved_dbml", json!({ "connection": "Sample" })).contains("no edits by the user"));
}

fn three_levels(db: &str) -> Value {
    json!([
        sqlite("m", "Masked", db, json!({ "enabled": true, "data": "masked" })),
        sqlite("f", "Full", db, json!({ "enabled": true, "data": "full" })),
        sqlite("s", "SchemaOnly", db, json!({ "enabled": true, "data": "schema" }))
    ])
}

#[test]
fn reads_rows_with_personal_data_masked() {
    let fx = Fixture::new("rows", three_levels);
    let mut c = fx.client();

    let page = c.ok_json("browse_rows", json!({ "connection": "Masked", "table": "users", "sort": [{ "column": "id" }] }));
    let email = page["columns"].as_array().unwrap().iter().position(|n| n == "email").unwrap();
    assert_eq!(page["rows"][0][email], "[masked: email]");
    assert_eq!(page["maskedColumns"]["email"], "email");
    let name = page["columns"].as_array().unwrap().iter().position(|n| n == "full_name").unwrap();
    assert_eq!(page["rows"][0][name], "[masked: name]", "full_name is a personal-data name");
    assert_eq!(page["hasMore"], false);

    let full = c.ok_json("browse_rows", json!({ "connection": "Full", "table": "users", "sort": [{ "column": "id" }] }));
    assert_eq!(full["rows"][0][email], "ann@x.io");
    assert!(full.get("maskedColumns").is_none());

    let refused = c.err("browse_rows", json!({ "connection": "SchemaOnly", "table": "users" }));
    assert!(refused.contains("schema only"), "{refused}");
    assert!(c.err("count_rows", json!({ "connection": "SchemaOnly", "table": "users" })).contains("schema only"));

    // Filtering still works on masked columns (the agent supplies the value).
    let one = c.ok_json(
        "browse_rows",
        json!({ "connection": "Masked", "table": "users", "columns": ["id", "role"], "include_sql": true,
                "filter": { "t": "group", "op": "and", "items": [{ "t": "cond", "column": "email", "op": "eq", "args": ["bob@x.io"] }] } }),
    );
    assert_eq!(one["columns"], json!(["id", "role"]));
    assert_eq!(one["rows"], json!([["2", "member"]]));
    assert!(one["sql"].as_str().unwrap().contains("bob@x.io"), "{}", one["sql"]);

    let count = c.ok_json("count_rows", json!({ "connection": "Masked", "table": "memberships",
        "filter": { "t": "rel", "schema": "public", "table": "organizations", "on": [["org_id", "id"]], "quant": "some",
                    "filter": { "t": "cond", "column": "slug", "op": "eq", "args": ["acme"] } } }));
    assert_eq!(count["count"], 1);

    let bad = c.err("browse_rows", json!({ "connection": "Masked", "table": "users",
        "filter": { "t": "cond", "column": "nope", "op": "eq", "args": ["1"] } }));
    assert!(bad.contains("nope"), "{bad}");
}

#[test]
fn counts_values_and_profiles_columns() {
    let fx = Fixture::new("stats", three_levels);
    let mut c = fx.client();
    let roles = c.ok_json("value_counts", json!({ "connection": "Masked", "table": "users", "column": "role" }));
    let values: Vec<&str> = roles["values"].as_array().unwrap().iter().filter_map(|v| v["value"].as_str()).collect();
    assert_eq!(values.len(), 2, "{roles}");
    assert!(c.err("value_counts", json!({ "connection": "Masked", "table": "users", "column": "email" })).contains("personal data"));
    let emails = c.ok_json("value_counts", json!({ "connection": "Full", "table": "users", "column": "email" }));
    assert_eq!(emails["values"].as_array().unwrap().len(), 2);

    let profile = c.ok_json("profile_table", json!({ "connection": "Masked", "table": "users" }));
    let email = profile["columns"].as_array().unwrap().iter().find(|col| col["name"] == "email").unwrap();
    assert_eq!(email["pii"], "email");
    assert_eq!(email["min"], "[masked: email]");
    assert!(email["top"].as_array().unwrap().iter().all(|t| t["value"] == "[masked: email]"));
    assert!(profile["masked"]["maskedColumns"]["email"].is_string());
}

#[test]
fn keeps_replies_small_enough_for_the_agent() {
    let fx = Fixture::new("big", three_levels);
    let db = rusqlite::Connection::open(fx.dir.join("sample.db")).unwrap();
    let cols: Vec<String> = (0..30).map(|i| format!("c{i}")).collect();
    let defs: Vec<String> = cols.iter().map(|c| format!("{c} TEXT")).collect();
    db.execute_batch(&format!("CREATE TABLE wide (id INTEGER PRIMARY KEY, {}); BEGIN;", defs.join(", "))).unwrap();
    let insert = format!("INSERT INTO wide ({}) VALUES ({})", cols.join(", "), vec!["?1"; cols.len()].join(", "));
    for _ in 0..250 {
        db.execute(&insert, ["v".repeat(400)]).unwrap();
    }
    db.execute_batch("COMMIT;").unwrap();
    drop(db);
    let mut c = fx.client();

    // 200 rows × 30 values × 400 characters is 2.4 MB: the page is cut, and the next one follows on.
    let page = c.ok_json("browse_rows", json!({ "connection": "Full", "table": "wide", "limit": 200 }));
    let kept = page["rows"].as_array().unwrap().len();
    assert!(kept > 0 && kept < 200, "{kept}");
    assert_eq!((page["rowsCut"].as_u64(), page["hasMore"].as_bool()), (Some(200 - kept as u64), Some(true)));
    let next = c.ok_json("browse_rows", json!({ "connection": "Full", "table": "wide", "limit": 200, "offset": kept }));
    assert_eq!(next["rows"][0][0], (kept + 1).to_string(), "pages are ordered by the primary key");
    let narrow = c.ok_json("browse_rows", json!({ "connection": "Full", "table": "wide", "limit": 200, "columns": ["id"] }));
    assert_eq!(narrow["rows"].as_array().unwrap().len(), 200);
    assert!(narrow.get("rowsCut").is_none());

    // A long saved DBML comes in parts that add up to the whole.
    let profile = xdiagram_core::profiles::load_profiles(&fx.dir).unwrap().remove(0);
    let drafts = xdiagram_core::drafts::Drafts::new(Some(fx.dir.join("drafts")));
    let dbml: String = (0..2000).map(|i| format!("Table t{i} {{\n  id int [pk, note: 'row {i} of the long saved schema']\n}}\n\n")).collect();
    drafts.save(&xdiagram_core::profiles::database_key(&profile), &json!({ "v": 1, "baseline": dbml, "dbml": null, "savedAt": "x" }).to_string()).unwrap();
    let mut body = String::new();
    let mut part = 1;
    loop {
        let reply = c.ok("get_saved_dbml", json!({ "connection": "Masked", "part": part }));
        assert!(reply.len() <= 60_000, "part {part}: {} bytes", reply.len());
        let mut lines = reply.splitn(3, '\n');
        let (_header, part_line) = (lines.next().unwrap(), lines.next().unwrap());
        assert!(part_line.starts_with(&format!("// Part {part} of ")), "{part_line}");
        body.push_str(lines.next().unwrap());
        if part_line.ends_with("the last.") {
            break;
        }
        part += 1;
    }
    assert!(part >= 2);
    assert_eq!(body, dbml);
    assert!(c.err("get_saved_dbml", json!({ "connection": "Masked", "part": part + 1 })).contains(&format!("from 1 to {part}")));
}

#[test]
fn joins_tables() {
    let fx = Fixture::new("join", three_levels);
    let mut c = fx.client();
    let rows = c.ok_json(
        "run_join_query",
        json!({
            "connection": "Masked",
            "tables": [{ "table": "memberships", "alias": "m" }, { "table": "users", "alias": "u" }, { "table": "organizations", "alias": "o" }],
            "joins": [{ "alias": "u", "parent": "m", "on": [["user_id", "id"]] }, { "alias": "o", "parent": "m", "on": [["org_id", "id"]] }],
            "columns": [{ "alias": "o", "column": "name" }, { "alias": "u", "column": "email" }, { "alias": "m", "column": "joined_at" }],
            "order_by": { "alias": "m", "column": "joined_at" },
            "include_sql": true
        }),
    );
    assert_eq!(rows["rows"].as_array().unwrap().len(), 2, "{rows}");
    assert_eq!(rows["rows"][0][0], "Acme");
    assert_eq!(rows["rows"][0][1], "[masked: email]");
    assert!(rows["sql"].as_str().unwrap().to_uppercase().contains("JOIN"));
    assert!(c.err("run_join_query", json!({ "connection": "SchemaOnly", "tables": [{ "table": "users", "alias": "u" }], "joins": [] })).contains("schema only"));
}

#[test]
fn finds_join_paths_and_refuses_xray_off_postgres() {
    let fx = Fixture::new("paths", three_levels);
    let mut c = fx.client();
    // Schema-only connections may plan joins: no rows are read.
    let found = c.ok_json("find_join_paths", json!({ "connection": "SchemaOnly", "from": "users", "to": "project_members" }));
    let best = &found["paths"][0];
    assert_eq!(best["tables"], json!(["users", "memberships", "project_members"]));
    assert_eq!(best["steps"][1]["on"], json!([["org_id", "org_id"], ["user_id", "user_id"]]), "the composite key");
    assert!(best["sql"].as_str().unwrap().contains("JOIN"));
    // The route's `query` feeds run_join_query as it is.
    let mut query = best["query"].clone();
    query["connection"] = json!("Full");
    let rows = c.ok_json("run_join_query", query);
    assert_eq!(rows["rows"], json!([]), "the sample has no project members");

    let none = c.ok("find_join_paths", json!({ "connection": "Full", "from": "users", "to": "organizations", "avoid": ["memberships"] }));
    assert!(none.contains("only through the avoided tables"), "{none}");
    assert!(c.err("find_join_paths", json!({ "connection": "Full", "from": "users", "to": "organization" })).contains("Did you mean \"organizations\""));
    assert!(c.err("xray_report", json!({ "connection": "Full" })).contains("not a PostgreSQL connection"));
    assert!(c.err("check_relation", json!({ "connection": "SchemaOnly", "child_table": "users", "child_columns": ["id"], "parent_table": "users", "parent_columns": ["id"] })).contains("schema only"));
}

fn stray_dir_has_docs(base: &Path) -> bool {
    base.join("stray/docs").exists()
}

#[test]
fn maps_the_linked_code_to_tables() {
    let base = std::env::temp_dir().join(format!("xd-mcp-linked-{}", std::process::id()));
    let code = base.join("shop");
    let stray = base.join("stray");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(code.join("src")).unwrap();
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(
        code.join("src/users.ts"),
        "export const rename = (db, id, n) => db.run(`UPDATE users SET full_name = ? WHERE id = ?`, n, id);\n\
         export const byEmail = (db, e) => db.get(`SELECT u.id, u.role FROM users u JOIN memberships m ON m.user_id = u.id WHERE u.email = ?`, e);\n",
    )
    .unwrap();
    std::fs::write(code.join("src/orgs.ts"), "export const all = (db) => db.all(\"SELECT id FROM organizations\");\n").unwrap();
    let (c1, c2) = (code.to_string_lossy().to_string(), stray.to_string_lossy().to_string());
    let fx = Fixture::new("code", |db| {
        let mut linked = sqlite("c", "Linked", db, json!({ "enabled": true, "data": "schema" }));
        linked["codePath"] = json!(c1);
        let mut writer = sqlite("w", "Writer", db, json!({ "enabled": true, "data": "schema", "writeFlows": true }));
        writer["codePath"] = json!(c1);
        let mut stray = sqlite("x", "Stray", db, json!({ "enabled": true, "writeFlows": true }));
        stray["codePath"] = json!(c2);
        json!([linked, writer, stray, sqlite("n", "Unlinked", db, json!({ "enabled": true }))])
    });
    // Only the folder chosen in the app may be read.
    xdiagram_core::code::folders::allow(&fx.dir, &code).unwrap();
    let mut c = fx.client();

    let map = c.ok_json("get_code_map", json!({ "connection": "Linked" }));
    let users = map["tables"].as_array().unwrap().iter().find(|t| t["table"] == "users").unwrap_or_else(|| panic!("{map}"));
    assert_eq!(users["writtenIn"], json!(["src/users.ts"]), "{map}");
    assert_eq!(map["busiestFiles"][0]["file"], "src/users.ts", "{map}");
    assert!(map["notInCode"].as_array().unwrap().iter().any(|t| t == "project_members"), "{map}");
    assert!(!map["notInCode"].as_array().unwrap().iter().any(|t| t == "organizations"), "{map}");

    let uses = c.ok_json("find_code_usages", json!({ "connection": "Linked", "table": "users", "column": "full_name" }));
    assert_eq!(uses["table"], "users.full_name");
    assert_eq!(uses["byFile"][0]["uses"][0]["kind"], "write", "{uses}");
    assert_eq!(uses["byFile"][0]["uses"][0]["line"], 1);
    let all = c.ok_json("find_code_usages", json!({ "connection": "Linked", "table": "USERS" }));
    assert!(all["uses"]["read"].as_u64().unwrap() >= 2 && all["uses"]["write"].as_u64().unwrap() >= 1, "{all}");
    let none = c.ok_json("find_code_usages", json!({ "connection": "Linked", "table": "project_members" }));
    assert_eq!(none["files"], json!([]));

    assert!(c.err("find_code_usages", json!({ "connection": "Linked", "table": "nope" })).contains("not a table"));
    assert!(c.err("find_code_usages", json!({ "connection": "Linked", "table": "users", "column": "nope" })).contains("no column"));
    assert!(c.err("get_code_map", json!({ "connection": "Unlinked" })).contains("No code folder is linked"));
    let stray = c.err("get_code_map", json!({ "connection": "Stray" }));
    assert!(!stray.contains("src/"), "{stray}");

    // Flows: read with MCP access, written only where the user allowed it, only under docs/flows.
    let flow = json!({ "name": "Rename user", "title": "Rename a user", "tables": ["USERS", "memberships", "users"],
        "mermaid": "sequenceDiagram\n  User->>API: PATCH /me\n  API->>users: UPDATE full_name", "summary": "src/users.ts:1" });
    let mut args = flow.clone();
    args["connection"] = json!("Linked");
    assert!(c.err("save_flow", args).contains("Saving flows is off"));
    assert!(!code.join("docs").exists());
    let mut args = flow.clone();
    args["connection"] = json!("Stray");
    assert!(c.err("save_flow", args).contains("Choose the code folder"));
    assert!(!stray_dir_has_docs(&base));
    let mut args = flow.clone();
    args["connection"] = json!("Writer");
    let saved = c.ok_json("save_flow", args.clone());
    assert_eq!(saved["saved"], "docs/flows/rename-user.md");
    assert_eq!(saved["tables"], json!(["users", "memberships"]));
    assert!(c.err("save_flow", args.clone()).contains("exists"));
    args["replace"] = json!(true);
    args["tables"] = json!(["users", "nope"]);
    assert!(c.err("save_flow", args.clone()).contains("nope"));
    args["tables"] = json!(["users"]);
    args["mermaid"] = json!("pie title no");
    assert!(c.err("save_flow", args).contains("sequenceDiagram"));

    let list = c.ok_json("list_flows", json!({ "connection": "Linked" }));
    assert_eq!(list["flows"][0]["title"], "Rename a user", "{list}");
    assert_eq!(list["canSave"], false);
    let got = c.ok_json("get_flow", json!({ "connection": "Linked", "name": "rename-user" }));
    assert!(got["mermaid"].as_str().unwrap().starts_with("sequenceDiagram"), "{got}");
    assert!(got["savedBy"].as_str().unwrap().starts_with("xdiagram-mcp, 20"), "{got}");
    assert!(c.err("get_flow", json!({ "connection": "Linked", "name": "../../etc/passwd" })).contains("no flow"));
    drop(c);
    let _ = std::fs::remove_dir_all(&base);
}
