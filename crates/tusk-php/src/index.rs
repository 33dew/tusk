use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use tree_sitter::{Node, Parser, Tree};

use crate::syntax::language;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Class,
    Interface,
    Trait,
    Enum,
    Method,
    Function,
    Property,
    Constant,
    EnumCase,
}

impl SymbolKind {
    pub fn is_class_like(&self) -> bool {
        matches!(self, SymbolKind::Class | SymbolKind::Interface | SymbolKind::Trait | SymbolKind::Enum)
    }

    pub fn letter(&self) -> &'static str {
        match self {
            SymbolKind::Class => "C",
            SymbolKind::Interface => "I",
            SymbolKind::Trait => "T",
            SymbolKind::Enum => "E",
            SymbolKind::Method => "M",
            SymbolKind::Function => "F",
            SymbolKind::Property => "P",
            SymbolKind::Constant => "K",
            SymbolKind::EnumCase => "E",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            SymbolKind::Class => "class",
            SymbolKind::Interface => "interface",
            SymbolKind::Trait => "trait",
            SymbolKind::Enum => "enum",
            SymbolKind::Method => "method",
            SymbolKind::Function => "function",
            SymbolKind::Property => "property",
            SymbolKind::Constant => "constant",
            SymbolKind::EnumCase => "case",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub fqn: String,
    pub container: Option<String>,
    pub path: Arc<PathBuf>,
    pub range: Range<usize>,
    pub full_range: Range<usize>,
    pub line: usize,
    pub detail: String,
    pub doc: Option<String>,
    pub is_static: bool,
    pub visibility: Option<String>,
    pub type_hint: Option<String>,
    pub extends: Vec<String>,
    pub implements: Vec<String>,
    pub traits: Vec<String>,
    pub vendor: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FileContext {
    pub namespace: String,
    pub uses: HashMap<String, String>,
    pub function_uses: HashMap<String, String>,
}

const BUILTIN_TYPES: &[&str] = &[
    "int", "integer", "float", "double", "string", "bool", "boolean", "array", "object", "mixed", "void", "null", "callable",
    "iterable", "never", "false", "true", "resource",
];

impl FileContext {
    pub fn from_tree(tree: &Tree, src: &str) -> Self {
        let mut ctx = FileContext::default();
        let root = tree.root_node();
        let mut c = root.walk();
        for n in root.children(&mut c) {
            match n.kind() {
                "namespace_definition" => {
                    if let Some(name) = n.child_by_field_name("name") {
                        ctx.namespace = text(name, src).to_string();
                    }
                }
                "namespace_use_declaration" => collect_uses(n, src, &mut ctx),
                _ => {}
            }
        }
        ctx
    }

    pub fn resolve_class(&self, name: &str) -> String {
        let name = name.trim();
        if let Some(stripped) = name.strip_prefix('\\') {
            return stripped.to_string();
        }
        let lower = name.to_ascii_lowercase();
        if BUILTIN_TYPES.contains(&lower.as_str()) {
            return lower;
        }
        let (first, rest) = match name.split_once('\\') {
            Some((a, b)) => (a, Some(b)),
            None => (name, None),
        };
        if let Some(full) = self.uses.get(&first.to_ascii_lowercase()) {
            return match rest {
                Some(r) => format!("{}\\{}", full, r),
                None => full.clone(),
            };
        }
        if let Some(r) = name.strip_prefix("namespace\\") {
            return join_ns(&self.namespace, r);
        }
        join_ns(&self.namespace, name)
    }

    pub fn resolve_function(&self, name: &str) -> Vec<String> {
        if let Some(stripped) = name.strip_prefix('\\') {
            return vec![stripped.to_string()];
        }
        if let Some(full) = self.function_uses.get(&name.to_ascii_lowercase()) {
            return vec![full.clone()];
        }
        let mut v = vec![join_ns(&self.namespace, name)];
        if !name.contains('\\') && !self.namespace.is_empty() {
            v.push(name.to_string());
        }
        v
    }
}

fn join_ns(ns: &str, name: &str) -> String {
    if ns.is_empty() { name.to_string() } else { format!("{}\\{}", ns, name) }
}

fn collect_uses(n: Node, src: &str, ctx: &mut FileContext) {
    let decl_type = n.child_by_field_name("type").map(|t| text(t, src).to_string());
    let mut prefix = String::new();
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        match ch.kind() {
            "namespace_name" => prefix = text(ch, src).to_string(),
            "namespace_use_clause" => add_use_clause(ch, src, "", decl_type.as_deref(), ctx),
            "namespace_use_group" => {
                let mut gc = ch.walk();
                for clause in ch.children(&mut gc) {
                    if clause.kind() == "namespace_use_clause" {
                        add_use_clause(clause, src, &prefix, decl_type.as_deref(), ctx);
                    }
                }
            }
            _ => {}
        }
    }
}

fn add_use_clause(clause: Node, src: &str, prefix: &str, decl_type: Option<&str>, ctx: &mut FileContext) {
    let kind = clause.child_by_field_name("type").map(|t| text(t, src).to_string()).or(decl_type.map(|s| s.to_string()));
    let alias = clause.child_by_field_name("alias").map(|a| text(a, src).to_string());
    let mut c = clause.walk();
    let target = clause
        .children(&mut c)
        .find(|ch| (ch.kind() == "qualified_name" || ch.kind() == "name") && Some(ch.id()) != clause.child_by_field_name("alias").map(|a| a.id()))
        .map(|ch| text(ch, src).trim_start_matches('\\').to_string());
    let Some(target) = target else { return };
    let full = if prefix.is_empty() { target } else { format!("{}\\{}", prefix.trim_start_matches('\\'), target) };
    let short = alias.unwrap_or_else(|| full.rsplit('\\').next().unwrap_or(&full).to_string());
    match kind.as_deref() {
        Some("function") => {
            ctx.function_uses.insert(short.to_ascii_lowercase(), full);
        }
        Some("const") => {}
        _ => {
            ctx.uses.insert(short.to_ascii_lowercase(), full);
        }
    }
}

pub fn text<'a>(n: Node, src: &'a str) -> &'a str {
    src.get(n.start_byte()..n.end_byte()).unwrap_or("")
}

fn doc_before(n: Node, src: &str) -> Option<String> {
    let mut prev = n.prev_sibling();
    while let Some(p) = prev {
        if p.kind() == "comment" {
            let t = text(p, src);
            if t.starts_with("/**") {
                return Some(clean_doc(t));
            }
            return None;
        }
        if p.kind() == "attribute_list" {
            prev = p.prev_sibling();
            continue;
        }
        return None;
    }
    None
}

pub fn clean_doc(raw: &str) -> String {
    raw.trim_start_matches("/**")
        .trim_end_matches("*/")
        .lines()
        .map(|l| l.trim().trim_start_matches('*').trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn doc_type(doc: &str, tag: &str, var: Option<&str>) -> Option<String> {
    for line in doc.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(tag) else { continue };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let mut parts = rest.split_whitespace();
        let ty = parts.next()?;
        if let Some(v) = var {
            let name = parts.next();
            if name.is_some() && name != Some(v) {
                continue;
            }
        }
        return Some(ty.to_string());
    }
    None
}

fn type_text(n: Option<Node>, src: &str) -> Option<String> {
    n.map(|t| text(t, src).trim().to_string()).filter(|s| !s.is_empty())
}

fn modifiers(n: Node, src: &str) -> (bool, Option<String>) {
    let mut is_static = false;
    let mut vis = None;
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        match ch.kind() {
            "static_modifier" => is_static = true,
            "visibility_modifier" => vis = Some(text(ch, src).to_string()),
            _ => {}
        }
    }
    (is_static, vis)
}

pub fn primary_type(ty: &str, ctx: &FileContext, self_fqn: Option<&str>) -> Option<String> {
    let cleaned = ty.trim().trim_start_matches('?');
    for part in cleaned.split(['|', '&']) {
        let part = part.trim().trim_start_matches('(').trim_end_matches(')');
        let base = part.split('<').next().unwrap_or(part).trim_end_matches("[]");
        let lower = base.to_ascii_lowercase();
        if lower == "null" || lower.is_empty() {
            continue;
        }
        if lower == "self" || lower == "static" || lower == "$this" {
            return self_fqn.map(|s| s.to_string());
        }
        if BUILTIN_TYPES.contains(&lower.as_str()) {
            continue;
        }
        return Some(ctx.resolve_class(base));
    }
    None
}

pub fn extract(src: &str, path: Arc<PathBuf>, vendor: bool) -> Vec<Symbol> {
    let mut parser = Parser::new();
    if parser.set_language(&language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(src, None) else { return Vec::new() };
    extract_from_tree(&tree, src, path, vendor)
}

pub fn extract_from_tree(tree: &Tree, src: &str, path: Arc<PathBuf>, vendor: bool) -> Vec<Symbol> {
    let ctx = FileContext::from_tree(tree, src);
    let mut out = Vec::new();
    let root = tree.root_node();
    walk_declarations(root, src, &ctx, &path, vendor, &mut out, &ctx.namespace.clone());
    out
}

fn walk_declarations(node: Node, src: &str, ctx: &FileContext, path: &Arc<PathBuf>, vendor: bool, out: &mut Vec<Symbol>, ns: &str) {
    let mut c = node.walk();
    let mut current_ns = ns.to_string();
    for n in node.children(&mut c) {
        match n.kind() {
            "namespace_definition" => {
                if let Some(name) = n.child_by_field_name("name") {
                    current_ns = text(name, src).to_string();
                }
                if let Some(body) = n.child_by_field_name("body") {
                    walk_declarations(body, src, ctx, path, vendor, out, &current_ns);
                }
            }
            "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration" => {
                class_like(n, src, ctx, path, vendor, out, &current_ns);
            }
            "function_definition" => {
                let Some(name) = n.child_by_field_name("name") else { continue };
                let nm = text(name, src).to_string();
                let params = n.child_by_field_name("parameters").map(|p| text(p, src).to_string()).unwrap_or_default();
                let ret = type_text(n.child_by_field_name("return_type"), src);
                let doc = doc_before(n, src);
                let ret_hint = ret.clone().or_else(|| doc.as_deref().and_then(|d| doc_type(d, "@return", None)));
                out.push(Symbol {
                    fqn: join_ns(&current_ns, &nm),
                    detail: format!("function {}{}{}", nm, compact(&params), ret.map(|r| format!(": {}", r)).unwrap_or_default()),
                    name: nm,
                    kind: SymbolKind::Function,
                    container: None,
                    path: path.clone(),
                    range: name.start_byte()..name.end_byte(),
                    full_range: n.start_byte()..n.end_byte(),
                    line: name.start_position().row,
                    doc,
                    is_static: false,
                    visibility: None,
                    type_hint: ret_hint.and_then(|t| primary_type(&t, ctx, None)),
                    extends: vec![],
                    implements: vec![],
                    traits: vec![],
                    vendor,
                });
            }
            "compound_statement" => walk_declarations(n, src, ctx, path, vendor, out, &current_ns),
            "declaration_list" => {}
            "if_statement" => {
                if let Some(body) = n.child_by_field_name("body") {
                    walk_declarations(body, src, ctx, path, vendor, out, &current_ns);
                }
            }
            "expression_statement"
                if !vendor => {
                    walk_declarations(n, src, ctx, path, vendor, out, &current_ns);
                }
            _ => {}
        }
    }
}

fn names_in(n: Node, src: &str, ctx: &FileContext) -> Vec<String> {
    let mut v = Vec::new();
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        if matches!(ch.kind(), "name" | "qualified_name" | "relative_name") {
            v.push(ctx.resolve_class(text(ch, src)));
        }
    }
    v
}

fn class_like(n: Node, src: &str, ctx: &FileContext, path: &Arc<PathBuf>, vendor: bool, out: &mut Vec<Symbol>, ns: &str) {
    let Some(name) = n.child_by_field_name("name") else { return };
    let nm = text(name, src).to_string();
    let fqn = join_ns(ns, &nm);
    let kind = match n.kind() {
        "interface_declaration" => SymbolKind::Interface,
        "trait_declaration" => SymbolKind::Trait,
        "enum_declaration" => SymbolKind::Enum,
        _ => SymbolKind::Class,
    };
    let mut extends = Vec::new();
    let mut implements = Vec::new();
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        match ch.kind() {
            "base_clause" => extends = names_in(ch, src, ctx),
            "class_interface_clause" => implements = names_in(ch, src, ctx),
            _ => {}
        }
    }
    let mut traits = Vec::new();
    let body = n.child_by_field_name("body");
    if let Some(body) = body {
        let mut bc = body.walk();
        for m in body.children(&mut bc) {
            if m.kind() == "use_declaration" {
                traits.extend(names_in(m, src, ctx));
            }
        }
    }
    let doc = doc_before(n, src);
    let mut detail = format!("{} {}", kind.label(), nm);
    if let Some(e) = extends.first() {
        detail.push_str(&format!(" extends {}", e.rsplit('\\').next().unwrap_or(e)));
    }
    out.push(Symbol {
        name: nm,
        kind,
        fqn: fqn.clone(),
        container: None,
        path: path.clone(),
        range: name.start_byte()..name.end_byte(),
        full_range: n.start_byte()..n.end_byte(),
        line: name.start_position().row,
        detail,
        doc: doc.clone(),
        is_static: false,
        visibility: None,
        type_hint: None,
        extends,
        implements,
        traits,
        vendor,
    });
    if let Some(doc) = doc.as_deref() {
        for line in doc.lines() {
            for (tag, is_method) in [("@property-read", false), ("@property-write", false), ("@property", false), ("@method", true)] {
                if let Some(rest) = line.trim().strip_prefix(tag) {
                    if !rest.starts_with(char::is_whitespace) {
                        continue;
                    }
                    if let Some(sym) = magic_member(rest.trim(), is_method, &fqn, ctx, path, &name, vendor) {
                        out.push(sym);
                    }
                    break;
                }
            }
        }
    }
    let Some(body) = body else { return };
    let mut bc = body.walk();
    for m in body.children(&mut bc) {
        match m.kind() {
            "method_declaration" => {
                let Some(mname) = m.child_by_field_name("name") else { continue };
                let mn = text(mname, src).to_string();
                let params_node = m.child_by_field_name("parameters");
                let params = params_node.map(|p| text(p, src).to_string()).unwrap_or_default();
                let ret = type_text(m.child_by_field_name("return_type"), src);
                let (is_static, vis) = modifiers(m, src);
                let mdoc = doc_before(m, src);
                let ret_hint = ret.clone().or_else(|| mdoc.as_deref().and_then(|d| doc_type(d, "@return", None)));
                out.push(Symbol {
                    fqn: format!("{}::{}", fqn, mn),
                    detail: format!(
                        "{}{}function {}{}{}",
                        vis.as_deref().map(|v| format!("{} ", v)).unwrap_or_default(),
                        if is_static { "static " } else { "" },
                        mn,
                        compact(&params),
                        ret.map(|r| format!(": {}", r)).unwrap_or_default()
                    ),
                    name: mn.clone(),
                    kind: SymbolKind::Method,
                    container: Some(fqn.clone()),
                    path: path.clone(),
                    range: mname.start_byte()..mname.end_byte(),
                    full_range: m.start_byte()..m.end_byte(),
                    line: mname.start_position().row,
                    doc: mdoc,
                    is_static,
                    visibility: vis,
                    type_hint: ret_hint.and_then(|t| primary_type(&t, ctx, Some(&fqn))),
                    extends: vec![],
                    implements: vec![],
                    traits: vec![],
                    vendor,
                });
                if mn == "__construct"
                    && let Some(params_node) = params_node {
                        let mut pc = params_node.walk();
                        for p in params_node.children(&mut pc) {
                            if p.kind() != "property_promotion_parameter" {
                                continue;
                            }
                            let Some(pn) = p.child_by_field_name("name") else { continue };
                            let pname = text(pn, src).trim_start_matches('$').to_string();
                            let ty = type_text(p.child_by_field_name("type"), src);
                            let vis = p.child_by_field_name("visibility").map(|v| text(v, src).to_string());
                            out.push(Symbol {
                                fqn: format!("{}::${}", fqn, pname),
                                detail: format!("{} {}${}", vis.clone().unwrap_or_else(|| "public".into()), ty.clone().map(|t| format!("{} ", t)).unwrap_or_default(), pname),
                                name: pname,
                                kind: SymbolKind::Property,
                                container: Some(fqn.clone()),
                                path: path.clone(),
                                range: pn.start_byte()..pn.end_byte(),
                                full_range: p.start_byte()..p.end_byte(),
                                line: pn.start_position().row,
                                doc: None,
                                is_static: false,
                                visibility: vis,
                                type_hint: ty.and_then(|t| primary_type(&t, ctx, Some(&fqn))),
                                extends: vec![],
                                implements: vec![],
                                traits: vec![],
                                vendor,
                            });
                        }
                    }
            }
            "property_declaration" => {
                let ty = type_text(m.child_by_field_name("type"), src);
                let (is_static, vis) = modifiers(m, src);
                let pdoc = doc_before(m, src);
                let mut pc = m.walk();
                for el in m.children(&mut pc) {
                    if el.kind() != "property_element" {
                        continue;
                    }
                    let Some(pn) = el.child_by_field_name("name") else { continue };
                    let pname = text(pn, src).trim_start_matches('$').to_string();
                    let hint = ty.clone().or_else(|| pdoc.as_deref().and_then(|d| doc_type(d, "@var", None)));
                    out.push(Symbol {
                        fqn: format!("{}::${}", fqn, pname),
                        detail: format!(
                            "{}{}{}${}",
                            vis.as_deref().map(|v| format!("{} ", v)).unwrap_or_default(),
                            if is_static { "static " } else { "" },
                            hint.clone().map(|t| format!("{} ", t)).unwrap_or_default(),
                            pname
                        ),
                        name: pname,
                        kind: SymbolKind::Property,
                        container: Some(fqn.clone()),
                        path: path.clone(),
                        range: pn.start_byte()..pn.end_byte(),
                        full_range: m.start_byte()..m.end_byte(),
                        line: pn.start_position().row,
                        doc: pdoc.clone(),
                        is_static,
                        visibility: vis.clone(),
                        type_hint: hint.and_then(|t| primary_type(&t, ctx, Some(&fqn))),
                        extends: vec![],
                        implements: vec![],
                        traits: vec![],
                        vendor,
                    });
                }
            }
            "const_declaration" => {
                let mut cc = m.walk();
                for el in m.children(&mut cc) {
                    if el.kind() != "const_element" {
                        continue;
                    }
                    let mut ec = el.walk();
                    let Some(cn) = el.children(&mut ec).find(|x| x.kind() == "name") else { continue };
                    let cname = text(cn, src).to_string();
                    out.push(Symbol {
                        fqn: format!("{}::{}", fqn, cname),
                        detail: format!("const {}", compact(text(el, src))),
                        name: cname,
                        kind: SymbolKind::Constant,
                        container: Some(fqn.clone()),
                        path: path.clone(),
                        range: cn.start_byte()..cn.end_byte(),
                        full_range: m.start_byte()..m.end_byte(),
                        line: cn.start_position().row,
                        doc: doc_before(m, src),
                        is_static: true,
                        visibility: None,
                        type_hint: None,
                        extends: vec![],
                        implements: vec![],
                        traits: vec![],
                        vendor,
                    });
                }
            }
            "enum_case" => {
                let Some(cn) = m.child_by_field_name("name") else { continue };
                let cname = text(cn, src).to_string();
                out.push(Symbol {
                    fqn: format!("{}::{}", fqn, cname),
                    detail: compact(text(m, src)),
                    name: cname,
                    kind: SymbolKind::EnumCase,
                    container: Some(fqn.clone()),
                    path: path.clone(),
                    range: cn.start_byte()..cn.end_byte(),
                    full_range: m.start_byte()..m.end_byte(),
                    line: cn.start_position().row,
                    doc: None,
                    is_static: true,
                    visibility: None,
                    type_hint: Some(fqn.clone()),
                    extends: vec![],
                    implements: vec![],
                    traits: vec![],
                    vendor,
                });
            }
            _ => {}
        }
    }
}

fn magic_member(rest: &str, is_method: bool, fqn: &str, ctx: &FileContext, path: &Arc<PathBuf>, anchor: &Node, vendor: bool) -> Option<Symbol> {
    let mut rest = rest;
    let mut is_static = false;
    if is_method
        && let Some(r) = rest.strip_prefix("static ") {
            is_static = true;
            rest = r.trim_start();
        }
    let (ty, name_part) = if is_method {
        let paren = rest.find('(')?;
        let head = rest[..paren].trim();
        match head.rsplit_once(char::is_whitespace) {
            Some((t, n)) => (Some(t.trim().to_string()), format!("{}{}", n, &rest[paren..rest.find(')').map(|i| i + 1).unwrap_or(rest.len())])),
            None => (None, format!("{}{}", head, &rest[paren..rest.find(')').map(|i| i + 1).unwrap_or(rest.len())])),
        }
    } else {
        let mut parts = rest.split_whitespace();
        let first = parts.next()?;
        if first.starts_with('$') {
            (None, first.to_string())
        } else {
            (Some(first.to_string()), parts.next()?.to_string())
        }
    };
    let name = if is_method {
        name_part.split('(').next()?.trim().to_string()
    } else {
        name_part.trim_start_matches('$').to_string()
    };
    if name.is_empty() {
        return None;
    }
    Some(Symbol {
        fqn: if is_method { format!("{}::{}", fqn, name) } else { format!("{}::${}", fqn, name) },
        detail: format!("{}{}{}", if is_static { "static " } else { "" }, ty.clone().map(|t| format!("{} ", t)).unwrap_or_default(), if is_method { name_part.clone() } else { format!("${}", name) }),
        name,
        kind: if is_method { SymbolKind::Method } else { SymbolKind::Property },
        container: Some(fqn.to_string()),
        path: path.clone(),
        range: anchor.start_byte()..anchor.end_byte(),
        full_range: anchor.start_byte()..anchor.end_byte(),
        line: anchor.start_position().row,
        doc: Some("Declared in class docblock".to_string()),
        is_static,
        visibility: Some("public".into()),
        type_hint: ty.and_then(|t| primary_type(&t, ctx, Some(fqn))),
        extends: vec![],
        implements: vec![],
        traits: vec![],
        vendor,
    })
}

fn compact(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.replace("( ", "(").replace(" )", ")").replace(", )", ")")
}

#[derive(Default)]
pub struct Index {
    files: HashMap<PathBuf, Vec<Symbol>>,
    classes: HashMap<String, Symbol>,
    functions: HashMap<String, Symbol>,
    members: HashMap<String, Vec<Symbol>>,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn symbol_count(&self) -> usize {
        self.files.values().map(|v| v.len()).sum()
    }

    pub fn update_file(&mut self, path: PathBuf, symbols: Vec<Symbol>) {
        self.remove_file(&path);
        for s in &symbols {
            self.insert_symbol(s.clone());
        }
        self.files.insert(path, symbols);
    }

    fn insert_symbol(&mut self, s: Symbol) {
        match s.kind {
            k if k.is_class_like() => {
                let key = s.fqn.to_ascii_lowercase();
                let replace = match self.classes.get(&key) {
                    Some(existing) => existing.vendor && !s.vendor,
                    None => true,
                };
                if replace {
                    self.classes.insert(key, s);
                }
            }
            SymbolKind::Function => {
                self.functions.entry(s.fqn.to_ascii_lowercase()).or_insert(s);
            }
            _ => {
                if let Some(c) = s.container.clone() {
                    self.members.entry(c.to_ascii_lowercase()).or_default().push(s);
                }
            }
        }
    }

    pub fn remove_file(&mut self, path: &Path) {
        let Some(old) = self.files.remove(path) else { return };
        for s in old {
            match s.kind {
                k if k.is_class_like() => {
                    let key = s.fqn.to_ascii_lowercase();
                    if self.classes.get(&key).map(|e| e.path.as_path() == path).unwrap_or(false) {
                        self.classes.remove(&key);
                        let replacement = self.files.values().flatten().find(|x| x.kind.is_class_like() && x.fqn.eq_ignore_ascii_case(&s.fqn)).cloned();
                        if let Some(r) = replacement {
                            self.classes.insert(key, r);
                        }
                    }
                }
                SymbolKind::Function => {
                    let key = s.fqn.to_ascii_lowercase();
                    if self.functions.get(&key).map(|e| e.path.as_path() == path).unwrap_or(false) {
                        self.functions.remove(&key);
                    }
                }
                _ => {
                    if let Some(c) = s.container
                        && let Some(v) = self.members.get_mut(&c.to_ascii_lowercase()) {
                            v.retain(|m| m.path.as_path() != path);
                        }
                }
            }
        }
    }

    pub fn class(&self, fqn: &str) -> Option<&Symbol> {
        self.classes.get(&fqn.trim_start_matches('\\').to_ascii_lowercase())
    }

    pub fn function(&self, fqn: &str) -> Option<&Symbol> {
        self.functions.get(&fqn.trim_start_matches('\\').to_ascii_lowercase())
    }

    pub fn classes(&self) -> impl Iterator<Item = &Symbol> {
        self.classes.values()
    }

    pub fn functions(&self) -> impl Iterator<Item = &Symbol> {
        self.functions.values()
    }

    pub fn all_symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.files.values().flatten()
    }

    pub fn file_symbols(&self, path: &Path) -> &[Symbol] {
        self.files.get(path).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn own_members(&self, class_fqn: &str) -> &[Symbol] {
        self.members.get(&class_fqn.to_ascii_lowercase()).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn ancestry(&self, class_fqn: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut queue = vec![class_fqn.to_string()];
        while let Some(c) = queue.pop() {
            if out.iter().any(|x: &String| x.eq_ignore_ascii_case(&c)) || out.len() > 64 {
                continue;
            }
            out.push(c.clone());
            if let Some(sym) = self.class(&c) {
                for t in &sym.traits {
                    queue.insert(0, t.clone());
                }
                for p in sym.extends.iter().chain(sym.implements.iter()) {
                    queue.insert(0, p.clone());
                }
            }
        }
        out
    }

    pub fn members(&self, class_fqn: &str) -> Vec<&Symbol> {
        let mut seen: HashMap<(String, bool), ()> = HashMap::new();
        let mut out = Vec::new();
        for c in self.ancestry(class_fqn) {
            for m in self.own_members(&c) {
                let key = (m.name.to_ascii_lowercase(), m.kind == SymbolKind::Method);
                if seen.insert(key, ()).is_none() {
                    out.push(m);
                }
            }
        }
        out
    }

    pub fn member(&self, class_fqn: &str, name: &str, kinds: &[SymbolKind]) -> Option<&Symbol> {
        for c in self.ancestry(class_fqn) {
            if let Some(m) = self.own_members(&c).iter().find(|m| kinds.contains(&m.kind) && m.name.eq_ignore_ascii_case(name)) {
                return Some(m);
            }
        }
        None
    }

    pub fn members_named(&self, name: &str, kinds: &[SymbolKind]) -> Vec<&Symbol> {
        self.members.values().flatten().filter(|m| kinds.contains(&m.kind) && m.name.eq_ignore_ascii_case(name)).collect()
    }
}

pub struct ScanResult {
    pub files: Vec<(PathBuf, Vec<Symbol>)>,
    pub php_files: Vec<PathBuf>,
    pub reused: usize,
}

pub fn php_files(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut project = Vec::new();
    let walker = ignore::WalkBuilder::new(root).hidden(true).git_ignore(true).build();
    for e in walker.flatten() {
        let p = e.path();
        if p.extension().map(|x| x == "php").unwrap_or(false) && e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            project.push(p.to_path_buf());
        }
    }
    let mut vendor = Vec::new();
    let vdir = root.join("vendor");
    if vdir.is_dir() {
        let walker = ignore::WalkBuilder::new(&vdir).hidden(true).git_ignore(false).ignore(false).parents(false).build();
        for e in walker.flatten() {
            let p = e.path();
            let s = p.to_string_lossy();
            if s.contains("/tests/") || s.contains("/Tests/") || s.contains("/stubs/") || s.contains("/fixtures/") {
                continue;
            }
            if p.extension().map(|x| x == "php").unwrap_or(false) && e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                vendor.push(p.to_path_buf());
            }
        }
    }
    project.retain(|p| !p.starts_with(&vdir));
    (project, vendor)
}

pub fn scan(root: &Path, progress: impl Fn(usize, usize) + Sync) -> ScanResult {
    scan_cached(root, None, progress)
}

pub fn scan_cached(root: &Path, cache_file: Option<&Path>, progress: impl Fn(usize, usize) + Sync) -> ScanResult {
    let stamp = crate::cache::stamp();
    let cached = cache_file.map(|f| crate::cache::load(f, &stamp)).unwrap_or_default();
    let (project, vendor) = php_files(root);
    let total = project.len() + vendor.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let reused = std::sync::atomic::AtomicUsize::new(0);
    let all: Vec<(PathBuf, bool)> = project.iter().map(|p| (p.clone(), false)).chain(vendor.into_iter().map(|p| (p, true))).collect();
    let entries: Vec<(PathBuf, u64, u64, Vec<Symbol>)> = all
        .par_iter()
        .filter_map(|(p, is_vendor)| {
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n.is_multiple_of(200) || n == total {
                progress(n, total);
            }
            let meta = std::fs::metadata(p).ok()?;
            if meta.len() > 2_000_000 {
                return None;
            }
            let (mtime, size) = crate::cache::file_stamp(&meta);
            if let Some(c) = cached.get(p)
                && c.mtime == mtime
                && c.size == size
                && c.symbols.iter().all(|s| s.vendor == *is_vendor)
            {
                reused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Some((p.clone(), mtime, size, c.symbols.clone()));
            }
            let src = std::fs::read_to_string(p).ok()?;
            let syms = extract(&src, Arc::new(p.clone()), *is_vendor);
            Some((p.clone(), mtime, size, syms))
        })
        .collect();
    let reused = reused.into_inner();
    if let Some(f) = cache_file
        && reused < entries.len()
    {
        let refs: Vec<(PathBuf, u64, u64, &[Symbol])> = entries.iter().map(|(p, m, s, y)| (p.clone(), *m, *s, y.as_slice())).collect();
        let _ = crate::cache::save(f, &crate::cache::encode(&stamp, &refs));
    }
    let files = entries.into_iter().map(|(p, _, _, y)| (p, y)).collect();
    ScanResult { files, php_files: project, reused }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_helper_functions_are_indexed() {
        let src = "<?php\n\nif (! function_exists('env')) {\n    function env($key, $default = null) {\n        return $default;\n    }\n}\n";
        for vendor in [true, false] {
            let syms = extract(src, Arc::new(PathBuf::from("helpers.php")), vendor);
            assert!(syms.iter().any(|s| s.name == "env" && s.kind == SymbolKind::Function), "vendor={vendor}");
        }
    }

    const SRC: &str = r#"<?php
namespace App\Services;

use App\Models\Order;
use App\Models\{Customer, Refund as R};
use function App\helper;

/**
 * Places orders.
 * @property-read int $count
 * @method static self make(array $a)
 */
final class OrderService extends BaseService implements Contracts\Places
{
    use Loggable;

    public const MAX = 10;

    private ?Order $last = null;

    public function __construct(private readonly Customer $customer) {}

    /** @return Order */
    public function place(array $items, int $qty = 1)
    {
        return new Order();
    }

    public static function boot(): static {}
}

function helper(string $x): string { return $x; }
"#;

    #[test]
    fn extracts_symbols() {
        let syms = extract(SRC, Arc::new(PathBuf::from("/p/OrderService.php")), false);
        let class = syms.iter().find(|s| s.name == "OrderService").unwrap();
        assert_eq!(class.fqn, "App\\Services\\OrderService");
        assert_eq!(class.extends, vec!["App\\Services\\BaseService".to_string()]);
        assert_eq!(class.implements, vec!["App\\Services\\Contracts\\Places".to_string()]);
        assert_eq!(class.traits, vec!["App\\Services\\Loggable".to_string()]);
        let place = syms.iter().find(|s| s.name == "place").unwrap();
        assert_eq!(place.type_hint.as_deref(), Some("App\\Models\\Order"));
        assert_eq!(place.detail, "public function place(array $items, int $qty = 1)");
        let last = syms.iter().find(|s| s.name == "last").unwrap();
        assert_eq!(last.type_hint.as_deref(), Some("App\\Models\\Order"));
        let customer = syms.iter().find(|s| s.name == "customer").unwrap();
        assert_eq!(customer.type_hint.as_deref(), Some("App\\Models\\Customer"));
        let boot = syms.iter().find(|s| s.name == "boot").unwrap();
        assert!(boot.is_static);
        assert_eq!(boot.type_hint.as_deref(), Some("App\\Services\\OrderService"));
        assert!(syms.iter().any(|s| s.name == "count" && s.kind == SymbolKind::Property));
        assert!(syms.iter().any(|s| s.name == "make" && s.kind == SymbolKind::Method && s.is_static));
        assert!(syms.iter().any(|s| s.name == "MAX" && s.kind == SymbolKind::Constant));
        assert!(syms.iter().any(|s| s.fqn == "App\\Services\\helper" && s.kind == SymbolKind::Function));
    }

    #[test]
    fn resolves_uses() {
        let mut p = Parser::new();
        p.set_language(&language()).unwrap();
        let t = p.parse(SRC, None).unwrap();
        let ctx = FileContext::from_tree(&t, SRC);
        assert_eq!(ctx.namespace, "App\\Services");
        assert_eq!(ctx.resolve_class("Order"), "App\\Models\\Order");
        assert_eq!(ctx.resolve_class("R"), "App\\Models\\Refund");
        assert_eq!(ctx.resolve_class("Customer"), "App\\Models\\Customer");
        assert_eq!(ctx.resolve_class("\\DateTime"), "DateTime");
        assert_eq!(ctx.resolve_class("Other"), "App\\Services\\Other");
        assert_eq!(ctx.resolve_function("helper"), vec!["App\\helper".to_string()]);
    }

    #[test]
    fn index_members_with_inheritance() {
        let base = "<?php\nnamespace App\\Services;\nabstract class BaseService { public function log(): void {} }\n";
        let mut idx = Index::new();
        idx.update_file(PathBuf::from("/p/a.php"), extract(SRC, Arc::new(PathBuf::from("/p/a.php")), false));
        idx.update_file(PathBuf::from("/p/b.php"), extract(base, Arc::new(PathBuf::from("/p/b.php")), false));
        assert!(idx.member("App\\Services\\OrderService", "log", &[SymbolKind::Method]).is_some());
        idx.remove_file(Path::new("/p/b.php"));
        assert!(idx.member("App\\Services\\OrderService", "log", &[SymbolKind::Method]).is_none());
    }
}
