use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl FileStatus {
    pub fn letter(&self) -> &'static str {
        match self {
            FileStatus::Modified => "M",
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Renamed => "R",
            FileStatus::Untracked => "?",
            FileStatus::Conflicted => "!",
        }
    }

    fn from_code(c: char) -> Option<Self> {
        match c {
            'M' | 'T' => Some(FileStatus::Modified),
            'A' => Some(FileStatus::Added),
            'D' => Some(FileStatus::Deleted),
            'R' | 'C' => Some(FileStatus::Renamed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusEntry {
    pub path: String,
    pub orig_path: Option<String>,
    pub staged: Option<FileStatus>,
    pub unstaged: Option<FileStatus>,
}

#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub entries: Vec<StatusEntry>,
}

impl RepoStatus {
    pub fn staged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.staged.is_some() && e.staged != Some(FileStatus::Untracked))
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.unstaged.is_some() && e.unstaged != Some(FileStatus::Untracked))
    }

    pub fn untracked(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.unstaged == Some(FileStatus::Untracked))
    }

    pub fn change_count(&self) -> usize {
        self.entries.len()
    }

    pub fn status_of(&self, rel: &str) -> Option<FileStatus> {
        let e = self.entries.iter().find(|e| e.path == rel)?;
        e.unstaged.or(e.staged)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<usize>,
    pub new_no: Option<usize>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub binary: bool,
}

impl FileDiff {
    pub fn added(&self) -> usize {
        self.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == LineKind::Added).count()
    }

    pub fn removed(&self) -> usize {
        self.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == LineKind::Removed).count()
    }
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub time: i64,
    pub refs: Vec<String>,
    pub subject: String,
    pub parents: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GutterMark {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    pub fn discover(path: &Path) -> Option<Self> {
        let out = Command::new("git").arg("-C").arg(path).args(["rev-parse", "--show-toplevel"]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Some(Self { root: PathBuf::from(root) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn relative(&self, path: &Path) -> Option<String> {
        let canon_root = self.root.canonicalize().unwrap_or(self.root.clone());
        let canon = path.canonicalize().unwrap_or(path.to_path_buf());
        canon.strip_prefix(&canon_root).ok().map(|p| p.to_string_lossy().replace('\\', "/"))
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["-c", "color.ui=false", "-c", "core.quotepath=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .with_context(|| format!("git {}", args.join(" ")))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
            bail!("{}", msg);
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn status(&self) -> Result<RepoStatus> {
        let raw = self.git(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
        Ok(parse_status(&raw))
    }

    pub fn diff_unstaged(&self, rel: &str) -> Result<FileDiff> {
        Ok(parse_diff(&self.git(&["diff", "--no-ext-diff", "-U3", "--", rel])?))
    }

    pub fn diff_staged(&self, rel: &str) -> Result<FileDiff> {
        Ok(parse_diff(&self.git(&["diff", "--no-ext-diff", "--cached", "-U3", "--", rel])?))
    }

    pub fn diff_untracked(&self, rel: &str) -> Result<FileDiff> {
        let content = std::fs::read(self.root.join(rel))?;
        if content.contains(&0) {
            return Ok(FileDiff { hunks: vec![], binary: true });
        }
        let text = String::from_utf8_lossy(&content);
        let lines: Vec<DiffLine> = text
            .lines()
            .enumerate()
            .map(|(i, l)| DiffLine { kind: LineKind::Added, old_no: None, new_no: Some(i + 1), text: l.to_string() })
            .collect();
        let n = lines.len();
        Ok(FileDiff { hunks: vec![Hunk { header: format!("@@ -0,0 +1,{} @@", n), old_start: 0, old_len: 0, new_start: 1, new_len: n, lines }], binary: false })
    }

    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        let mut args = vec!["add", "--"];
        args.extend_from_slice(paths);
        self.git(&args).map(|_| ())
    }

    pub fn unstage(&self, paths: &[&str]) -> Result<()> {
        let has_head = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
        let mut args = if has_head { vec!["restore", "--staged", "--"] } else { vec!["rm", "--cached", "-q", "--"] };
        args.extend_from_slice(paths);
        self.git(&args).map(|_| ())
    }

    pub fn discard(&self, paths: &[&str]) -> Result<()> {
        let mut args = vec!["restore", "--worktree", "--"];
        args.extend_from_slice(paths);
        self.git(&args).map(|_| ())
    }

    pub fn commit(&self, message: &str, amend: bool) -> Result<String> {
        let mut args = vec!["commit", "-m", message];
        if amend {
            args.push("--amend");
        }
        self.git(&args)
    }

    pub fn pull(&self) -> Result<String> {
        self.git(&["pull", "--ff-only"])
    }

    pub fn push(&self) -> Result<String> {
        match self.git(&["push"]) {
            Ok(o) => Ok(o),
            Err(e) if e.to_string().contains("no upstream") || e.to_string().contains("--set-upstream") => {
                let branch = self.git(&["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
                self.git(&["push", "-u", "origin", &branch])
            }
            Err(e) => Err(e),
        }
    }

    pub fn fetch(&self) -> Result<()> {
        self.git(&["fetch", "--quiet"]).map(|_| ())
    }

    pub fn branches(&self) -> Result<Vec<String>> {
        Ok(self.git(&["branch", "--format=%(refname:short)"])?.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
    }

    pub fn checkout(&self, branch: &str) -> Result<()> {
        self.git(&["switch", branch]).map(|_| ())
    }

    pub fn create_branch(&self, name: &str) -> Result<()> {
        self.git(&["switch", "-c", name]).map(|_| ())
    }

    pub fn log(&self, limit: usize) -> Result<Vec<Commit>> {
        let n = format!("-n{}", limit);
        let raw = self.git(&["log", &n, "--date-order", "--format=%H%x1f%h%x1f%an%x1f%at%x1f%D%x1f%P%x1f%s%x1e"]);
        let raw = match raw {
            Ok(r) => r,
            Err(e) if e.to_string().contains("does not have any commits") => return Ok(vec![]),
            Err(e) => return Err(e),
        };
        Ok(parse_log(&raw))
    }

    pub fn head_content(&self, rel: &str) -> Option<String> {
        self.git(&["show", &format!("HEAD:{}", rel)]).ok()
    }

    pub fn index_content(&self, rel: &str) -> Option<String> {
        self.git(&["show", &format!(":{}", rel)]).ok()
    }

    pub fn clone_repo(url: &str, dest: &Path) -> Result<()> {
        let out = Command::new("git").args(["clone", "--", url]).arg(dest).env("GIT_TERMINAL_PROMPT", "0").output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }
}

pub fn parse_status(raw: &str) -> RepoStatus {
    let mut st = RepoStatus::default();
    let mut parts = raw.split('\0').peekable();
    while let Some(rec) = parts.next() {
        if rec.is_empty() {
            continue;
        }
        if let Some(h) = rec.strip_prefix("# ") {
            if let Some(b) = h.strip_prefix("branch.head ") {
                st.branch = (b != "(detached)").then(|| b.to_string());
            } else if let Some(u) = h.strip_prefix("branch.upstream ") {
                st.upstream = Some(u.to_string());
            } else if let Some(ab) = h.strip_prefix("branch.ab ") {
                for p in ab.split_whitespace() {
                    if let Some(a) = p.strip_prefix('+') {
                        st.ahead = a.parse().unwrap_or(0);
                    } else if let Some(b) = p.strip_prefix('-') {
                        st.behind = b.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        let kind = rec.chars().next().unwrap_or(' ');
        match kind {
            '1' | '2' => {
                let fields: Vec<&str> = rec.splitn(if kind == '1' { 9 } else { 10 }, ' ').collect();
                let xy: Vec<char> = fields.get(1).copied().unwrap_or("..").chars().collect();
                let path = fields.last().copied().unwrap_or("").to_string();
                let orig = if kind == '2' { parts.next().map(|s| s.to_string()) } else { None };
                st.entries.push(StatusEntry {
                    path,
                    orig_path: orig,
                    staged: xy.first().and_then(|c| FileStatus::from_code(*c)),
                    unstaged: xy.get(1).and_then(|c| FileStatus::from_code(*c)),
                });
            }
            'u' => {
                let path = rec.splitn(11, ' ').last().unwrap_or("").to_string();
                st.entries.push(StatusEntry { path, orig_path: None, staged: None, unstaged: Some(FileStatus::Conflicted) });
            }
            '?' => {
                st.entries.push(StatusEntry { path: rec[2..].to_string(), orig_path: None, staged: None, unstaged: Some(FileStatus::Untracked) });
            }
            _ => {}
        }
    }
    st
}

pub fn parse_diff(raw: &str) -> FileDiff {
    let mut diff = FileDiff::default();
    let mut old_no = 0;
    let mut new_no = 0;
    for line in raw.lines() {
        if line.starts_with("Binary files") {
            diff.binary = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            let mut it = rest.split_whitespace();
            let (os, ol) = parse_range(it.next().unwrap_or("-0").trim_start_matches('-'));
            let (ns, nl) = parse_range(it.next().unwrap_or("+0").trim_start_matches('+'));
            old_no = os;
            new_no = ns;
            diff.hunks.push(Hunk { header: line.to_string(), old_start: os, old_len: ol, new_start: ns, new_len: nl, lines: vec![] });
            continue;
        }
        let Some(h) = diff.hunks.last_mut() else { continue };
        if let Some(t) = line.strip_prefix('+') {
            h.lines.push(DiffLine { kind: LineKind::Added, old_no: None, new_no: Some(new_no), text: t.to_string() });
            new_no += 1;
        } else if let Some(t) = line.strip_prefix('-') {
            h.lines.push(DiffLine { kind: LineKind::Removed, old_no: Some(old_no), new_no: None, text: t.to_string() });
            old_no += 1;
        } else if let Some(t) = line.strip_prefix(' ') {
            h.lines.push(DiffLine { kind: LineKind::Context, old_no: Some(old_no), new_no: Some(new_no), text: t.to_string() });
            old_no += 1;
            new_no += 1;
        } else if line.is_empty() {
            h.lines.push(DiffLine { kind: LineKind::Context, old_no: Some(old_no), new_no: Some(new_no), text: String::new() });
            old_no += 1;
            new_no += 1;
        }
    }
    diff
}

fn parse_range(s: &str) -> (usize, usize) {
    match s.split_once(',') {
        Some((a, b)) => (a.parse().unwrap_or(0), b.parse().unwrap_or(0)),
        None => (s.parse().unwrap_or(0), 1),
    }
}

pub fn parse_log(raw: &str) -> Vec<Commit> {
    raw.split('\x1e')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            if rec.is_empty() {
                return None;
            }
            let f: Vec<&str> = rec.split('\x1f').collect();
            if f.len() < 7 {
                return None;
            }
            Some(Commit {
                hash: f[0].to_string(),
                short: f[1].to_string(),
                author: f[2].to_string(),
                time: f[3].parse().unwrap_or(0),
                refs: f[4].split(", ").filter(|s| !s.is_empty()).map(|s| s.trim_start_matches("HEAD -> ").to_string()).collect(),
                parents: f[5].split_whitespace().map(|s| s.to_string()).collect(),
                subject: f[6].trim_end().to_string(),
            })
        })
        .collect()
}

pub fn gutter_marks(base: &str, current: &str) -> Vec<(usize, GutterMark)> {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(base, current);
    let mut out = Vec::new();
    for op in diff.ops() {
        let mut removed = 0;
        let mut added_rows = Vec::new();
        for change in diff.iter_changes(op) {
            match change.tag() {
                ChangeTag::Delete => removed += 1,
                ChangeTag::Insert => {
                    if let Some(i) = change.new_index() {
                        added_rows.push(i);
                    }
                }
                ChangeTag::Equal => {}
            }
        }
        if added_rows.is_empty() && removed > 0 {
            let at = op.new_range().start;
            out.push((at, GutterMark::Deleted));
        } else {
            for (k, r) in added_rows.iter().enumerate() {
                out.push((*r, if k < removed { GutterMark::Modified } else { GutterMark::Added }));
            }
        }
    }
    out
}

pub fn relative_time(ts: i64, now: i64) -> String {
    let d = (now - ts).max(0);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        86400..=172799 => "yesterday".into(),
        _ if d < 86400 * 30 => format!("{} days ago", d / 86400),
        _ if d < 86400 * 365 => format!("{} months ago", d / (86400 * 30)),
        _ => format!("{} years ago", d / (86400 * 365)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_v2() {
        let raw = "# branch.oid abc\0# branch.head feature/x\0# branch.upstream origin/feature/x\0# branch.ab +2 -1\x001 M. N... 100644 100644 100644 a b app/A.php\x001 .M N... 100644 100644 100644 a b app/B.php\x002 R. N... 100644 100644 100644 a b R100 app/New.php\0app/Old.php\0? notes.md\0";
        let s = parse_status(raw);
        assert_eq!(s.branch.as_deref(), Some("feature/x"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        assert_eq!(s.entries.len(), 4);
        assert_eq!(s.staged().count(), 2);
        assert_eq!(s.unstaged().count(), 1);
        assert_eq!(s.untracked().count(), 1);
        assert_eq!(s.entries[2].orig_path.as_deref(), Some("app/Old.php"));
        assert_eq!(s.entries[2].path, "app/New.php");
    }

    #[test]
    fn parses_unified_diff() {
        let raw = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@ fn\n a\n-b\n+B\n+C\n c\n";
        let d = parse_diff(raw);
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.added(), 2);
        assert_eq!(d.removed(), 1);
        assert_eq!(d.hunks[0].lines[3].new_no, Some(3));
    }

    #[test]
    fn gutter() {
        let marks = gutter_marks("a\nb\nc\n", "a\nB\nc\nd\n");
        assert!(marks.contains(&(1, GutterMark::Modified)));
        assert!(marks.contains(&(3, GutterMark::Added)));
        let marks = gutter_marks("a\nb\nc\n", "a\nc\n");
        assert_eq!(marks, vec![(1, GutterMark::Deleted)]);
    }

    #[test]
    fn real_repo_roundtrip() {
        let dir = std::env::temp_dir().join(format!("tusk-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        std::fs::write(dir.join("a.php"), "<?php\necho 1;\n").unwrap();
        let repo = Repo::discover(&dir).unwrap();
        assert_eq!(repo.status().unwrap().untracked().count(), 1);
        repo.stage(&["a.php"]).unwrap();
        assert_eq!(repo.status().unwrap().staged().count(), 1);
        repo.unstage(&["a.php"]).unwrap();
        assert_eq!(repo.status().unwrap().untracked().count(), 1);
        repo.stage(&["a.php"]).unwrap();
        repo.commit("Initial commit", false).unwrap();
        std::fs::write(dir.join("a.php"), "<?php\necho 2;\n").unwrap();
        let d = repo.diff_unstaged("a.php").unwrap();
        assert_eq!((d.added(), d.removed()), (1, 1));
        let log = repo.log(10).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].subject, "Initial commit");
        assert!(log[0].refs.iter().any(|r| r == "main"));
        assert_eq!(repo.head_content("a.php").as_deref(), Some("<?php\necho 1;\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
