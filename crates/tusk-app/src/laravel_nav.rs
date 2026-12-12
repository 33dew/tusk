use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    View,
    Component,
    Config,
    Trans,
    Route,
    Env,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf, usize),
    Route(String),
}

fn is_chain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-' | '>' | '@' | '\\' | '(' | ')')
}

pub fn call_at(text: &str, offset: usize) -> Option<(Kind, String)> {
    arg_at(text, offset).map(|(k, r)| (k, text[r].to_string()))
}

pub fn arg_at(text: &str, offset: usize) -> Option<(Kind, std::ops::Range<usize>)> {
    let offset = offset.min(text.len());
    let ls = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let le = text[offset..].find('\n').map(|i| offset + i).unwrap_or(text.len());
    let line = &text[ls..le];
    let col = offset - ls;

    if let Some(tag) = line[..col].rfind("<x-") {
        let name_end = line[tag + 3..].find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))).map(|i| tag + 3 + i).unwrap_or(line.len());
        if col > tag && col <= name_end {
            let name = &line[tag + 3..name_end];
            if !name.is_empty() || col == tag + 3 {
                return Some((Kind::Component, ls + tag + 3..ls + name_end));
            }
        }
    }

    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let q = bytes[i];
        if q != b'\'' && q != b'"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < bytes.len() && bytes[j] != q {
            if bytes[j] == b'\\' {
                j += 1;
            }
            j += 1;
        }
        let close = j.min(bytes.len());
        if col > i && col <= close {
            let before = line[..i].trim_end();
            let kind = if let Some(b) = before.strip_suffix('(') {
                let b = b.trim_end();
                let start = b.char_indices().rev().take_while(|(_, c)| is_chain(*c)).last().map(|(k, _)| k).unwrap_or(b.len());
                classify(&b[start..])?
            } else {
                let b = before.strip_suffix(':')?;
                let w = b.trim_end().rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
                match w {
                    "view" | "markdown" | "html" | "text" => Kind::View,
                    _ => return None,
                }
            };
            return Some((kind, ls + i + 1..ls + close));
        }
        i = close + 1;
    }
    None
}

fn classify(chain: &str) -> Option<Kind> {
    let last = chain.rsplit(['>', ':']).next().unwrap_or(chain);
    let lower = chain.to_ascii_lowercase();
    let recv = &lower[..lower.len() - last.len()];
    Some(match last {
        "view" | "@include" | "@includeIf" | "@extends" | "@component" | "@each" | "@includeFirst" | "@livewire" => Kind::View,
        "make" if recv.ends_with("view::") => Kind::View,
        "render" if lower.contains("inertia") => Kind::View,
        "config" => Kind::Config,
        "get" | "string" | "integer" | "float" | "boolean" | "array" if recv.ends_with("config::") || recv.ends_with("config()->") => Kind::Config,
        "__" | "trans" | "trans_choice" | "@lang" | "@choice" => Kind::Trans,
        "get" if recv.ends_with("lang::") => Kind::Trans,
        "route" | "to_route" | "signedRoute" | "temporarySignedRoute" => Kind::Route,
        "routeIs" | "named" | "is" if lower.contains("route") => Kind::Route,
        "env" => Kind::Env,
        _ => return None,
    })
}

fn studly(s: &str) -> String {
    s.split(['-', '_'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

pub fn key_line(src: &str, keys: &[&str]) -> Option<usize> {
    let lines: Vec<&str> = src.lines().collect();
    let mut from = 0;
    let mut found = None;
    for k in keys {
        let pats = [format!("'{k}'"), format!("\"{k}\"")];
        let hit = (from..lines.len()).find(|&i| {
            let t = lines[i].trim_start();
            pats.iter().any(|p| t.starts_with(p.as_str()) && t[p.len()..].trim_start().starts_with("=>"))
        })?;
        found = Some(hit);
        from = hit + 1;
    }
    found
}

fn first_existing(cands: Vec<PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.is_file())
}

fn lang_dir(root: &Path) -> Option<PathBuf> {
    [root.join("lang"), root.join("resources/lang")].into_iter().find(|p| p.is_dir())
}

fn locale(root: &Path, dir: &Path) -> Option<String> {
    let cfg = std::fs::read_to_string(root.join("config/app.php")).ok();
    let from_cfg = cfg.and_then(|c| {
        let i = c.find("'locale'")?;
        let rest = &c[i..];
        let q = rest.find(['\'', '"']).map(|p| p + 8)?;
        let rest = &rest[q..];
        let start = rest.find(['\'', '"'])? + 1;
        let end = rest[start..].find(['\'', '"'])? + start;
        Some(rest[start..end].to_string())
    });
    if let Some(l) = from_cfg.filter(|l| dir.join(l).is_dir() || dir.join(format!("{l}.json")).is_file()) {
        return Some(l);
    }
    if dir.join("en").is_dir() {
        return Some("en".into());
    }
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).min()
}

pub fn resolve(root: &Path, kind: &Kind, value: &str) -> Option<Target> {
    match kind {
        Kind::Route => Some(Target::Route(value.to_string())),
        Kind::View => {
            if value.contains("::") {
                return None;
            }
            let rel = value.replace('.', "/");
            first_existing(vec![root.join(format!("resources/views/{rel}.blade.php")), root.join(format!("resources/views/{rel}.php")), root.join(format!("resources/js/Pages/{value}.vue")), root.join(format!("resources/js/Pages/{value}.tsx"))])
                .map(|p| Target::File(p, 0))
        }
        Kind::Component => {
            if value.contains("::") {
                return None;
            }
            let rel = value.replace('.', "/");
            let class_rel: Vec<String> = value.split('.').map(studly).collect();
            first_existing(vec![
                root.join(format!("resources/views/components/{rel}.blade.php")),
                root.join(format!("resources/views/components/{rel}/index.blade.php")),
                root.join(format!("app/View/Components/{}.php", class_rel.join("/"))),
            ])
            .map(|p| Target::File(p, 0))
        }
        Kind::Config => {
            let mut parts = value.split('.');
            let file = parts.next()?;
            let path = first_existing(vec![root.join(format!("config/{file}.php")), root.join(format!("vendor/laravel/framework/config/{file}.php"))])?;
            let keys: Vec<&str> = parts.collect();
            let line = std::fs::read_to_string(&path).ok().and_then(|s| key_line(&s, &keys)).unwrap_or(0);
            Some(Target::File(path, line))
        }
        Kind::Trans => {
            let dir = lang_dir(root)?;
            let loc = locale(root, &dir)?;
            let json = dir.join(format!("{loc}.json"));
            let looks_like_key = value.contains('.') && !value.contains(' ');
            let group = value.split('.').next().unwrap_or("");
            let has_group = dir.join(&loc).join(format!("{group}.php")).is_file() || root.join(format!("vendor/laravel/framework/src/Illuminate/Translation/lang/en/{group}.php")).is_file();
            if !looks_like_key || !has_group {
                if json.is_file() {
                    let src = std::fs::read_to_string(&json).ok()?;
                    let needle = format!("\"{}\"", value.replace('"', "\\\""));
                    let line = src.lines().position(|l| l.trim_start().starts_with(&needle)).unwrap_or(0);
                    return Some(Target::File(json, line));
                }
                if !looks_like_key {
                    return None;
                }
            }
            let mut parts = value.split('.');
            let file = parts.next()?;
            let path = first_existing(vec![dir.join(&loc).join(format!("{file}.php")), dir.join("en").join(format!("{file}.php")), root.join(format!("vendor/laravel/framework/src/Illuminate/Translation/lang/en/{file}.php"))])?;
            let keys: Vec<&str> = parts.collect();
            let line = std::fs::read_to_string(&path).ok().and_then(|s| key_line(&s, &keys)).unwrap_or(0);
            Some(Target::File(path, line))
        }
        Kind::Env => {
            for f in [".env", ".env.example"] {
                let p = root.join(f);
                if let Ok(src) = std::fs::read_to_string(&p)
                    && let Some(line) = src.lines().position(|l| l.trim_start().strip_prefix(value).is_some_and(|r| r.trim_start().starts_with('=')))
                {
                    return Some(Target::File(p, line));
                }
            }
            None
        }
    }
}

pub fn project_root(path: &Path) -> Option<PathBuf> {
    path.ancestors().skip(1).find(|d| d.join("artisan").is_file() || d.join("composer.json").is_file()).map(Path::to_path_buf)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

pub fn array_keys(src: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut depth_at: Vec<i32> = Vec::new();
    let mut depth = 0i32;
    let mut started = false;
    for (n, line) in src.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
            continue;
        }
        if !started {
            if t.starts_with("return") {
                started = true;
                depth += t.matches('[').count() as i32 - t.matches(']').count() as i32;
            }
            continue;
        }
        let key = t.strip_prefix('\'').and_then(|r| r.split_once('\'')).or_else(|| t.strip_prefix('"').and_then(|r| r.split_once('"')));
        if let Some((k, rest)) = key
            && let Some(val) = rest.trim_start().strip_prefix("=>")
        {
            let full = if stack.is_empty() { k.to_string() } else { format!("{}.{}", stack.join("."), k) };
            out.push((full, n));
            let v = val.trim();
            if v.starts_with('[') && !v.contains(']') {
                stack.push(k.to_string());
                depth += 1;
                depth_at.push(depth);
                continue;
            }
        }
        depth += t.matches('[').count() as i32 - t.matches(']').count() as i32;
        while depth_at.last().is_some_and(|d| depth < *d) {
            depth_at.pop();
            stack.pop();
        }
    }
    out
}

fn rel_dotted(base: &Path, p: &Path, ext: &str) -> Option<String> {
    let r = p.strip_prefix(base).ok()?.to_string_lossy().to_string();
    let r = r.strip_suffix(ext)?;
    Some(r.replace('/', "."))
}

fn kebab(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn candidates(root: &Path, kind: &Kind) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    match kind {
        Kind::View | Kind::Component => {
            let base = if *kind == Kind::View { root.join("resources/views") } else { root.join("resources/views/components") };
            let mut files = Vec::new();
            walk(&base, &mut files);
            for f in files {
                if let Some(n) = rel_dotted(&base, &f, ".blade.php") {
                    let n = n.strip_suffix(".index").map(str::to_string).unwrap_or(n);
                    out.push((n, f.strip_prefix(root).unwrap_or(&f).to_string_lossy().to_string()));
                }
            }
            if *kind == Kind::Component {
                let cb = root.join("app/View/Components");
                let mut files = Vec::new();
                walk(&cb, &mut files);
                for f in files {
                    if let Some(n) = rel_dotted(&cb, &f, ".php") {
                        let n = n.split('.').map(kebab).collect::<Vec<_>>().join(".");
                        if !out.iter().any(|(x, _)| *x == n) {
                            out.push((n, f.strip_prefix(root).unwrap_or(&f).to_string_lossy().to_string()));
                        }
                    }
                }
            }
        }
        Kind::Config => {
            let mut files = Vec::new();
            walk(&root.join("config"), &mut files);
            for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "php")) {
                let Some(stem) = f.file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
                let label = format!("config/{stem}.php");
                out.push((stem.clone(), label.clone()));
                if let Ok(src) = std::fs::read_to_string(f) {
                    out.extend(array_keys(&src).into_iter().map(|(k, _)| (format!("{stem}.{k}"), label.clone())));
                }
            }
        }
        Kind::Trans => {
            let Some(dir) = lang_dir(root) else { return out };
            let Some(loc) = locale(root, &dir) else { return out };
            let mut files = Vec::new();
            walk(&dir.join(&loc), &mut files);
            for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "php")) {
                let Some(stem) = f.file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
                let label = format!("lang/{loc}/{stem}.php");
                if let Ok(src) = std::fs::read_to_string(f) {
                    out.extend(array_keys(&src).into_iter().map(|(k, _)| (format!("{stem}.{k}"), label.clone())));
                }
            }
            if let Ok(src) = std::fs::read_to_string(dir.join(format!("{loc}.json")))
                && let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(&src)
            {
                out.extend(m.keys().map(|k| (k.clone(), format!("lang/{loc}.json"))));
            }
        }
        Kind::Route => {
            let mut files = Vec::new();
            walk(&root.join("routes"), &mut files);
            for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "php")) {
                let Ok(src) = std::fs::read_to_string(f) else { continue };
                let label = f.strip_prefix(root).unwrap_or(f).to_string_lossy().to_string();
                for part in src.split("name(").skip(1) {
                    let Some(q) = part.chars().next().filter(|c| *c == '\'' || *c == '"') else { continue };
                    if let Some(end) = part[1..].find(q) {
                        let n = &part[1..1 + end];
                        if !n.ends_with('.') && !out.iter().any(|(x, _)| x == n) {
                            out.push((n.to_string(), label.clone()));
                        }
                    }
                }
            }
        }
        Kind::Env => {
            for f in [".env", ".env.example"] {
                if let Ok(src) = std::fs::read_to_string(root.join(f)) {
                    for l in src.lines() {
                        if let Some((k, _)) = l.split_once('=')
                            && !k.trim_start().starts_with('#')
                            && !out.iter().any(|(x, _)| x == k.trim())
                        {
                            out.push((k.trim().to_string(), f.to_string()));
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(src: &str, marker: &str) -> Option<(Kind, String)> {
        let off = src.find(marker).unwrap() + 1;
        call_at(src, off)
    }

    #[test]
    fn detects_calls() {
        assert_eq!(at("return view('orders.show', $d);", "orders"), Some((Kind::View, "orders.show".into())));
        assert_eq!(at("$n = config(\"app.name\");", "app"), Some((Kind::Config, "app.name".into())));
        assert_eq!(at("{{ __('mail.order.heading') }}", "mail"), Some((Kind::Trans, "mail.order.heading".into())));
        assert_eq!(at("return redirect()->route('orders.index');", "orders"), Some((Kind::Route, "orders.index".into())));
        assert_eq!(at("@include('partials.nav')", "partials"), Some((Kind::View, "partials.nav".into())));
        assert_eq!(at("new Content(markdown: 'mail.order-confirmation')", "mail"), Some((Kind::View, "mail.order-confirmation".into())));
        assert_eq!(at("<x-ui.button :url=\"$x\">", "ui"), Some((Kind::Component, "ui.button".into())));
        assert_eq!(at("new Address(config()->string('mail.from.address'), $x)", "mail"), Some((Kind::Config, "mail.from.address".into())));
        assert_eq!(at("env('APP_URL')", "APP"), Some((Kind::Env, "APP_URL".into())));
        assert_eq!(at("echo strtolower('abc');", "abc"), None);
    }

    #[test]
    fn finds_nested_key_line() {
        let src = "<?php\nreturn [\n    'name' => 'x',\n    'mail' => [\n        'from' => [\n            'address' => 'a',\n        ],\n    ],\n];\n";
        assert_eq!(key_line(src, &["mail", "from", "address"]), Some(5));
        assert_eq!(key_line(src, &["name"]), Some(2));
        assert_eq!(key_line(src, &["missing"]), None);
    }

    #[test]
    fn collects_array_keys() {
        let src = "<?php\n\nreturn [\n    'name' => env('APP'),\n    'mail' => [\n        'from' => [\n            'address' => 'a',\n        ],\n        'to' => 'b',\n    ],\n    'debug' => true,\n];\n";
        let keys: Vec<String> = array_keys(src).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, vec!["name", "mail", "mail.from", "mail.from.address", "mail.to", "debug"]);
    }

    #[test]
    fn studly_case() {
        assert_eq!(studly("order-summary"), "OrderSummary");
    }
}

pub fn view_name(root: &Path, blade: &Path) -> Option<String> {
    let rel = blade.strip_prefix(root.join("resources/views")).ok()?.to_string_lossy().to_string();
    let rel = rel.strip_suffix(".blade.php")?;
    Some(rel.replace('/', "."))
}

fn quoted(s: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"['"]([A-Za-z_]\w*)['"]"#).unwrap();
    re.captures_iter(s).map(|c| c[1].to_string()).collect()
}

fn passed_vars(stmt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let compact = regex::Regex::new(r"compact\(([^)]*)\)").unwrap();
    for c in compact.captures_iter(stmt) {
        out.extend(quoted(&c[1]));
    }
    let with_one = regex::Regex::new(r#"->with\(\s*['"]([A-Za-z_]\w*)['"]\s*,"#).unwrap();
    out.extend(with_one.captures_iter(stmt).map(|c| c[1].to_string()));
    let key = regex::Regex::new(r#"['"]([A-Za-z_]\w*)['"]\s*=>"#).unwrap();
    for c in key.captures_iter(stmt) {
        let at = c.get(0).map(|m| m.start()).unwrap_or(0);
        let depth = stmt[..at].chars().fold(0i32, |d, ch| match ch {
            '[' => d + 1,
            ']' => d - 1,
            _ => d,
        });
        if depth == 1 {
            out.push(c[1].to_string());
        }
    }
    out
}

pub fn blade_vars(root: &Path, blade: &Path, src: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let push = |name: String, from: String, out: &mut Vec<(String, String)>| {
        if !out.iter().any(|(n, _)| *n == name) {
            out.push((name, from));
        }
    };
    if let Some(name) = view_name(root, blade) {
        let call = regex::Regex::new(&format!(r#"(?:view|View::make|->view|Route::view)\(\s*(?:['"][^'"]*['"]\s*,\s*)?['"]{}['"]"#, regex::escape(&name))).unwrap();
        let mut files = Vec::new();
        walk(&root.join("app"), &mut files);
        walk(&root.join("routes"), &mut files);
        for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "php")) {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            let from = f.strip_prefix(root).unwrap_or(f).to_string_lossy().to_string();
            for m in call.find_iter(&text) {
                let rest = &text[m.end()..];
                let stmt = &rest[..rest.find(';').unwrap_or(rest.len())];
                for v in passed_vars(stmt) {
                    push(v, from.clone(), &mut out);
                }
            }
        }
        if let Some(comp) = name.strip_prefix("components.") {
            let class = comp
                .split('.')
                .map(|seg| seg.split('-').map(|w| {
                    let mut c = w.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                }).collect::<String>())
                .collect::<Vec<_>>()
                .join("/");
            let path = root.join(format!("app/View/Components/{class}.php"));
            if let Ok(text) = std::fs::read_to_string(&path) {
                let from = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
                let prop = regex::Regex::new(r"public\s+(?:readonly\s+)?(?:[\w\\?|]+\s+)?\$(\w+)").unwrap();
                for c in prop.captures_iter(&text) {
                    push(c[1].to_string(), from.clone(), &mut out);
                }
            }
            push("slot".into(), "component".into(), &mut out);
            push("attributes".into(), "component".into(), &mut out);
        }
    }
    let loops = regex::Regex::new(r"@(?:foreach|forelse)\s*\(.*?\bas\s+(?:\$(\w+)\s*=>\s*)?\$(\w+)").unwrap();
    for c in loops.captures_iter(src) {
        if let Some(k) = c.get(1) {
            push(k.as_str().to_string(), "@foreach".into(), &mut out);
        }
        push(c[2].to_string(), "@foreach".into(), &mut out);
    }
    if src.contains("@foreach") || src.contains("@forelse") {
        push("loop".into(), "@foreach".into(), &mut out);
    }
    push("errors".into(), "Laravel".into(), &mut out);
    let any = regex::Regex::new(r"\$([A-Za-z_]\w*)").unwrap();
    for c in any.captures_iter(src) {
        push(c[1].to_string(), "this view".into(), &mut out);
    }
    out
}

#[cfg(test)]
mod blade_tests {
    use super::*;

    #[test]
    fn view_arguments() {
        let v = passed_vars(", compact('books', \"total\"))->with('title', 'x')->with(['page' => 1, 'f' => ['q' => 2]])");
        assert_eq!(v, vec!["books", "total", "title", "page", "f"]);
        let v = passed_vars(", ['book' => $book, 'related' => $book->related()->get()])");
        assert_eq!(v, vec!["book", "related"]);
    }
}
