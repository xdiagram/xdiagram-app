//! Indexing a small repository: which files and lines use which tables and columns.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use xdiagram_core::code::{CodeIndex, index_code};
use xdiagram_core::db::types::DatabaseSchema;

fn schema(tables: &[(&str, &str, &[&str])]) -> DatabaseSchema {
    let mut fields = serde_json::Map::new();
    for (s, t, cols) in tables {
        let list: Vec<Value> = cols
            .iter()
            .map(|c| json!({"name": c, "type": {"type_name": "int4", "schemaName": null}, "dbdefault": null, "not_null": false, "increment": false, "note": {"value": ""}}))
            .collect();
        fields.insert(format!("{s}.{t}"), Value::Array(list));
    }
    serde_json::from_value(json!({
        "tables": tables.iter().map(|(s, t, _)| json!({"name": t, "schemaName": s, "note": {"value": ""}})).collect::<Vec<_>>(),
        "fields": fields, "enums": [], "tableConstraints": {}, "refs": [], "indexes": {}, "checks": {},
    }))
    .unwrap()
}

fn shop() -> DatabaseSchema {
    schema(&[
        ("public", "users", &["id", "email", "nick"]),
        ("public", "orders", &["id", "user_id", "total", "status"]),
        ("public", "order_items", &["order_id", "sku", "qty"]),
    ])
}

/// A fresh folder with the given files.
fn repo(files: &[(&str, &str)]) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("xdiagram-code-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

/// `file:line table[.column] kind via confidence`, one per usage.
fn lines(index: &CodeIndex) -> Vec<String> {
    index
        .usages
        .iter()
        .map(|u| {
            let what = u.column.as_ref().map_or(u.table.clone(), |c| format!("{}.{c}", u.table));
            format!("{}:{} {what} {:?} {:?} {:?}", u.file, u.line, u.kind, u.via, u.confidence).to_lowercase()
        })
        .collect()
}

const FILES: &[(&str, &str)] = &[
    (".gitignore", "generated/\n"),
    ("generated/client.ts", "db.query('SELECT * FROM users')"),
    ("node_modules/pkg/index.js", "db.query('SELECT * FROM users')"),
    (
        "src/users.ts",
        "export async function findUser(db, id) {\n  return db.query(`\n    SELECT u.email, u.nick\n    FROM users u\n    WHERE u.id = $1`, [id]);\n}\n\
         export const rename = (db) => db.query(\"UPDATE users SET nick = $1 WHERE id = $2\");\n\
         // db.query(\"DELETE FROM orders\") is only a comment\n\
         export const items = () => knex('order_items').where({ qty: 0 });\n\
         export const label = 'users';\n",
    ),
    (
        "app/report.py",
        "SQL = \"\"\"\nSELECT o.total, o.status FROM orders o\nJOIN order_items i ON i.order_id = o.id\n\"\"\"\n\ndef add(cur):\n    # SELECT * FROM users\n    cur.execute(\"INSERT INTO orders (user_id, total) VALUES (%s, %s)\", (1, 2))\n",
    ),
    ("Api/Repo.cs", "var sql = @\"SELECT Email\n  FROM Users WHERE Id = @id\";\n"),
    ("mapper/OrderMapper.xml", "<mapper>\n  <select id=\"byUser\">SELECT total FROM orders WHERE user_id = #{id}</select>\n</mapper>\n"),
    ("db/migrations/V1__init.sql", "CREATE TABLE users (id int, email text);\n"),
    ("src/Migrations/20240101_Init.cs", "migrationBuilder.CreateTable(name: \"order_items\", columns: table => new { });\n"),
    ("README.md", "SELECT * FROM users"),
];

#[test]
fn finds_tables_and_columns_across_languages() {
    let dir = repo(FILES);
    let index = index_code(&dir, &shop(), None, "k", &|| false).unwrap();
    assert_eq!(index.files_scanned, 6, "ignored folders and other file types are skipped");
    assert_eq!(
        lines(&index),
        [
            "api/repo.cs:1 public.users.email read sql medium",
            "api/repo.cs:2 public.users read sql high",
            "api/repo.cs:2 public.users.id read sql medium",
            "app/report.py:2 public.orders.total read sql high",
            "app/report.py:2 public.orders.status read sql high",
            "app/report.py:2 public.orders read sql high",
            "app/report.py:3 public.order_items read sql high",
            "app/report.py:3 public.order_items.order_id read sql high",
            "app/report.py:3 public.orders.id read sql high",
            "app/report.py:8 public.orders write sql high",
            "app/report.py:8 public.orders.user_id write sql high",
            "app/report.py:8 public.orders.total write sql high",
            "db/migrations/v1__init.sql:1 public.users migration sql high",
            "db/migrations/v1__init.sql:1 public.users.id migration sql medium",
            "db/migrations/v1__init.sql:1 public.users.email migration sql medium",
            "mapper/ordermapper.xml:2 public.orders.total read sql medium",
            "mapper/ordermapper.xml:2 public.orders read sql high",
            "mapper/ordermapper.xml:2 public.orders.user_id read sql medium",
            "src/migrations/20240101_init.cs:1 public.order_items migration name medium",
            "src/users.ts:3 public.users.email read sql high",
            "src/users.ts:3 public.users.nick read sql high",
            "src/users.ts:4 public.users read sql high",
            "src/users.ts:5 public.users.id read sql high",
            "src/users.ts:7 public.users write sql high",
            "src/users.ts:7 public.users.nick write sql high",
            "src/users.ts:7 public.users.id read sql medium",
            "src/users.ts:9 public.order_items reference name medium",
            "src/users.ts:10 public.users reference name low",
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_cache_keeps_unchanged_files_and_follows_changes() {
    let dir = repo(&[("a.ts", "q('SELECT * FROM users')"), ("b.ts", "q('SELECT * FROM orders')")]);
    let cache = dir.with_extension("cache");
    let first = index_code(&dir, &shop(), Some(&cache), "db", &|| false).unwrap();
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
    let again = index_code(&dir, &shop(), Some(&cache), "db", &|| false).unwrap();
    assert_eq!(lines(&again), lines(&first));

    // A changed file is read again (its size changes, whatever the clock's resolution).
    std::fs::write(dir.join("b.ts"), "q('DELETE FROM order_items')").unwrap();
    let changed = index_code(&dir, &shop(), Some(&cache), "db", &|| false).unwrap();
    assert_eq!(lines(&changed), ["a.ts:1 public.users read sql high", "b.ts:1 public.order_items write sql high"]);

    // A changed schema finds again in unchanged files too.
    let renamed = schema(&[("public", "accounts", &["id"]), ("public", "order_items", &["qty"])]);
    let after = index_code(&dir, &renamed, Some(&cache), "db", &|| false).unwrap();
    assert_eq!(lines(&after), ["b.ts:1 public.order_items write sql high"]);

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn stops_when_asked_and_refuses_a_missing_folder() {
    let dir = repo(&[("a.ts", "")]);
    assert!(matches!(index_code(&dir, &shop(), None, "k", &|| true), Err(xdiagram_core::error::AppError::Cancelled)));
    assert!(index_code(Path::new("/no/such/folder"), &shop(), None, "k", &|| false).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

const FRAMEWORKS: [&str; 8] = ["prisma", "typeorm", "django", "sqlalchemy", "efcore", "jpa", "doctrine", "ecto"];

fn fixture_schema() -> DatabaseSchema {
    schema(&[
        ("public", "users", &["id", "email", "nick", "created_at"]),
        ("public", "orders", &["id", "user_id", "total", "status"]),
        ("public", "order_items", &["order_id", "sku", "qty"]),
    ])
}

/// What indexing `dir` finds, one line per model and per usage.
fn indexed(dir: &Path) -> String {
    let index = index_code(dir, &fixture_schema(), None, "k", &|| false).unwrap();
    let mut got: Vec<String> = index.models.iter().map(|m| format!("model {} {} -> {} ({})", m.file, m.class, m.table, m.fields.iter().map(|f| format!("{}={}", f.field, f.column)).collect::<Vec<_>>().join(", "))).collect();
    got.extend(lines(&index));
    got.join("\n") + "\n"
}

/// Each framework's fixture repository (`tests/code/<framework>/`) against `expected.txt` in it,
/// whatever the line ends of the checkout (git writes CRLF on Windows with `core.autocrlf`).
/// `UPDATE_EXPECTED=1 cargo test` rewrites those files.
#[test]
fn orm_adapters_match_their_fixtures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/code");
    let mut failed = Vec::new();
    for framework in FRAMEWORKS {
        let dir = root.join(framework);
        let got = indexed(&dir);
        let path = dir.join("expected.txt");
        if std::env::var_os("UPDATE_EXPECTED").is_some() {
            std::fs::write(&path, &got).unwrap();
        } else if std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n") != got {
            failed.push(format!("{framework}:\n{got}"));
        }
    }
    assert!(failed.is_empty(), "differs from expected.txt:\n{}", failed.join("\n"));
}

/// The fixture `framework` copied into a fresh folder with every line ending in `eol`.
fn fixture_with_line_ends(framework: &str, eol: &str) -> PathBuf {
    fn copy(from: &Path, to: &Path, eol: &str) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target, eol);
            } else {
                let text = std::fs::read_to_string(entry.path()).unwrap().replace("\r\n", "\n");
                std::fs::write(target, text.replace('\n', eol)).unwrap();
            }
        }
    }
    let dir = repo(&[]);
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/code").join(framework), &dir, eol);
    dir
}

/// Code saved with Windows line ends is read like any other: Ecto's statements end at a blank
/// line, which in a CRLF file is `\r\n\r\n`, and once took in the next function's writes.
#[test]
fn crlf_files_are_indexed_like_lf_files() {
    for framework in FRAMEWORKS {
        let (lf, crlf) = (fixture_with_line_ends(framework, "\n"), fixture_with_line_ends(framework, "\r\n"));
        assert_eq!(indexed(&crlf), indexed(&lf), "{framework}");
        let _ = std::fs::remove_dir_all(lf);
        let _ = std::fs::remove_dir_all(crlf);
    }
}
