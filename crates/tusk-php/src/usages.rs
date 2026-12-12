use std::ops::Range;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Tree};

use crate::index::{Index, SymbolKind};
use crate::resolve::{Location, Resolver};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Class,
    Function,
    Method,
    Property,
    Constant,
    Variable,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub def: Location,
    pub kind: TargetKind,
    pub container: Option<String>,
}

impl Target {
    pub fn case_insensitive(&self) -> bool {
        matches!(self.kind, TargetKind::Class | TargetKind::Function | TargetKind::Method)
    }

    pub fn is_local(&self) -> bool {
        self.kind == TargetKind::Variable
    }

    pub fn label(&self) -> String {
        match (&self.kind, &self.container) {
            (TargetKind::Variable, _) => format!("${}", self.name),
            (TargetKind::Property, Some(c)) => format!("{}::${}", short(c), self.name),
            (TargetKind::Method | TargetKind::Constant, Some(c)) => format!("{}::{}", short(c), self.name),
            _ => self.name.clone(),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            TargetKind::Class => "class",
            TargetKind::Function => "function",
            TargetKind::Method => "method",
            TargetKind::Property => "property",
            TargetKind::Constant => "constant",
            TargetKind::Variable => "variable",
        }
    }

    pub fn matches_text(&self, text: &str) -> bool {
        if self.case_insensitive() { text.eq_ignore_ascii_case(&self.name) } else { text == self.name }
    }

    pub fn might_contain(&self, src: &str) -> bool {
        if self.case_insensitive() {
            let n = self.name.to_ascii_lowercase();
            src.to_ascii_lowercase().contains(&n)
        } else {
            src.contains(&self.name)
        }
    }
}

fn short(fqn: &str) -> &str {
    fqn.rsplit('\\').next().unwrap_or(fqn)
}

#[derive(Clone, Debug)]
pub struct Usage {
    pub path: PathBuf,
    pub range: Range<usize>,
    pub line: usize,
    pub col: usize,
    pub line_text: String,
    pub exact: bool,
    pub is_decl: bool,
}

fn ident_at(src: &str, offset: usize) -> Option<(usize, String)> {
    let b = src.as_bytes();
    let is_id = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut s = offset.min(b.len());
    while s > 0 && is_id(b[s - 1]) {
        s -= 1;
    }
    let mut e = offset.min(b.len());
    while e < b.len() && is_id(b[e]) {
        e += 1;
    }
    (e > s).then(|| (s, src[s..e].to_string()))
}

fn kind_of(k: SymbolKind) -> TargetKind {
    match k {
        SymbolKind::Function => TargetKind::Function,
        SymbolKind::Method => TargetKind::Method,
        SymbolKind::Property => TargetKind::Property,
        SymbolKind::Constant | SymbolKind::EnumCase => TargetKind::Constant,
        k if k.is_class_like() => TargetKind::Class,
        _ => TargetKind::Constant,
    }
}

pub fn target_at(tree: &Tree, src: &str, index: &Index, path: &Path, offset: usize) -> Option<Target> {
    let (_, name) = ident_at(src, offset).or_else(|| ident_at(src, offset.saturating_sub(1)))?;
    let r = Resolver::new(tree, src, index, path);
    let defs = r.definition(offset);
    let def = match defs.len() {
        1 => defs.into_iter().next(),
        0 => None,
        _ => return None,
    };
    let def = match def {
        Some(d) => d,
        None => {
            let sym = index.file_symbols(path).iter().find(|s| s.range.start <= offset && offset <= s.range.end)?;
            return Some(Target {
                name: sym.name.clone(),
                def: Location { path: path.to_path_buf(), range: sym.range.clone(), line: sym.line },
                kind: kind_of(sym.kind),
                container: sym.container.clone(),
            });
        }
    };
    let sym = index.file_symbols(&def.path).iter().find(|s| s.range == def.range).cloned();
    match sym {
        Some(s) => Some(Target { name: s.name.clone(), def, kind: kind_of(s.kind), container: s.container.clone() }),
        None if def.path == path => {
            let var = src.get(def.range.clone()).filter(|t| t.starts_with('$'))?;
            Some(Target { name: var.trim_start_matches('$').to_string(), def, kind: TargetKind::Variable, container: None })
        }
        None => Some(Target { name, def, kind: TargetKind::Constant, container: None }),
    }
}

fn collect_names<'a>(root: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == "name" {
            out.push(n);
            continue;
        }
        let mut c = n.walk();
        for ch in n.children(&mut c) {
            stack.push(ch);
        }
    }
}

pub fn usages_in(tree: &Tree, src: &str, index: &Index, path: &Path, target: &Target) -> Vec<Usage> {
    if target.is_local() && target.def.path != path {
        return Vec::new();
    }
    let r = Resolver::new(tree, src, index, path);
    let mut names = Vec::new();
    collect_names(tree.root_node(), &mut names);
    let mut out = Vec::new();
    for n in names {
        let t = &src[n.start_byte()..n.end_byte()];
        if !target.matches_text(t) {
            continue;
        }
        let outer = n.parent().filter(|p| p.kind() == "variable_name").unwrap_or(n);
        let is_decl = path == target.def.path && (outer.byte_range() == target.def.range || n.byte_range() == target.def.range);
        let (exact, hit) = if is_decl {
            (true, true)
        } else {
            let defs = r.definition(n.start_byte());
            (defs.len() == 1, defs.contains(&target.def))
        };
        if !hit {
            continue;
        }
        let line = n.start_position().row;
        let ls = src[..n.start_byte()].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let le = src[n.start_byte()..].find('\n').map(|i| n.start_byte() + i).unwrap_or(src.len());
        out.push(Usage {
            path: path.to_path_buf(),
            range: n.byte_range(),
            line,
            col: n.start_byte() - ls,
            line_text: src[ls..le].to_string(),
            exact,
            is_decl,
        });
    }
    out.sort_by_key(|u| u.range.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::extract;
    use crate::syntax::Document;
    use std::sync::Arc;

    fn parse(src: &str) -> Document {
        let mut d = Document::new();
        d.parse(src);
        d
    }

    #[test]
    fn finds_method_and_class_usages() {
        let a = "<?php\nnamespace App;\n\nclass Order\n{\n    public function total(): int { return 1; }\n}\n";
        let b = "<?php\nnamespace App;\n\nuse App\\Order;\n\nclass Cart\n{\n    public function sum(Order $o): int\n    {\n        $x = new Order();\n        return $o->total() + $x->total();\n    }\n}\n";
        let pa = PathBuf::from("/p/Order.php");
        let pb = PathBuf::from("/p/Cart.php");
        let mut idx = Index::new();
        idx.update_file(pa.clone(), extract(a, Arc::new(pa.clone()), false));
        idx.update_file(pb.clone(), extract(b, Arc::new(pb.clone()), false));
        let da = parse(a);
        let db = parse(b);

        let off = a.find("total").unwrap() + 1;
        let t = target_at(da.tree().unwrap(), a, &idx, &pa, off).unwrap();
        assert_eq!(t.kind, TargetKind::Method);
        let ua = usages_in(da.tree().unwrap(), a, &idx, &pa, &t);
        assert_eq!(ua.len(), 1);
        assert!(ua[0].is_decl);
        let ub = usages_in(db.tree().unwrap(), b, &idx, &pb, &t);
        assert_eq!(ub.len(), 2);
        assert!(ub.iter().all(|u| u.exact));

        let off = b.find("new Order").unwrap() + 5;
        let t = target_at(db.tree().unwrap(), b, &idx, &pb, off).unwrap();
        assert_eq!(t.kind, TargetKind::Class);
        let ub = usages_in(db.tree().unwrap(), b, &idx, &pb, &t);
        assert_eq!(ub.len(), 3);
        let ua = usages_in(da.tree().unwrap(), a, &idx, &pa, &t);
        assert_eq!(ua.len(), 1);
    }

    #[test]
    fn local_variable_scope() {
        let a = "<?php\nfunction f($a) {\n    $b = $a + 1;\n    return $b;\n}\nfunction g() {\n    $b = 2;\n    return $b;\n}\n";
        let pa = PathBuf::from("/p/f.php");
        let mut idx = Index::new();
        idx.update_file(pa.clone(), extract(a, Arc::new(pa.clone()), false));
        let d = parse(a);
        let off = a.find("return $b").unwrap() + 8;
        let t = target_at(d.tree().unwrap(), a, &idx, &pa, off).unwrap();
        assert_eq!(t.kind, TargetKind::Variable);
        let u = usages_in(d.tree().unwrap(), a, &idx, &pa, &t);
        assert_eq!(u.len(), 2);
        assert!(u.iter().all(|x| x.range.start < a.find("function g").unwrap()));
    }
}
