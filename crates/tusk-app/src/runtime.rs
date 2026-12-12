use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runtime {
    Local,
    Compose { dir: PathBuf, service: String, workdir: String },
}

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub ok: bool,
}

impl Runtime {
    pub fn label(&self) -> String {
        match self {
            Runtime::Local => "Local PHP".into(),
            Runtime::Compose { service, .. } => format!("Docker · {service}"),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Runtime::Local => "local".into(),
            Runtime::Compose { .. } => "docker".into(),
        }
    }

    pub fn path_in(&self, root: &Path, host: &Path) -> String {
        match self {
            Runtime::Local => host.to_string_lossy().to_string(),
            Runtime::Compose { workdir, .. } => {
                let rel = host.strip_prefix(root).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
                if rel.is_empty() { workdir.clone() } else { format!("{}/{}", workdir.trim_end_matches('/'), rel) }
            }
        }
    }

    pub fn host_path(&self, root: &Path, remote: &str) -> PathBuf {
        match self {
            Runtime::Local => PathBuf::from(remote),
            Runtime::Compose { workdir, .. } => match remote.strip_prefix(workdir.trim_end_matches('/')) {
                Some(rest) => root.join(rest.trim_start_matches('/')),
                None => PathBuf::from(remote),
            },
        }
    }

    pub fn shell_command(&self, root: &Path, php_args: &[String]) -> (PathBuf, String) {
        let args = php_args.iter().map(|a| crate::laravel::shell_quote(a)).collect::<Vec<_>>().join(" ");
        match self {
            Runtime::Local => (root.to_path_buf(), format!("exec php {args}")),
            Runtime::Compose { dir, service, workdir } => {
                (dir.clone(), format!("exec docker compose exec -T -w {} {} php {args}", crate::laravel::shell_quote(workdir), crate::laravel::shell_quote(service)))
            }
        }
    }

    pub fn run_php(&self, root: &Path, php_args: &[String], stdin: Option<&str>) -> anyhow::Result<Output> {
        let (cwd, cmd) = self.shell_command(root, php_args);
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let mut child = Command::new(shell)
            .arg("-lc")
            .arg(cmd)
            .current_dir(cwd)
            .env("NO_COLOR", "1")
            .env_remove("AI_AGENT")
            .env_remove("CLAUDECODE")
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let _ = pipe.write_all(input.as_bytes());
        }
        let out = child.wait_with_output()?;
        Ok(Output { stdout: strip_ansi(&String::from_utf8_lossy(&out.stdout)), stderr: strip_ansi(&String::from_utf8_lossy(&out.stderr)), ok: out.status.success() })
    }
}

pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

impl Runtime {
    fn script_location(&self, root: &Path, name: &str) -> PathBuf {
        let unique = format!("tusk-{name}-{}-{}.php", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0));
        match self {
            Runtime::Local => std::env::temp_dir().join(unique),
            Runtime::Compose { .. } => {
                let dir = root.join("storage/framework");
                if dir.is_dir() { dir.join(unique) } else { root.join(format!(".{unique}")) }
            }
        }
    }

    pub fn run_script(&self, root: &Path, name: &str, source: &str, payload: &[u8]) -> anyhow::Result<Output> {
        let host = self.script_location(root, name);
        std::fs::write(&host, source)?;
        let args = vec![self.path_in(root, &host), self.path_in(root, root), base64(payload)];
        let res = self.run_php(root, &args, None);
        let _ = std::fs::remove_file(&host);
        res
    }
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn compose_file(dir: &Path) -> Option<PathBuf> {
    ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

pub fn parse_compose(dir: &Path, src: &str, root: &Path) -> Option<Runtime> {
    let mut v: serde_yaml::Value = serde_yaml::from_str(src).ok()?;
    v.apply_merge().ok()?;
    let services = v.get("services")?.as_mapping()?;
    let mut best: Option<(i32, Runtime)> = None;
    for (name, svc) in services {
        let Some(name) = name.as_str() else { continue };
        let Some(vols) = svc.get("volumes").and_then(|v| v.as_sequence()) else { continue };
        for vol in vols {
            let (host, target) = match vol {
                serde_yaml::Value::String(s) => {
                    let mut parts = s.splitn(3, ':');
                    match (parts.next(), parts.next()) {
                        (Some(h), Some(t)) => (h.to_string(), t.to_string()),
                        _ => continue,
                    }
                }
                serde_yaml::Value::Mapping(_) => match (vol.get("source").and_then(|x| x.as_str()), vol.get("target").and_then(|x| x.as_str())) {
                    (Some(h), Some(t)) => (h.to_string(), t.to_string()),
                    _ => continue,
                },
                _ => continue,
            };
            if !(host.starts_with('.') || host.starts_with('/')) {
                continue;
            }
            let host_abs = normalize(&dir.join(&host));
            let workdir = if host_abs == root {
                target.clone()
            } else if let Ok(rel) = root.strip_prefix(&host_abs) {
                format!("{}/{}", target.trim_end_matches('/'), rel.to_string_lossy())
            } else {
                continue;
            };
            let mut score = 0;
            let lname = name.to_ascii_lowercase();
            if ["api", "app", "php", "laravel.test", "web", "backend"].contains(&lname.as_str()) {
                score += 10;
            }
            if ["queue", "scheduler", "horizon", "worker", "cron"].iter().any(|w| lname.contains(w)) {
                score -= 10;
            }
            if svc.get("image").and_then(|i| i.as_str()).is_some_and(|i| i.contains("php") || i.contains("sail")) || svc.get("build").is_some() {
                score += 3;
            }
            if host_abs == root {
                score += 2;
            }
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, Runtime::Compose { dir: dir.to_path_buf(), service: name.to_string(), workdir }));
            }
        }
    }
    best.map(|(_, r)| r)
}

pub fn detect_compose(root: &Path) -> Option<Runtime> {
    for dir in root.ancestors().take(4) {
        if let Some(f) = compose_file(dir)
            && let Ok(src) = std::fs::read_to_string(&f)
            && let Some(rt) = parse_compose(dir, &src, root)
        {
            return Some(rt);
        }
    }
    None
}

pub fn choose(root: &Path, cx: &gpui::App) -> (Runtime, Option<Runtime>) {
    let docker = detect_compose(root);
    let choice = cx.global::<crate::project::AppState>().runtimes.get(root).cloned();
    let rt = match (choice.as_deref(), &docker) {
        (Some("local"), _) | (_, None) => Runtime::Local,
        (_, Some(d)) => d.clone(),
    };
    (rt, docker)
}

pub fn toggle(root: &Path, current: &Runtime, docker: &Option<Runtime>, cx: &mut gpui::App) -> Runtime {
    let next = match (current, docker) {
        (Runtime::Local, Some(d)) => d.clone(),
        _ => Runtime::Local,
    };
    let (root, key) = (root.to_path_buf(), next.key());
    crate::project::update_state(cx, |s| {
        s.runtimes.insert(root, key);
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_service_with_anchor_merge() {
        let src = "x-php: &php\n  build:\n    context: docker/php\n  volumes:\n    - ./apps/api:/var/www/api\nservices:\n  api:\n    <<: *php\n  queue:\n    <<: *php\n  postgres:\n    image: postgres\n";
        let rt = parse_compose(Path::new("/p"), src, Path::new("/p/apps/api"));
        assert_eq!(rt, Some(Runtime::Compose { dir: "/p".into(), service: "api".into(), workdir: "/var/www/api".into() }));
    }

    #[test]
    fn maps_paths_both_ways() {
        let rt = Runtime::Compose { dir: "/p".into(), service: "api".into(), workdir: "/var/www/api".into() };
        let root = Path::new("/p/apps/api");
        assert_eq!(rt.path_in(root, Path::new("/p/apps/api/app/User.php")), "/var/www/api/app/User.php");
        assert_eq!(rt.host_path(root, "/var/www/api/app/User.php"), PathBuf::from("/p/apps/api/app/User.php"));
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b"1+1;"), "MSsxOw==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn strips_ansi() {
        assert_eq!(strip_ansi("\x1b[32mok\x1b[0m"), "ok");
    }
}
