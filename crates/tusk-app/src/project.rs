use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub dim: bool,
}

pub struct FileTree {
    pub root: PathBuf,
    pub expanded: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Vec<(String, bool)>>,
    pub rows: Vec<TreeRow>,
}

const HIDDEN: &[&str] = &[".git", ".DS_Store", ".idea", ".tusk"];
const DIM: &[&str] = &["vendor", "node_modules", "storage", "bootstrap", ".phpunit.cache", "public/build"];

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Self { root: root.clone(), expanded: HashSet::new(), cache: HashMap::new(), rows: Vec::new() };
        t.expanded.insert(root);
        t.rebuild();
        t
    }

    fn children(&mut self, dir: &Path) -> Vec<(String, bool)> {
        if let Some(c) = self.cache.get(dir) {
            return c.clone();
        }
        let mut out: Vec<(String, bool)> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().to_string();
                        if HIDDEN.contains(&name.as_str()) {
                            return None;
                        }
                        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false) || e.path().is_dir();
                        Some((name, is_dir))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        self.cache.insert(dir.to_path_buf(), out.clone());
        out
    }

    pub fn invalidate(&mut self) {
        self.cache.clear();
        self.rebuild();
    }

    pub fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.walk(&root, 0, false, &mut rows);
        self.rows = rows;
    }

    fn walk(&mut self, dir: &Path, depth: usize, dim: bool, rows: &mut Vec<TreeRow>) {
        for (name, is_dir) in self.children(dir) {
            let path = dir.join(&name);
            let rel = path.strip_prefix(&self.root).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let row_dim = dim || DIM.contains(&rel.as_str());
            let expanded = is_dir && self.expanded.contains(&path);
            rows.push(TreeRow { path: path.clone(), name, depth, is_dir, expanded, dim: row_dim });
            if expanded {
                self.walk(&path, depth + 1, row_dim, rows);
            }
        }
    }

    pub fn toggle(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
        }
        self.rebuild();
    }

    pub fn reveal(&mut self, path: &Path) -> Option<usize> {
        let mut p = path.parent();
        while let Some(d) = p {
            if !d.starts_with(&self.root) {
                break;
            }
            self.expanded.insert(d.to_path_buf());
            p = d.parent();
        }
        self.rebuild();
        self.rows.iter().position(|r| r.path == path)
    }

    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        self.expanded.insert(self.root.clone());
        self.rebuild();
    }
}

pub fn list_files(root: &Path, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(root).hidden(false).git_ignore(true).filter_entry(|e| e.file_name() != ".git").build();
    for e in walker.flatten() {
        if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            if let Ok(rel) = e.path().strip_prefix(root) {
                out.push(rel.to_string_lossy().to_string());
            }
            if out.len() >= limit {
                break;
            }
        }
    }
    out.sort_by_key(|s| (s.matches('/').count(), s.clone()));
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppState {
    #[serde(default)]
    pub recent: Vec<PathBuf>,
    #[serde(default)]
    pub light: bool,
    #[serde(default)]
    pub open_files: HashMap<PathBuf, Vec<PathBuf>>,
    #[serde(default)]
    pub side_w: Option<f32>,
    #[serde(default)]
    pub right_w: Option<f32>,
    #[serde(default)]
    pub bottom_h: Option<f32>,
    #[serde(default)]
    pub settings: crate::settings::Settings,
    #[serde(default)]
    pub runtimes: HashMap<PathBuf, String>,
}

fn state_path() -> Option<PathBuf> {
    let base = dirs::config_dir()?;
    Some(base.join("tusk").join("state.json"))
}

impl gpui::Global for AppState {}

pub fn update_state(cx: &mut gpui::App, f: impl FnOnce(&mut AppState)) {
    gpui::BorrowAppContext::update_global::<AppState, _>(cx, |s, _| {
        f(s);
        s.save();
    });
}

impl AppState {
    pub fn load() -> Self {
        state_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = state_path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }

    pub fn touch_recent(&mut self, root: &Path) {
        self.recent.retain(|p| p != root);
        self.recent.insert(0, root.to_path_buf());
        self.recent.truncate(40);
    }
}

pub fn jetbrains_recent() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else { return Vec::new() };
    let base = home.join("Library/Application Support/JetBrains");
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("options/recentProjects.xml"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((_, file)) = files.first() else { return Vec::new() };
    jetbrains_parse(&std::fs::read_to_string(file).unwrap_or_default(), &home)
}

pub fn jetbrains_parse(xml: &str, home: &Path) -> Vec<PathBuf> {
    let entry = regex::Regex::new(r#"(?s)<entry key="([^"]+)">(.*?)</entry>"#).unwrap();
    let ts = regex::Regex::new(r#"activationTimestamp" value="(\d+)""#).unwrap();
    let mut out: Vec<(u64, PathBuf)> = entry
        .captures_iter(xml)
        .map(|c| {
            let p = c[1].replace("$USER_HOME$", &home.to_string_lossy());
            let t = ts.captures(&c[2]).and_then(|t| t[1].parse().ok()).unwrap_or(0);
            (t, PathBuf::from(p))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, p)| p).filter(|p| p.is_dir()).collect()
}

pub fn project_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split(|c: char| c == '-' || c == '_' || c == ' ' || c == '.').filter(|s| !s.is_empty()).collect();
    let s: String = if parts.len() >= 2 {
        parts.iter().take(2).filter_map(|p| p.chars().next()).collect()
    } else {
        name.chars().take(2).collect()
    };
    s.to_uppercase()
}

pub fn detect_framework(root: &Path) -> Option<String> {
    let lock = std::fs::read_to_string(root.join("composer.lock")).ok();
    let find = |pkg: &str| -> Option<String> {
        let l = lock.as_ref()?;
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        let pkgs = v.get("packages")?.as_array()?;
        let p = pkgs.iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(pkg))?;
        let ver = p.get("version")?.as_str()?.trim_start_matches('v');
        let mm: Vec<&str> = ver.split('.').take(2).collect();
        Some(mm.join("."))
    };
    if root.join("artisan").exists() {
        return Some(match find("laravel/framework") {
            Some(v) => format!("Laravel {v}"),
            None => "Laravel".into(),
        });
    }
    if root.join("bin/console").exists() {
        return Some(match find("symfony/framework-bundle") {
            Some(v) => format!("Symfony {v}"),
            None => "Symfony".into(),
        });
    }
    root.join("composer.json").exists().then(|| "Composer".into())
}

pub fn php_version() -> Option<String> {
    let out = std::process::Command::new("php").arg("-r").arg("echo PHP_MAJOR_VERSION.'.'.PHP_MINOR_VERSION;").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn php_stub(root: &Path, path: &Path) -> String {
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let rel_dir = path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let mut namespace: Option<String> = None;
    if let Some(json) = std::fs::read_to_string(root.join("composer.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        let mut best: Option<(usize, String)> = None;
        for section in ["autoload", "autoload-dev"] {
            let Some(map) = json.get(section).and_then(|a| a.get("psr-4")).and_then(|m| m.as_object()) else { continue };
            for (ns, dirs) in map {
                let dirs: Vec<String> = match dirs {
                    serde_json::Value::String(s) => vec![s.clone()],
                    serde_json::Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                    _ => continue,
                };
                for d in dirs {
                    let d = d.trim_end_matches('/').to_string();
                    let rest = if d.is_empty() || d == "." {
                        Some(rel_dir.as_str())
                    } else if rel_dir == d {
                        Some("")
                    } else {
                        rel_dir.strip_prefix(&format!("{d}/"))
                    };
                    if let Some(rest) = rest {
                        let full = format!("{}{}", ns, rest.replace('/', "\\")).trim_end_matches('\\').to_string();
                        if best.as_ref().is_none_or(|(l, _)| d.len() > *l) {
                            best = Some((d.len(), full));
                        }
                    }
                }
            }
        }
        namespace = best.map(|(_, n)| n);
    }
    let kind = if name.ends_with("Interface") {
        "interface"
    } else if name.ends_with("Trait") {
        "trait"
    } else {
        "class"
    };
    let is_class_name = name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let mut out = String::from("<?php\n\ndeclare(strict_types=1);\n\n");
    if let Some(ns) = namespace.filter(|n| !n.is_empty()) {
        out.push_str(&format!("namespace {ns};\n\n"));
    }
    if is_class_name {
        out.push_str(&format!("{kind} {name}\n{{\n}}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::php_stub;
    use std::path::Path;

    #[test]
    fn parses_jetbrains_recent() {
        let dir = std::env::temp_dir().join("tusk-jb-test");
        let _ = std::fs::create_dir_all(dir.join("Praca/a"));
        let _ = std::fs::create_dir_all(dir.join("Praca/b"));
        let xml = r#"<map><entry key="$USER_HOME$/Praca/a"><value><option name="activationTimestamp" value="10" /></value></entry><entry key="$USER_HOME$/Praca/b"><value><option name="activationTimestamp" value="20" /></value></entry><entry key="$USER_HOME$/Praca/gone"><value></value></entry></map>"#;
        let r = super::jetbrains_parse(xml, &dir);
        assert_eq!(r, vec![dir.join("Praca/b"), dir.join("Praca/a")]);
    }

    #[test]
    fn stub_uses_psr4_namespace() {
        let dir = std::env::temp_dir().join(format!("tusk-stub-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app/Models")).unwrap();
        std::fs::write(dir.join("composer.json"), r#"{"autoload":{"psr-4":{"App\\":"app/"}},"autoload-dev":{"psr-4":{"Tests\\":"tests/"}}}"#).unwrap();
        let s = php_stub(&dir, &dir.join("app/Models/Order.php"));
        assert!(s.contains("namespace App\\Models;"), "{s}");
        assert!(s.contains("class Order\n{\n}"), "{s}");
        let s = php_stub(&dir, &dir.join("app/Contracts/PaysInterface.php"));
        assert!(s.contains("namespace App\\Contracts;") && s.contains("interface PaysInterface"), "{s}");
        let s = php_stub(&dir, &dir.join("tests/Feature/OrderTest.php"));
        assert!(s.contains("namespace Tests\\Feature;"), "{s}");
        let s = php_stub(&dir, &dir.join("app/Foo.php"));
        assert!(s.contains("namespace App;"), "{s}");
        let s = php_stub(&dir, &dir.join("routes/web.php"));
        assert!(!s.contains("namespace") && !s.contains("class"), "{s}");
        let _ = std::fs::remove_dir_all(Path::new(&dir));
    }
}
