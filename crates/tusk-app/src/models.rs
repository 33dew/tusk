use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollStrategy, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, px, relative, uniform_list,
};
use regex::Regex;

use crate::editor::{Editor, EditorEvent};
use crate::laravel::ToolEvent;
use crate::theme::{ActiveTheme, MONO_FONT, Theme};
use crate::ui::{ButtonKind, Tone, button, chip, icon_button, icon_sized, sym_badge};

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub migration: String,
}

#[derive(Clone, Debug, Default)]
pub struct Relation {
    pub name: String,
    pub kind: String,
    pub related: Option<String>,
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Member {
    pub name: String,
    pub detail: String,
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ModelInfo {
    pub name: String,
    pub fqn: String,
    pub path: PathBuf,
    pub parent: String,
    pub table: String,
    pub explicit_table: bool,
    pub fillable: Vec<String>,
    pub guarded: Option<Vec<String>>,
    pub hidden: Vec<String>,
    pub casts: Vec<(String, String)>,
    pub relations: Vec<Relation>,
    pub scopes: Vec<Member>,
    pub accessors: Vec<Member>,
    pub traits: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Migration {
    pub name: String,
    pub path: PathBuf,
    pub batch: Option<u32>,
    pub ran: Option<bool>,
}

fn line_of(src: &str, offset: usize) -> usize {
    src[..offset.min(src.len())].matches('\n').count()
}

fn strings_in(s: &str) -> Vec<String> {
    let re = Regex::new(r#"['"]([^'"]+)['"]"#).unwrap();
    re.captures_iter(s).map(|c| c[1].to_string()).collect()
}

fn basename(s: &str) -> String {
    s.trim().trim_start_matches('\\').rsplit('\\').next().unwrap_or(s).to_string()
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

fn array_after(src: &str, re: &Regex) -> Option<Vec<String>> {
    let m = re.find(src)?;
    let rest = &src[m.end()..];
    let mut depth = 1;
    let mut end = rest.len();
    for (i, ch) in rest.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    Some(strings_in(&rest[..end]))
}

const RELATIONS: [&str; 11] =
    ["BelongsToMany", "BelongsTo", "HasManyThrough", "HasOneThrough", "HasMany", "HasOne", "MorphToMany", "MorphedByMany", "MorphMany", "MorphOne", "MorphTo"];

pub fn parse_model(src: &str, name: &str) -> ModelInfo {
    let mut m = ModelInfo { name: name.to_string(), ..Default::default() };
    let table = Regex::new(r#"(?:protected\s+\$table\s*=\s*|#\[Table\(\s*(?:name:\s*)?)['"]([\w.]+)['"]"#).unwrap();
    match table.captures(src) {
        Some(c) => {
            m.table = c[1].to_string();
            m.explicit_table = true;
        }
        None => m.table = plural(&snake(name)),
    }
    m.fillable = array_after(src, &Regex::new(r"(?:\$fillable\s*=\s*\[|#\[Fillable\(\s*\[)").unwrap()).unwrap_or_default();
    m.guarded = array_after(src, &Regex::new(r"(?:\$guarded\s*=\s*\[|#\[Guarded\(\s*\[)").unwrap());
    m.hidden = array_after(src, &Regex::new(r"(?:\$hidden\s*=\s*\[|#\[Hidden\(\s*\[)").unwrap()).unwrap_or_default();
    let casts_block = Regex::new(r"(?s)(?:function\s+casts\s*\(\s*\)[^{]*\{.*?return\s*\[|\$casts\s*=\s*\[)").unwrap();
    if let Some(mm) = casts_block.find(src) {
        let rest = &src[mm.end()..];
        let end = rest.find("];").unwrap_or(rest.len());
        let pair = Regex::new(r#"['"](\w+)['"]\s*=>\s*([^,\n]+)"#).unwrap();
        for c in pair.captures_iter(&rest[..end]) {
            let v = c[2].trim().trim_end_matches(',').trim();
            let v = v.strip_suffix("::class").map(basename).unwrap_or_else(|| v.trim_matches(|c| c == '\'' || c == '"').to_string());
            m.casts.push((c[1].to_string(), v));
        }
    }
    let uses = Regex::new(r"(?m)^\s{4}use\s+([\w\\,\s]+);").unwrap();
    for c in uses.captures_iter(src) {
        m.traits.extend(c[1].split(',').map(|s| basename(s.trim())).filter(|s| !s.is_empty()));
    }
    let method = Regex::new(r"(?m)^[ \t]*(?:#\[[^\n]*\]\s*)*(?:public|protected|private)?\s*(?:static\s+)?function\s+(\w+)\s*\(([^)]*)\)\s*(?::\s*\??([\w\\|]+))?").unwrap();
    let related_re = Regex::new(r"->(?:belongsTo|hasMany|hasOne|belongsToMany|morphMany|morphOne|morphToMany|morphedByMany|hasManyThrough|hasOneThrough)\(\s*([\w\\]+)::class").unwrap();
    let starts: Vec<usize> = method.find_iter(src).map(|x| x.start()).collect();
    for (i, c) in method.captures_iter(src).enumerate() {
        let whole = c.get(0).unwrap();
        let fname = c[1].to_string();
        let params = c[2].trim().to_string();
        let ret = c.get(3).map(|r| basename(r.as_str())).unwrap_or_default();
        let body_end = starts.get(i + 1).copied().unwrap_or(src.len());
        let body = &src[whole.end()..body_end];
        let line = line_of(src, c.get(1).unwrap().start());
        if let Some(kind) = RELATIONS.iter().find(|k| ret == **k) {
            let related = related_re.captures(body).map(|r| if &r[1] == "self" || &r[1] == "static" { name.to_string() } else { basename(&r[1]) });
            m.relations.push(Relation { name: fname, kind: kind.to_string(), related, line });
            continue;
        }
        let scope_attr = whole.as_str().contains("#[Scope]");
        let sig = |p: &str| {
            let rest: Vec<&str> = p.split(',').skip(1).map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
            rest.join(", ")
        };
        if let Some(s) = fname.strip_prefix("scope").filter(|s| s.chars().next().is_some_and(|c| c.is_uppercase())) {
            let n = format!("{}{}", s[..1].to_lowercase(), &s[1..]);
            m.scopes.push(Member { name: format!("{n}({})", sig(&params)), detail: "scope".into(), line });
        } else if scope_attr {
            m.scopes.push(Member { name: format!("{fname}({})", sig(&params)), detail: "#[Scope]".into(), line });
        } else if ret == "Attribute" {
            m.accessors.push(Member { name: snake(&fname), detail: "Attribute".into(), line });
        } else if let Some(a) = fname.strip_prefix("get").and_then(|s| s.strip_suffix("Attribute")).filter(|s| !s.is_empty()) {
            m.accessors.push(Member { name: snake(a), detail: format!("accessor{}", if ret.is_empty() { String::new() } else { format!(" · {ret}") }), line });
        }
    }
    m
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
                    cols.push(Column { name: n.to_string(), ty: ty.to_string(), nullable, migration: name.clone() });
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

pub fn parse_migrate_status(out: &str) -> HashMap<String, (Option<u32>, bool)> {
    let re = Regex::new(r"(?m)^\s*(\d{4}_\d{2}_\d{2}_\d{6}_\w+)\s*\.*\s*(?:\[(\d+)\]\s*)?(Ran|Pending)").unwrap();
    re.captures_iter(out).map(|c| (c[1].to_string(), (c.get(2).and_then(|b| b.as_str().parse().ok()), &c[3] == "Ran"))).collect()
}

pub fn find_models(root: &Path) -> Vec<ModelInfo> {
    let class_re = Regex::new(r"(?m)^(?:final\s+|abstract\s+)*class\s+(\w+)\s+extends\s+([\w\\]+)").unwrap();
    let ns_re = Regex::new(r"(?m)^namespace\s+([\w\\]+);").unwrap();
    let mut found: Vec<(String, String, String, PathBuf, String)> = Vec::new();
    for e in ignore::WalkBuilder::new(root.join("app")).build().flatten() {
        let p = e.path();
        if !p.extension().is_some_and(|x| x == "php") {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(p) else { continue };
        if src.contains("abstract class") {
            continue;
        }
        if let Some(c) = class_re.captures(&src) {
            let ns = ns_re.captures(&src).map(|n| n[1].to_string()).unwrap_or_default();
            found.push((c[1].to_string(), basename(&c[2]), ns, p.to_path_buf(), src));
        }
    }
    let mut model_names: std::collections::HashSet<String> = ["Model", "Authenticatable", "Pivot", "MorphPivot", "User"].iter().map(|s| s.to_string()).collect();
    let mut models = Vec::new();
    let mut changed = true;
    let mut taken = vec![false; found.len()];
    while changed {
        changed = false;
        for (i, (name, parent, ns, path, src)) in found.iter().enumerate() {
            if taken[i] || !model_names.contains(parent) || (name == "User" && parent == "User") {
                continue;
            }
            taken[i] = true;
            changed = true;
            model_names.insert(name.clone());
            let mut info = parse_model(src, name);
            info.fqn = if ns.is_empty() { name.clone() } else { format!("{ns}\\{name}") };
            info.path = path.clone();
            info.parent = parent.clone();
            models.push(info);
        }
    }
    models.sort_by(|a, b| a.name.cmp(&b.name));
    models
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

fn auto_cast(col: &str) -> Option<&'static str> {
    match col {
        "created_at" | "updated_at" | "deleted_at" => Some("datetime"),
        _ => None,
    }
}

fn wants_cast(ty: &str) -> bool {
    let t = ty.split('(').next().unwrap_or(ty);
    matches!(t, "timestamp" | "timestamp tz" | "date" | "date time" | "datetime" | "date time tz" | "json" | "jsonb" | "boolean")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sel {
    Model(usize),
    Migrations,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Header(&'static str),
    Model(usize),
    Migrations,
}

pub struct ModelsView {
    root: PathBuf,
    models: Vec<ModelInfo>,
    tables: HashMap<String, Vec<Column>>,
    migrations: Vec<Migration>,
    status_error: Option<String>,
    status_loading: bool,
    rows: Vec<Row>,
    filter: Entity<Editor>,
    selected: Option<Sel>,
    loading: bool,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
    _status_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for ModelsView {}

impl Focusable for ModelsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl ModelsView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter models", cx));
        let subs = vec![cx.subscribe_in(&filter, window, |this, _, ev: &EditorEvent, _, cx| match ev {
            EditorEvent::Edited => this.refilter(cx),
            EditorEvent::Up => this.move_sel(-1, cx),
            EditorEvent::Down => this.move_sel(1, cx),
            EditorEvent::Submit => {
                if let Some(Sel::Model(i)) = this.selected {
                    this.open_model(i, 0, cx);
                }
            }
            _ => {}
        })];
        let mut v = Self {
            root,
            models: Vec::new(),
            tables: HashMap::new(),
            migrations: Vec::new(),
            status_error: None,
            status_loading: false,
            rows: Vec::new(),
            filter,
            selected: None,
            loading: false,
            scroll: UniformListScrollHandle::new(),
            _task: None,
            _status_task: None,
            _subs: subs,
        };
        v.reload(cx);
        v
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let root = self.root.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let (models, tables, migrations) = cx
                .background_executor()
                .spawn(async move {
                    let models = find_models(&root);
                    let files = read_migrations(&root);
                    let pairs: Vec<(String, String)> = files.iter().map(|(n, _, s)| (n.clone(), s.clone())).collect();
                    let tables = parse_migrations(&pairs);
                    let migrations: Vec<Migration> = files.into_iter().map(|(name, path, _)| Migration { name, path, batch: None, ran: None }).collect();
                    (models, tables, migrations)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                let prev = v.selected.and_then(|s| if let Sel::Model(i) = s { v.models.get(i).map(|m| m.fqn.clone()) } else { None });
                v.models = models;
                v.tables = tables;
                let old: HashMap<String, (Option<u32>, Option<bool>)> = v.migrations.iter().map(|m| (m.name.clone(), (m.batch, m.ran))).collect();
                v.migrations = migrations;
                for m in &mut v.migrations {
                    if let Some((b, r)) = old.get(&m.name) {
                        m.batch = *b;
                        m.ran = *r;
                    }
                }
                v.selected = match prev {
                    Some(fqn) => v.models.iter().position(|m| m.fqn == fqn).map(Sel::Model),
                    None => v.selected.filter(|s| *s == Sel::Migrations).or(if v.models.is_empty() { None } else { Some(Sel::Model(0)) }),
                };
                v.refilter(cx);
            });
        }));
        self.load_status(cx);
        cx.notify();
    }

    fn load_status(&mut self, cx: &mut Context<Self>) {
        self.status_loading = true;
        let root = self.root.clone();
        self._status_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
                    let out = Command::new(shell)
                        .arg("-lc")
                        .arg("php artisan migrate:status --no-ansi --no-interaction")
                        .current_dir(&root)
                        .stdin(Stdio::null())
                        .output();
                    match out {
                        Ok(o) => {
                            let text = String::from_utf8_lossy(&o.stdout).into_owned();
                            let parsed = parse_migrate_status(&text);
                            if o.status.success() && !parsed.is_empty() {
                                Ok(parsed)
                            } else if o.status.success() && text.contains("Migration table not found") {
                                Ok(HashMap::new())
                            } else {
                                let err = String::from_utf8_lossy(&o.stderr).into_owned() + &text;
                                let line = err
                                    .lines()
                                    .map(str::trim)
                                    .find(|l| l.contains("SQLSTATE"))
                                    .or_else(|| err.lines().map(str::trim).find(|l| l.contains("ERROR") || (l.contains("Exception") && l.contains(' '))))
                                    .or_else(|| err.lines().map(str::trim).find(|l| !l.is_empty()))
                                    .unwrap_or("migrate:status failed")
                                    .to_string();
                                Err(line)
                            }
                        }
                        Err(e) => Err(e.to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.status_loading = false;
                match res {
                    Ok(map) => {
                        v.status_error = None;
                        for m in &mut v.migrations {
                            match map.get(&m.name) {
                                Some((b, ran)) => {
                                    m.batch = *b;
                                    m.ran = Some(*ran);
                                }
                                None => {
                                    m.batch = None;
                                    m.ran = Some(false);
                                }
                            }
                        }
                    }
                    Err(e) => v.status_error = Some(e),
                }
                cx.notify();
            });
        }));
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let mut rows = vec![Row::Header("Models")];
        for (i, m) in self.models.iter().enumerate() {
            if q.is_empty() || m.name.to_lowercase().contains(&q) || m.table.contains(&q) {
                rows.push(Row::Model(i));
            }
        }
        rows.push(Row::Header("Database"));
        rows.push(Row::Migrations);
        self.rows = rows;
        cx.notify();
    }

    fn move_sel(&mut self, d: isize, cx: &mut Context<Self>) {
        let sels: Vec<(usize, Sel)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(ri, r)| match r {
                Row::Model(i) => Some((ri, Sel::Model(*i))),
                Row::Migrations => Some((ri, Sel::Migrations)),
                Row::Header(_) => None,
            })
            .collect();
        if sels.is_empty() {
            return;
        }
        let pos = self.selected.and_then(|s| sels.iter().position(|(_, x)| *x == s)).map(|p| p as isize).unwrap_or(-1);
        let next = (pos + d).clamp(0, sels.len() as isize - 1) as usize;
        self.selected = Some(sels[next].1);
        self.scroll.scroll_to_item(sels[next].0, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string())
    }

    fn open_path(&self, p: &Path, line: usize, cx: &mut Context<Self>) {
        cx.emit(ToolEvent::OpenAction { action: "Closure".into(), path: Some(format!("{}:{}", self.rel(p), line + 1)) });
    }

    fn open_model(&self, i: usize, line: usize, cx: &mut Context<Self>) {
        if let Some(m) = self.models.get(i) {
            self.open_path(&m.path, line, cx);
        }
    }

    fn select_model_named(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.models.iter().position(|m| m.name == name) {
            self.selected = Some(Sel::Model(i));
            if let Some(ri) = self.rows.iter().position(|r| *r == Row::Model(i)) {
                self.scroll.scroll_to_item(ri, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn pending_count(&self) -> Option<usize> {
        if self.migrations.iter().any(|m| m.ran.is_none()) {
            None
        } else {
            Some(self.migrations.iter().filter(|m| m.ran == Some(false)).count())
        }
    }

    fn creating_migration(&self, table: &str) -> Option<&Migration> {
        let re = Regex::new(&format!(r#"Schema::create\(\s*['"]{}['"]"#, regex::escape(table))).ok()?;
        self.migrations.iter().find(|m| std::fs::read_to_string(&m.path).map(|s| re.is_match(&s)).unwrap_or(false))
    }

    fn section(t: &Theme, title: &str, sub: Option<String>) -> gpui::Div {
        div()
            .flex()
            .items_baseline()
            .gap(px(8.))
            .pt(px(10.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).child(title.to_string()))
            .when_some(sub, |d, s| d.child(div().text_size(px(11.5)).text_color(t.tx3).child(s)))
    }

    fn model_detail(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(m) = self.models.get(i).cloned() else { return div().into_any_element() };
        let cols = self.tables.get(&m.table).cloned();
        let cast_of = |c: &str| m.casts.iter().find(|(k, _)| k == c).map(|(_, v)| v.clone());
        let fillable = |c: &str| {
            if !m.fillable.is_empty() {
                m.fillable.iter().any(|f| f == c)
            } else if let Some(g) = &m.guarded {
                !g.iter().any(|x| x == c || x == "*")
            } else {
                false
            }
        };
        let mut warnings: Vec<(String, String)> = Vec::new();
        let mut table = div().flex().flex_col().rounded(px(7.)).border_1().border_color(t.line).overflow_hidden();
        let hcell = |s: &'static str, w: f32| div().w(relative(w)).flex_none().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(s);
        table = table.child(
            div()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(12.))
                .bg(t.bg2)
                .border_b_1()
                .border_color(t.line)
                .child(hcell("COLUMN", 0.28))
                .child(hcell("TYPE", 0.22))
                .child(hcell("NULL", 0.1))
                .child(hcell("CAST", 0.26))
                .child(hcell("FILLABLE", 0.14)),
        );
        if let Some(cols) = &cols {
            for (ci, c) in cols.iter().enumerate() {
                let cast = cast_of(&c.name).or_else(|| auto_cast(&c.name).map(|s| s.to_string()));
                let missing_cast = cast.is_none() && wants_cast(&c.ty);
                if missing_cast {
                    warnings.push((c.name.clone(), format!("column is {} but has no cast", c.ty)));
                }
                let hidden = m.hidden.contains(&c.name);
                let cell = |w: f32| div().w(relative(w)).flex_none().overflow_hidden().whitespace_nowrap().font_family(MONO_FONT).text_size(px(12.));
                table = table.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(28.))
                        .px(px(12.))
                        .when(ci + 1 < cols.len(), |d| d.border_b_1().border_color(t.line.opacity(0.6)))
                        .child(
                            cell(0.28)
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_color(if missing_cast { t.warn } else { t.tx })
                                .child(c.name.clone())
                                .when(missing_cast, |d| d.child("⚠"))
                                .when(hidden, |d| d.child(div().text_size(px(10.5)).text_color(t.tx3).child("hidden"))),
                        )
                        .child(cell(0.22).text_color(t.ty).child(c.ty.clone()))
                        .child(cell(0.1).text_color(if c.nullable { t.tx2 } else { t.tx3 }).child(if c.nullable { "yes" } else { "—" }))
                        .child(cell(0.26).text_color(if cast.is_some() { t.pu } else { t.tx3 }).child(cast.unwrap_or_else(|| if missing_cast { "not cast".into() } else { "—".into() })))
                        .child(cell(0.14).text_color(if fillable(&c.name) { t.ok } else { t.tx3 }).child(if fillable(&c.name) { "✓" } else { "—" })),
                );
            }
            for f in &m.fillable {
                if !cols.iter().any(|c| &c.name == f) {
                    warnings.push((f.clone(), "is fillable but no migration creates this column".into()));
                }
            }
            for (k, _) in &m.casts {
                if !cols.iter().any(|c| &c.name == k) && !m.accessors.iter().any(|a| &a.name == k) {
                    warnings.push((k.clone(), "has a cast but no migration creates this column".into()));
                }
            }
        } else {
            table = table.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(t.warn)
                    .child(format!("No migration creates table `{}`.{}", m.table, if m.explicit_table { "" } else { " (table name guessed from the class name)" })),
            );
        }
        let created = self.creating_migration(&m.table).map(|mg| (mg.name.clone(), mg.path.clone()));
        let mut rels = div().flex().flex_col().gap(px(2.));
        for r in &m.relations {
            let line = r.line;
            let related = r.related.clone();
            let known = related.as_ref().is_some_and(|n| self.models.iter().any(|x| &x.name == n));
            rels = rels.child(
                div()
                    .id(eid("rel", &r.name))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg3))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_model(i, line, cx)))
                    .child(sym_badge("M", t.fn_))
                    .child(div().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx).child(format!("{}()", r.name)))
                    .child(div().text_size(px(11.5)).text_color(t.tx3).child(r.kind.clone()))
                    .child(div().flex_1())
                    .when_some(related, |d, n| {
                        let n2 = n.clone();
                        d.child(
                            div()
                                .id(eid("relto", &r.name))
                                .px(px(6.))
                                .rounded(px(4.))
                                .font_family(MONO_FONT)
                                .text_size(px(12.))
                                .text_color(if known { t.ty } else { t.tx2 })
                                .when(known, |d| d.hover(|s| s.bg(t.bg4)))
                                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.select_model_named(&n2, cx);
                                }))
                                .child(n),
                        )
                    }),
            );
        }
        let member_row = |id: gpui::ElementId, letter: &'static str, color: Hsla, name: String, detail: String, line: usize, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(t.bg3))
                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_model(i, line, cx)))
                .child(sym_badge(letter, color))
                .child(div().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx).child(name))
                .child(div().text_size(px(11.5)).text_color(t.tx3).child(detail))
        };
        let mut members = div().flex().flex_col().gap(px(2.));
        for s in &m.scopes {
            members = members.child(member_row(eid("scope", &s.name), "S", t.pu, s.name.clone(), s.detail.clone(), s.line, cx));
        }
        for a in &m.accessors {
            members = members.child(member_row(eid("acc", &a.name), "A", t.va, a.name.clone(), a.detail.clone(), a.line, cx));
        }
        let traits: Vec<String> = m.traits.iter().filter(|t| !t.is_empty()).cloned().collect();
        let path = m.path.clone();
        div()
            .id("model-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(18.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(sym_badge("C", t.ty))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(m.name.clone()))
                    .child(div().text_size(px(12.)).text_color(t.tx3).child(format!("extends {}", m.parent)))
                    .child(div().flex_1())
                    .child(button("m-open", "Open class", ButtonKind::Primary, true, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_path(&path, 0, cx))))
                    .when_some(created.clone(), |d, (_, p)| {
                        d.child(button("m-mig", "Open migration", ButtonKind::Default, true, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_path(&p, 0, cx))))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(div().font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx2).child(m.fqn.clone()))
                    .child(chip(format!("table {}", m.table), Tone::Info, cx))
                    .children(traits.into_iter().map(|tr| chip(tr, Tone::Neutral, cx))),
            )
            .child(Self::section(
                &t,
                "Columns",
                Some(match &created {
                    Some((n, _)) => format!("from migrations ({n}…) · casts and fillable from the class"),
                    None => "from migrations · casts and fillable from the class".into(),
                }),
            ))
            .child(table)
            .when(!warnings.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(t.warnw)
                        .children(warnings.into_iter().map(|(c, w)| {
                            div()
                                .flex()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .child(div().text_color(t.warn).child("⚠"))
                                .child(div().font_family(MONO_FONT).text_color(t.tx).child(c))
                                .child(div().text_color(t.tx2).child(w))
                        })),
                )
            })
            .child(Self::section(&t, "Relations", Some(m.relations.len().to_string())))
            .child(if m.relations.is_empty() { div().text_size(px(12.)).text_color(t.tx3).child("No relation methods with a return type found.") } else { rels })
            .child(Self::section(&t, "Scopes & accessors", Some((m.scopes.len() + m.accessors.len()).to_string())))
            .child(if m.scopes.is_empty() && m.accessors.is_empty() { div().text_size(px(12.)).text_color(t.tx3).child("None.") } else { members })
            .into_any_element()
    }

    fn migrations_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let pending = self.pending_count();
        let mut list = div().flex().flex_col().rounded(px(7.)).border_1().border_color(t.line).overflow_hidden();
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(28.))
                .px(px(12.))
                .bg(t.bg2)
                .border_b_1()
                .border_color(t.line)
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.tx3)
                .child(div().flex_1().child("MIGRATION"))
                .child(div().w(px(50.)).child("BATCH"))
                .child(div().w(px(80.)).child("STATUS"))
                .child(div().w(px(80.))),
        );
        let n = self.migrations.len();
        for (mi, m) in self.migrations.iter().enumerate().rev() {
            let path = m.path.clone();
            let rel = self.rel(&m.path);
            let (label, color) = match m.ran {
                Some(true) => ("Ran", t.ok),
                Some(false) => ("Pending", t.warn),
                None => ("unknown", t.tx3),
            };
            let is_pending = m.ran == Some(false);
            list = list.child(
                div()
                    .id(("mig", mi))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(30.))
                    .px(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg3))
                    .when(mi > 0 || n == 1, |d| d.border_b_1().border_color(t.line.opacity(0.5)))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_path(&path, 0, cx)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx).child(m.name.clone()))
                    .child(div().w(px(50.)).font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx2).child(m.batch.map(|b| b.to_string()).unwrap_or_else(|| "—".into())))
                    .child(div().w(px(80.)).flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(color).child(div().size(px(6.)).rounded_full().bg(color)).child(label))
                    .child(div().w(px(80.)).flex().justify_end().when(is_pending, |d| {
                        d.child(button(("mig-run", mi), "Run this", ButtonKind::Default, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ToolEvent::Run(format!("php artisan migrate --path={}", crate::laravel::shell_quote(&rel))));
                        })))
                    })),
            );
        }
        div()
            .id("migrations-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(18.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon_sized("db", 18., t.ac))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Migrations"))
                    .when_some(pending, |d, p| d.child(chip(if p == 0 { "up to date".to_string() } else { format!("{p} pending") }, if p == 0 { Tone::Ok } else { Tone::Warn }, cx)))
                    .child(div().flex_1())
                    .child(icon_button("mig-refresh", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reload(cx))))
                    .child(button("mig-rollback", "Rollback last batch", ButtonKind::Default, true, cx).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        cx.emit(ToolEvent::Run("php artisan migrate:rollback".into()))
                    })))
                    .child(
                        button("mig-run-all", if pending.is_some_and(|p| p > 0) { "Run pending" } else { "php artisan migrate" }, ButtonKind::Primary, true, cx)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ToolEvent::Run("php artisan migrate".into())))),
                    ),
            )
            .child(div().text_size(px(12.)).text_color(t.tx3).child("Commands run in the terminal, so artisan's own production confirmation still applies."))
            .when(self.status_loading, |d| d.child(div().text_size(px(12.)).text_color(t.tx3).child("Reading migrate:status…")))
            .when_some(self.status_error.clone(), |d, e| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(t.warnw)
                        .child(div().text_size(px(12.)).text_color(t.warn).child("Could not read migration status from the database"))
                        .child(div().font_family(MONO_FONT).text_size(px(11.5)).text_color(t.tx2).child(e)),
                )
            })
            .child(list)
            .into_any_element()
    }
}

fn eid(prefix: &str, name: &str) -> gpui::ElementId {
    gpui::ElementId::Name(format!("{prefix}-{name}").into())
}

impl Render for ModelsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let rows = self.rows.clone();
        let names: std::sync::Arc<Vec<(String, String, bool)>> = std::sync::Arc::new(self.models.iter().map(|m| (m.name.clone(), m.table.clone(), self.tables.contains_key(&m.table))).collect());
        let selected = self.selected;
        let pending = self.pending_count();
        let count = self.models.len();
        let list = uniform_list(
            "models",
            rows.len(),
            cx.processor(move |_v, range: std::ops::Range<usize>, _window, cx| {
                let t = cx.theme().clone();
                range
                    .map(|ri| match rows[ri] {
                        Row::Header(h) => div()
                            .id(("mh", ri))
                            .w_full()
                            .flex()
                            .items_end()
                            .gap(px(6.))
                            .h(px(28.))
                            .px(px(14.))
                            .pb(px(5.))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.tx3)
                            .child(h.to_uppercase())
                            .when(h == "Models", |d| d.child(count.to_string())),
                        Row::Model(i) => {
                            let on = selected == Some(Sel::Model(i));
                            let (name, table, has_table) = &names[i];
                            div()
                                .id(("mr", ri))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(28.))
                                .mx(px(6.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .when(on, |d| d.bg(t.acw))
                                .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                                .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                                    v.selected = Some(Sel::Model(i));
                                    window.focus(&v.filter.focus_handle(cx), cx);
                                    if ev.click_count() >= 2 {
                                        v.open_model(i, 0, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(sym_badge("C", t.ty))
                                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.5)).text_color(if on { t.tx } else { t.tx2 }).child(name.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(MONO_FONT)
                                        .text_size(px(10.5))
                                        .text_color(if *has_table { t.tx3 } else { t.warn })
                                        .child(if *has_table { table.clone() } else { "no table".into() }),
                                )
                        }
                        Row::Migrations => {
                            let on = selected == Some(Sel::Migrations);
                            div()
                                .id(("mr", ri))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(28.))
                                .mx(px(6.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .when(on, |d| d.bg(t.acw))
                                .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                                .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                                    v.selected = Some(Sel::Migrations);
                                    cx.notify();
                                }))
                                .child(icon_sized("db", 14., t.tx3))
                                .child(div().flex_1().text_size(px(12.5)).text_color(if on { t.tx } else { t.tx2 }).child("Migrations"))
                                .when_some(pending.filter(|p| *p > 0), |d, p| d.child(div().text_size(px(10.5)).text_color(t.warn).child(format!("{p} pending"))))
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        let detail = match self.selected {
            Some(Sel::Model(i)) => self.model_detail(i, cx),
            Some(Sel::Migrations) => self.migrations_detail(cx),
            None => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(t.tx3)
                .child(if self.loading { "Scanning models and migrations…" } else { "No Eloquent models found in app/" })
                .into_any_element(),
        };
        div()
            .flex()
            .size_full()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(260.))
                    .h_full()
                    .border_r_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .h(px(44.))
                            .px(px(12.))
                            .border_b_1()
                            .border_color(t.line)
                            .child(icon_sized("layers", 15., t.ac))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Eloquent"))
                            .child(div().flex_1())
                            .child(icon_button("models-refresh", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reload(cx)))),
                    )
                    .child(
                        div().flex_none().p(px(8.)).child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(t.bg)
                                .border_1()
                                .border_color(t.line2)
                                .child(icon_sized("search", 13., t.tx3))
                                .child(div().flex_1().min_w_0().child(self.filter.clone())),
                        ),
                    )
                    .child(div().flex().flex_col().flex_1().min_h_0().pb(px(6.)).child(list)),
            )
            .child(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_model_source() {
        let src = r#"<?php
namespace App\Models;
#[Fillable(['parent_id', 'name'])]
class Category extends Model
{
    use BelongsToStore, SoftDeletes;
    use HasFactory;

    protected $hidden = ['secret'];

    protected function casts(): array
    {
        return [
            'status' => OrderStatus::class,
            'paid_at' => 'immutable_datetime',
        ];
    }

    public function parent(): BelongsTo
    {
        return $this->belongsTo(self::class);
    }

    public function products(): BelongsToMany
    {
        return $this->belongsToMany(Product::class);
    }

    #[Scope]
    protected function ordered(Builder $query, int $limit = 5): void
    {
    }

    public function scopePaid($query) {}

    protected function fullName(): Attribute {}
}
"#;
        let m = parse_model(src, "Category");
        assert_eq!(m.table, "categories");
        assert_eq!(m.fillable, vec!["parent_id", "name"]);
        assert_eq!(m.hidden, vec!["secret"]);
        assert_eq!(m.casts, vec![("status".to_string(), "OrderStatus".to_string()), ("paid_at".to_string(), "immutable_datetime".to_string())]);
        assert_eq!(m.traits, vec!["BelongsToStore", "SoftDeletes", "HasFactory"]);
        assert_eq!(m.relations.len(), 2);
        assert_eq!(m.relations[0].related.as_deref(), Some("Category"));
        assert_eq!(m.relations[1].kind, "BelongsToMany");
        assert_eq!(m.relations[1].related.as_deref(), Some("Product"));
        let scopes: Vec<&str> = m.scopes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(scopes, vec!["ordered(int $limit = 5)", "paid()"]);
        assert_eq!(m.accessors[0].name, "full_name");
    }

    #[test]
    fn parses_migrations_in_order() {
        let a = r#"Schema::create('orders', function (Blueprint $table) {
            $table->id();
            $table->string('number', 40)->unique();
            $table->foreignId('customer_id')->nullable()->constrained();
            $table->timestamp('paid_at')->nullable();
            $table->timestamps();
            $table->index(['customer_id']);
        });
        Schema::create('order_items', function (Blueprint $table) {
            $table->id();
            $table->morphs('owner');
        });"#;
        let b = r#"Schema::table('orders', function (Blueprint $table) {
            $table->dropColumn('number');
            $table->jsonb('meta')
                ->nullable();
        });
        public function down() { Schema::dropIfExists('orders'); }"#;
        let t = parse_migrations(&[("a".into(), a.into()), ("b".into(), b.into())]);
        let names: Vec<&str> = t["orders"].iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["id", "customer_id", "paid_at", "created_at", "updated_at", "meta"]);
        assert!(t["orders"][1].nullable);
        assert_eq!(t["orders"][5].ty, "jsonb");
        assert!(t["orders"][5].nullable);
        let items: Vec<&str> = t["order_items"].iter().map(|c| c.name.as_str()).collect();
        assert_eq!(items, vec!["id", "owner_type", "owner_id"]);
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural(&snake("OrderItem")), "order_items");
        assert_eq!(plural("address"), "addresses");
        assert_eq!(plural("store_seo_settings"), "store_seo_settings");
        assert_eq!(plural("status"), "statuses");
    }

    #[test]
    fn parses_status() {
        let out = "  Migration name .......... Batch / Status\n  0001_01_01_000000_create_users_table ........ [1] Ran\n  2026_12_09_200000_create_newsletter_tables ..... Pending\n";
        let s = parse_migrate_status(out);
        assert_eq!(s["0001_01_01_000000_create_users_table"], (Some(1), true));
        assert_eq!(s["2026_12_09_200000_create_newsletter_tables"], (None, false));
    }
}
