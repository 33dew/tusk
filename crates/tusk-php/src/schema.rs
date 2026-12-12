use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub migration: String,
    pub offset: usize,
}

pub fn strings_in(s: &str) -> Vec<String> {
    let re = Regex::new(r#"['"]([^'"]+)['"]"#).unwrap();
    re.captures_iter(s).map(|c| c[1].to_string()).collect()
}

pub fn snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn plural(s: &str) -> String {
    let irregular = [("person", "people"), ("child", "children"), ("man", "men"), ("woman", "women"), ("media", "media"), ("data", "data")];
    for (a, b) in irregular {
        if s == a || s.ends_with(&format!("_{a}")) {
            return format!("{}{b}", &s[..s.len() - a.len()]);
        }
    }
    let last = s.rsplit('_').next().unwrap_or(s);
    if last.ends_with('s') && !last.ends_with("ss") && !last.ends_with("us") && !last.ends_with("is") && last.len() > 3 {
        return s.to_string();
    }
    if s.ends_with('y') && !s.ends_with("ay") && !s.ends_with("ey") && !s.ends_with("oy") && !s.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if s.ends_with('s') || s.ends_with('x') || s.ends_with("ch") || s.ends_with("sh") || s.ends_with('z') {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

const SKIP: [&str; 24] = [
    "index",
    "unique",
    "primary",
    "foreign",
    "dropForeign",
    "dropIndex",
    "dropUnique",
    "dropPrimary",
    "engine",
    "charset",
    "collation",
    "comment",
    "temporary",
    "spatialIndex",
    "fullText",
    "rawIndex",
    "dropConstrainedForeignId",
    "dropForeignIdFor",
    "foreignIdFor",
    "renameIndex",
    "after",
    "change",
    "dropIfExists",
    "drop",
];

pub fn parse_migrations(files: &[(String, String)]) -> HashMap<String, Vec<Column>> {
    let mut tables: HashMap<String, Vec<Column>> = HashMap::new();
    let schema = Regex::new(r#"Schema::(?:connection\([^)]*\)->)?(create|table|drop|dropIfExists|rename)\(\s*['"](\w+)['"](?:\s*,\s*['"](\w+)['"])?"#).unwrap();
    let call = Regex::new(r#"^\s*\$table->(\w+)\(([^;]*?)\)((?:->\w+\([^;]*?\))*)\s*$"#).unwrap();
    for (name, src) in files {
        let up_end = src.find("function down").unwrap_or(src.len());
        let src = &src[..up_end];
        let hits: Vec<_> = schema.captures_iter(src).map(|c| (c.get(0).unwrap().start(), c[1].to_string(), c[2].to_string(), c.get(3).map(|x| x.as_str().to_string()))).collect();
        for (i, (start, op, table, to)) in hits.iter().enumerate() {
            match op.as_str() {
                "drop" | "dropIfExists" => {
                    tables.remove(table);
                    continue;
                }
                "rename" => {
                    if let (Some(cols), Some(to)) = (tables.remove(table), to) {
                        tables.insert(to.clone(), cols);
                    }
                    continue;
                }
                _ => {}
            }
            let end = hits.get(i + 1).map(|h| h.0).unwrap_or(src.len());
            let block = &src[*start..end];
            let cols = tables.entry(table.clone()).or_default();
            if op == "create" {
                cols.clear();
            }
            for stmt in block.split(';') {
                let Some(at) = stmt.find("$table->") else { continue };
                let offset = stmt.as_ptr() as usize - src.as_ptr() as usize + at;
                let stmt = &stmt[at..];
                let Some(c) = call.captures(stmt.lines().map(str::trim).collect::<Vec<_>>().join("").as_str()).map(|c| {
                    (c[1].to_string(), c[2].to_string(), c.get(3).map(|x| x.as_str().to_string()).unwrap_or_default())
                }) else {
                    continue;
                };
                let (method, args, chain) = c;
                let strs = strings_in(&args);
                let nullable = chain.contains("->nullable(") && !chain.contains("->nullable(false");
                let add = |cols: &mut Vec<Column>, n: &str, ty: &str, nullable: bool| {
                    cols.retain(|x| x.name != n);
                    cols.push(Column { name: n.to_string(), ty: ty.to_string(), nullable, migration: name.clone(), offset });
                };
                if SKIP.contains(&method.as_str()) {
                    continue;
                }
                match method.as_str() {
                    "id" | "bigIncrements" => add(cols, strs.first().map(|s| s.as_str()).unwrap_or("id"), "bigint unsigned", false),
                    "increments" => add(cols, strs.first().map(|s| s.as_str()).unwrap_or("id"), "int unsigned", false),
                    "timestamps" | "timestampsTz" | "nullableTimestamps" => {
                        add(cols, "created_at", "timestamp", true);
                        add(cols, "updated_at", "timestamp", true);
                    }
                    "softDeletes" | "softDeletesTz" => add(cols, strs.first().map(|s| s.as_str()).unwrap_or("deleted_at"), "timestamp", true),
                    "rememberToken" => add(cols, "remember_token", "string(100)", true),
                    "morphs" | "nullableMorphs" | "uuidMorphs" | "ulidMorphs" | "nullableUuidMorphs" | "nullableUlidMorphs" => {
                        if let Some(n) = strs.first() {
                            let null = method.starts_with("nullable");
                            let id_ty = if method.contains("Uuid") { "uuid" } else if method.contains("Ulid") { "ulid" } else { "bigint unsigned" };
                            add(cols, &format!("{n}_type"), "string", null);
                            add(cols, &format!("{n}_id"), id_ty, null);
                        }
                    }
                    "dropColumn" | "dropColumns" => {
                        cols.retain(|x| !strs.contains(&x.name));
                    }
                    "dropTimestamps" => cols.retain(|x| x.name != "created_at" && x.name != "updated_at"),
                    "dropSoftDeletes" => cols.retain(|x| x.name != "deleted_at"),
                    "dropRememberToken" => cols.retain(|x| x.name != "remember_token"),
                    "renameColumn" => {
                        if strs.len() >= 2
                            && let Some(c) = cols.iter_mut().find(|x| x.name == strs[0])
                        {
                            c.name = strs[1].clone();
                        }
                    }
                    "foreignId" => {
                        if let Some(n) = strs.first() {
                            add(cols, n, "bigint unsigned", nullable);
                        }
                    }
                    "foreignUuid" | "foreignUlid" => {
                        if let Some(n) = strs.first() {
                            add(cols, n, if method == "foreignUuid" { "uuid" } else { "ulid" }, nullable);
                        }
                    }
                    m if m.starts_with("drop") || m.starts_with("rename") => {}
                    m => {
                        let Some(n) = strs.first() else { continue };
                        if !args.trim_start().starts_with(['\'', '"']) {
                            continue;
                        }
                        let nums: Vec<&str> = args.split(',').skip(1).map(|s| s.trim()).filter(|s| s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty()).collect();
                        let mut ty = snake(m).replace('_', " ");
                        if !nums.is_empty() {
                            ty = format!("{ty}({})", nums.join(","));
                        }
                        add(cols, n, &ty, nullable);
                    }
                }
            }
        }
    }
    tables
}

pub fn read_migrations(root: &Path) -> Vec<(String, PathBuf, String)> {
    let dir = root.join("database/migrations");
    let mut out: Vec<(String, PathBuf, String)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "php"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().to_string();
            let src = std::fs::read_to_string(&p).ok()?;
            Some((name, p, src))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}


#[derive(Clone, Debug)]
pub struct ColumnLoc {
    pub name: String,
    pub ty: String,
    pub path: PathBuf,
    pub offset: usize,
    pub line: usize,
}

type Stamp = Vec<(PathBuf, Option<std::time::SystemTime>)>;
type Tables = HashMap<String, Vec<ColumnLoc>>;

type Cache = HashMap<PathBuf, (Stamp, std::sync::Arc<Tables>)>;

static CACHE: std::sync::LazyLock<std::sync::Mutex<Cache>> = std::sync::LazyLock::new(Default::default);

fn stamp(dir: &Path) -> Stamp {
    let mut out: Stamp = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.path(), e.metadata().ok().and_then(|m| m.modified().ok())))
        .filter(|(p, _)| p.extension().is_some_and(|x| x == "php"))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn tables(root: &Path) -> std::sync::Arc<Tables> {
    let dir = root.join("database/migrations");
    let st = stamp(&dir);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, t)) = cache.get(root)
        && *s == st
    {
        return t.clone();
    }
    let files = read_migrations(root);
    let pairs: Vec<(String, String)> = files.iter().map(|(n, _, s)| (n.clone(), s.clone())).collect();
    let mut out: Tables = HashMap::new();
    for (table, cols) in parse_migrations(&pairs) {
        let locs = cols
            .into_iter()
            .filter_map(|c| {
                let (_, path, src) = files.iter().find(|(n, _, _)| *n == c.migration)?;
                let line = src[..c.offset.min(src.len())].matches('\n').count();
                Some(ColumnLoc { name: c.name, ty: c.ty, path: path.clone(), offset: c.offset, line })
            })
            .collect();
        out.insert(table, locs);
    }
    let arc = std::sync::Arc::new(out);
    cache.insert(root.to_path_buf(), (st, arc.clone()));
    arc
}

pub fn project_root(path: &Path) -> Option<PathBuf> {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.file_name().is_some_and(|n| n == "vendor") {
            dir = d.parent();
            continue;
        }
        if d.join("composer.json").is_file() && !d.components().any(|c| c.as_os_str() == "vendor") {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}
