use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter::{InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Keyword,
    Type,
    Function,
    Variable,
    String,
    Number,
    Comment,
    DocTag,
    Property,
    Punctuation,
    Text,
    Tag,
    Constant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub source: &'static str,
}

const EXTRA_HIGHLIGHTS: &str = r#"
(class_declaration name: (name) @type)
(interface_declaration name: (name) @type)
(trait_declaration name: (name) @type)
(enum_declaration name: (name) @type)
(base_clause [(name) (qualified_name)] @type)
(class_interface_clause [(name) (qualified_name)] @type)
(use_declaration [(name) (qualified_name)] @type)
(class_constant_access_expression . [(name) (qualified_name)] @type)
(scoped_property_access_expression scope: [(name) (qualified_name)] @type)
(enum_case name: (name) @constant)
(attribute_list) @attribute
(nullsafe_member_call_expression name: (name) @function.method)
(nullsafe_member_access_expression name: (name) @property)
["->" "?->" "::" "=>"] @punctuation
[(primitive_type) (cast_type)] @keyword
(named_type (name) @keyword (#any-of? @keyword "static" "self" "parent"))
(relative_scope) @keyword
(boolean) @keyword
(null) @keyword
((variable_name) @keyword (#eq? @keyword "$this"))
"#;

pub fn language() -> Language {
    tree_sitter_php::LANGUAGE_PHP.into()
}

fn query() -> &'static Query {
    static Q: OnceLock<Query> = OnceLock::new();
    Q.get_or_init(|| {
        let src = format!("{}\n{}", EXTRA_HIGHLIGHTS, tree_sitter_php::HIGHLIGHTS_QUERY);
        Query::new(&language(), &src).expect("highlight query")
    })
}

fn kind_for_capture(name: &str) -> Option<Kind> {
    Some(match name {
        "keyword" | "variable.builtin" | "constant.builtin" | "function.builtin" | "module.builtin" => Kind::Keyword,
        "type" | "type.builtin" | "constructor" => Kind::Type,
        "function" | "function.method" => Kind::Function,
        "variable" => Kind::Variable,
        "string" => Kind::String,
        "number" => Kind::Number,
        "comment" => Kind::Comment,
        "attribute" => Kind::DocTag,
        "property" => Kind::Property,
        "punctuation" => Kind::Punctuation,
        "tag" => Kind::Tag,
        "constant" => Kind::Constant,
        "module" => Kind::Text,
        _ => return None,
    })
}

pub struct Document {
    parser: Parser,
    tree: Option<Tree>,
    edited: bool,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        let mut parser = Parser::new();
        parser.set_language(&language()).expect("php grammar");
        Self { parser, tree: None, edited: false }
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    pub fn edit(&mut self, e: &tusk_edit::Edit) {
        if let Some(tree) = self.tree.as_mut() {
            self.edited = true;
            tree.edit(&InputEdit {
                start_byte: e.start_byte,
                old_end_byte: e.old_end_byte,
                new_end_byte: e.new_end_byte,
                start_position: Point::new(e.start.0, e.start.1),
                old_end_position: Point::new(e.old_end.0, e.old_end.1),
                new_end_position: Point::new(e.new_end.0, e.new_end.1),
            });
        }
    }

    pub fn parse(&mut self, text: &str) {
        let old = self.tree.take().filter(|_| self.edited);
        self.edited = false;
        self.tree = self.parser.parse(text, old.as_ref());
        if self.tree.is_none() {
            self.tree = self.parser.parse(text, None);
        }
    }

    pub fn highlights(&self, text: &str, range: Range<usize>) -> Vec<(Range<usize>, Kind)> {
        let Some(tree) = self.tree.as_ref() else { return Vec::new() };
        highlight_tree(tree, text, range)
    }

    pub fn diagnostics(&self, text: &str) -> Vec<Diagnostic> {
        let Some(tree) = self.tree.as_ref() else { return Vec::new() };
        syntax_errors(tree.root_node(), text)
    }
}

pub mod tusk_edit {
    #[derive(Clone, Copy, Debug)]
    pub struct Edit {
        pub start_byte: usize,
        pub old_end_byte: usize,
        pub new_end_byte: usize,
        pub start: (usize, usize),
        pub old_end: (usize, usize),
        pub new_end: (usize, usize),
    }
}

pub fn highlight_tree(tree: &Tree, text: &str, range: Range<usize>) -> Vec<(Range<usize>, Kind)> {
    let start = range.start.min(text.len());
    let end = range.end.min(text.len()).max(start);
    let len = end - start;
    if len == 0 {
        return Vec::new();
    }
    let q = query();
    let names = q.capture_names();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(start..end);
    let mut caps: Vec<(usize, usize, Kind, usize)> = Vec::new();
    let mut it = cursor.captures(q, tree.root_node(), text.as_bytes());
    while let Some((m, idx)) = it.next() {
        let c = m.captures[*idx];
        let Some(kind) = kind_for_capture(names[c.index as usize]) else { continue };
        let n = c.node;
        let s = n.start_byte().max(start);
        let e = n.end_byte().min(end);
        if s >= e {
            continue;
        }
        let kind = if kind == Kind::Comment && text[n.start_byte()..].starts_with("/**") { Kind::Comment } else { kind };
        caps.push((s, e, kind, m.pattern_index));
    }
    caps.sort_by(|a, b| (b.1 - b.0).cmp(&(a.1 - a.0)).then(b.3.cmp(&a.3)));
    let mut paint: Vec<Option<Kind>> = vec![None; len];
    for (s, e, k, _) in caps {
        for slot in &mut paint[s - start..e - start] {
            *slot = Some(k);
        }
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < len {
        if paint[i] == Some(Kind::Comment) && bytes[start + i] == b'@' {
            let mut j = i + 1;
            while j < len && (bytes[start + j].is_ascii_alphanumeric() || bytes[start + j] == b'-' || bytes[start + j] == b'_') && paint[j] == Some(Kind::Comment) {
                j += 1;
            }
            let doc = is_doc_comment_at(text, start + i);
            if doc && j > i + 1 {
                for slot in &mut paint[i..j] {
                    *slot = Some(Kind::DocTag);
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    let mut out: Vec<(Range<usize>, Kind)> = Vec::new();
    let mut i = 0;
    while i < len {
        let k = paint[i];
        let mut j = i + 1;
        while j < len && paint[j] == k {
            j += 1;
        }
        if let Some(k) = k {
            out.push((start + i..start + j, k));
        }
        i = j;
    }
    out
}

fn is_doc_comment_at(text: &str, at: usize) -> bool {
    let before = &text[..at];
    match (before.rfind("/**"), before.rfind("*/")) {
        (Some(o), Some(c)) => o > c,
        (Some(_), None) => true,
        _ => false,
    }
}

fn syntax_errors(root: Node, text: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if !root.has_error() {
        return out;
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if out.len() > 200 {
            break;
        }
        if n.is_missing() {
            let kind = n.kind();
            out.push(Diagnostic {
                range: n.start_byte()..n.end_byte().max(n.start_byte() + 1).min(text.len().max(n.start_byte())),
                severity: Severity::Error,
                message: format!("Syntax error: expected `{}`", kind),
                source: "Tusk",
            });
            continue;
        }
        if n.is_error() {
            let s = n.start_byte();
            let e = n.end_byte();
            let snippet: String = text.get(s..e).unwrap_or("").chars().take(24).collect();
            let snippet = snippet.split('\n').next().unwrap_or("").trim().to_string();
            out.push(Diagnostic {
                range: s..e.max(s + 1),
                severity: Severity::Error,
                message: if snippet.is_empty() { "Syntax error".to_string() } else { format!("Syntax error: unexpected `{}`", snippet) },
                source: "Tusk",
            });
            continue;
        }
        if n.has_error() {
            let mut c = n.walk();
            for ch in n.children(&mut c) {
                stack.push(ch);
            }
        }
    }
    out.sort_by_key(|d| d.range.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_basic_php() {
        let src = "<?php\nnamespace App;\n/** @var int */\nclass Order extends Model {\n  public function place(int $x): void { $this->items()->save(); }\n}\n";
        let mut d = Document::new();
        d.parse(src);
        let h = d.highlights(src, 0..src.len());
        let kind_of = |needle: &str| {
            let at = src.find(needle).unwrap();
            h.iter().find(|(r, _)| r.contains(&at)).map(|(_, k)| *k)
        };
        assert_eq!(kind_of("class"), Some(Kind::Keyword));
        assert_eq!(kind_of("Order"), Some(Kind::Type));
        assert_eq!(kind_of("Model"), Some(Kind::Type));
        assert_eq!(kind_of("place"), Some(Kind::Function));
        assert_eq!(kind_of("$x"), Some(Kind::Variable));
        assert_eq!(kind_of("$this"), Some(Kind::Keyword));
        assert_eq!(kind_of("items"), Some(Kind::Function));
        assert_eq!(kind_of("@var"), Some(Kind::DocTag));
        assert_eq!(kind_of("->"), Some(Kind::Punctuation));
    }

    #[test]
    fn reports_syntax_errors() {
        let src = "<?php\nfunction a( { return 1 }\n";
        let mut d = Document::new();
        d.parse(src);
        assert!(!d.diagnostics(src).is_empty());
        let ok = "<?php\nfunction a() { return 1; }\n";
        d.parse(ok);
        assert!(d.diagnostics(ok).is_empty());
    }
}
