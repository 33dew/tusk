use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::index::{Symbol, SymbolKind};

const MAGIC: &[u8; 8] = b"TUSKIDX\0";
const FORMAT: u32 = 1;

pub struct Cached {
    pub mtime: u64,
    pub size: u64,
    pub symbols: Vec<Symbol>,
}

pub fn stamp() -> String {
    let exe = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
    let t = exe.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}:{t}", env!("CARGO_PKG_VERSION"))
}

pub fn file_stamp(meta: &std::fs::Metadata) -> (u64, u64) {
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
    (mtime, meta.len())
}

pub fn location(root: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut h: u64 = 0xcbf29ce484222325;
    for b in root.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Some(PathBuf::from(home).join(format!("Library/Caches/dev.tusk.ide/index/{name}-{h:016x}.bin")))
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.0.extend_from_slice(s.as_bytes());
    }
    fn opt(&mut self, s: &Option<String>) {
        match s {
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
            None => self.u8(0),
        }
    }
    fn list(&mut self, v: &[String]) {
        self.u64(v.len() as u64);
        for s in v {
            self.str(s);
        }
    }
}

struct R<'a> {
    buf: &'a [u8],
    at: usize,
}

impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.buf.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u64()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn opt(&mut self) -> Option<Option<String>> {
        match self.u8()? {
            0 => Some(None),
            _ => Some(Some(self.str()?)),
        }
    }
    fn list(&mut self) -> Option<Vec<String>> {
        let n = self.u64()? as usize;
        (0..n).map(|_| self.str()).collect()
    }
}

const KINDS: [SymbolKind; 9] = [
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Trait,
    SymbolKind::Enum,
    SymbolKind::Method,
    SymbolKind::Function,
    SymbolKind::Property,
    SymbolKind::Constant,
    SymbolKind::EnumCase,
];

fn write_symbol(w: &mut W, s: &Symbol) {
    w.str(&s.name);
    w.u8(KINDS.iter().position(|k| *k == s.kind).unwrap_or(0) as u8);
    w.str(&s.fqn);
    w.opt(&s.container);
    w.u64(s.range.start as u64);
    w.u64(s.range.end as u64);
    w.u64(s.full_range.start as u64);
    w.u64(s.full_range.end as u64);
    w.u64(s.line as u64);
    w.str(&s.detail);
    w.opt(&s.doc);
    w.u8(s.is_static as u8);
    w.opt(&s.visibility);
    w.opt(&s.type_hint);
    w.list(&s.extends);
    w.list(&s.implements);
    w.list(&s.traits);
    w.u8(s.vendor as u8);
}

fn read_symbol(r: &mut R, path: &Arc<PathBuf>) -> Option<Symbol> {
    Some(Symbol {
        name: r.str()?,
        kind: *KINDS.get(r.u8()? as usize)?,
        fqn: r.str()?,
        container: r.opt()?,
        path: path.clone(),
        range: r.u64()? as usize..r.u64()? as usize,
        full_range: r.u64()? as usize..r.u64()? as usize,
        line: r.u64()? as usize,
        detail: r.str()?,
        doc: r.opt()?,
        is_static: r.u8()? != 0,
        visibility: r.opt()?,
        type_hint: r.opt()?,
        extends: r.list()?,
        implements: r.list()?,
        traits: r.list()?,
        vendor: r.u8()? != 0,
    })
}

pub fn encode(stamp: &str, files: &[(PathBuf, u64, u64, &[Symbol])]) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(files.len() * 512));
    w.0.extend_from_slice(MAGIC);
    w.u64(FORMAT as u64);
    w.str(stamp);
    w.u64(files.len() as u64);
    for (path, mtime, size, syms) in files {
        w.str(&path.to_string_lossy());
        w.u64(*mtime);
        w.u64(*size);
        w.u64(syms.len() as u64);
        for s in syms.iter() {
            write_symbol(&mut w, s);
        }
    }
    w.0
}

pub fn decode(buf: &[u8], stamp: &str) -> Option<HashMap<PathBuf, Cached>> {
    let mut r = R { buf, at: 0 };
    if r.take(8)? != MAGIC || r.u64()? != FORMAT as u64 || r.str()? != stamp {
        return None;
    }
    let n = r.u64()? as usize;
    let mut out = HashMap::with_capacity(n.min(1 << 20));
    for _ in 0..n {
        let path = PathBuf::from(r.str()?);
        let mtime = r.u64()?;
        let size = r.u64()?;
        let count = r.u64()? as usize;
        let shared = Arc::new(path.clone());
        let symbols = (0..count).map(|_| read_symbol(&mut r, &shared)).collect::<Option<Vec<_>>>()?;
        out.insert(path, Cached { mtime, size, symbols });
    }
    Some(out)
}

pub fn load(file: &Path, stamp: &str) -> HashMap<PathBuf, Cached> {
    std::fs::read(file).ok().and_then(|b| decode(&b, stamp)).unwrap_or_default()
}

pub fn save(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::extract;

    #[test]
    fn round_trips_symbols() {
        let src = "<?php\nnamespace App;\n/** Doc */\nfinal class A extends B implements C { use T; public static ?int $x = 1; public function f(int $a): static {} }\n";
        let p = PathBuf::from("/p/A.php");
        let syms = extract(src, Arc::new(p.clone()), true);
        let bytes = encode("s1", &[(p.clone(), 7, 9, &syms)]);
        assert!(decode(&bytes, "s2").is_none());
        let back = decode(&bytes, "s1").unwrap();
        let c = &back[&p];
        assert_eq!((c.mtime, c.size), (7, 9));
        assert_eq!(c.symbols.len(), syms.len());
        for (a, b) in c.symbols.iter().zip(&syms) {
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
        }
        assert!(decode(&bytes[..bytes.len() - 3], "s1").is_none());
    }
}
