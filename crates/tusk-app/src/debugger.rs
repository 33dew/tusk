use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crate::runtime::Runtime;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub level: usize,
    pub file: PathBuf,
    pub line: usize,
    pub func: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Var {
    pub name: String,
    pub fullname: String,
    pub kind: String,
    pub class: Option<String>,
    pub value: String,
    pub num_children: usize,
    pub children: Vec<Var>,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Run,
    StepOver,
    StepInto,
    StepOut,
    Stop,
    Eval(String),
    Expand(String),
    SelectFrame(usize),
    SetBreakpoints(BTreeMap<PathBuf, Vec<usize>>),
}

#[derive(Clone, Debug)]
pub enum Event {
    Listening(u16),
    ListenFailed(String),
    Connected { file: PathBuf },
    Running,
    Break { frames: Vec<Frame>, vars: Vec<Var>, exception: Option<String> },
    FrameVars { level: usize, vars: Vec<Var> },
    Expanded { fullname: String, var: Var },
    EvalResult { expr: String, result: Result<Var, String> },
    Ended,
}

pub fn encode_command(tx: usize, name: &str, args: &str, data: Option<&str>) -> Vec<u8> {
    let mut s = format!("{name} -i {tx}");
    if !args.is_empty() {
        s.push(' ');
        s.push_str(args);
    }
    if let Some(d) = data {
        s.push_str(" -- ");
        s.push_str(&crate::runtime::base64(d.as_bytes()));
    }
    let mut b = s.into_bytes();
    b.push(0);
    b
}

pub fn read_packet(r: &mut impl BufRead) -> std::io::Result<String> {
    let mut len_buf = Vec::new();
    r.read_until(0, &mut len_buf)?;
    if len_buf.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "closed"));
    }
    len_buf.pop();
    let len: usize = String::from_utf8_lossy(&len_buf).trim().parse().map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad length"))?;
    let mut body = vec![0u8; len + 1];
    r.read_exact(&mut body)?;
    body.pop();
    Ok(String::from_utf8_lossy(&body).into_owned())
}

pub fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn uri_path(uri: &str) -> String {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    let bytes = p.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&p[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_b64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut buf = 0u32;
    let mut bits = 0;
    let mut out = Vec::new();
    for c in s.bytes() {
        let Some(v) = T.iter().position(|&x| x == c) else { continue };
        buf = buf << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_property(n: roxmltree::Node) -> Var {
    let attr = |k: &str| n.attribute(k).unwrap_or("").to_string();
    let text: String = n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
    let raw = if attr("encoding") == "base64" { decode_b64(text.trim()) } else { text.trim().to_string() };
    let kind = attr("type");
    let value = match kind.as_str() {
        "string" => format!("\"{raw}\""),
        "null" | "uninitialized" => "null".into(),
        "array" => format!("array({})", attr("numchildren")),
        "object" => attr("classname"),
        _ => raw,
    };
    Var {
        name: attr("name"),
        fullname: attr("fullname"),
        class: n.attribute("classname").map(String::from),
        num_children: attr("numchildren").parse().unwrap_or(0),
        children: n.children().filter(|c| c.has_tag_name("property")).map(parse_property).collect(),
        kind,
        value,
    }
}

pub fn parse_vars(xml: &str) -> Vec<Var> {
    roxmltree::Document::parse(xml).map(|d| d.root_element().children().filter(|c| c.has_tag_name("property")).map(parse_property).collect()).unwrap_or_default()
}

pub fn parse_stack(xml: &str, map: &dyn Fn(&str) -> PathBuf) -> Vec<Frame> {
    let Ok(d) = roxmltree::Document::parse(xml) else { return Vec::new() };
    d.root_element()
        .children()
        .filter(|c| c.has_tag_name("stack"))
        .map(|s| Frame {
            level: s.attribute("level").and_then(|l| l.parse().ok()).unwrap_or(0),
            file: map(&uri_path(s.attribute("filename").unwrap_or(""))),
            line: s.attribute("lineno").and_then(|l| l.parse::<usize>().ok()).unwrap_or(1).saturating_sub(1),
            func: s.attribute("where").unwrap_or("{main}").to_string(),
        })
        .collect()
}

pub struct Status {
    pub status: String,
    pub reason: String,
    pub exception: Option<String>,
    pub error: Option<String>,
}

pub fn parse_status(xml: &str) -> Status {
    let mut st = Status { status: String::new(), reason: String::new(), exception: None, error: None };
    if let Ok(d) = roxmltree::Document::parse(xml) {
        let r = d.root_element();
        st.status = r.attribute("status").unwrap_or("").to_string();
        st.reason = r.attribute("reason").unwrap_or("").to_string();
        for c in r.descendants() {
            if c.tag_name().name() == "message" && c.attribute("exception").is_some() {
                let msg: String = c.children().filter_map(|x| x.text()).collect();
                st.exception = Some(format!("{}: {}", c.attribute("exception").unwrap_or(""), msg.trim()));
            }
            if c.tag_name().name() == "error" {
                let msg: String = c.descendants().filter_map(|x| x.text()).collect();
                st.error = Some(msg.trim().to_string());
            }
        }
    }
    st
}

struct Conn {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    tx: usize,
}

impl Conn {
    fn send(&mut self, name: &str, args: &str, data: Option<&str>) -> std::io::Result<String> {
        self.tx += 1;
        let id = self.tx;
        self.writer.write_all(&encode_command(id, name, args, data))?;
        loop {
            let pkt = read_packet(&mut self.reader)?;
            if pkt.contains("<stream") {
                continue;
            }
            if pkt.contains(&format!("transaction_id=\"{id}\"")) {
                return Ok(pkt);
            }
        }
    }
}

pub struct Handle {
    pub cmds: Sender<Cmd>,
    pub events: Receiver<Event>,
}

pub fn listen(port: u16, root: PathBuf, rt: Runtime, breakpoints: BTreeMap<PathBuf, Vec<usize>>) -> Handle {
    let (ctx, crx) = channel::<Cmd>();
    let (etx, erx) = channel::<Event>();
    std::thread::spawn(move || {
        let listener = match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => l,
            Err(e) => {
                let _ = etx.send(Event::ListenFailed(format!("Port {port}: {e}")));
                return;
            }
        };
        let _ = listener.set_nonblocking(true);
        let _ = etx.send(Event::Listening(port));
        let mut bps = breakpoints;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if session(stream, &root, &rt, &mut bps, &crx, &etx).is_err() {
                        let _ = etx.send(Event::Ended);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    loop {
                        match crx.try_recv() {
                            Ok(Cmd::SetBreakpoints(b)) => bps = b,
                            Ok(_) => {}
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    });
    Handle { cmds: ctx, events: erx }
}

fn session(stream: TcpStream, root: &Path, rt: &Runtime, bps: &mut BTreeMap<PathBuf, Vec<usize>>, crx: &Receiver<Cmd>, etx: &Sender<Event>) -> std::io::Result<()> {
    let writer = stream.try_clone()?;
    let mut c = Conn { reader: BufReader::new(stream), writer, tx: 0 };
    let init = read_packet(&mut c.reader)?;
    let file = roxmltree::Document::parse(&init).map(|d| uri_path(d.root_element().attribute("fileuri").unwrap_or(""))).unwrap_or_default();
    let to_host = |remote: &str| rt.host_path(root, remote);
    let _ = etx.send(Event::Connected { file: to_host(&file) });
    for (k, v) in [("max_depth", "1"), ("max_children", "100"), ("max_data", "4096"), ("resolved_breakpoints", "1")] {
        c.send("feature_set", &format!("-n {k} -v {v}"), None)?;
    }
    let mut ids: Vec<String> = Vec::new();
    let set_bps = |c: &mut Conn, bps: &BTreeMap<PathBuf, Vec<usize>>, ids: &mut Vec<String>| -> std::io::Result<()> {
        for id in ids.drain(..) {
            c.send("breakpoint_remove", &format!("-d {id}"), None)?;
        }
        for (path, rows) in bps {
            let remote = rt.path_in(root, path);
            for r in rows {
                let resp = c.send("breakpoint_set", &format!("-t line -f {} -n {}", file_uri(&remote), r + 1), None)?;
                if let Some(id) = roxmltree::Document::parse(&resp).ok().and_then(|d| d.root_element().attribute("id").map(String::from)) {
                    ids.push(id);
                }
            }
        }
        c.send("breakpoint_set", "-t exception -x *", None).ok();
        Ok(())
    };
    set_bps(&mut c, bps, &mut ids)?;
    let mut next = Some(("run", String::new()));
    loop {
        if let Some((name, args)) = next.take() {
            let _ = etx.send(Event::Running);
            let resp = c.send(name, &args, None)?;
            let st = parse_status(&resp);
            if st.status == "stopping" || st.status == "stopped" {
                let _ = c.send("stop", "", None);
                let _ = etx.send(Event::Ended);
                return Ok(());
            }
            if st.status == "break" {
                let stack = c.send("stack_get", "", None)?;
                let frames = parse_stack(&stack, &to_host);
                let vars = parse_vars(&c.send("context_get", "-d 0 -c 0", None)?);
                let _ = etx.send(Event::Break { frames, vars, exception: st.exception });
            }
        }
        match crx.recv() {
            Ok(Cmd::Run) => next = Some(("run", String::new())),
            Ok(Cmd::StepOver) => next = Some(("step_over", String::new())),
            Ok(Cmd::StepInto) => next = Some(("step_into", String::new())),
            Ok(Cmd::StepOut) => next = Some(("step_out", String::new())),
            Ok(Cmd::Stop) => {
                let _ = c.send("stop", "", None);
                let _ = etx.send(Event::Ended);
                return Ok(());
            }
            Err(_) => {
                let _ = c.send("detach", "", None);
                let _ = etx.send(Event::Ended);
                return Ok(());
            }
            Ok(Cmd::Eval(expr)) => {
                let resp = c.send("eval", "", Some(&expr))?;
                let st = parse_status(&resp);
                let result = match st.error {
                    Some(e) => Err(e),
                    None => parse_vars(&resp).into_iter().next().ok_or_else(|| "No result".to_string()),
                };
                let _ = etx.send(Event::EvalResult { expr, result });
            }
            Ok(Cmd::Expand(fullname)) => {
                let resp = c.send("property_get", &format!("-n {} -d 0", shell_arg(&fullname)), None)?;
                if let Some(var) = parse_vars(&resp).into_iter().next() {
                    let _ = etx.send(Event::Expanded { fullname, var });
                }
            }
            Ok(Cmd::SelectFrame(level)) => {
                let vars = parse_vars(&c.send("context_get", &format!("-d {level} -c 0"), None)?);
                let _ = etx.send(Event::FrameVars { level, vars });
            }
            Ok(Cmd::SetBreakpoints(b)) => {
                *bps = b;
                set_bps(&mut c, bps, &mut ids)?;
            }
        }
    }
}

fn shell_arg(s: &str) -> String {
    if s.chars().any(|c| c.is_whitespace() || c == '"') { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) } else { s.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_reads_packets() {
        assert_eq!(encode_command(3, "eval", "", Some("1+1")), b"eval -i 3 -- MSsx\0".to_vec());
        let xml = "<?xml version=\"1.0\"?><init/>";
        let raw = format!("{}\0{}\0", xml.len(), xml);
        let mut r = BufReader::new(raw.as_bytes());
        assert_eq!(read_packet(&mut r).unwrap(), xml);
    }

    #[test]
    fn uri_roundtrip() {
        assert_eq!(file_uri("/var/www/a b.php"), "file:///var/www/a%20b.php");
        assert_eq!(uri_path("file:///var/www/a%20b.php"), "/var/www/a b.php");
    }

    #[test]
    fn parses_stack_and_properties() {
        let stack = r#"<response xmlns="urn:debugger_protocol_v1" command="stack_get" transaction_id="5"><stack where="App\Http\Controllers\X->index" level="0" type="file" filename="file:///var/www/api/app/X.php" lineno="12"/><stack where="{main}" level="1" type="file" filename="file:///var/www/api/public/index.php" lineno="20"/></response>"#;
        let frames = parse_stack(stack, &|p| PathBuf::from(p.replace("/var/www/api", "/p")));
        assert_eq!(frames[0], Frame { level: 0, file: "/p/app/X.php".into(), line: 11, func: "App\\Http\\Controllers\\X->index".into() });
        let ctx = r#"<response command="context_get" transaction_id="6"><property name="$name" fullname="$name" type="string" size="3" encoding="base64"><![CDATA[YWJj]]></property><property name="$items" fullname="$items" type="array" children="1" numchildren="2"><property name="0" fullname="$items[0]" type="int"><![CDATA[1]]></property></property><property name="$user" fullname="$user" type="object" classname="App\Models\User" children="1" numchildren="5"></property></response>"#;
        let vars = parse_vars(ctx);
        assert_eq!(vars[0].value, "\"abc\"");
        assert_eq!(vars[1].value, "array(2)");
        assert_eq!(vars[1].children[0].value, "1");
        assert_eq!(vars[2].value, "App\\Models\\User");
        let st = parse_status(r#"<response command="run" transaction_id="7" status="break" reason="exception"><xdebug:message xmlns:xdebug="https://xdebug.org/dbgp/xdebug" filename="file:///a.php" lineno="3" exception="RuntimeException"><![CDATA[boom]]></xdebug:message></response>"#);
        assert_eq!(st.status, "break");
        assert_eq!(st.exception.as_deref(), Some("RuntimeException: boom"));
    }

    fn packet(xml: &str) -> Vec<u8> {
        let mut v = format!("{}\0", xml.len()).into_bytes();
        v.extend_from_slice(xml.as_bytes());
        v.push(0);
        v
    }

    #[test]
    fn full_session_against_fake_engine() {
        let port = 19003 + (std::process::id() % 500) as u16;
        let mut bps = BTreeMap::new();
        bps.insert(PathBuf::from("/p/app/X.php"), vec![11]);
        let rt = Runtime::Compose { dir: "/p".into(), service: "api".into(), workdir: "/var/www/api".into() };
        let h = listen(port, PathBuf::from("/p"), rt, bps);
        assert!(matches!(h.events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Listening(_)));
        let engine = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(&packet(r#"<init fileuri="file:///var/www/api/public/index.php" idekey="TUSK"/>"#)).unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut seen = Vec::new();
            loop {
                let mut cmd = Vec::new();
                if r.read_until(0, &mut cmd).unwrap_or(0) == 0 {
                    break;
                }
                cmd.pop();
                let cmd = String::from_utf8(cmd).unwrap();
                let name = cmd.split_whitespace().next().unwrap().to_string();
                let id = cmd.split_whitespace().nth(2).unwrap().to_string();
                seen.push(cmd.clone());
                let body = match name.as_str() {
                    "run" if !seen.iter().any(|c| c.starts_with("step_over")) => format!(r#"<response command="run" transaction_id="{id}" status="break" reason="ok"/>"#),
                    "run" => format!(r#"<response command="run" transaction_id="{id}" status="stopping" reason="ok"/>"#),
                    "step_over" => format!(r#"<response command="step_over" transaction_id="{id}" status="break" reason="ok"/>"#),
                    "stack_get" => format!(r#"<response command="stack_get" transaction_id="{id}"><stack where="{{main}}" level="0" filename="file:///var/www/api/app/X.php" lineno="12"/></response>"#),
                    "context_get" => format!(r#"<response command="context_get" transaction_id="{id}"><property name="$a" fullname="$a" type="int"><![CDATA[42]]></property></response>"#),
                    "eval" => format!(r#"<response command="eval" transaction_id="{id}"><property type="int"><![CDATA[2]]></property></response>"#),
                    "breakpoint_set" => format!(r#"<response command="breakpoint_set" transaction_id="{id}" id="1"/>"#),
                    _ => format!(r#"<response command="{name}" transaction_id="{id}" success="1"/>"#),
                };
                s.write_all(&packet(&body)).unwrap();
                if name == "stop" {
                    break;
                }
            }
            seen
        });
        let mut got_break = 0;
        loop {
            match h.events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Break { frames, vars, .. } => {
                    got_break += 1;
                    assert_eq!(frames[0].file, PathBuf::from("/p/app/X.php"));
                    assert_eq!(frames[0].line, 11);
                    assert_eq!(vars[0].value, "42");
                    if got_break == 1 {
                        h.cmds.send(Cmd::Eval("1+1".into())).unwrap();
                    } else {
                        h.cmds.send(Cmd::Run).unwrap();
                    }
                }
                Event::EvalResult { result, .. } => {
                    assert_eq!(result.unwrap().value, "2");
                    h.cmds.send(Cmd::StepOver).unwrap();
                }
                Event::Ended => break,
                _ => {}
            }
        }
        let seen = engine.join().unwrap();
        assert_eq!(got_break, 2);
        assert!(seen.iter().any(|c| c.contains("breakpoint_set") && c.contains("-f file:///var/www/api/app/X.php -n 12")), "{seen:?}");
    }
}
