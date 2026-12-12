use std::ops::Range;
use std::path::Path;

use tusk_php::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Js,
    Json,
    Css,
    Yaml,
    Env,
    Markdown,
    Html,
    Blade,
    Shell,
    Sql,
    Toml,
}

pub fn lang_for(path: &Path) -> Option<Lang> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".blade.php") {
        return Some(Lang::Blade);
    }
    if name == "makefile" || name == "dockerfile" || name.starts_with("dockerfile.") || name.ends_with(".mk") {
        return Some(Lang::Shell);
    }
    if name == ".env" || name.starts_with(".env.") || name.ends_with(".env") || name == ".editorconfig" || name.ends_with(".ini") {
        return Some(Lang::Env);
    }
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Some(match ext.as_str() {
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" => Lang::Js,
        "json" | "lock" | "jsonc" => Lang::Json,
        "css" | "scss" | "sass" | "less" | "pcss" => Lang::Css,
        "yml" | "yaml" | "neon" => Lang::Yaml,
        "md" | "markdown" => Lang::Markdown,
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => Lang::Html,
        "sh" | "bash" | "zsh" => Lang::Shell,
        "sql" => Lang::Sql,
        "toml" => Lang::Toml,
        _ => return None,
    })
}

const JS_KW: &[&str] = &[
    "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export", "extends",
    "finally", "for", "from", "function", "if", "import", "in", "instanceof", "let", "new", "of", "return", "static", "super", "switch", "this",
    "throw", "try", "typeof", "var", "void", "while", "with", "yield", "as", "interface", "type", "enum", "implements", "private", "public",
    "protected", "readonly", "declare", "namespace", "abstract", "satisfies", "keyof",
];
const JS_CONST: &[&str] = &["true", "false", "null", "undefined", "NaN", "Infinity"];
const SH_KW: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case", "esac", "function", "return", "export", "local",
    "set", "unset", "echo", "exit", "source", "cd", "FROM", "RUN", "COPY", "ADD", "WORKDIR", "ENV", "ARG", "EXPOSE", "CMD", "ENTRYPOINT",
    "USER", "VOLUME", "LABEL", "HEALTHCHECK", "AS", "ifeq", "ifneq", "ifdef", "ifndef", "endif", "include", "define", "endef",
];
const SQL_KW: &[&str] = &[
    "select", "from", "where", "and", "or", "not", "insert", "into", "values", "update", "set", "delete", "create", "table", "drop", "alter",
    "add", "column", "index", "primary", "key", "foreign", "references", "join", "left", "right", "inner", "outer", "on", "as", "group",
    "by", "order", "having", "limit", "offset", "distinct", "union", "all", "null", "is", "in", "like", "between", "exists", "case", "when",
    "then", "else", "end", "default", "unique", "constraint", "if", "begin", "commit", "rollback", "asc", "desc", "true", "false",
];

struct Scan<'a> {
    s: &'a str,
    b: &'a [u8],
    out: Vec<(Range<usize>, Kind)>,
}

fn is_id_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c >= 0x80
}

fn is_id(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

impl<'a> Scan<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, b: s.as_bytes(), out: Vec::new() }
    }

    fn push(&mut self, r: Range<usize>, k: Kind) {
        if r.end > r.start {
            self.out.push((r, k));
        }
    }

    fn at(&self, i: usize, pat: &str) -> bool {
        self.s.get(i..).is_some_and(|t| t.starts_with(pat))
    }

    fn until(&self, i: usize, pat: &str) -> usize {
        self.s[i..].find(pat).map(|p| i + p + pat.len()).unwrap_or(self.b.len())
    }

    fn line_end(&self, i: usize) -> usize {
        self.s[i..].find('\n').map(|p| i + p).unwrap_or(self.b.len())
    }

    fn string(&self, i: usize, q: u8, multiline: bool) -> usize {
        let mut j = i + 1;
        while j < self.b.len() {
            let c = self.b[j];
            if c == b'\\' {
                j += 2;
                continue;
            }
            if c == q {
                return j + 1;
            }
            if c == b'\n' && !multiline {
                return j;
            }
            j += 1;
        }
        self.b.len()
    }

    fn number(&self, i: usize) -> usize {
        let mut j = i;
        while j < self.b.len() && (self.b[j].is_ascii_alphanumeric() || self.b[j] == b'.' || self.b[j] == b'_') {
            j += 1;
        }
        j
    }

    fn ident(&self, i: usize) -> usize {
        let mut j = i;
        while j < self.b.len() && is_id(self.b[j]) {
            j += 1;
        }
        j
    }

    fn next_non_space(&self, mut j: usize) -> Option<u8> {
        while j < self.b.len() && (self.b[j] == b' ' || self.b[j] == b'\t') {
            j += 1;
        }
        self.b.get(j).copied()
    }

    fn js(&mut self, from: usize, to: usize, stop: Option<&str>) -> usize {
        let mut i = from;
        while i < to {
            if let Some(st) = stop
                && self.at(i, st)
            {
                return i;
            }
            let c = self.b[i];
            if self.at(i, "//") {
                let e = self.line_end(i);
                self.push(i..e, Kind::Comment);
                i = e;
            } else if self.at(i, "/*") {
                let e = self.until(i + 2, "*/");
                self.push(i..e, Kind::Comment);
                i = e;
            } else if c == b'"' || c == b'\'' || c == b'`' {
                let e = self.string(i, c, c == b'`');
                let k = if self.next_non_space(e) == Some(b':') { Kind::Property } else { Kind::String };
                self.push(i..e, k);
                i = e;
            } else if c.is_ascii_digit() {
                let e = self.number(i);
                self.push(i..e, Kind::Number);
                i = e;
            } else if is_id_start(c) {
                let e = self.ident(i);
                let w = &self.s[i..e];
                let prev_dot = i > 0 && self.b[i - 1] == b'.';
                let k = if JS_KW.contains(&w) && !prev_dot {
                    Kind::Keyword
                } else if JS_CONST.contains(&w) {
                    Kind::Constant
                } else if self.next_non_space(e) == Some(b'(') {
                    Kind::Function
                } else if w.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    Kind::Type
                } else if prev_dot || self.next_non_space(e) == Some(b':') && !prev_dot {
                    Kind::Property
                } else {
                    Kind::Text
                };
                if k != Kind::Text {
                    self.push(i..e, k);
                }
                i = e;
            } else {
                i += 1;
            }
        }
        to
    }

    fn json(&mut self) {
        let mut i = 0;
        while i < self.b.len() {
            let c = self.b[i];
            if c == b'"' {
                let e = self.string(i, b'"', false);
                let k = if self.next_non_space(e) == Some(b':') { Kind::Property } else { Kind::String };
                self.push(i..e, k);
                i = e;
            } else if c == b'-' || c.is_ascii_digit() {
                let e = self.number(i + 1);
                self.push(i..e, Kind::Number);
                i = e;
            } else if self.at(i, "true") || self.at(i, "false") || self.at(i, "null") {
                let e = self.ident(i);
                self.push(i..e, Kind::Constant);
                i = e;
            } else if self.at(i, "//") {
                let e = self.line_end(i);
                self.push(i..e, Kind::Comment);
                i = e;
            } else {
                i += 1;
            }
        }
    }

    fn css(&mut self, from: usize, to: usize, stop: Option<&str>) -> usize {
        let mut i = from;
        let mut depth = 0usize;
        while i < to {
            if let Some(st) = stop
                && self.at(i, st)
            {
                return i;
            }
            let c = self.b[i];
            if self.at(i, "/*") {
                let e = self.until(i + 2, "*/");
                self.push(i..e, Kind::Comment);
                i = e;
            } else if self.at(i, "//") && (i == 0 || self.b[i - 1] != b':') {
                let e = self.line_end(i);
                self.push(i..e, Kind::Comment);
                i = e;
            } else if c == b'"' || c == b'\'' {
                let e = self.string(i, c, false);
                self.push(i..e, Kind::String);
                i = e;
            } else if c == b'{' {
                depth += 1;
                i += 1;
            } else if c == b'}' {
                depth = depth.saturating_sub(1);
                i += 1;
            } else if c == b'@' {
                let e = self.ident(i + 1);
                self.push(i..e, Kind::Keyword);
                i = e.max(i + 1);
            } else if c == b'$' || (c == b'-' && self.at(i, "--")) {
                let mut e = i + 1;
                while e < to && (is_id(self.b[e]) || self.b[e] == b'-') {
                    e += 1;
                }
                self.push(i..e, Kind::Variable);
                i = e;
            } else if (c == b'#' || c == b'.') && depth == 0 && self.b.get(i + 1).is_some_and(|n| is_id_start(*n)) {
                let mut e = i + 1;
                while e < to && (is_id(self.b[e]) || self.b[e] == b'-') {
                    e += 1;
                }
                self.push(i..e, Kind::Type);
                i = e;
            } else if c == b'#' && depth > 0 {
                let mut e = i + 1;
                while e < to && self.b[e].is_ascii_hexdigit() {
                    e += 1;
                }
                self.push(i..e, Kind::Number);
                i = e;
            } else if c.is_ascii_digit() {
                let mut e = i;
                while e < to && (self.b[e].is_ascii_alphanumeric() || self.b[e] == b'.' || self.b[e] == b'%') {
                    e += 1;
                }
                self.push(i..e, Kind::Number);
                i = e;
            } else if is_id_start(c) || c == b'-' {
                let mut e = i;
                while e < to && (is_id(self.b[e]) || self.b[e] == b'-') {
                    e += 1;
                }
                let k = if depth > 0 && self.next_non_space(e) == Some(b':') {
                    Kind::Property
                } else if depth == 0 {
                    Kind::Tag
                } else if self.next_non_space(e) == Some(b'(') {
                    Kind::Function
                } else {
                    Kind::Constant
                };
                self.push(i..e, k);
                i = e.max(i + 1);
            } else {
                i += 1;
            }
        }
        to
    }

    fn yaml(&mut self, env: bool) {
        let mut i = 0;
        while i < self.b.len() {
            let le = self.line_end(i);
            let line = &self.s[i..le];
            let trimmed = line.trim_start();
            let lead = i + (line.len() - trimmed.len());
            if trimmed.starts_with('#') || trimmed.starts_with(';') && env {
                self.push(lead..le, Kind::Comment);
            } else if env && trimmed.starts_with('[') {
                self.push(lead..le, Kind::Type);
            } else {
                let mut k0 = lead;
                if !env && trimmed.starts_with("- ") {
                    self.push(lead..lead + 1, Kind::Punctuation);
                    k0 = lead + 2;
                }
                let rest = &self.s[k0..le];
                let sep = if env { rest.find('=') } else { rest.find(": ").or_else(|| rest.strip_suffix(':').map(|r| r.len())) };
                let mut vstart = k0;
                if let Some(p) = sep {
                    let key = &rest[..p];
                    if !key.contains(' ') || key.starts_with("export ") || key.starts_with('"') || key.starts_with('\'') {
                        self.push(k0..k0 + p, Kind::Property);
                        vstart = k0 + p + 1;
                    }
                }
                self.value(vstart, le, env);
            }
            i = le + 1;
        }
    }

    fn value(&mut self, from: usize, to: usize, env: bool) {
        let v = self.s[from..to].trim();
        if v.is_empty() {
            return;
        }
        let start = from + self.s[from..to].find(v).unwrap_or(0);
        let mut end = start + v.len();
        if let Some(h) = self.s[start..end].find(" #") {
            self.push(start + h + 1..end, Kind::Comment);
            end = start + h;
        }
        let v = self.s[start..end].trim_end();
        let end = start + v.len();
        let lower = v.to_ascii_lowercase();
        if v.starts_with('"') || v.starts_with('\'') {
            self.push(start..end, Kind::String);
        } else if matches!(lower.as_str(), "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off") {
            self.push(start..end, Kind::Constant);
        } else if v.parse::<f64>().is_ok() {
            self.push(start..end, Kind::Number);
        } else if v.starts_with('&') || v.starts_with('*') || v.starts_with('!') || v.starts_with('%') && !env {
            self.push(start..end, Kind::Type);
        } else if v.contains("${") || v.starts_with('$') {
            self.push(start..end, Kind::Variable);
        } else if env || !v.starts_with(['[', '{', '|', '>']) {
            self.push(start..end, Kind::String);
        }
    }

    fn markdown(&mut self) {
        let mut i = 0;
        let mut fence = false;
        while i < self.b.len() {
            let le = self.line_end(i);
            let line = &self.s[i..le];
            let t = line.trim_start();
            let lead = i + (line.len() - t.len());
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = !fence;
                self.push(lead..le, Kind::Comment);
            } else if fence {
                self.push(i..le, Kind::String);
            } else if t.starts_with('#') {
                self.push(lead..le, Kind::Keyword);
            } else if t.starts_with('>') {
                self.push(lead..le, Kind::Comment);
            } else {
                if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
                    self.push(lead..lead + 1, Kind::Punctuation);
                }
                let mut j = i;
                while j < le {
                    let c = self.b[j];
                    if c == b'`' {
                        let e = self.s[j + 1..le].find('`').map(|p| j + 1 + p + 1).unwrap_or(le);
                        self.push(j..e, Kind::String);
                        j = e;
                    } else if self.at(j, "**") || self.at(j, "__") {
                        let pat = &self.s[j..j + 2];
                        let e = self.s[j + 2..le].find(pat).map(|p| j + 2 + p + 2).unwrap_or(j + 2);
                        self.push(j..e, Kind::Type);
                        j = e;
                    } else if c == b'[' {
                        if let Some(close) = self.s[j..le].find("](") {
                            let e = self.s[j + close..le].find(')').map(|p| j + close + p + 1).unwrap_or(le);
                            self.push(j..j + close + 1, Kind::Function);
                            self.push(j + close + 1..e, Kind::Comment);
                            j = e;
                        } else {
                            j += 1;
                        }
                    } else {
                        j += 1;
                    }
                }
            }
            i = le + 1;
        }
    }

    fn shell(&mut self) {
        let mut i = 0;
        let mut line_start = true;
        while i < self.b.len() {
            let c = self.b[i];
            if c == b'\n' {
                line_start = true;
                i += 1;
                continue;
            }
            if line_start {
                let le = self.line_end(i);
                let line = &self.s[i..le];
                if !line.starts_with([' ', '\t', '#'])
                    && let Some(p) = line.find(':')
                    && !line[..p].contains(['=', ' ', '$'])
                    && !line[p..].starts_with(":=")
                    && p > 0
                {
                    self.push(i..i + p, Kind::Function);
                }
                line_start = false;
            }
            if c == b'#' {
                let e = self.line_end(i);
                self.push(i..e, Kind::Comment);
                i = e;
            } else if c == b'"' || c == b'\'' {
                let e = self.string(i, c, true);
                self.push(i..e, Kind::String);
                i = e;
            } else if c == b'$' {
                let e = if self.b.get(i + 1) == Some(&b'{') || self.b.get(i + 1) == Some(&b'(') {
                    let close = if self.b[i + 1] == b'{' { "}" } else { ")" };
                    self.until(i + 2, close)
                } else {
                    self.ident(i + 1).max(i + 2)
                };
                self.push(i..e.min(self.b.len()), Kind::Variable);
                i = e;
            } else if is_id_start(c) {
                let e = self.ident(i);
                let w = &self.s[i..e];
                if SH_KW.contains(&w) {
                    self.push(i..e, Kind::Keyword);
                } else if self.b.get(e) == Some(&b'=') {
                    self.push(i..e, Kind::Property);
                }
                i = e;
            } else if c.is_ascii_digit() && (i == 0 || !is_id(self.b[i - 1])) {
                let e = self.number(i);
                self.push(i..e, Kind::Number);
                i = e;
            } else {
                i += 1;
            }
        }
    }

    fn sql(&mut self) {
        let mut i = 0;
        while i < self.b.len() {
            let c = self.b[i];
            if self.at(i, "--") {
                let e = self.line_end(i);
                self.push(i..e, Kind::Comment);
                i = e;
            } else if self.at(i, "/*") {
                let e = self.until(i + 2, "*/");
                self.push(i..e, Kind::Comment);
                i = e;
            } else if c == b'\'' || c == b'"' || c == b'`' {
                let e = self.string(i, c, true);
                self.push(i..e, if c == b'\'' { Kind::String } else { Kind::Property });
                i = e;
            } else if c.is_ascii_digit() {
                let e = self.number(i);
                self.push(i..e, Kind::Number);
                i = e;
            } else if is_id_start(c) {
                let e = self.ident(i);
                let w = self.s[i..e].to_ascii_lowercase();
                if SQL_KW.contains(&w.as_str()) {
                    self.push(i..e, Kind::Keyword);
                } else if self.next_non_space(e) == Some(b'(') {
                    self.push(i..e, Kind::Function);
                }
                i = e;
            } else {
                i += 1;
            }
        }
    }

    fn html(&mut self, blade: bool) {
        let mut i = 0;
        while i < self.b.len() {
            let c = self.b[i];
            if blade && self.at(i, "{{--") {
                let e = self.until(i, "--}}");
                self.push(i..e, Kind::Comment);
                i = e;
            } else if blade && (self.at(i, "{{") || self.at(i, "{!!")) {
                let (open, close) = if self.at(i, "{{") { (2, "}}") } else { (3, "!!}") };
                self.push(i..i + open, Kind::Keyword);
                let end = self.s[i + open..].find(close).map(|p| i + open + p).unwrap_or(self.b.len());
                self.php_expr(i + open, end);
                let e2 = (end + close.len()).min(self.b.len());
                self.push(end..e2, Kind::Keyword);
                i = e2;
            } else if blade && c == b'@' && self.b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic()) && (i == 0 || !is_id(self.b[i - 1])) {
                let e = self.ident(i + 1);
                let word = &self.s[i + 1..e];
                self.push(i..e, Kind::Keyword);
                if word == "php" {
                    let end = self.s[e..].find("@endphp").map(|p| e + p).unwrap_or(self.b.len());
                    self.php_expr(e, end);
                    i = end;
                } else if self.b.get(e) == Some(&b'(') {
                    let mut depth = 0;
                    let mut j = e;
                    while j < self.b.len() {
                        match self.b[j] {
                            b'(' => depth += 1,
                            b')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    self.php_expr(e + 1, j);
                    i = (j + 1).min(self.b.len());
                } else {
                    i = e;
                }
            } else if self.at(i, "<!--") {
                let e = self.until(i, "-->");
                self.push(i..e, Kind::Comment);
                i = e;
            } else if c == b'<' && self.b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || *n == b'/' || *n == b'!') {
                let close = self.b[i + 1] == b'/';
                let ns = i + 1 + close as usize;
                let mut ne = ns;
                while ne < self.b.len() && (is_id(self.b[ne]) || matches!(self.b[ne], b'-' | b':' | b'.' | b'!')) {
                    ne += 1;
                }
                let tag = self.s[ns..ne].to_ascii_lowercase();
                self.push(ns..ne, if tag.contains('-') || tag.starts_with("x-") || tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) { Kind::Type } else { Kind::Tag });
                let mut j = ne;
                while j < self.b.len() && self.b[j] != b'>' {
                    let d = self.b[j];
                    if d == b'"' || d == b'\'' {
                        let e = self.string(j, d, true);
                        self.push(j..e, Kind::String);
                        j = e;
                    } else if blade && self.at(j, "{{") {
                        let end = self.s[j..].find("}}").map(|p| j + p + 2).unwrap_or(self.b.len());
                        self.push(j..end, Kind::Variable);
                        j = end;
                    } else if is_id_start(d) || matches!(d, b':' | b'@' | b'#' | b'v') {
                        let mut e = j;
                        while e < self.b.len() && (is_id(self.b[e]) || matches!(self.b[e], b'-' | b':' | b'@' | b'.' | b'#')) {
                            e += 1;
                        }
                        let e = e.max(j + 1);
                        self.push(j..e, Kind::Property);
                        j = e;
                    } else {
                        j += 1;
                    }
                }
                i = (j + 1).min(self.b.len());
                if !close && (tag == "script" || tag == "style") {
                    let stop = if tag == "script" { "</script" } else { "</style" };
                    let end = self.s[i..].find(stop).map(|p| i + p).unwrap_or(self.b.len());
                    if tag == "script" {
                        self.js(i, end, None);
                    } else {
                        self.css(i, end, None);
                    }
                    i = end;
                }
            } else if c == b'&' {
                let e = self.s[i..].find(';').filter(|p| *p < 10).map(|p| i + p + 1).unwrap_or(i + 1);
                self.push(i..e, Kind::Constant);
                i = e;
            } else {
                i += 1;
            }
        }
    }

    fn php_expr(&mut self, from: usize, to: usize) {
        let mut i = from;
        while i < to {
            let c = self.b[i];
            if c == b'$' && self.b.get(i + 1).is_some_and(|n| is_id_start(*n)) {
                let e = self.ident(i + 1).min(to);
                self.push(i..e, Kind::Variable);
                i = e;
            } else if c == b'\'' || c == b'"' {
                let e = self.string(i, c, true).min(to);
                self.push(i..e, Kind::String);
                i = e;
            } else if c.is_ascii_digit() {
                let e = self.number(i).min(to);
                self.push(i..e, Kind::Number);
                i = e;
            } else if is_id_start(c) {
                let e = self.ident(i).min(to);
                let w = &self.s[i..e];
                let arrow = i >= 2 && &self.s[i - 2..i] == "->";
                let k = if matches!(w, "true" | "false" | "null") {
                    Kind::Constant
                } else if matches!(w, "fn" | "function" | "use" | "new" | "as" | "foreach" | "if" | "else" | "return" | "match" | "instanceof") {
                    Kind::Keyword
                } else if self.next_non_space(e) == Some(b'(') {
                    Kind::Function
                } else if arrow {
                    Kind::Property
                } else if w.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    Kind::Type
                } else {
                    Kind::Text
                };
                if k != Kind::Text {
                    self.push(i..e, k);
                }
                i = e;
            } else {
                i += 1;
            }
        }
    }
}

pub fn highlight_all(lang: Lang, text: &str) -> Vec<(Range<usize>, Kind)> {
    let mut s = Scan::new(text);
    match lang {
        Lang::Js => {
            s.js(0, text.len(), None);
        }
        Lang::Json => s.json(),
        Lang::Css => {
            s.css(0, text.len(), None);
        }
        Lang::Yaml => s.yaml(false),
        Lang::Env | Lang::Toml => s.yaml(true),
        Lang::Markdown => s.markdown(),
        Lang::Html => s.html(false),
        Lang::Blade => s.html(true),
        Lang::Shell => s.shell(),
        Lang::Sql => s.sql(),
    }
    let mut out = s.out;
    out.retain(|(r, _)| r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
    out.sort_by_key(|(r, _)| r.start);
    let mut cleaned: Vec<(Range<usize>, Kind)> = Vec::with_capacity(out.len());
    for (r, k) in out {
        if let Some(last) = cleaned.last()
            && r.start < last.0.end
        {
            continue;
        }
        cleaned.push((r, k));
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(lang: Lang, src: &str) -> Vec<(String, Kind)> {
        highlight_all(lang, src).into_iter().map(|(r, k)| (src[r].to_string(), k)).collect()
    }

    #[test]
    fn detects_languages() {
        assert_eq!(lang_for(Path::new("resources/views/a.blade.php")), Some(Lang::Blade));
        assert_eq!(lang_for(Path::new(".env.example")), Some(Lang::Env));
        assert_eq!(lang_for(Path::new("Makefile")), Some(Lang::Shell));
        assert_eq!(lang_for(Path::new("app.tsx")), Some(Lang::Js));
        assert_eq!(lang_for(Path::new("phpstan.neon")), Some(Lang::Yaml));
        assert_eq!(lang_for(Path::new("a.php")), None);
    }

    #[test]
    fn js_tokens() {
        let k = kinds(Lang::Js, "const a = foo('x'); // hi\nreturn {key: 1}");
        assert!(k.contains(&("const".into(), Kind::Keyword)));
        assert!(k.contains(&("foo".into(), Kind::Function)));
        assert!(k.contains(&("'x'".into(), Kind::String)));
        assert!(k.contains(&("// hi".into(), Kind::Comment)));
        assert!(k.contains(&("key".into(), Kind::Property)));
    }

    #[test]
    fn json_keys() {
        let k = kinds(Lang::Json, r#"{"name": "tusk", "n": 2, "ok": true}"#);
        assert!(k.contains(&("\"name\"".into(), Kind::Property)));
        assert!(k.contains(&("\"tusk\"".into(), Kind::String)));
        assert!(k.contains(&("true".into(), Kind::Constant)));
    }

    #[test]
    fn env_and_yaml() {
        let k = kinds(Lang::Env, "# c\nAPP_NAME=Tusk\nAPP_DEBUG=true\n");
        assert!(k.contains(&("APP_NAME".into(), Kind::Property)));
        assert!(k.contains(&("true".into(), Kind::Constant)));
        let k = kinds(Lang::Yaml, "services:\n  app:\n    image: \"php:8\"\n    ports:\n      - 80\n");
        assert!(k.contains(&("services".into(), Kind::Property)));
        assert!(k.contains(&("\"php:8\"".into(), Kind::String)));
    }

    #[test]
    fn blade() {
        let k = kinds(Lang::Blade, "@if($user)\n<div class=\"a\">{{ $user->name }}</div>\n@endif\n{{-- note --}}");
        assert!(k.contains(&("@if".into(), Kind::Keyword)));
        assert!(k.contains(&("$user".into(), Kind::Variable)));
        assert!(k.contains(&("div".into(), Kind::Tag)));
        assert!(k.contains(&("name".into(), Kind::Property)));
        assert!(k.contains(&("{{-- note --}}".into(), Kind::Comment)));
    }

    #[test]
    fn makefile_targets() {
        let k = kinds(Lang::Shell, "up: ## start\n\tdocker compose up -d $(ARGS)\n");
        assert!(k.contains(&("up".into(), Kind::Function)));
        assert!(k.contains(&("$(ARGS)".into(), Kind::Variable)));
    }
}
