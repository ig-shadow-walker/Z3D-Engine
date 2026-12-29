//! The editor window: a page in the person's browser, served from here to this computer only.
//!
//! `z3d animate open` starts this server in the background (one for a game) and opens its page. The
//! page shows the model and sends the same operations as `z3d animate do`; all the maths stays in
//! the CLI. The server watches the animation files, so what an agent changes shows at once, and what
//! the person looks at is written down for `z3d animate info`.
//!
//! Only pages with the secret in their address get an answer, and only over this computer's own
//! address, so no website and no other program's page can read or change the game.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::doc::Store;
use super::names::Part;
use super::ops::{self, Cursor};
use super::pose::Pose;
use super::props;
use super::rig::slot_name;
use super::work::Work;
use super::joints::Joints;
use super::{check, retarget, stances, weigh};

/// How long the server stays after its last page is closed.
const IDLE: Duration = Duration::from_secs(600);

const PAGE: &[(&str, &str, &[u8])] = &[
    ("", "text/html; charset=utf-8", include_bytes!("page/index.html")),
    ("style.css", "text/css; charset=utf-8", include_bytes!("page/style.css")),
    ("app.js", "text/javascript; charset=utf-8", include_bytes!("page/app.js")),
    ("core.js", "text/javascript; charset=utf-8", include_bytes!("page/core.js")),
    ("view.js", "text/javascript; charset=utf-8", include_bytes!("page/view.js")),
    ("timeline.js", "text/javascript; charset=utf-8", include_bytes!("page/timeline.js")),
    ("weights.js", "text/javascript; charset=utf-8", include_bytes!("page/weights.js")),
    ("panels.js", "text/javascript; charset=utf-8", include_bytes!("page/panels.js")),
    ("three.js", "text/javascript; charset=utf-8", include_bytes!("page/three/three.js")),
    ("licences.txt", "text/plain; charset=utf-8", include_bytes!("NOTICE.md")),
];

fn note(project: &Path) -> PathBuf {
    project.join(".z3d/animate/window.json")
}

/// The game's running server: its port and secret, when it answers.
fn running(project: &Path) -> Option<(u16, String)> {
    let v: Value = serde_json::from_slice(&std::fs::read(note(project)).ok()?).ok()?;
    let (port, key) = (v["port"].as_u64()? as u16, v["key"].as_str()?.to_string());
    (ask(port, "GET", &format!("/{key}/api/hello"))? == "z3d animate").then_some((port, key))
}

/// A short question to the server.
fn ask(port: u16, method: &str, path: &str) -> Option<String> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok()?;
    let mut text = String::new();
    s.read_to_string(&mut text).ok()?;
    text.starts_with("HTTP/1.1 200").then(|| text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()))?
}

/// Starts the server if it isn't running, and gives the page's address.
pub fn open(project: &Path, name: Option<&str>) -> Result<String, String> {
    let address = |(port, key): (u16, String)| format!("http://127.0.0.1:{port}/{key}/{}", name.map(|n| format!("#{n}")).unwrap_or_default());
    if let Some(s) = running(project) {
        return Ok(address(s));
    }
    let exe = std::env::current_exe().map_err(|e| format!("can't find z3d itself: {e}"))?;
    let folder = project.join(".z3d/animate");
    std::fs::create_dir_all(&folder).map_err(|e| format!("can't make {}: {e}", folder.display()))?;
    let log_path = folder.join("window.log");
    let log = std::fs::File::create(&log_path).map_err(|e| format!("can't write {}: {e}", log_path.display()))?;
    let mut command = std::process::Command::new(exe);
    command.args(["animate", "serve"]).current_dir(project).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
    // It outlives this command.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without a console window of its own.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| format!("can't start the window's server: {e}"))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(s) = running(project) {
            return Ok(address(s));
        }
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Err(format!("the window's server didn't start: {}", std::fs::read_to_string(&log_path).unwrap_or_default().trim()))
}

pub fn close(project: &Path) -> bool {
    running(project).is_some_and(|(port, key)| ask(port, "POST", &format!("/{key}/api/close")).is_some())
}

/// What the person's window shows of a file, when one is open.
pub fn seeing(project: &Path, store: &Store) -> Option<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(store.seen()).ok()?).ok()?;
    running(project).map(|_| v)
}

struct Opened {
    work: Work,
    text: String,
    /// A stroke of the brush is under way: the weights aren't the file's.
    painting: bool,
}

struct Server {
    project: PathBuf,
    key: String,
    port: u16,
    files: Mutex<HashMap<String, Arc<Mutex<Opened>>>>,
    pages: AtomicUsize,
    /// When something last happened with no page open.
    quiet: Mutex<Instant>,
}

enum Reply {
    Json(Value),
    Bytes(&'static str, Vec<u8>),
}

struct Ask {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Ask {
    fn get(&self, k: &str) -> Result<&str, String> {
        self.query.get(k).map(String::as_str).ok_or_else(|| format!("{k} is missing"))
    }

    fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body).map_err(|e| format!("that isn't JSON: {e}"))
    }
}

pub fn serve(project: &Path) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("can't open a port: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let server = Arc::new(Server { project: project.to_path_buf(), key: crate::zetta::login::random_state(), port, files: Mutex::default(), pages: AtomicUsize::new(0), quiet: Mutex::new(Instant::now()) });
    let path = note(project);
    super::doc::replace(&path, json!({ "port": port, "key": server.key, "pid": std::process::id() }).to_string().as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    {
        let server = server.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                if server.pages.load(Ordering::Relaxed) == 0 && server.quiet.lock().unwrap().elapsed() > IDLE {
                    server.leave();
                }
            }
        });
    }
    for stream in listener.incoming().flatten() {
        let server = server.clone();
        std::thread::spawn(move || {
            let _ = server.answer(stream);
        });
    }
    Ok(())
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(bytes.len()), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn send(s: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self' blob: data:; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' blob:; style-src 'self' 'unsafe-inline'\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    s.write_all(body)
}

impl Server {
    fn leave(&self) -> ! {
        // Not another server's note, should one have taken over.
        if std::fs::read_to_string(note(&self.project)).is_ok_and(|t| t.contains(&self.key)) {
            let _ = std::fs::remove_file(note(&self.project));
        }
        std::process::exit(0);
    }

    fn answer(&self, mut stream: TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        stream.set_nodelay(true)?;
        let mut from = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        // Nothing here has long lines; a program that sends them isn't our page.
        (&mut from).take(16_384).read_line(&mut line)?;
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let mut headers: HashMap<String, String> = HashMap::new();
        for _ in 0..100 {
            let mut line = String::new();
            (&mut from).take(16_384).read_line(&mut line)?;
            match line.trim_end().split_once(':') {
                Some((k, v)) => headers.insert(k.to_lowercase(), v.trim().to_string()),
                None => break,
            };
        }
        let own = [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)];
        let ours = headers.get("host").is_some_and(|h| own.contains(h)) && headers.get("origin").is_none_or(|o| own.iter().any(|h| *o == format!("http://{h}")));
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let Some(rest) = path.strip_prefix('/').and_then(|p| p.strip_prefix(self.key.as_str())).and_then(|p| p.strip_prefix('/')).filter(|_| ours) else {
            return send(&mut stream, "404 Not Found", "text/plain", b"Open this window with `z3d animate open`.");
        };
        let length: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        if length > 512 << 20 {
            return send(&mut stream, "413 Content Too Large", "text/plain", b"too big");
        }
        let mut body = Vec::new();
        from.take(length as u64).read_to_end(&mut body)?;
        *self.quiet.lock().unwrap() = Instant::now();
        let ask = Ask { method, path: rest.to_string(), query: query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect(), body };
        if let Some((_, kind, bytes)) = PAGE.iter().find(|p| p.0 == rest) {
            // While working on the page itself: its files straight from this folder.
            let fresh = std::env::var_os("Z3D_ANIMATE_PAGE").and_then(|d| std::fs::read(Path::new(&d).join(if rest.is_empty() { "index.html" } else { rest })).ok());
            return send(&mut stream, "200 OK", kind, fresh.as_deref().unwrap_or(bytes));
        }
        match rest {
            "api/hello" => return send(&mut stream, "200 OK", "text/plain", b"z3d animate"),
            "api/events" => return self.events(stream, &ask),
            "api/close" if ask.method == "POST" => {
                send(&mut stream, "200 OK", "text/plain", b"closed")?;
                self.leave();
            }
            _ => {}
        }
        // A mistake in one request must not end the window.
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle(&ask))).unwrap_or_else(|_| Err("something broke in z3d while doing that (the details are in .z3d/animate/window.log)".into()));
        match made {
            Ok(Reply::Json(v)) => send(&mut stream, "200 OK", "application/json", v.to_string().as_bytes()),
            Ok(Reply::Bytes(kind, b)) => send(&mut stream, "200 OK", kind, &b),
            Err(e) => send(&mut stream, "400 Bad Request", "application/json", json!({ "error": e }).to_string().as_bytes()),
        }
    }

    /// Tells a page whenever its file, or the list of files, changes.
    fn events(&self, mut stream: TcpStream, ask: &Ask) -> std::io::Result<()> {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
        self.pages.fetch_add(1, Ordering::Relaxed);
        let store = ask.query.get("file").filter(|f| super::good_name(f).is_ok()).map(|f| Store::new(&self.project, f));
        let stamp = |p: &Path| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        // The model too: weights are changed in it.
        let mut own = store.as_ref().map(|s| (stamp(&s.path), self.project.join(s.load().map(|d| d.model).unwrap_or_default())));
        let mut look = || {
            let file = store.as_ref().and_then(|s| stamp(&s.path));
            if let (Some(s), Some(o)) = (&store, &mut own)
                && o.0 != file
            {
                *o = (file, self.project.join(s.load().map(|d| d.model).unwrap_or_default()));
            }
            ((file, own.as_ref().and_then(|o| stamp(&o.1))), super::files(&self.project))
        };
        let mut last = look();
        let mut beat = Instant::now();
        let done = (|| loop {
            std::thread::sleep(Duration::from_millis(120));
            let now = look();
            if now != last {
                let what = if now.0 != last.0 { "file" } else { "files" };
                last = now;
                write!(stream, "data: {what}\n\n")?;
            } else if beat.elapsed() > Duration::from_secs(4) {
                // Also how a closed page is noticed.
                beat = Instant::now();
                stream.write_all(b": still here\n\n")?;
            }
            stream.flush()?;
        })();
        self.pages.fetch_sub(1, Ordering::Relaxed);
        *self.quiet.lock().unwrap() = Instant::now();
        done
    }

    /// The file as it is now, opened.
    fn opened(&self, name: &str) -> Result<(Store, Arc<Mutex<Opened>>), String> {
        super::good_name(name)?;
        let store = super::store(&self.project, Some(name))?;
        let text = store.text()?;
        let known = self.files.lock().unwrap().get(name).cloned();
        if let Some(o) = known {
            // A panic while it was held can't have left the file itself half changed.
            let mut held = o.lock().unwrap_or_else(|e| e.into_inner());
            if !held.work.stale() {
                if held.text != text {
                    let doc = store.load()?;
                    held.work.set_doc(doc)?;
                    held.text = text;
                }
                drop(held);
                return Ok((store, o));
            }
        }
        let work = Work::open(&self.project, &store)?;
        let o = Arc::new(Mutex::new(Opened { work, text, painting: false }));
        self.files.lock().unwrap().insert(name.to_string(), o.clone());
        Ok((store, o))
    }

    fn handle(&self, a: &Ask) -> Result<Reply, String> {
        let post = a.method == "POST";
        match (a.path.as_str(), post) {
            ("api/files", false) => {
                let game = self.project.file_name().unwrap_or_default().to_string_lossy().to_string();
                return Ok(Reply::Json(json!({ "game": game, "files": super::files(&self.project), "models": models(&self.project) })));
            }
            ("api/ops", false) => return Ok(Reply::Json(super::describe(None)?)),
            ("api/new", true) => {
                let v = a.json()?;
                let (name, model) = (v["name"].as_str().unwrap_or_default(), v["model"].as_str().unwrap_or_default());
                super::create(&self.project, name, model, v["takes"].as_bool().unwrap_or(false), None, "person")?;
                return Ok(Reply::Json(json!({ "name": name })));
            }
            _ => {}
        }
        let (store, opened) = self.opened(a.get("file")?)?;
        let mut held = opened.lock().unwrap_or_else(|e| e.into_inner());
        let o = &mut *held;
        if o.painting && a.path != "api/brush" {
            o.work.forget_weights();
            o.painting = false;
        }
        let frame = a.query.get("frame").and_then(|f| f.parse::<i32>().ok()).unwrap_or(0);
        let clip = a.query.get("clip").and_then(|c| o.work.doc.clip(c));
        let shown = a.query.get("clip").map(String::as_str);
        let cursor = || Cursor { clip: clip.map(|c| o.work.doc.clips[c].name.clone()), frame };
        Ok(match (a.path.as_str(), post) {
            ("api/state", false) => Reply::Json(state(&store, &o.work, shown)),
            ("api/rig", false) => Reply::Json(rig(&o.work)),
            ("api/model", false) => Reply::Bytes("model/gltf-binary", o.work.scene.to_glb()),
            ("api/prop", false) => {
                let p = o.work.doc.props.iter().find(|p| Some(&p.name) == a.query.get("name")).ok_or("no such prop")?;
                Reply::Bytes("model/gltf-binary", o.work.things[&p.name].scene.to_glb())
            }
            ("api/bake", false) => {
                let rest = super::clip::Clip::empty("rest", 30, 1);
                let c = clip.map_or(&rest, |c| &o.work.doc.clips[c]);
                Reply::Bytes("application/octet-stream", bake(&o.work, c, 0..=c.length))
            }
            // The skin: its parts, then for every point where it rests (three numbers) and what holds it.
            ("api/skin", false) => {
                let joints = Joints::new(&o.work.rig);
                let poses: Vec<String> = stances::tests(&joints).into_iter().map(|s| s.name).collect();
                let skin = o.work.skin()?;
                let parts: Vec<Value> = skin.parts.iter().map(|p| json!({ "name": p.name, "mesh": p.mesh, "primitive": p.primitive, "start": p.start, "count": p.count })).collect();
                let head = json!({ "parts": parts, "shape": skin.shape(), "poses": poses }).to_string();
                let mut out = (head.len() as u32).to_le_bytes().to_vec();
                out.extend(head.bytes());
                out.resize(out.len().next_multiple_of(4), 0);
                skin.rest.iter().for_each(|p| p.to_array().iter().for_each(|x| out.extend(x.to_le_bytes())));
                skin.held.iter().for_each(|h| held_bytes(h, &mut out));
                Reply::Bytes("application/octet-stream", out)
            }
            ("api/weights", false) => {
                let check = o.work.judge()?;
                let mut v = weigh::summary(&mut o.work, &check, 60)?;
                v["poses"] = json!(check.poses);
                Reply::Json(v)
            }
            // A test pose, or the frame a trouble is worst in when that's no clip here.
            ("api/stance", false) => {
                let list = match a.query.get("trouble") {
                    Some(t) => {
                        let t = o.work.judge()?.find(t).cloned().ok_or("that trouble is gone")?;
                        o.work.stances(&[], Some(&t))?
                    }
                    None => o.work.stances(&[a.get("name")?.to_string()], None)?,
                };
                let s = list.first().ok_or("no such pose")?;
                let mut out = Vec::new();
                bake_pose(&o.work, &s.pose, None, 0.0, &mut out);
                Reply::Bytes("application/octet-stream", out)
            }
            // Dabs of a stroke while it's painted. Only the points they changed come back, and nothing
            // is kept until the whole stroke comes as an operation.
            ("api/brush", true) => {
                let op = a.json()?;
                let was = o.work.skin()?.held.clone();
                o.painting = true;
                weigh::strokes(&mut o.work, &ops::Args(op.as_object().ok_or("an operation")?))?;
                let mut out = Vec::new();
                for (v, (now, _)) in o.work.skin()?.held.iter().zip(&was).enumerate().filter(|(_, (now, was))| now != was) {
                    out.extend((v as u32).to_le_bytes());
                    held_bytes(now, &mut out);
                }
                Reply::Bytes("application/octet-stream", out)
            }
            ("api/pose", false) => {
                let c = &o.work.doc.clips[clip.ok_or("no such clip")?];
                Reply::Json(pose(&o.work, c, frame))
            }
            ("api/check", false) => Reply::Json(check::check(&o.work.rig, &o.work.doc.clips[clip.ok_or("no such clip")?], &o.work.limbs)),
            ("api/measure", false) => Reply::Json(o.work.measure(&o.work.doc.clips[clip.ok_or("no such clip")?], a.get("of")?)?),
            ("api/picture", false) => {
                let c = &o.work.doc.clips[clip.ok_or("no such clip")?];
                let p = c.pictures.iter().find(|p| p.f == frame).ok_or("no picture on this frame")?;
                Reply::Bytes("image/*", std::fs::read(self.project.join(&p.file)).map_err(|e| format!("can't read {}: {e}", p.file))?)
            }
            // One frame as it would be after some operations, without keeping them: what shows
            // while something is dragged.
            ("api/preview", true) => {
                let list = a.json()?;
                let mut cur = cursor();
                let before = o.work.doc.clone();
                let done = ops::run(&mut o.work, &mut cur, list.as_array().ok_or("a list of operations")?);
                let bytes = done.map(|_| {
                    let c = o.work.pick(cur.clip.as_deref()).map(|c| o.work.doc.clips[c].clone());
                    c.map(|c| bake(&o.work, &c, frame..=frame)).unwrap_or_default()
                });
                o.work.set_doc(before)?;
                o.work.forget_weights();
                Reply::Bytes("application/octet-stream", bytes?)
            }
            ("api/do", true) => {
                let list = a.json()?;
                let mut cur = cursor();
                let done = super::change(&store, &mut o.work, &mut cur, list.as_array().ok_or("a list of operations")?, "person")?;
                o.text = store.text()?;
                Reply::Json(json!({ "done": done, "clip": cur.clip, "frame": cur.frame, "state": state(&store, &o.work, cur.clip.as_deref().or(shown)) }))
            }
            ("api/undo", true) => {
                let steps = a.get("steps")?.parse().map_err(|_| "steps is a number")?;
                let (done, note) = super::step_back(&store, &mut o.work, steps)?;
                o.text = store.text()?;
                Reply::Json(json!({ "done": done, "note": note, "state": state(&store, &o.work, shown) }))
            }
            // A file dropped on the window: kept with the history, so importing it can be redone.
            ("api/drop", true) => {
                let name = a.get("name")?.rsplit(['/', '\\']).next().unwrap_or_default().trim_start_matches('.').to_string();
                if name.is_empty() {
                    return Err("the file has no name".into());
                }
                let path = store.dropped().join(name);
                super::doc::replace(&path, &a.body)?;
                Reply::Json(json!({ "path": path }))
            }
            // Where the person is, for `z3d animate info`.
            ("api/see", true) => {
                super::doc::replace(&store.seen(), a.json()?.to_string().as_bytes())?;
                Reply::Json(json!({}))
            }
            _ => return Err(format!("nothing here called {}", a.path)),
        })
    }
}

/// The game's models that could be animated: not the motion written from the animation files.
fn models(project: &Path) -> Vec<String> {
    let written: Vec<PathBuf> = super::files(project).iter().map(|n| project.join(super::assets(project)).join(format!("animations/{n}.glb"))).collect();
    let mut out = Vec::new();
    let mut todo = vec![project.join(super::assets(project))];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().and_then(|x| x.to_str()).is_some_and(|x| ["glb", "gltf", "fbx"].contains(&x.to_lowercase().as_str()))
                && !written.contains(&path)
                && let Ok(p) = path.strip_prefix(project)
            {
                out.push(p.to_string_lossy().replace('\\', "/"));
            }
        }
        if out.len() > 2000 {
            break;
        }
    }
    out.sort();
    out
}

/// The file as the page needs it: everything but the keys' values, and the keys of one clip only,
/// since recorded clips have one on every frame.
fn state(store: &Store, work: &Work, shown: Option<&str>) -> Value {
    let h = store.history();
    let from = h.steps.len().saturating_sub(60);
    let steps: Vec<Value> = h.steps[from..].iter().map(|s| json!({ "what": s.label, "by": s.who, "time": s.time, "clip": s.at.as_ref().map(|a| &a.0), "frame": s.at.as_ref().map(|a| a.1) })).collect();
    let clips: Vec<Value> = work
        .doc
        .clips
        .iter()
        .map(|c| {
            let mut m = c.head();
            m.insert("pin_ends".into(), json!(c.pins.iter().map(|p| c.pin_end(p)).collect::<Vec<_>>()));
            m.insert("keys".into(), json!(c.key_count()));
            Value::Object(m)
        })
        .collect();
    let keys: Option<serde_json::Map<String, Value>> = shown.and_then(|c| work.doc.clip(c)).map(|c| {
        let key = |k: &super::curve::Key| if k.e == super::curve::Ease::Auto { json!([k.f]) } else { json!([k.f, k.e.name()]) };
        work.doc.clips[c].tracks.iter().map(|(id, t)| (id.to_string(), t.iter().map(key).collect())).collect()
    });
    let rest = Pose::rest(&work.rig);
    json!({
        "file": store.name, "model": work.doc.model, "model_at": work.stamped(), "out": work.doc.out, "clips": clips, "shown": shown, "keys": keys, "steps": steps, "at": h.at as i64 - from as i64, "can_undo": h.at > 0, "can_redo": h.at + 1 < h.steps.len(),
        "limbs": work.limbs.iter().map(|l| json!({ "id": l.id, "kind": format!("{:?}", l.kind).to_lowercase(), "side": l.side.name(), "bones": l.bones() })).collect::<Vec<_>>(),
        "props": work.doc.props.iter().map(|p| work.prop_info(p, &rest)).collect::<Vec<_>>(),
    })
}

/// What doesn't change while the model stays the same.
fn rig(work: &Work) -> Value {
    let r = &work.rig;
    let slots: HashMap<usize, String> = r.human.iter().map(|(s, i)| (*i, slot_name(*s))).collect();
    let fingers: Vec<usize> = r.human.iter().filter(|((_, p), _)| matches!(p, Part::Finger(..))).map(|(_, i)| *i).collect();
    json!({
        "nodes": r.nodes.iter().enumerate().map(|(i, n)| json!({ "key": n.key, "label": n.label, "file": n.file, "parent": n.parent, "up": n.up, "bone": n.bone, "body": slots.get(&i), "finger": fingers.contains(&i), "moves": r.can_move(i) })).collect::<Vec<_>>(),
        "shapes": r.shapes.iter().map(|s| json!({ "name": s.name, "places": s.places })).collect::<Vec<_>>(),
        "left": r.left.to_array(), "forward": r.forward.to_array(), "height": r.height, "floor": r.floor, "metre": r.metre, "hips": r.hips(),
        "takes": work.scene.takes().iter().filter(|t| t.seconds() > 0.0).map(|t| json!({ "name": t.name, "fps": retarget::rate(t) })).collect::<Vec<_>>(),
    })
}

/// Every node's place, turn, size and position in the scene, then the face shapes, then the props'
/// places (all zero when one isn't there), for each frame: 13 numbers a node, 1 a shape, 16 a prop.
fn bake(work: &Work, clip: &super::clip::Clip, frames: std::ops::RangeInclusive<i32>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for f in frames {
        bake_pose(work, &work.pose(clip, f as f64), Some(clip), f as f64, &mut out);
    }
    out
}

fn bake_pose(work: &Work, pose: &Pose, clip: Option<&super::clip::Clip>, frame: f64, out: &mut Vec<u8>) {
    let mut put = |v: f64| out.extend((v as f32).to_le_bytes());
    for (t, m) in pose.local.iter().zip(&pose.world) {
        t.p.to_array().into_iter().chain(t.q.to_array()).chain(t.s.to_array()).chain(m.w_axis.truncate().to_array()).for_each(&mut put);
    }
    pose.shapes.iter().copied().for_each(&mut put);
    for p in &work.doc.props {
        match clip.and_then(|c| props::place(&work.rig, pose, p, c, frame)) {
            Some(m) => (m * work.things[&p.name].stand).to_cols_array().into_iter().for_each(&mut put),
            None => (0..16).for_each(|_| put(0.0)),
        }
    }
}

/// Four bones (their place in the list of nodes) and four shares.
fn held_bytes(h: &super::skin::Held, out: &mut Vec<u8>) {
    h.bones.iter().for_each(|b| out.extend(b.to_le_bytes()));
    h.shares.iter().for_each(|s| out.extend(s.to_le_bytes()));
}

/// The numbers the window's fields show for a frame.
fn pose(work: &Work, clip: &super::clip::Clip, frame: i32) -> Value {
    let (pose, missed) = Pose::of(&work.rig, clip, frame as f64, &work.limbs);
    let hands: serde_json::Map<String, Value> = super::names::SIDES
        .into_iter()
        .filter(|s| work.rig.slot(*s, Part::Finger(1, 1)).is_some())
        .map(|s| (s.name().to_string(), super::hands::read_hand(&work.rig, &pose, s).iter().map(|f| json!({ "bend": f.bend, "spread": f.spread })).collect()))
        .collect();
    json!({
        "bones": work.rig.bones().map(|i| (i.to_string(), json!({ "at": work.rig.from_scene(pose.at(i)), "turn": work.turn(&pose, i) }))).collect::<serde_json::Map<_, _>>(),
        "hands": hands, "missed": missed, "between": clip.poses_around(frame as f64),
    })
}
