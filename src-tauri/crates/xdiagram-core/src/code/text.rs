//! Source text helpers: the language of a file, its string literals, and line positions.

/// The languages the indexer reads, by file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// TypeScript and JavaScript.
    Js,
    Python,
    CSharp,
    /// Java and Kotlin.
    Java,
    Php,
    Elixir,
    Sql,
    Prisma,
    Xml,
}

impl Lang {
    /// The language of a file, or None for files the indexer skips (declarations, minified code).
    pub fn of(path: &str) -> Option<Lang> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".d.ts") || lower.ends_with(".min.js") {
            return None;
        }
        let ext = lower.rsplit_once('.')?.1;
        Some(match ext {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Lang::Js,
            "py" => Lang::Python,
            "cs" => Lang::CSharp,
            "java" | "kt" | "kts" => Lang::Java,
            "php" => Lang::Php,
            "ex" | "exs" => Lang::Elixir,
            "sql" => Lang::Sql,
            "prisma" => Lang::Prisma,
            "xml" => Lang::Xml,
            _ => return None,
        })
    }
}

/// Byte offsets of the starts of lines, for 1-based line and column numbers.
pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
        Lines { starts }
    }

    /// 1-based line and column (in characters) of a byte offset on a character boundary.
    pub fn pos(&self, text: &str, offset: usize) -> (u32, u32) {
        let line = self.starts.partition_point(|&s| s <= offset).max(1);
        let start = self.starts[line - 1];
        let col = text.get(start..offset).map_or(1, |s| s.chars().count() + 1);
        (line as u32, col as u32)
    }

    /// The text of a 1-based line, without its line break.
    pub fn line<'a>(&self, text: &'a str, line: u32) -> &'a str {
        let i = (line as usize).saturating_sub(1).min(self.starts.len() - 1);
        let end = self.starts.get(i + 1).map_or(text.len(), |e| e - 1);
        text.get(self.starts[i]..end).unwrap_or("").trim_end_matches('\r')
    }
}

/// A line as shown next to a usage: trimmed, at most 160 characters.
pub fn snippet(line: &str) -> String {
    let t = line.trim();
    if t.chars().count() <= 160 {
        return t.to_string();
    }
    let mut s: String = t.chars().take(159).collect();
    s.push('…');
    s
}

/// The content of a string literal: a byte range of the file, without its quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Literal {
    pub start: usize,
    pub end: usize,
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    b.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn line_end(b: &[u8], from: usize) -> usize {
    find(b, from, b"\n").unwrap_or(b.len())
}

/// The string literals of a source file, comments skipped: `'…'`, `"…"`, template strings
/// (JavaScript), triple-quoted strings (Python, Java and Kotlin text blocks, C# raw strings) and C#
/// verbatim strings. A one-line string that reaches the end of its line ends there, so a stray
/// apostrophe does not swallow the rest of the file.
pub fn literals(text: &str, lang: Lang) -> Vec<Literal> {
    use Lang::*;
    let b = text.as_bytes();
    let n = b.len();
    let slash_comments = matches!(lang, Js | CSharp | Java | Prisma | Php);
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if slash_comments && c == b'/' && b.get(i + 1) == Some(&b'/') {
            i = line_end(b, i);
            continue;
        }
        if slash_comments && c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = find(b, i + 2, b"*/").map_or(n, |e| e + 2);
            continue;
        }
        // `#` comments; in PHP `#[…]` is an attribute.
        if (lang == Python || lang == Elixir || (lang == Php && b.get(i + 1) != Some(&b'['))) && c == b'#' {
            i = line_end(b, i);
            continue;
        }
        if lang == Php && b[i..].starts_with(b"<<<") {
            if let Some((start, end, next)) = heredoc(b, i + 3) {
                out.push(Literal { start, end });
                i = next;
                continue;
            }
            i += 3;
            continue;
        }
        if lang == Elixir {
            // `?"` is the code of a character, not a string.
            if c == b'?' && matches!(b.get(i + 1), Some(b'"' | b'\'' | b'#')) {
                i += 2;
                continue;
            }
            // Sigils: `~s(…)`, `~S|…|`; `~s"…"` is read as a string below.
            if c == b'~' && b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
                let mut j = i + 1;
                while j < n && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let close = match b.get(j) {
                    Some(b'(') => b')',
                    Some(b'[') => b']',
                    Some(b'{') => b'}',
                    Some(b'<') => b'>',
                    Some(&d @ (b'/' | b'|')) => d,
                    _ => {
                        i = j;
                        continue;
                    }
                };
                let start = j + 1;
                let end = b[start..].iter().position(|&x| x == close).map_or(n, |p| start + p);
                out.push(Literal { start, end });
                i = (end + 1).min(n);
                continue;
            }
        }
        let quote = c == b'"' || c == b'\'' || (c == b'`' && lang == Js);
        if !quote {
            i += 1;
            continue;
        }
        let triple_kind = match lang {
            Python | Elixir => c != b'`',
            Java | CSharp => c == b'"',
            _ => false,
        };
        if triple_kind && b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c) {
            let start = i + 3;
            let end = find(b, start, &[c, c, c]).unwrap_or(n);
            out.push(Literal { start, end });
            i = (end + 3).min(n);
            continue;
        }
        let verbatim = lang == CSharp && c == b'"' && i > 0 && (b[i - 1] == b'@' || (b[i - 1] == b'$' && i > 1 && b[i - 2] == b'@'));
        // PHP and Elixir strings may span lines.
        let multiline = c == b'`' || verbatim || matches!(lang, Php | Elixir);
        let start = i + 1;
        let mut j = start;
        while j < n {
            let d = b[j];
            if verbatim {
                if d == b'"' {
                    if b.get(j + 1) == Some(&b'"') {
                        j += 2;
                        continue;
                    }
                    break;
                }
            } else if d == b'\\' {
                j += 2;
                continue;
            } else if d == c {
                break;
            }
            if d == b'\n' && !multiline {
                break;
            }
            j += 1;
        }
        let end = j.min(n);
        out.push(Literal { start, end });
        i = if end < n && b[end] == c { end + 1 } else { end };
    }
    out
}

/// A PHP heredoc or nowdoc whose identifier starts at `at` (after `<<<`): the content's
/// (start, end) and where to go on, or None when it is not one.
fn heredoc(b: &[u8], at: usize) -> Option<(usize, usize, usize)> {
    let mut i = at;
    while b.get(i) == Some(&b' ') {
        i += 1;
    }
    let quoted = matches!(b.get(i), Some(b'\'' | b'"'));
    if quoted {
        i += 1;
    }
    let id_start = i;
    while b.get(i).is_some_and(|x| x.is_ascii_alphanumeric() || *x == b'_') {
        i += 1;
    }
    let id = &b[id_start..i];
    if id.is_empty() {
        return None;
    }
    if quoted {
        i += 1;
    }
    let start = line_end(b, i) + 1;
    let mut line = start;
    while line < b.len() {
        let mut k = line;
        while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
            k += 1;
        }
        if b[k..].starts_with(id) && !b.get(k + id.len()).is_some_and(|x| x.is_ascii_alphanumeric() || *x == b'_') {
            return Some((start.min(b.len()), line.saturating_sub(1).max(start).min(b.len()), k + id.len()));
        }
        line = line_end(b, line) + 1;
    }
    Some((start.min(b.len()), b.len(), b.len()))
}

/// XML with its tags blanked out (same offsets, line breaks kept), so the SQL between them can be
/// read: MyBatis mappers, Hibernate named queries. CDATA markers are blanked, their content kept.
pub fn strip_tags(text: &str) -> String {
    let mut b = text.as_bytes().to_vec();
    let n = b.len();
    let mut i = 0;
    while i < n {
        if b[i] == b'<' {
            if b[i..].starts_with(b"<![CDATA[") {
                b[i..i + 9].fill(b' ');
                i += 9;
                continue;
            }
            let end = b[i..].iter().position(|&x| x == b'>').map_or(n, |p| i + p + 1);
            for x in &mut b[i..end] {
                if *x != b'\n' {
                    *x = b' ';
                }
            }
            i = end;
        } else if b[i..].starts_with(b"]]>") {
            b[i..i + 3].fill(b' ');
            i += 3;
        } else {
            i += 1;
        }
    }
    // Only whole characters were replaced (by spaces), so the text is still UTF-8.
    String::from_utf8(b).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lits(text: &str, lang: Lang) -> Vec<&str> {
        literals(text, lang).into_iter().map(|l| &text[l.start..l.end]).collect()
    }

    #[test]
    fn finds_literals_per_language() {
        assert_eq!(lits("const a = 'x'; // 'not'\n/* \"no\" */ b(`SELECT ${id}\nFROM t`)", Lang::Js), ["x", "SELECT ${id}\nFROM t"]);
        assert_eq!(lits("q = \"\"\"\nSELECT 1\n\"\"\"  # 'comment'\nr = f'x'", Lang::Python), ["\nSELECT 1\n", "x"]);
        assert_eq!(lits("var s = @\"SELECT \"\"a\"\"\nFROM t\"; var c = \"x\\\"y\";", Lang::CSharp), ["SELECT \"\"a\"\"\nFROM t", "x\\\"y"]);
        assert_eq!(lits("String q = \"\"\"\n  SELECT 1\"\"\";", Lang::Java), ["\n  SELECT 1"]);
        assert_eq!(
            lits("#[ORM\\Table(name: 'users')]\n# 'no'\n$q = <<<SQL\n  SELECT 1\n  FROM t\n  SQL;\n$r = \"a\nb\"; $n = <<<'X'\nraw\nX;", Lang::Php),
            ["users", "  SELECT 1\n  FROM t", "a\nb", "raw"]
        );
        assert_eq!(
            lits("# 'no'\nq = \"\"\"\nSELECT 1\n\"\"\"\nc = ?\"\ns = ~s(FROM t) <> ~S|x| <> 'y'", Lang::Elixir),
            ["\nSELECT 1\n", "FROM t", "x", "y"]
        );
        // A stray quote stops at the end of its line.
        assert_eq!(lits("it's\nx = \"y\"", Lang::Js), ["s", "y"]);
    }

    #[test]
    fn positions_and_tags() {
        let text = "ab\ncdé f\n";
        let lines = Lines::new(text);
        assert_eq!(lines.pos(text, 0), (1, 1));
        assert_eq!(lines.pos(text, text.find('f').unwrap()), (2, 5));
        assert_eq!(lines.line(text, 2), "cdé f");
        let xml = "<select id=\"a\">\nSELECT * FROM t\n</select><![CDATA[x > 1]]>";
        let stripped = strip_tags(xml);
        assert_eq!(stripped.len(), xml.len());
        assert_eq!(stripped.trim(), "SELECT * FROM t\n                  x > 1");
    }
}
