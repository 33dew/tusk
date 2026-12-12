use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::index::{Index, Symbol, SymbolKind};
use crate::resolve::{CompletionItem, CompletionKind, Location};
use crate::schema;

pub const MODEL: &str = "Illuminate\\Database\\Eloquent\\Model";
pub const BUILDER: &str = "Illuminate\\Database\\Eloquent\\Builder";
pub const QUERY: &str = "Illuminate\\Database\\Query\\Builder";
pub const COLLECTION: &str = "Illuminate\\Database\\Eloquent\\Collection";
pub const RELATION: &str = "Illuminate\\Database\\Eloquent\\Relations\\Relation";
const SUPPORT_COLLECTION: &str = "Illuminate\\Support\\Collection";
const ATTRIBUTE: &str = "Illuminate\\Database\\Eloquent\\Casts\\Attribute";

const TO_MODEL: &[&str] = &[
    "find", "findorfail", "findornew", "findor", "first", "firstorfail", "firstornew", "firstorcreate", "firstor", "updateorcreate", "create",
    "forcecreate", "make", "sole", "firstwhere", "createorfirst", "newmodelinstance", "findsole",
];
const TO_COLLECTION: &[&str] = &["get", "all", "findmany", "hydrate", "fromquery"];
const COLLECTION_TO_MODEL: &[&str] = &["first", "last", "find", "firstwhere", "sole", "pop", "shift", "get", "pull", "random", "firstorfail"];
const SINGLE_RELATIONS: &[&str] = &["BelongsTo", "HasOne", "MorphOne", "HasOneThrough", "MorphTo"];

static RELATED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"->(?:belongsTo|hasMany|hasOne|belongsToMany|morphMany|morphOne|morphToMany|morphedByMany|hasManyThrough|hasOneThrough)\(\s*([\w\\]+)::class").unwrap()
});
static DOC_GENERIC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@return\s+\\?[\w\\]+<\s*\\?([\w\\]+)").unwrap());
static USE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^use\s+\\?([\w\\]+?)(?:\s+as\s+(\w+))?\s*;").unwrap());
static TABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:protected\s+\$table\s*=\s*|#\[Table\(\s*(?:name:\s*)?)['"]([\w.]+)['"]"#).unwrap());

pub fn split(ty: &str) -> (&str, Option<&str>) {
    match ty.find('<') {
        Some(i) if ty.ends_with('>') => (&ty[..i], Some(&ty[i + 1..ty.len() - 1])),
        _ => (ty, None),
    }
}

pub fn base(ty: &str) -> &str {
    split(ty).0
}

fn generic(base: &str, arg: &str) -> String {
    format!("{base}<{arg}>")
}

fn extends(index: &Index, class: &str, target: &str) -> bool {
    index.ancestry(class).iter().any(|c| c.eq_ignore_ascii_case(target))
}

pub fn is_model(index: &Index, class: &str) -> bool {
    !class.eq_ignore_ascii_case(MODEL) && extends(index, class, MODEL)
}

fn returns_self(m: &Symbol) -> bool {
    match (&m.type_hint, &m.container) {
        (Some(h), Some(c)) => h.eq_ignore_ascii_case(c),
        _ => false,
    }
}

fn source(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn resolve_in_file(name: &str, src: &str, namespace: &str) -> String {
    if let Some(s) = name.strip_prefix('\\') {
        return s.to_string();
    }
    let (first, rest) = match name.split_once('\\') {
        Some((a, b)) => (a, Some(b)),
        None => (name, None),
    };
    for c in USE_RE.captures_iter(src) {
        let full = &c[1];
        let alias = c.get(2).map(|a| a.as_str()).unwrap_or_else(|| full.rsplit('\\').next().unwrap_or(full));
        if alias.eq_ignore_ascii_case(first) {
            return match rest {
                Some(r) => format!("{full}\\{r}"),
                None => full.to_string(),
            };
        }
    }
    if namespace.is_empty() { name.to_string() } else { format!("{namespace}\\{name}") }
}

pub fn related_model(index: &Index, m: &Symbol) -> Option<String> {
    let hint = m.type_hint.as_deref()?;
    if !extends(index, hint, RELATION) {
        return None;
    }
    let container = m.container.as_deref()?;
    let namespace = container.rsplit_once('\\').map(|(ns, _)| ns).unwrap_or("");
    let src = source(&m.path)?;
    let body = src.get(m.full_range.clone()).unwrap_or("");
    let raw = RELATED_RE
        .captures(body)
        .map(|c| c[1].to_string())
        .or_else(|| m.doc.as_deref().and_then(|d| DOC_GENERIC_RE.captures(d)).map(|c| c[1].to_string()))?;
    if raw.eq_ignore_ascii_case("self") || raw.eq_ignore_ascii_case("static") {
        return Some(container.to_string());
    }
    Some(resolve_in_file(&raw, &src, namespace))
}

fn relation_type(index: &Index, m: &Symbol) -> Option<(String, String)> {
    let related = related_model(index, m)?;
    Some((m.type_hint.clone()?, related))
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn studly(snake: &str) -> String {
    snake
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

pub fn scopes<'a>(index: &'a Index, model: &str) -> Vec<(String, &'a Symbol)> {
    let mut out = Vec::new();
    for m in index.members(model) {
        if m.kind != SymbolKind::Method {
            continue;
        }
        if let Some(rest) = m.name.strip_prefix("scope").filter(|r| r.chars().next().is_some_and(char::is_uppercase)) {
            out.push((lower_first(rest), m));
        } else if !m.vendor && is_scope_attr(m) {
            out.push((m.name.clone(), m));
        }
    }
    out
}

fn is_scope_attr(m: &Symbol) -> bool {
    let Some(src) = source(&m.path) else { return false };
    let start = m.full_range.start.min(src.len());
    let head = &src[start..m.range.start.min(src.len()).max(start)];
    head.contains("#[Scope")
}

fn scope<'a>(index: &'a Index, model: &str, name: &str) -> Option<&'a Symbol> {
    let prefixed = format!("scope{}", name);
    if let Some(m) = index.member(model, &prefixed, &[SymbolKind::Method]) {
        return Some(m);
    }
    index.member(model, name, &[SymbolKind::Method]).filter(|m| !m.vendor && is_scope_attr(m))
}

fn chain_ret(index: &Index, m: &Symbol, model: &str, lname: &str, keep: &str) -> Option<String> {
    if TO_MODEL.contains(&lname) {
        return Some(model.to_string());
    }
    if TO_COLLECTION.contains(&lname) {
        return Some(generic(COLLECTION, model));
    }
    let hint = m.type_hint.as_deref()?;
    if returns_self(m) || hint.eq_ignore_ascii_case(BUILDER) || hint.eq_ignore_ascii_case(QUERY) || extends(index, hint, BUILDER) {
        return Some(keep.to_string());
    }
    Some(hint.to_string())
}

fn builder_method<'a>(index: &'a Index, model: &str, name: &str, lname: &str, keep: &str) -> Option<(&'a Symbol, Option<String>)> {
    for cls in [BUILDER, QUERY] {
        if let Some(m) = index.member(cls, name, &[SymbolKind::Method]) {
            return Some((m, chain_ret(index, m, model, lname, keep)));
        }
    }
    None
}

pub fn method<'a>(index: &'a Index, ty: &str, name: &str, is_static: bool) -> Option<(&'a Symbol, Option<String>)> {
    let (base, arg) = split(ty);
    let lname = name.to_ascii_lowercase();
    if is_model(index, base) {
        let model = base;
        if let Some(m) = index.member(model, name, &[SymbolKind::Method]) {
            if let Some((rel, related)) = relation_type(index, m) {
                return Some((m, Some(generic(&rel, &related))));
            }
            let ret = if TO_COLLECTION.contains(&lname.as_str()) && is_static {
                Some(generic(COLLECTION, model))
            } else if returns_self(m) {
                Some(model.to_string())
            } else {
                match m.type_hint.as_deref() {
                    Some(h) if h.eq_ignore_ascii_case(BUILDER) => Some(generic(BUILDER, model)),
                    other => other.map(str::to_string),
                }
            };
            return Some((m, ret));
        }
        if let Some(s) = scope(index, model, name) {
            return Some((s, Some(generic(BUILDER, model))));
        }
        return builder_method(index, model, name, &lname, &generic(BUILDER, model));
    }
    let model = arg?;
    if extends(index, base, BUILDER) || extends(index, base, RELATION) {
        if let Some(m) = index.member(base, name, &[SymbolKind::Method]) {
            return Some((m, chain_ret(index, m, model, &lname, ty)));
        }
        if let Some(s) = scope(index, model, name) {
            return Some((s, Some(ty.to_string())));
        }
        return builder_method(index, model, name, &lname, ty);
    }
    if extends(index, base, SUPPORT_COLLECTION) {
        let m = index.member(base, name, &[SymbolKind::Method])?;
        let ret = if COLLECTION_TO_MODEL.contains(&lname.as_str()) {
            Some(model.to_string())
        } else if returns_self(m) {
            Some(ty.to_string())
        } else {
            m.type_hint.clone()
        };
        return Some((m, ret));
    }
    None
}

pub fn table_of(index: &Index, model: &str) -> Option<String> {
    let sym = index.class(model)?;
    let src = source(&sym.path)?;
    if let Some(c) = TABLE_RE.captures(&src) {
        return Some(c[1].to_string());
    }
    Some(schema::plural(&schema::snake(&sym.name)))
}

pub fn columns(index: &Index, model: &str) -> Vec<schema::ColumnLoc> {
    let Some(sym) = index.class(model) else { return Vec::new() };
    let Some(root) = schema::project_root(&sym.path) else { return Vec::new() };
    let Some(table) = table_of(index, model) else { return Vec::new() };
    schema::tables(&root).get(&table).cloned().unwrap_or_default()
}

fn accessor<'a>(index: &'a Index, model: &str, name: &str) -> Option<&'a Symbol> {
    let st = studly(name);
    if let Some(m) = index.member(model, &format!("get{st}Attribute"), &[SymbolKind::Method]) {
        return Some(m);
    }
    index
        .member(model, &lower_first(&st), &[SymbolKind::Method])
        .filter(|m| m.type_hint.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(ATTRIBUTE)))
}

pub fn property(index: &Index, ty: &str, name: &str) -> Option<(Location, Option<String>)> {
    let model = base(ty);
    if !is_model(index, model) {
        return None;
    }
    if let Some(m) = index.member(model, name, &[SymbolKind::Method])
        && let Some((rel, related)) = relation_type(index, m)
    {
        let single = SINGLE_RELATIONS.iter().any(|k| rel.rsplit('\\').next() == Some(*k));
        let t = if single { related } else { generic(COLLECTION, &related) };
        return Some((Location::of(m), Some(t)));
    }
    if let Some(m) = accessor(index, model, name) {
        return Some((Location::of(m), None));
    }
    let col = columns(index, model).into_iter().find(|c| c.name == name)?;
    Some((Location { path: col.path, range: col.offset..col.offset, line: col.line }, None))
}

fn item(label: String, kind: CompletionKind, detail: String, insert: String, doc: Option<String>, source: &str) -> CompletionItem {
    CompletionItem { label, kind, detail, insert, doc, source: source.to_string(), auto_import: None }
}

fn method_items(index: &Index, class: &str, out: &mut Vec<CompletionItem>, seen: &mut HashMap<String, ()>) {
    for m in index.members(class) {
        if m.kind != SymbolKind::Method || m.visibility.as_deref().is_some_and(|v| v != "public") || m.name.starts_with("__") {
            continue;
        }
        if seen.insert(m.name.to_ascii_lowercase(), ()).is_some() {
            continue;
        }
        out.push(item(m.name.clone(), CompletionKind::Method, m.detail.clone(), format!("{}()", m.name), m.doc.clone(), m.container.as_deref().unwrap_or("")));
    }
}

pub fn completions(index: &Index, ty: &str, is_static: bool) -> Vec<CompletionItem> {
    let (base, arg) = split(ty);
    let mut out = Vec::new();
    let mut seen = HashMap::new();
    let model = if is_model(index, base) {
        Some(base)
    } else if extends(index, base, BUILDER) || extends(index, base, RELATION) {
        arg
    } else {
        None
    };
    let Some(model) = model else { return out };
    let on_model_instance = !is_static && is_model(index, base);
    if on_model_instance {
        for c in columns(index, model) {
            if seen.insert(format!("${}", c.name), ()).is_none() {
                out.push(item(c.name.clone(), CompletionKind::Property, c.ty.clone(), c.name.clone(), None, "column"));
            }
        }
        for m in index.members(model) {
            if m.kind == SymbolKind::Method && !m.vendor && let Some((rel, _)) = relation_type(index, m) {
                let short = rel.rsplit('\\').next().unwrap_or(&rel).to_string();
                out.push(item(m.name.clone(), CompletionKind::Property, short, m.name.clone(), None, "relation"));
            }
        }
        return out;
    }
    for (name, m) in scopes(index, model) {
        if seen.insert(name.to_ascii_lowercase(), ()).is_none() {
            out.push(item(name.clone(), CompletionKind::Method, "scope".into(), format!("{name}()"), m.doc.clone(), "scope"));
        }
    }
    if is_static {
        for m in index.members(model) {
            if m.kind == SymbolKind::Method && m.is_static {
                seen.insert(m.name.to_ascii_lowercase(), ());
            }
        }
    }
    method_items(index, BUILDER, &mut out, &mut seen);
    method_items(index, QUERY, &mut out, &mut seen);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_generics() {
        assert_eq!(split("A\\B<C\\D>"), ("A\\B", Some("C\\D")));
        assert_eq!(split("A\\B"), ("A\\B", None));
    }

    #[test]
    fn casing_helpers() {
        assert_eq!(studly("first_name"), "FirstName");
        assert_eq!(lower_first("Published"), "published");
    }

    #[test]
    fn resolves_names_with_uses() {
        let src = "<?php\nnamespace App\\Models;\nuse App\\Domain\\Author as Writer;\nuse Foo\\Bar;\n";
        assert_eq!(resolve_in_file("Writer", src, "App\\Models"), "App\\Domain\\Author");
        assert_eq!(resolve_in_file("Bar\\Baz", src, "App\\Models"), "Foo\\Bar\\Baz");
        assert_eq!(resolve_in_file("Review", src, "App\\Models"), "App\\Models\\Review");
    }
}
