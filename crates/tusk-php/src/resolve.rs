use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Tree};

use crate::eloquent;
use crate::index::{FileContext, Index, Symbol, SymbolKind, doc_type, primary_type, text};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range<usize>,
    pub line: usize,
}

impl Location {
    pub(crate) fn of(s: &Symbol) -> Self {
        Self { path: s.path.as_ref().clone(), range: s.range.clone(), line: s.line }
    }
}

#[derive(Clone, Debug)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: String,
    pub insert: String,
    pub doc: Option<String>,
    pub source: String,
    pub auto_import: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Method,
    Property,
    Constant,
    Class,
    Function,
    Variable,
    Keyword,
    Folder,
    File,
}

impl CompletionKind {
    pub fn letter(&self) -> &'static str {
        match self {
            CompletionKind::Method => "m",
            CompletionKind::Property => "p",
            CompletionKind::Constant => "k",
            CompletionKind::Class => "c",
            CompletionKind::Function => "f",
            CompletionKind::Variable => "v",
            CompletionKind::Keyword => "kw",
            CompletionKind::Folder => "d",
            CompletionKind::File => "fi",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Completions {
    pub replace: Range<usize>,
    pub prefix: String,
    pub items: Vec<CompletionItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodStub {
    pub class: String,
    pub path: PathBuf,
    pub name: String,
    pub is_static: bool,
    pub private: bool,
    pub params: Vec<String>,
}

impl MethodStub {
    pub fn render(&self, indent: &str) -> (String, usize) {
        let head = format!(
            "{indent}{} {}function {}({})\n{indent}{{\n{indent}{indent}",
            if self.private { "private" } else { "public" },
            if self.is_static { "static " } else { "" },
            self.name,
            self.params.join(", ")
        );
        let caret = head.len();
        (format!("{head}\n{indent}}}\n"), caret)
    }
}

pub fn method_insertion(src: &str, class: &Symbol, stub: &MethodStub) -> Option<(usize, String, usize)> {
    let close = class.full_range.end.checked_sub(1)?;
    if !src.get(close..)?.starts_with('}') {
        return None;
    }
    let line_start = src[..close].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let body = &src[class.full_range.start..close];
    let indent = body
        .lines()
        .skip(1)
        .find(|l| !l.trim().is_empty())
        .map(|l| l[..l.len() - l.trim_start().len()].to_string())
        .filter(|i| !i.is_empty())
        .unwrap_or_else(|| "    ".into());
    let (text, caret) = stub.render(&indent);
    if src[line_start..close].trim().is_empty() {
        let empty = src[..line_start].trim_end().ends_with('{');
        let lead = if empty { "" } else { "\n" };
        Some((line_start, format!("{lead}{text}"), lead.len() + caret))
    } else {
        Some((close, format!("\n{text}"), 1 + caret))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    pub params: Vec<Range<usize>>,
    pub active: usize,
    pub args: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct Hover {
    pub title: String,
    pub detail: String,
    pub doc: Option<String>,
    pub range: Range<usize>,
}

const KEYWORDS: &[&str] = &[
    "abstract", "array", "as", "break", "case", "catch", "class", "clone", "const", "continue", "declare", "default", "do", "echo", "else",
    "elseif", "empty", "enum", "extends", "false", "final", "finally", "fn", "for", "foreach", "function", "global", "if", "implements",
    "include", "instanceof", "interface", "isset", "list", "match", "namespace", "new", "null", "parent", "private", "protected", "public",
    "readonly", "require", "require_once", "return", "self", "static", "switch", "throw", "trait", "true", "try", "unset", "use", "while",
    "yield",
];

pub struct Resolver<'a> {
    pub tree: &'a Tree,
    pub src: &'a str,
    pub index: &'a Index,
    pub path: &'a Path,
    pub ctx: FileContext,
}

impl<'a> Resolver<'a> {
    pub fn new(tree: &'a Tree, src: &'a str, index: &'a Index, path: &'a Path) -> Self {
        let ctx = FileContext::from_tree(tree, src);
        Self { tree, src, index, path, ctx }
    }

    pub(crate) fn node_at(&self, offset: usize) -> Option<Node<'a>> {
        let root = self.tree.root_node();
        let n = root.descendant_for_byte_range(offset, offset)?;
        if n.start_byte() == offset && offset > 0 && !is_identifier_node(n) {
            let prev = root.descendant_for_byte_range(offset - 1, offset - 1)?;
            if is_identifier_node(prev) {
                return Some(prev);
            }
        }
        Some(n)
    }

    pub fn enclosing_class_fqn(&self, node: Node) -> Option<String> {
        let mut cur = Some(node);
        while let Some(n) = cur {
            if matches!(n.kind(), "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration") {
                let name = n.child_by_field_name("name")?;
                let nm = text(name, self.src);
                return Some(if self.ctx.namespace.is_empty() { nm.to_string() } else { format!("{}\\{}", self.ctx.namespace, nm) });
            }
            cur = n.parent();
        }
        None
    }

    fn enclosing_function(&self, node: Node<'a>) -> Option<Node<'a>> {
        let mut cur = Some(node);
        while let Some(n) = cur {
            if matches!(n.kind(), "method_declaration" | "function_definition" | "anonymous_function" | "arrow_function") {
                return Some(n);
            }
            cur = n.parent();
        }
        None
    }

    pub fn scope_at(&self, offset: usize) -> (Option<String>, Option<String>) {
        let Some(n) = self.node_at(offset) else { return (None, None) };
        let class = self.enclosing_class_fqn(n).map(|c| c.rsplit('\\').next().unwrap_or(&c).to_string());
        let mut cur = Some(n);
        let mut func = None;
        while let Some(x) = cur {
            if matches!(x.kind(), "method_declaration" | "function_definition") {
                func = x.child_by_field_name("name").map(|nm| format!("{}()", text(nm, self.src)));
                break;
            }
            cur = x.parent();
        }
        (class, func)
    }

    fn resolve_scope_name(&self, scope: Node, at: Node) -> Option<String> {
        let t = text(scope, self.src);
        match t.to_ascii_lowercase().as_str() {
            "self" | "static" => self.enclosing_class_fqn(at),
            "parent" => {
                let c = self.enclosing_class_fqn(at)?;
                self.index.class(&c)?.extends.first().cloned()
            }
            _ => {
                if scope.kind() == "name" || scope.kind() == "qualified_name" || scope.kind() == "relative_name" {
                    Some(self.ctx.resolve_class(t))
                } else {
                    self.infer(scope, 0)
                }
            }
        }
    }

    pub fn infer(&self, expr: Node, depth: usize) -> Option<String> {
        if depth > 12 {
            return None;
        }
        let self_fqn = self.enclosing_class_fqn(expr);
        match expr.kind() {
            "variable_name" => {
                let name = text(expr, self.src);
                if name == "$this" {
                    return self_fqn;
                }
                self.infer_variable(expr, name, depth)
            }
            "parenthesized_expression" => expr.named_child(0).and_then(|c| self.infer(c, depth + 1)),
            "object_creation_expression" => {
                let mut c = expr.walk();
                let name = expr.named_children(&mut c).find(|n| matches!(n.kind(), "name" | "qualified_name" | "relative_name"))?;
                let t = text(name, self.src);
                match t.to_ascii_lowercase().as_str() {
                    "static" | "self" => self_fqn,
                    _ => Some(self.ctx.resolve_class(t)),
                }
            }
            "member_access_expression" | "nullsafe_member_access_expression" => {
                let obj = expr.child_by_field_name("object")?;
                let name = expr.child_by_field_name("name")?;
                let class = self.infer(obj, depth + 1)?;
                let pname = text(name, self.src).trim_start_matches('$');
                if let Some(m) = self.index.member(eloquent::base(&class), pname, &[SymbolKind::Property]) {
                    return m.type_hint.clone();
                }
                eloquent::property(self.index, &class, pname).and_then(|(_, t)| t)
            }
            "member_call_expression" | "nullsafe_member_call_expression" => {
                let obj = expr.child_by_field_name("object")?;
                let name = expr.child_by_field_name("name")?;
                let class = self.infer(obj, depth + 1)?;
                if let Some((_, t)) = eloquent::method(self.index, &class, text(name, self.src), false) {
                    return t;
                }
                let class = eloquent::base(&class).to_string();
                let m = self.index.member(&class, text(name, self.src), &[SymbolKind::Method])?;
                if m.type_hint.as_deref().map(|t| t.eq_ignore_ascii_case(m.container.as_deref().unwrap_or(""))).unwrap_or(false) {
                    return Some(class);
                }
                m.type_hint.clone()
            }
            "scoped_call_expression" => {
                let scope = expr.child_by_field_name("scope")?;
                let name = expr.child_by_field_name("name")?;
                let class = self.resolve_scope_name(scope, expr)?;
                if let Some((_, t)) = eloquent::method(self.index, &class, text(name, self.src), true) {
                    return t;
                }
                let m = self.index.member(&class, text(name, self.src), &[SymbolKind::Method])?;
                if m.type_hint.as_deref().map(|t| t.eq_ignore_ascii_case(m.container.as_deref().unwrap_or(""))).unwrap_or(false) {
                    return Some(class);
                }
                m.type_hint.clone()
            }
            "scoped_property_access_expression" => {
                let scope = expr.child_by_field_name("scope")?;
                let name = expr.child_by_field_name("name")?;
                let class = self.resolve_scope_name(scope, expr)?;
                let m = self.index.member(&class, text(name, self.src).trim_start_matches('$'), &[SymbolKind::Property])?;
                m.type_hint.clone()
            }
            "class_constant_access_expression" => {
                let scope = expr.named_child(0)?;
                let class = self.resolve_scope_name(scope, expr)?;
                let name = expr.named_child(1)?;
                let m = self.index.member(&class, text(name, self.src), &[SymbolKind::EnumCase, SymbolKind::Constant])?;
                if m.kind == SymbolKind::EnumCase { Some(class) } else { m.type_hint.clone() }
            }
            "function_call_expression" => {
                let f = expr.child_by_field_name("function")?;
                for cand in self.ctx.resolve_function(text(f, self.src)) {
                    if let Some(s) = self.index.function(&cand) {
                        return s.type_hint.clone();
                    }
                }
                None
            }
            "name" | "qualified_name" | "relative_name" => Some(self.ctx.resolve_class(text(expr, self.src))),
            "assignment_expression" => expr.child_by_field_name("right").and_then(|r| self.infer(r, depth + 1)),
            _ => None,
        }
    }

    fn infer_variable(&self, at: Node, name: &str, depth: usize) -> Option<String> {
        let func = self.enclosing_function(at);
        let self_fqn = self.enclosing_class_fqn(at);
        let scope_node = func.unwrap_or(self.tree.root_node());
        if let Some(f) = func
            && let Some(params) = f.child_by_field_name("parameters") {
                let mut c = params.walk();
                for p in params.named_children(&mut c) {
                    let Some(pn) = p.child_by_field_name("name") else { continue };
                    if text(pn, self.src) == name {
                        if let Some(t) = p.child_by_field_name("type") {
                            return primary_type(text(t, self.src), &self.ctx, self_fqn.as_deref());
                        }
                        let doc = self.doc_comment_before(f)?;
                        let t = doc_type(&doc, "@param", Some(name))?;
                        return primary_type(&t, &self.ctx, self_fqn.as_deref());
                    }
                }
            }
        let mut best: Option<String> = None;
        let mut stack = vec![scope_node];
        let limit = at.start_byte();
        while let Some(n) = stack.pop() {
            if n.start_byte() >= limit {
                continue;
            }
            if n.id() != scope_node.id() && matches!(n.kind(), "method_declaration" | "function_definition" | "anonymous_function" | "class_declaration") {
                continue;
            }
            match n.kind() {
                "assignment_expression" => {
                    if let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right"))
                        && l.kind() == "variable_name" && text(l, self.src) == name && r.end_byte() <= limit
                            && let Some(t) = self.infer(r, depth + 1) {
                                best = Some(t);
                            }
                }
                "comment" => {
                    let t = text(n, self.src);
                    if t.starts_with("/**") && t.contains(name)
                        && let Some(ty) = doc_type(&crate::index::clean_doc(t), "@var", Some(name)) {
                            best = primary_type(&ty, &self.ctx, self_fqn.as_deref());
                        }
                }
                _ => {}
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            for ch in children.into_iter().rev() {
                stack.push(ch);
            }
        }
        best
    }

    fn doc_comment_before(&self, n: Node) -> Option<String> {
        let mut prev = n.prev_sibling();
        while let Some(p) = prev {
            if p.kind() == "comment" {
                let t = text(p, self.src);
                return t.starts_with("/**").then(|| crate::index::clean_doc(t));
            }
            if p.kind() == "attribute_list" {
                prev = p.prev_sibling();
                continue;
            }
            return None;
        }
        None
    }

    pub fn definition(&self, offset: usize) -> Vec<Location> {
        self.target(offset).map(|(syms, _)| syms).unwrap_or_default()
    }

    pub fn label_of(&self, loc: &Location) -> String {
        let short = |c: &str| c.rsplit('\\').next().unwrap_or(c).to_string();
        let syms = self.index.file_symbols(&loc.path);
        let hit = syms.iter().find(|s| s.range == loc.range && s.container.is_some()).or_else(|| syms.iter().find(|s| s.range == loc.range));
        match hit {
            Some(s) => match s.container.as_deref() {
                Some(c) => format!("{}::{}", short(c), s.name),
                None => short(&s.fqn),
            },
            None => loc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        }
    }

    pub fn missing_class(&self, offset: usize) -> Option<String> {
        let mut n = self.node_at(offset)?;
        while matches!(n.parent().map(|p| p.kind()), Some("qualified_name" | "namespace_name" | "relative_name")) {
            n = n.parent()?;
        }
        if !matches!(n.kind(), "name" | "qualified_name" | "relative_name") {
            return None;
        }
        let pk = n.parent().map(|p| p.kind()).unwrap_or("");
        let fqn = match pk {
            "namespace_use_clause" => text(n, self.src).trim_start_matches('\\').to_string(),
            "base_clause" | "class_interface_clause" | "named_type" | "object_creation_expression" | "scoped_call_expression"
            | "class_constant_access_expression" | "scoped_property_access_expression" | "use_declaration" | "attribute"
            | "binary_expression" | "catch_clause" | "type_list" => self.ctx.resolve_class(text(n, self.src)),
            _ => return None,
        };
        if fqn.is_empty() || self.index.class(&fqn).is_some() {
            return None;
        }
        Some(fqn)
    }

    fn target(&self, offset: usize) -> Option<(Vec<Location>, Option<Symbol>)> {
        let node = self.node_at(offset)?;
        let mut n = node;
        if n.kind() == "name" && n.parent().map(|p| p.kind() == "variable_name").unwrap_or(false) {
            n = n.parent()?;
        }
        if n.kind() == "name"
            && let Some(p) = n.parent()
                && matches!(p.kind(), "qualified_name" | "relative_name" | "namespace_name") {
                    n = p;
                }
        if n.kind() == "namespace_name"
            && let Some(p) = n.parent()
                && p.kind() == "qualified_name" {
                    n = p;
                }
        let parent = n.parent();
        let pk = parent.map(|p| p.kind()).unwrap_or("");
        let is_field = |field: &str| parent.and_then(|p| p.child_by_field_name(field)).map(|f| f.id() == n.id()).unwrap_or(false);
        let one = |s: Option<&Symbol>| s.map(|s| (vec![Location::of(s)], Some(s.clone())));
        let many = |v: Vec<&Symbol>| {
            let first = v.first().map(|s| (*s).clone());
            (v.into_iter().map(Location::of).collect::<Vec<_>>(), first)
        };
        match pk {
            "member_call_expression" | "nullsafe_member_call_expression" if is_field("name") => {
                let p = parent?;
                let name = text(n, self.src);
                if let Some(class) = p.child_by_field_name("object").and_then(|o| self.infer(o, 0)) {
                    if let Some((m, _)) = eloquent::method(self.index, &class, name, false) {
                        return one(Some(m));
                    }
                    if let Some(r) = one(self.index.member(eloquent::base(&class), name, &[SymbolKind::Method])) {
                        return Some(r);
                    }
                    if self.index.class(eloquent::base(&class)).is_some() {
                        return None;
                    }
                }
                return Some(many(self.index.members_named(name, &[SymbolKind::Method])));
            }
            "member_access_expression" | "nullsafe_member_access_expression" if is_field("name") => {
                let p = parent?;
                let name = text(n, self.src).trim_start_matches('$');
                if let Some(class) = p.child_by_field_name("object").and_then(|o| self.infer(o, 0)) {
                    if let Some(r) = one(self.index.member(eloquent::base(&class), name, &[SymbolKind::Property])) {
                        return Some(r);
                    }
                    if let Some((loc, _)) = eloquent::property(self.index, &class, name) {
                        return Some((vec![loc], None));
                    }
                    if self.index.class(eloquent::base(&class)).is_some() {
                        return None;
                    }
                }
                return Some(many(self.index.members_named(name, &[SymbolKind::Property])));
            }
            "scoped_call_expression" if is_field("name") => {
                let p = parent?;
                let class = self.resolve_scope_name(p.child_by_field_name("scope")?, p)?;
                if let Some((m, _)) = eloquent::method(self.index, &class, text(n, self.src), true) {
                    return one(Some(m));
                }
                return one(self.index.member(&class, text(n, self.src), &[SymbolKind::Method]));
            }
            "scoped_property_access_expression" if is_field("name") => {
                let p = parent?;
                let class = self.resolve_scope_name(p.child_by_field_name("scope")?, p)?;
                return one(self.index.member(&class, text(n, self.src).trim_start_matches('$'), &[SymbolKind::Property]));
            }
            "class_constant_access_expression" => {
                let p = parent?;
                let first = p.named_child(0)?;
                if first.id() != n.id() {
                    let class = self.resolve_scope_name(first, p)?;
                    if text(n, self.src) == "class" {
                        return one(self.index.class(&class));
                    }
                    return one(self.index.member(&class, text(n, self.src), &[SymbolKind::Constant, SymbolKind::EnumCase]));
                }
            }
            "function_call_expression" if is_field("function") => {
                for cand in self.ctx.resolve_function(text(n, self.src)) {
                    if let Some(r) = one(self.index.function(&cand)) {
                        return Some(r);
                    }
                }
                return None;
            }
            "namespace_use_clause" => {
                let t = text(n, self.src).trim_start_matches('\\');
                let prefix = parent
                    .and_then(|p| p.parent())
                    .filter(|g| g.kind() == "namespace_use_group")
                    .and_then(|g| g.parent())
                    .and_then(|d| {
                        let mut c = d.walk();
                        d.children(&mut c).find(|x| x.kind() == "namespace_name").map(|x| text(x, self.src).to_string())
                    });
                let full = match prefix {
                    Some(pfx) => format!("{}\\{}", pfx.trim_start_matches('\\'), t),
                    None => t.to_string(),
                };
                return one(self.index.class(&full).or_else(|| self.index.function(&full)));
            }
            _ => {}
        }
        match n.kind() {
            "qualified_name" | "name" | "relative_name" => {
                let t = text(n, self.src);
                let lower = t.to_ascii_lowercase();
                if lower == "self" || lower == "static" {
                    return one(self.enclosing_class_fqn(n).and_then(|c| self.index.class(&c)));
                }
                if lower == "parent" {
                    let c = self.enclosing_class_fqn(n)?;
                    let p = self.index.class(&c)?.extends.first()?.clone();
                    return one(self.index.class(&p));
                }
                if matches!(pk, "method_declaration" | "function_definition" | "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration") {
                    return self.declaration_target(n, pk);
                }
                let fqn = self.ctx.resolve_class(t);
                if let Some(r) = one(self.index.class(&fqn)) {
                    return Some(r);
                }
                for cand in self.ctx.resolve_function(t) {
                    if let Some(r) = one(self.index.function(&cand)) {
                        return Some(r);
                    }
                }
                None
            }
            "variable_name" => {
                let name = text(n, self.src);
                if name == "$this" {
                    return one(self.enclosing_class_fqn(n).and_then(|c| self.index.class(&c)));
                }
                let loc = self.variable_declaration(n, name)?;
                Some((vec![loc], None))
            }
            _ => None,
        }
    }

    fn declaration_target(&self, n: Node, pk: &str) -> Option<(Vec<Location>, Option<Symbol>)> {
        let name = text(n, self.src);
        if pk == "method_declaration" {
            let class = self.enclosing_class_fqn(n)?;
            let sym = self.index.class(&class)?;
            for parent in sym.extends.iter().chain(sym.implements.iter()) {
                if let Some(m) = self.index.member(parent, name, &[SymbolKind::Method]) {
                    return Some((vec![Location::of(m)], Some(m.clone())));
                }
            }
        }
        None
    }

    fn variable_declaration(&self, at: Node, name: &str) -> Option<Location> {
        let func = self.enclosing_function(at);
        let scope = func.unwrap_or(self.tree.root_node());
        if let Some(f) = func
            && let Some(params) = f.child_by_field_name("parameters") {
                let mut c = params.walk();
                for p in params.named_children(&mut c) {
                    if let Some(pn) = p.child_by_field_name("name")
                        && text(pn, self.src) == name {
                            return Some(self.loc(pn));
                        }
                }
            }
        let mut stack = vec![scope];
        let mut found: Option<Node> = None;
        while let Some(n) = stack.pop() {
            if n.start_byte() > at.start_byte() {
                continue;
            }
            if n.kind() == "variable_name" && text(n, self.src) == name
                && found.map(|f| n.start_byte() < f.start_byte()).unwrap_or(true) {
                    found = Some(n);
                }
            let mut c = n.walk();
            for ch in n.children(&mut c) {
                stack.push(ch);
            }
        }
        found.map(|n| self.loc(n))
    }

    fn loc(&self, n: Node) -> Location {
        Location { path: self.path.to_path_buf(), range: n.start_byte()..n.end_byte(), line: n.start_position().row }
    }

    pub fn import_candidates(&self, offset: usize) -> Option<(String, Vec<String>)> {
        let n = self.node_at(offset)?;
        if n.kind() != "name" {
            return None;
        }
        let p = n.parent()?;
        if matches!(p.kind(), "qualified_name" | "namespace_name" | "relative_name") {
            return None;
        }
        if matches!(p.kind(), "scoped_call_expression" | "class_constant_access_expression" | "scoped_property_access_expression")
            && p.child_by_field_name("scope").map(|s| s.id()) != Some(n.id())
        {
            return None;
        }
        self.missing_class(offset)?;
        let name = text(n, self.src).to_string();
        let mut found: Vec<&Symbol> = self.index.classes().filter(|c| c.name.eq_ignore_ascii_case(&name)).collect();
        found.sort_by_key(|c| (c.vendor, c.fqn.len()));
        let mut fqns: Vec<String> = Vec::new();
        for c in found {
            if !fqns.iter().any(|f| f.eq_ignore_ascii_case(&c.fqn)) {
                fqns.push(c.fqn.clone());
            }
        }
        (!fqns.is_empty()).then_some((name, fqns))
    }

    pub fn missing_method(&self, offset: usize) -> Option<MethodStub> {
        let n = self.node_at(offset)?;
        if n.kind() != "name" {
            return None;
        }
        let call = n.parent()?;
        if call.child_by_field_name("name").map(|x| x.id()) != Some(n.id()) {
            return None;
        }
        let here = self.enclosing_class_fqn(call);
        let (ty, is_static) = match call.kind() {
            "member_call_expression" | "nullsafe_member_call_expression" => (self.infer(call.child_by_field_name("object")?, 0)?, false),
            "scoped_call_expression" => {
                let scope = text(call.child_by_field_name("scope")?, self.src);
                match scope.to_ascii_lowercase().as_str() {
                    "self" | "static" => (here.clone()?, true),
                    "parent" => return None,
                    _ => (self.ctx.resolve_class(scope), true),
                }
            }
            _ => return None,
        };
        let class = eloquent::base(&ty).to_string();
        let sym = self.index.class(&class)?;
        if sym.vendor || !matches!(sym.kind, SymbolKind::Class | SymbolKind::Trait | SymbolKind::Enum) {
            return None;
        }
        let name = text(n, self.src).to_string();
        if self.index.member(&class, &name, &[SymbolKind::Method]).is_some() || eloquent::method(self.index, &ty, &name, is_static).is_some() {
            return None;
        }
        let mut params: Vec<String> = Vec::new();
        if let Some(args) = call.child_by_field_name("arguments") {
            let mut cur = args.walk();
            for (i, a) in args.named_children(&mut cur).filter(|a| a.kind() == "argument").enumerate() {
                let expr = a.named_child(a.named_child_count().saturating_sub(1));
                let mut pname = match expr {
                    Some(e) if e.kind() == "variable_name" => text(e, self.src).to_string(),
                    _ => format!("$arg{}", i + 1),
                };
                if params.iter().any(|p| p.ends_with(&pname)) {
                    pname = format!("{pname}{}", i + 1);
                }
                let literal = expr.and_then(|e| match e.kind() {
                    "string" | "encapsed_string" | "heredoc" | "nowdoc" => Some("string".to_string()),
                    "integer" => Some("int".to_string()),
                    "float" => Some("float".to_string()),
                    "boolean" => Some("bool".to_string()),
                    "array_creation_expression" => Some("array".to_string()),
                    _ => None,
                });
                let declared = expr.filter(|e| e.kind() == "variable_name").and_then(|e| self.param_type(e));
                let ty = literal.or(declared).or_else(|| expr.and_then(|e| self.infer(e, 0)).map(|t| eloquent::base(&t).to_string()));
                let hint = ty.and_then(|t| {
                    let lower = t.to_ascii_lowercase();
                    if matches!(lower.as_str(), "int" | "float" | "string" | "bool" | "array") {
                        return Some(lower);
                    }
                    let short = t.rsplit('\\').next().unwrap_or(&t).to_string();
                    let same_ns = t.rsplit_once('\\').map(|(ns, _)| ns).unwrap_or("").eq_ignore_ascii_case(sym.fqn.rsplit_once('\\').map(|(ns, _)| ns).unwrap_or(""));
                    (same_ns && sym.path.as_path() == self.path).then_some(short)
                });
                params.push(match hint {
                    Some(h) => format!("{h} {pname}"),
                    None => pname,
                });
            }
        }
        let private = here.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&class));
        Some(MethodStub { class: sym.fqn.clone(), path: sym.path.as_ref().clone(), name, is_static, private, params })
    }

    fn param_type(&self, var: Node) -> Option<String> {
        let name = text(var, self.src);
        let mut cur = var.parent();
        while let Some(n) = cur {
            if matches!(n.kind(), "method_declaration" | "function_definition" | "arrow_function" | "anonymous_function") {
                let params = n.child_by_field_name("parameters")?;
                let mut c = params.walk();
                let p = params.named_children(&mut c).find(|p| p.child_by_field_name("name").is_some_and(|x| text(x, self.src) == name))?;
                let ty = text(p.child_by_field_name("type")?, self.src).trim_start_matches('?').to_ascii_lowercase();
                return matches!(ty.as_str(), "int" | "float" | "string" | "bool" | "array").then_some(ty);
            }
            cur = n.parent();
        }
        None
    }

    pub fn implementations(&self, offset: usize) -> Vec<Location> {
        let Some((_, Some(sym))) = self.target(offset) else { return Vec::new() };
        let (base, method) = if sym.kind.is_class_like() {
            (sym.fqn.clone(), None)
        } else if let (Some(c), SymbolKind::Method) = (&sym.container, sym.kind) {
            (c.clone(), Some(sym.name.clone()))
        } else {
            return Vec::new();
        };
        let mut out: Vec<(bool, Location)> = Vec::new();
        for c in self.index.classes() {
            if c.fqn.eq_ignore_ascii_case(&base) || !self.index.ancestry(&c.fqn).iter().skip(1).any(|a| a.eq_ignore_ascii_case(&base)) {
                continue;
            }
            match &method {
                None => out.push((c.vendor, Location::of(c))),
                Some(m) => {
                    if let Some(s) = self.index.own_members(&c.fqn).iter().find(|s| s.kind == SymbolKind::Method && s.name.eq_ignore_ascii_case(m)) {
                        out.push((c.vendor, Location::of(s)));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
        out.into_iter().map(|(_, l)| l).collect()
    }

    pub fn signature(&self, offset: usize) -> Option<Signature> {
        let mut n = self.tree.root_node().descendant_for_byte_range(offset, offset)?;
        let args = loop {
            if n.kind() == "arguments" && n.start_byte() < offset && (offset < n.end_byte() || !text(n, self.src).ends_with(')')) {
                break n;
            }
            if matches!(n.kind(), "compound_statement" | "class_declaration" | "program") {
                return None;
            }
            n = n.parent()?;
        };
        let call = args.parent()?;
        let sym = match call.kind() {
            "object_creation_expression" => {
                let mut cur = call.walk();
                let name = call.named_children(&mut cur).find(|c| matches!(c.kind(), "name" | "qualified_name"))?;
                let fqn = self.ctx.resolve_class(text(name, self.src));
                self.index.member(&fqn, "__construct", &[SymbolKind::Method])?.clone()
            }
            "function_call_expression" => self.target(call.child_by_field_name("function")?.end_byte())?.1?,
            "member_call_expression" | "nullsafe_member_call_expression" | "scoped_call_expression" => self.target(call.child_by_field_name("name")?.start_byte())?.1?,
            _ => return None,
        };
        let label = sym.detail.clone();
        let open = label.find('(')?;
        let mut params = Vec::new();
        let mut depth = 0i32;
        let mut start = open + 1;
        let mut close = None;
        for (i, ch) in label.char_indices().skip_while(|(i, _)| *i <= open) {
            match ch {
                '(' | '[' | '{' | '<' => depth += 1,
                ')' if depth == 0 => {
                    close = Some(i);
                    break;
                }
                ')' | ']' | '}' | '>' => depth -= 1,
                ',' if depth == 0 => {
                    params.push(start..i);
                    start = i + 1;
                }
                _ => {}
            }
        }
        let close = close?;
        if label[start..close].trim().is_empty() {
            if !params.is_empty() {
                params.push(start..close);
            }
        } else {
            params.push(start..close);
        }
        let params: Vec<Range<usize>> = params
            .into_iter()
            .map(|r| {
                let seg = &label[r.clone()];
                let lead = seg.len() - seg.trim_start().len();
                let trail = seg.len() - seg.trim_end().len();
                r.start + lead..r.end - trail
            })
            .collect();
        let mut active = 0;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut prev = ' ';
        for ch in self.src.get(args.start_byte() + 1..offset.min(self.src.len())).unwrap_or("").chars() {
            match quote {
                Some(q) => {
                    if ch == q && prev != '\\' {
                        quote = None;
                    }
                }
                None => match ch {
                    '\'' | '"' => quote = Some(ch),
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => depth -= 1,
                    ',' if depth == 0 => active += 1,
                    _ => {}
                },
            }
            prev = ch;
        }
        if active >= params.len() && params.last().is_some_and(|r| label[r.clone()].contains("...")) {
            active = params.len() - 1;
        }
        Some(Signature { label, params, active, args: args.start_byte()..args.end_byte() })
    }

    pub fn hover(&self, offset: usize) -> Option<Hover> {
        let mut node = self.node_at(offset)?;
        if node.kind() == "name" && node.parent().map(|p| p.kind() == "variable_name").unwrap_or(false) {
            node = node.parent()?;
        }
        if !is_identifier_node(node) {
            return None;
        }
        let range = node.start_byte()..node.end_byte();
        let (_, sym) = self.target(offset)?;
        if let Some(s) = sym {
            let title = match (&s.container, s.kind) {
                (Some(c), _) => format!("{}::{}", c.rsplit('\\').next().unwrap_or(c), s.name),
                (None, _) => s.fqn.clone(),
            };
            return Some(Hover { title, detail: s.detail.clone(), doc: s.doc.clone(), range });
        }
        if node.kind() == "variable_name" {
            let ty = self.infer(node, 0);
            return Some(Hover {
                title: text(node, self.src).to_string(),
                detail: ty.map(|t| format!("{} {}", t, text(node, self.src))).unwrap_or_else(|| format!("mixed {}", text(node, self.src))),
                doc: None,
                range,
            });
        }
        None
    }

    pub fn completions(&self, offset: usize) -> Completions {
        let src = self.src;
        let offset = offset.min(src.len());
        let before = &src[..offset];
        let start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$' || *c == '\\')
            .last()
            .map(|(i, _)| i)
            .unwrap_or(offset);
        let prefix = src[start..offset].to_string();
        let lead = before[..start].trim_end_matches([' ', '\t']);
        let mut out = Completions { replace: start..offset, prefix: prefix.clone(), items: Vec::new() };
        if lead.ends_with("->") || lead.ends_with("?->") {
            let arrow = if lead.ends_with("?->") { lead.len() - 3 } else { lead.len() - 2 };
            if let Some(class) = self.expr_type_ending_at(arrow) {
                out.items.extend(eloquent::completions(self.index, &class, false));
                let class = eloquent::base(&class).to_string();
                let inside = self
                    .node_at(arrow.saturating_sub(1))
                    .and_then(|n| self.enclosing_class_fqn(n))
                    .is_some_and(|c| c.eq_ignore_ascii_case(&class) || self.index.ancestry(&c).iter().any(|a| a.eq_ignore_ascii_case(&class)));
                let model = eloquent::is_model(self.index, &class);
                for m in self.index.members(&class) {
                    if m.is_static && m.kind != SymbolKind::Method {
                        continue;
                    }
                    if !inside && (m.visibility.as_deref().is_some_and(|v| v != "public") || m.name.starts_with("__")) {
                        continue;
                    }
                    if model && !inside && m.kind == SymbolKind::Method && m.name.starts_with("scope") && m.name[5..].starts_with(char::is_uppercase) {
                        continue;
                    }
                    if matches!(m.kind, SymbolKind::Constant | SymbolKind::EnumCase) {
                        continue;
                    }
                    out.items.push(member_item(m, false));
                }
            }
        } else if lead.ends_with("::") {
            let colons = lead.len() - 2;
            let scope_text: String = lead[..colons]
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '\\')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let class = match scope_text.to_ascii_lowercase().as_str() {
                "self" | "static" => self.node_at(colons.saturating_sub(1)).and_then(|n| self.enclosing_class_fqn(n)),
                "parent" => self
                    .node_at(colons.saturating_sub(1))
                    .and_then(|n| self.enclosing_class_fqn(n))
                    .and_then(|c| self.index.class(&c).and_then(|s| s.extends.first().cloned())),
                "" => self.expr_type_ending_at(colons),
                _ => Some(self.ctx.resolve_class(&scope_text)),
            };
            if let Some(class) = class {
                out.items.extend(eloquent::completions(self.index, &class, true));
                for m in self.index.members(&class) {
                    let ok = m.is_static || matches!(m.kind, SymbolKind::Constant | SymbolKind::EnumCase) || scope_text.eq_ignore_ascii_case("parent");
                    if ok {
                        out.items.push(member_item(m, true));
                    }
                }
                out.items.push(CompletionItem {
                    label: "class".into(),
                    kind: CompletionKind::Keyword,
                    detail: "string".into(),
                    insert: "class".into(),
                    doc: None,
                    source: String::new(),
                    auto_import: None,
                });
            }
        } else if prefix.starts_with('$') {
            for v in self.variables_in_scope(offset) {
                if v == prefix {
                    continue;
                }
                out.items.push(CompletionItem {
                    label: v.clone(),
                    kind: CompletionKind::Variable,
                    detail: String::new(),
                    insert: v,
                    doc: None,
                    source: String::new(),
                    auto_import: None,
                });
            }
        } else {
            let after_new = lead.ends_with("new") || lead.ends_with("extends") || lead.ends_with("implements") || lead.ends_with("instanceof");
            if prefix.is_empty() && !after_new {
                return out;
            }
            let lower = prefix.to_ascii_lowercase();
            let short = lower.rsplit('\\').next().unwrap_or(&lower).to_string();
            if !after_new {
                for k in KEYWORDS {
                    if k.starts_with(&lower) && *k != lower {
                        out.items.push(CompletionItem {
                            label: k.to_string(),
                            kind: CompletionKind::Keyword,
                            detail: String::new(),
                            insert: k.to_string(),
                            doc: None,
                            source: String::new(),
                            auto_import: None,
                        });
                    }
                }
                for v in self.variables_in_scope(offset) {
                    if v[1..].to_ascii_lowercase().starts_with(&lower) {
                        out.items.push(CompletionItem {
                            label: v.clone(),
                            kind: CompletionKind::Variable,
                            detail: String::new(),
                            insert: v,
                            doc: None,
                            source: String::new(),
                            auto_import: None,
                        });
                    }
                }
                let mut fcount = 0;
                for f in self.index.functions() {
                    if fcount > 200 {
                        break;
                    }
                    if f.name.to_ascii_lowercase().starts_with(&short) {
                        fcount += 1;
                        out.items.push(CompletionItem {
                            label: f.name.clone(),
                            kind: CompletionKind::Function,
                            detail: f.detail.trim_start_matches("function ").to_string(),
                            insert: f.name.clone(),
                            doc: f.doc.clone(),
                            source: f.fqn.rsplit_once('\\').map(|(ns, _)| ns.to_string()).unwrap_or_default(),
                            auto_import: None,
                        });
                    }
                }
            }
            let imported: HashSet<String> = self.ctx.uses.values().map(|v| v.to_ascii_lowercase()).collect();
            let mut classes: Vec<&Symbol> = self.index.classes().filter(|c| c.name.to_ascii_lowercase().starts_with(&short)).collect();
            classes.sort_by_key(|c| (c.vendor, c.name.len()));
            for c in classes.into_iter().take(301) {
                let ns = c.fqn.rsplit_once('\\').map(|(ns, _)| ns.to_string()).unwrap_or_default();
                let needs_import = !prefix.contains('\\') && !ns.eq_ignore_ascii_case(&self.ctx.namespace) && !imported.contains(&c.fqn.to_ascii_lowercase()) && !ns.is_empty();
                out.items.push(CompletionItem {
                    label: c.name.clone(),
                    kind: CompletionKind::Class,
                    detail: c.kind.label().to_string(),
                    insert: c.name.clone(),
                    doc: c.doc.clone(),
                    source: ns,
                    auto_import: needs_import.then(|| c.fqn.clone()),
                });
            }
        }
        Self::dedupe(&mut out.items);
        out
    }

    fn dedupe(items: &mut Vec<CompletionItem>) {
        let mut seen = HashSet::new();
        items.retain(|i| seen.insert((i.label.trim_start_matches('$').to_ascii_lowercase(), i.kind == CompletionKind::Method)));
    }

    fn expr_type_ending_at(&self, end: usize) -> Option<String> {
        if end == 0 {
            return None;
        }
        let root = self.tree.root_node();
        let mut n = root.descendant_for_byte_range(end - 1, end - 1)?;
        let mut best: Option<Node> = None;
        loop {
            if n.end_byte() == end && n.kind() != "ERROR" && n.kind() != "program" && n.kind() != "expression_statement" {
                best = Some(n);
            } else if n.end_byte() > end || n.kind() == "ERROR" {
                break;
            }
            match n.parent() {
                Some(p) => n = p,
                None => break,
            }
        }
        let b = best?;
        let mut e = b;
        while matches!(e.kind(), "name" | "arguments") {
            e = e.parent()?;
        }
        self.infer(e, 0)
    }

    pub fn variables_in_scope(&self, offset: usize) -> Vec<String> {
        let Some(node) = self.node_at(offset.saturating_sub(1)) else { return Vec::new() };
        let scope = self.enclosing_function(node).unwrap_or(self.tree.root_node());
        let mut seen = Vec::new();
        if self.enclosing_class_fqn(node).is_some() && scope.kind() != "program" {
            seen.push("$this".to_string());
        }
        let mut stack = vec![scope];
        while let Some(n) = stack.pop() {
            if n.start_byte() >= offset {
                continue;
            }
            if n.id() != scope.id() && matches!(n.kind(), "method_declaration" | "function_definition" | "class_declaration") {
                continue;
            }
            if n.kind() == "variable_name" && n.end_byte() < offset {
                let t = text(n, self.src).to_string();
                let parent_kind = n.parent().map(|p| p.kind()).unwrap_or("");
                if !seen.contains(&t) && parent_kind != "member_access_expression" && parent_kind != "property_element" {
                    seen.push(t);
                }
            }
            let mut c = n.walk();
            for ch in n.children(&mut c) {
                stack.push(ch);
            }
        }
        seen
    }
}

fn member_item(m: &Symbol, is_static_ctx: bool) -> CompletionItem {
    let (kind, label, insert) = match m.kind {
        SymbolKind::Method => (CompletionKind::Method, m.name.clone(), format!("{}()", m.name)),
        SymbolKind::Property => {
            let n = if is_static_ctx { format!("${}", m.name) } else { m.name.clone() };
            (CompletionKind::Property, n.clone(), n)
        }
        _ => (CompletionKind::Constant, m.name.clone(), m.name.clone()),
    };
    let detail = match m.kind {
        SymbolKind::Method => {
            let sig = m.detail.split("function ").nth(1).unwrap_or(&m.detail);
            sig.strip_prefix(&m.name).unwrap_or(sig).to_string()
        }
        _ => m.type_hint.clone().map(|t| t.rsplit('\\').next().unwrap_or(&t).to_string()).unwrap_or_default(),
    };
    CompletionItem {
        label,
        kind,
        detail,
        insert,
        doc: m.doc.clone(),
        source: m.container.clone().map(|c| c.rsplit('\\').next().unwrap_or(&c).to_string()).unwrap_or_default(),
        auto_import: None,
    }
}

fn is_identifier_node(n: Node) -> bool {
    matches!(n.kind(), "name" | "variable_name" | "qualified_name")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::extract;
    use std::sync::Arc;
    use tree_sitter::Parser;

    const MODEL: &str = "<?php\nnamespace App\\Models;\nclass Order {\n  public ?Customer $customer;\n  public function items(): HasMany { }\n  public function total(): int { return 1; }\n  public static function open(): static {}\n}\nclass Customer { public function defaultPaymentMethod(): string {} }\n";

    const SERVICE: &str = "<?php\nnamespace App\\Services;\n\nuse App\\Models\\Order;\n\nclass OrderService\n{\n    public function place(Order $order): Order\n    {\n        $o = Order::open();\n        $order->customer->defaultPaymentMethod();\n        $x = $order->total();\n        return $o->items();\n    }\n}\n";

    fn setup() -> (Index, Tree) {
        let mut idx = Index::new();
        idx.update_file(PathBuf::from("/p/Order.php"), extract(MODEL, Arc::new(PathBuf::from("/p/Order.php")), false));
        idx.update_file(PathBuf::from("/p/OrderService.php"), extract(SERVICE, Arc::new(PathBuf::from("/p/OrderService.php")), false));
        let mut p = Parser::new();
        p.set_language(&crate::syntax::language()).unwrap();
        let t = p.parse(SERVICE, None).unwrap();
        (idx, t)
    }

    #[test]
    fn goes_to_definition() {
        let (idx, tree) = setup();
        let r = Resolver::new(&tree, SERVICE, &idx, Path::new("/p/OrderService.php"));
        let at = SERVICE.find("defaultPaymentMethod").unwrap() + 2;
        let d = r.definition(at);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, PathBuf::from("/p/Order.php"));
        assert_eq!(&MODEL[d[0].range.clone()], "defaultPaymentMethod");

        let at = SERVICE.find("Order::open").unwrap() + 1;
        let d = r.definition(at);
        assert_eq!(&MODEL[d[0].range.clone()], "Order");

        let at = SERVICE.find("open()").unwrap() + 1;
        assert_eq!(&MODEL[r.definition(at)[0].range.clone()], "open");

        let at = SERVICE.find("$o->items").unwrap() + 4;
        assert_eq!(&MODEL[r.definition(at)[0].range.clone()], "items");

        let at = SERVICE.rfind("$order->customer").unwrap() + 1;
        let d = r.definition(at);
        assert_eq!(d[0].path, PathBuf::from("/p/OrderService.php"));
    }

    #[test]
    fn quick_fixes() {
        let src = "<?php\nnamespace App\\Services;\n\nclass Svc\n{\n    public function run(int $n)\n    {\n        $o = new Order();\n        $this->makeIt($n, 'x');\n        self::boot();\n        $this->run(1);\n    }\n}\n";
        let mut idx = Index::new();
        idx.update_file(PathBuf::from("/p/Order.php"), extract(MODEL, Arc::new(PathBuf::from("/p/Order.php")), false));
        idx.update_file(PathBuf::from("/p/Svc.php"), extract(src, Arc::new(PathBuf::from("/p/Svc.php")), false));
        let mut p = Parser::new();
        p.set_language(&crate::syntax::language()).unwrap();
        let t = p.parse(src, None).unwrap();
        let r = Resolver::new(&t, src, &idx, Path::new("/p/Svc.php"));
        let (name, fqns) = r.import_candidates(src.find("Order()").unwrap() + 1).unwrap();
        assert_eq!(name, "Order");
        assert_eq!(fqns, vec!["App\\Models\\Order".to_string()]);
        assert!(r.import_candidates(src.find("Svc").unwrap()).is_none());

        let stub = r.missing_method(src.find("makeIt").unwrap() + 1).unwrap();
        assert_eq!(stub.class, "App\\Services\\Svc");
        assert_eq!(stub.params, vec!["int $n".to_string(), "string $arg2".to_string()]);
        assert!(stub.private && !stub.is_static);
        assert!(r.missing_method(src.find("boot").unwrap() + 1).unwrap().is_static);
        assert!(r.missing_method(src.find("run(1)").unwrap() + 1).is_none());

        let class = idx.class("App\\Services\\Svc").unwrap();
        let (at, text, caret) = method_insertion(src, class, &stub).unwrap();
        let out = format!("{}{}{}", &src[..at], text, &src[at..]);
        assert!(out.ends_with("    }\n\n    private function makeIt(int $n, string $arg2)\n    {\n        \n    }\n}\n"), "{out}");
        assert_eq!(&out[at + caret - 8..at + caret], "        ");
    }

    #[test]
    fn signature_and_implementations() {
        let src = "<?php\nnamespace App;\ninterface Shape { public function area(int $scale, string ...$tags): float; }\nclass Circle implements Shape { public function area(int $scale, string ...$tags): float {} }\nclass Square implements Shape { public function area(int $scale, string ...$tags): float {} }\nclass Run { public function go(Shape $s) { $s->area(2, 'a', ['x', 'y'], ); } }\n";
        let mut idx = Index::new();
        idx.update_file(PathBuf::from("/p/S.php"), extract(src, Arc::new(PathBuf::from("/p/S.php")), false));
        let mut p = Parser::new();
        p.set_language(&crate::syntax::language()).unwrap();
        let t = p.parse(src, None).unwrap();
        let r = Resolver::new(&t, src, &idx, Path::new("/p/S.php"));
        let open = src.find("area(2").unwrap() + 5;
        let sig = r.signature(open).unwrap();
        assert_eq!(&sig.label[sig.params[0].clone()], "int $scale");
        assert_eq!(sig.active, 0);
        let sig = r.signature(src.find("'a'").unwrap()).unwrap();
        assert_eq!(sig.active, 1);
        let sig = r.signature(src.find("], )").unwrap() + 3).unwrap();
        assert_eq!(sig.active, 1);
        assert!(r.signature(src.find("$s->area").unwrap()).is_none());
        let impls = r.implementations(src.find("$s->area").unwrap() + 5);
        assert_eq!(impls.len(), 2);
        let impls = r.implementations(src.find("Shape $s").unwrap() + 1);
        assert_eq!(impls.len(), 2);
    }

    #[test]
    fn completes_members_after_arrow() {
        let (idx, _) = setup();
        let src = SERVICE.replace("$x = $order->total();", "$x = $order->to");
        let mut p = Parser::new();
        p.set_language(&crate::syntax::language()).unwrap();
        let t = p.parse(&src, None).unwrap();
        let r = Resolver::new(&t, &src, &idx, Path::new("/p/OrderService.php"));
        let at = src.find("$order->to").unwrap() + "$order->to".len();
        let c = r.completions(at);
        assert_eq!(c.prefix, "to");
        assert!(c.items.iter().any(|i| i.label == "total" && i.kind == CompletionKind::Method));
        assert!(c.items.iter().any(|i| i.label == "customer"));
    }

    #[test]
    fn completes_static_and_classes() {
        let (idx, _) = setup();
        let src = "<?php\nnamespace App\\Http;\nuse App\\Models\\Order;\nfunction f() { Order::o; $a = new Cus; }\n";
        let mut p = Parser::new();
        p.set_language(&crate::syntax::language()).unwrap();
        let t = p.parse(src, None).unwrap();
        let r = Resolver::new(&t, src, &idx, Path::new("/p/x.php"));
        let c = r.completions(src.find("::o").unwrap() + 3);
        assert!(c.items.iter().any(|i| i.label == "open"));
        let c = r.completions(src.find("Cus;").unwrap() + 3);
        let cust = c.items.iter().find(|i| i.label == "Customer").unwrap();
        assert_eq!(cust.auto_import.as_deref(), Some("App\\Models\\Customer"));
    }

    #[test]
    fn hover_shows_signature() {
        let (idx, tree) = setup();
        let r = Resolver::new(&tree, SERVICE, &idx, Path::new("/p/OrderService.php"));
        let h = r.hover(SERVICE.find("total()").unwrap() + 1).unwrap();
        assert_eq!(h.title, "Order::total");
        assert_eq!(h.detail, "public function total(): int");
        assert_eq!(r.scope_at(SERVICE.find("total()").unwrap()), (Some("OrderService".into()), Some("place()".into())));
    }
}
