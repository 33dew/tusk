use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Tree};

use crate::index::text;

fn first_segment(name: &str) -> Option<String> {
    if name.starts_with('\\') {
        return None;
    }
    name.split('\\').next().filter(|s| !s.is_empty()).map(|s| s.to_ascii_lowercase())
}

fn inside(n: Node, kinds: &[&str]) -> bool {
    let mut p = n.parent();
    while let Some(x) = p {
        if kinds.contains(&x.kind()) {
            return true;
        }
        p = x.parent();
    }
    false
}

fn collect_used(n: Node, src: &str, out: &mut HashSet<String>) {
    match n.kind() {
        "namespace_use_declaration" => return,
        "namespace_definition" => {
            let mut cur = n.walk();
            for c in n.named_children(&mut cur) {
                if c.kind() != "namespace_name" {
                    collect_used(c, src, out);
                }
            }
            return;
        }
        "qualified_name" => {
            if let Some(s) = first_segment(text(n, src)) {
                out.insert(s);
            }
            return;
        }
        "name" if !inside(n, &["qualified_name"]) => {
            out.insert(text(n, src).to_ascii_lowercase());
        }
        "comment" => {
            let t = text(n, src);
            let mut word = String::new();
            for ch in t.chars().chain(std::iter::once(' ')) {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '\\' {
                    word.push(ch);
                } else if !word.is_empty() {
                    if let Some(s) = first_segment(&word) {
                        out.insert(s);
                    }
                    word.clear();
                }
            }
        }
        _ => {}
    }
    let mut cur = n.walk();
    for c in n.children(&mut cur) {
        collect_used(c, src, out);
    }
}

fn aliases(decl: Node, src: &str) -> Option<Vec<String>> {
    let body = text(decl, src).trim().trim_start_matches("use").trim_end_matches(';').trim();
    let body = body.strip_prefix("function ").or_else(|| body.strip_prefix("const ")).unwrap_or(body);
    if body.contains('{') {
        return None;
    }
    Some(
        body.split(',')
            .map(|clause| {
                let clause = clause.trim();
                match clause.rsplit_once(" as ") {
                    Some((_, a)) => a.trim().to_ascii_lowercase(),
                    None => clause.rsplit('\\').next().unwrap_or(clause).to_ascii_lowercase(),
                }
            })
            .collect(),
    )
}

fn sort_key(t: &str) -> (u8, String) {
    let body = t.trim_start_matches("use").trim_start();
    let order = if body.starts_with("function ") {
        1
    } else if body.starts_with("const ") {
        2
    } else {
        0
    };
    (order, body.trim_start_matches('\\').to_ascii_lowercase())
}

fn use_run<'a>(parent: Node<'a>) -> Option<Vec<Node<'a>>> {
    let mut cur = parent.walk();
    let mut run = Vec::new();
    for c in parent.named_children(&mut cur) {
        if c.kind() == "namespace_use_declaration" {
            run.push(c);
        } else if !run.is_empty() {
            break;
        }
    }
    if !run.is_empty() {
        return Some(run);
    }
    let mut cur = parent.walk();
    let kids: Vec<Node> = parent.named_children(&mut cur).collect();
    kids.into_iter().find_map(|c| match c.kind() {
        "namespace_definition" => c.child_by_field_name("body").and_then(use_run),
        _ => None,
    })
}

pub fn optimize(tree: &Tree, src: &str) -> Option<(Range<usize>, String)> {
    let root = tree.root_node();
    let run = use_run(root)?;
    let mut used = HashSet::new();
    collect_used(root, src, &mut used);
    let mut kept: Vec<&str> = run
        .iter()
        .filter(|d| match aliases(**d, src) {
            Some(names) => names.iter().any(|a| used.contains(a)),
            None => true,
        })
        .map(|d| text(*d, src))
        .collect();
    kept.sort_by_key(|t| sort_key(t));
    kept.dedup();
    let start = run.first()?.start_byte();
    let mut end = run.last()?.end_byte();
    let new = kept.join("\n");
    if kept.is_empty() {
        let rest = &src[end..];
        let skip = rest.len() - rest.trim_start_matches(['\n', '\r', ' ', '\t']).len();
        end += skip;
    }
    if src[start..end] == new {
        return None;
    }
    Some((start..end, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> String {
        let mut p = tree_sitter::Parser::new();
        p.set_language(&tree_sitter_php::LANGUAGE_PHP.into()).unwrap();
        let tree = p.parse(src, None).unwrap();
        match optimize(&tree, src) {
            Some((r, t)) => format!("{}{}{}", &src[..r.start], t, &src[r.end..]),
            None => src.to_string(),
        }
    }

    #[test]
    fn removes_unused_and_sorts() {
        let src = "<?php\n\nnamespace App;\n\nuse Illuminate\\Support\\Str;\nuse App\\Models\\Book;\nuse App\\Unused;\nuse Foo\\Bar as Baz;\nuse Some\\Doc;\n\n/** @var Doc $x */\nclass A extends Book\n{\n    public function f(): Baz\n    {\n        return Str::of('');\n    }\n}\n";
        let out = run(src);
        assert_eq!(
            out,
            "<?php\n\nnamespace App;\n\nuse App\\Models\\Book;\nuse Foo\\Bar as Baz;\nuse Illuminate\\Support\\Str;\nuse Some\\Doc;\n\n/** @var Doc $x */\nclass A extends Book\n{\n    public function f(): Baz\n    {\n        return Str::of('');\n    }\n}\n"
        );
    }

    #[test]
    fn keeps_qualified_prefix_and_drops_all() {
        let src = "<?php\nnamespace App;\n\nuse App\\Models;\n\nclass A { function f() { return new Models\\Book; } }\n";
        assert_eq!(run(src), src);
        let src = "<?php\nnamespace App;\n\nuse App\\Gone;\n\nclass A {}\n";
        assert_eq!(run(src), "<?php\nnamespace App;\n\nclass A {}\n");
    }
}
