use std::path::Path;

const FILES: &[&str] = &[".gitignore", ".gitattributes", ".dockerignore", ".npmignore", ".prettierignore", ".eslintignore", ".stylelintignore", ".vercelignore", ".helmignore", ".ignore", ".rgignore"];

pub fn applies_to(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| FILES.contains(&n))
}

pub fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '@' | '+')
}

pub struct Query {
    pub dir: String,
    pub partial_len: usize,
}

pub fn query(line_before_caret: &str) -> Option<Query> {
    let t = line_before_caret.trim_start();
    if t.starts_with('#') || t.chars().any(char::is_whitespace) {
        return None;
    }
    let t = t.trim_start_matches('!').trim_start_matches('/');
    if !t.chars().all(is_path_char) {
        return None;
    }
    let (dir, partial) = match t.rfind('/') {
        Some(i) => (&t[..=i], &t[i + 1..]),
        None => ("", t),
    };
    if dir.split('/').any(|s| s == "..") {
        return None;
    }
    Some(Query { dir: dir.to_string(), partial_len: partial.len() })
}

pub fn entries(base: &Path, dir: &str) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(base.join(dir)) else { return Vec::new() };
    let mut out: Vec<(String, bool)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if name == ".git" || name == ".DS_Store" {
                return None;
            }
            let is_dir = e.file_type().ok()?.is_dir();
            Some((name, is_dir))
        })
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_splits_dir_and_partial() {
        let q = query("/storage/fra").unwrap();
        assert_eq!(q.dir, "storage/");
        assert_eq!(q.partial_len, 3);
        let q = query("!node").unwrap();
        assert_eq!(q.dir, "");
        assert_eq!(q.partial_len, 4);
        assert!(query("# comment").is_none());
        assert!(query("*.log text").is_none());
        assert!(query("../x").is_none());
        assert!(query("").is_some());
    }

    #[test]
    fn recognises_ignore_files() {
        assert!(applies_to(Path::new("/p/.gitignore")));
        assert!(applies_to(Path::new("/p/sub/.dockerignore")));
        assert!(!applies_to(Path::new("/p/gitignore.txt")));
    }
}
