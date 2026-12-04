//! Action flows: Markdown files in the linked code folder's `docs/flows/`, each a front matter
//! (title, tables, who saved it), a summary and one Mermaid diagram. Agents write them through
//! xdiagram-mcp when the user allows it for the connection; the app lists and draws them.
//!
//! ```text
//! ---
//! title: "Place an order"
//! tables: [public.orders, public.order_items]
//! saved_by: "xdiagram-mcp, 2026-12-04"
//! ---
//! What happens when a customer checks out.
//!
//! ```mermaid
//! sequenceDiagram
//!   …
//! ```
//! ```

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::AppError;
use crate::fsutil::atomic_write;

/// Where flows live, relative to the code folder.
pub const FLOWS_DIR: [&str; 2] = ["docs", "flows"];
/// Flows listed at most, and the largest file read.
const MAX_FLOWS: usize = 500;
const MAX_FILE: u64 = 512 * 1024;
/// The largest diagram saved.
pub const MAX_MERMAID: usize = 100_000;
/// Diagram kinds a flow may be.
const KINDS: [&str; 6] = ["sequenceDiagram", "flowchart", "graph", "stateDiagram", "stateDiagram-v2", "erDiagram"];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowInfo {
    /// The file name without `.md`: what `read` and `save` take.
    pub name: String,
    pub title: String,
    pub tables: Vec<String>,
    pub summary: String,
    pub saved_by: String,
    /// Relative to the code folder.
    pub file: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    #[serde(flatten)]
    pub info: FlowInfo,
    /// The diagram, without its fence; empty when the file has none.
    pub mermaid: String,
}

pub struct NewFlow<'a> {
    pub name: &'a str,
    pub title: &'a str,
    pub mermaid: &'a str,
    pub tables: &'a [String],
    pub summary: &'a str,
}

/// A flow's file name from what an agent called it: lower-case letters, digits and dashes.
pub fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.trim().trim_end_matches(".md").chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').chars().take(80).collect::<String>().trim_end_matches('-').to_string();
    (!out.is_empty()).then_some(out)
}

/// Whether a diagram is one Mermaid diagram of a kind a flow may be, and fits in a Markdown fence.
pub fn check_mermaid(text: &str) -> Result<(), String> {
    if text.len() > MAX_MERMAID {
        return Err(format!("The diagram is {} characters; at most {MAX_MERMAID}.", text.len()));
    }
    if text.contains("```") {
        return Err("Pass the Mermaid alone, without ``` fences.".into());
    }
    let first = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("%%")).unwrap_or("");
    let kind = first.split_whitespace().next().unwrap_or("");
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(format!("A flow is a Mermaid {}; this one starts with \"{first}\".", KINDS[..3].join(", ")))
    }
}

/// The flows in `<root>/docs/flows/`, by title. A missing folder means none.
pub fn list(root: &Path) -> Result<Vec<FlowInfo>, AppError> {
    let Some(dir) = existing_dir(root)? else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)?.flatten().take(MAX_FLOWS * 4) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".md")) else { continue };
        if slug(name).as_deref() != Some(name) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if let Ok(flow) = read_file(&path, name) {
            out.push(flow.info);
        }
        if out.len() == MAX_FLOWS {
            break;
        }
    }
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// One flow, by its name.
pub fn read(root: &Path, name: &str) -> Result<Flow, AppError> {
    let missing = || AppError::Invalid(format!("There is no flow \"{name}\" in {}", FLOWS_DIR.join("/")));
    let slugged = slug(name).filter(|s| s == name).ok_or_else(missing)?;
    let dir = existing_dir(root)?.ok_or_else(missing)?;
    let path = dir.join(format!("{slugged}.md"));
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return Err(missing());
    }
    read_file(&path, &slugged)
}

/// Writes a flow to `<root>/docs/flows/<slug>.md`, creating the folders; refuses to replace one
/// unless asked, and anything that is a link. Returns what was saved.
pub fn save(root: &Path, flow: &NewFlow, replace: bool, saved_by: &str) -> Result<FlowInfo, AppError> {
    let name = slug(flow.name).ok_or_else(|| AppError::Invalid("Name the flow with letters or digits".into()))?;
    let title = one_line(flow.title);
    if title.is_empty() {
        return Err(AppError::Invalid("Give the flow a title".into()));
    }
    check_mermaid(flow.mermaid).map_err(AppError::Invalid)?;
    let mut dir = root.to_path_buf();
    for part in FLOWS_DIR {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(AppError::Invalid(format!("{} is not a plain folder", dir.display()))),
            Err(_) => std::fs::create_dir(&dir)?,
        }
    }
    let path = dir.join(format!("{name}.md"));
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        if !m.is_file() {
            return Err(AppError::Invalid(format!("{} is not a plain file", path.display())));
        }
        if !replace {
            return Err(AppError::Invalid(format!("A flow named \"{name}\" exists; pass replace to overwrite it, or another name")));
        }
    }
    let tables = flow.tables.iter().map(|t| one_line(t).replace([',', '[', ']'], "")).filter(|t| !t.is_empty()).collect::<Vec<_>>();
    let summary = flow.summary.trim().replace("```", "'''");
    let text = format!(
        "---\ntitle: {}\ntables: [{}]\nsaved_by: {}\n---\n{}{}```mermaid\n{}\n```\n",
        quote(&title),
        tables.join(", "),
        quote(&one_line(saved_by)),
        summary,
        if summary.is_empty() { "" } else { "\n\n" },
        flow.mermaid.trim_end()
    );
    atomic_write(&path, text.as_bytes())?;
    Ok(FlowInfo { file: format!("{}/{name}.md", FLOWS_DIR.join("/")), name, title, tables, summary, saved_by: one_line(saved_by) })
}

/// `<root>/docs/flows` when it is a real folder inside `root`.
fn existing_dir(root: &Path) -> Result<Option<PathBuf>, AppError> {
    let dir = FLOWS_DIR.iter().fold(root.to_path_buf(), |p, part| p.join(part));
    if !dir.is_dir() {
        return Ok(None);
    }
    let canonical = dir.canonicalize()?;
    if !canonical.starts_with(root.canonicalize()?) {
        return Err(AppError::Invalid(format!("{} leads out of the code folder", FLOWS_DIR.join("/"))));
    }
    Ok(Some(canonical))
}

fn read_file(path: &Path, name: &str) -> Result<Flow, AppError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(AppError::Invalid(format!("{name}.md is too large to be a flow")));
    }
    let text = std::fs::read_to_string(path)?;
    Ok(parse(&text, name))
}

/// A flow from its file's text; lenient, since people edit them too.
pub fn parse(text: &str, name: &str) -> Flow {
    let text = text.replace("\r\n", "\n");
    let (front, body) = match text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---")) {
        Some((front, body)) => (front, body.strip_prefix('\n').unwrap_or(body.trim_start_matches('-'))),
        None => ("", text.as_str()),
    };
    let field = |key: &str| front.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.trim_start().strip_prefix(':'))).map(|v| unquote(v.trim()));
    let tables = field("tables")
        .map(|v| v.trim_start_matches('[').trim_end_matches(']').split(',').map(|t| unquote(t.trim())).filter(|t| !t.is_empty()).collect())
        .unwrap_or_default();
    let (summary, mermaid) = match body.find("```mermaid") {
        Some(at) => {
            let after = &body[at + "```mermaid".len()..];
            let after = after.split_once('\n').map_or("", |(_, rest)| rest);
            let end = after.find("\n```").map_or(after.len(), |e| e + 1);
            (body[..at].trim(), after[..end].trim_end())
        }
        None => (body.trim(), ""),
    };
    let heading = summary.lines().find_map(|l| l.strip_prefix("# ")).map(str::trim);
    let title = field("title").filter(|t| !t.is_empty()).or_else(|| heading.map(String::from)).unwrap_or_else(|| name.replace('-', " "));
    Flow {
        info: FlowInfo {
            file: format!("{}/{name}.md", FLOWS_DIR.join("/")),
            name: name.to_string(),
            title,
            tables,
            summary: summary.to_string(),
            saved_by: field("saved_by").unwrap_or_default(),
        },
        mermaid: mermaid.to_string(),
    }
}

/// Today's date, `YYYY-MM-DD` (UTC).
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    civil((secs / 86_400) as i64)
}

/// Days since 1970-01-01 → `YYYY-MM-DD` (Howard Hinnant's algorithm).
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquote(s: &str) -> String {
    match s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => s.trim_matches('\'').to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEQ: &str = "sequenceDiagram\n  User->>API: POST /orders\n  API->>DB: INSERT orders";

    #[test]
    fn dates() {
        assert_eq!(civil(0), "1970-01-01");
        assert_eq!(civil(20_791), "2026-12-04");
        assert_eq!(civil(11_016), "2000-02-29");
    }

    #[test]
    fn names_and_diagrams() {
        assert_eq!(slug("Place an Order!").as_deref(), Some("place-an-order"));
        assert_eq!(slug("../../etc/passwd").as_deref(), Some("etc-passwd"));
        assert_eq!(slug("checkout.md").as_deref(), Some("checkout"));
        assert_eq!(slug(" -- "), None);
        assert!(check_mermaid(SEQ).is_ok());
        assert!(check_mermaid("%% note\nflowchart LR\n a --> b").is_ok());
        assert!(check_mermaid("```mermaid\nflowchart LR\n```").is_err());
        assert!(check_mermaid("pie title x").is_err());
    }

    #[test]
    fn saves_reads_lists_and_stays_inside() {
        let root = std::env::temp_dir().join(format!("xdiagram-flows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let tables = vec!["public.orders".to_string(), "public.stock".to_string()];
        let flow = NewFlow { name: "Place order", title: "Place an \"order\"", mermaid: SEQ, tables: &tables, summary: "Checkout.\nTwo lines." };
        let saved = save(&root, &flow, false, "xdiagram-mcp, 2026-12-04").unwrap();
        assert_eq!(saved.name, "place-order");
        assert_eq!(saved.file, "docs/flows/place-order.md");
        let text = std::fs::read_to_string(root.join("docs/flows/place-order.md")).unwrap();
        assert!(text.starts_with("---\ntitle: \"Place an \\\"order\\\"\"\ntables: [public.orders, public.stock]\n"), "{text}");

        let back = read(&root, "place-order").unwrap();
        assert_eq!(back.info, saved);
        assert_eq!(back.mermaid, SEQ);
        assert!(save(&root, &flow, false, "x").unwrap_err().to_string().contains("exists"));
        assert!(save(&root, &flow, true, "x").is_ok());
        assert!(save(&root, &NewFlow { mermaid: "pie", ..flow }, true, "x").is_err());

        // Written by hand: no front matter, a heading instead.
        std::fs::write(root.join("docs/flows/refund.md"), "# Refund\nMoney back.\n\n```mermaid\nflowchart LR\n  a --> b\n```\n").unwrap();
        std::fs::write(root.join("docs/flows/README.txt"), "not a flow").unwrap();
        let all = list(&root).unwrap();
        assert_eq!(all.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Place an \"order\"", "Refund"]);
        assert_eq!(read(&root, "refund").unwrap().mermaid, "flowchart LR\n  a --> b");
        assert!(read(&root, "../refund").is_err());
        assert!(read(&root, "missing").is_err());

        #[cfg(unix)]
        {
            // A flows folder that is a link out of the code folder is neither written nor read.
            let other = root.join("../xdiagram-flows-out");
            let linked = root.join("linked");
            std::fs::create_dir_all(other.join("flows")).unwrap();
            std::fs::create_dir_all(&linked).unwrap();
            std::os::unix::fs::symlink(&other, linked.join("docs")).unwrap();
            assert!(save(&linked, &flow, false, "x").is_err());
            assert!(!other.join("flows/place-order.md").exists());
            std::fs::write(other.join("flows/leak.md"), "# Leak").unwrap();
            assert!(list(&linked).is_err());
            let _ = std::fs::remove_dir_all(&other);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
