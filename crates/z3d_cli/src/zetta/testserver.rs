//! A stand-in Zetta 3D API for tests: answers canned responses by method and path and records
//! every request (headers and body), so tests can check what z3d sends without a real account.
//!
//! ```ignore
//! let server = TestServer::start(vec![Route::json("POST", "/api/3d/quote", json!({"credits": 42, "lines": []}))]);
//! let client = server.client();
//! ...
//! let sent = server.requests();
//! assert_eq!(sent[0].json()["engine"], "n25");
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::client::Client;
use super::credentials::Profile;

/// A canned answer.
#[derive(Clone, Debug)]
pub struct Route {
    pub method: String,
    /// The path to answer (without the query); a trailing `*` matches anything after it.
    pub path: String,
    pub status: u16,
    pub body: String,
    pub content_type: String,
    /// Answer this many times, then fall through to the next matching route (0: always).
    pub times: usize,
}

impl Route {
    pub fn json(method: &str, path: &str, body: Value) -> Route {
        Route { method: method.into(), path: path.into(), status: 200, body: body.to_string(), content_type: "application/json".into(), times: 0 }
    }

    pub fn status(mut self, status: u16) -> Route {
        self.status = status;
        self
    }

    pub fn bytes(method: &str, path: &str, body: &str) -> Route {
        Route { method: method.into(), path: path.into(), status: 200, body: body.into(), content_type: "application/octet-stream".into(), times: 0 }
    }

    pub fn times(mut self, n: usize) -> Route {
        self.times = n;
        self
    }

    fn matches(&self, method: &str, path: &str) -> bool {
        self.method.eq_ignore_ascii_case(method) && if let Some(prefix) = self.path.strip_suffix('*') { path.starts_with(prefix) } else { self.path == path }
    }
}

/// A request the server received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    /// The path with its query.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub struct TestServer {
    pub base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl TestServer {
    /// Starts answering on a free port (until the test ends).
    pub fn start(routes: Vec<Route>) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let routes = Arc::new(Mutex::new(routes.into_iter().map(|r| (r, 0usize)).collect::<Vec<_>>()));
        let record = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("").to_string();
                let mut headers = Vec::new();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        let (k, v) = (k.trim().to_string(), v.trim().to_string());
                        if k.eq_ignore_ascii_case("content-length") {
                            length = v.parse().unwrap_or(0);
                        }
                        headers.push((k, v));
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let path = target.split('?').next().unwrap_or("").to_string();
                record.lock().unwrap().push(Seen { method: method.clone(), target: target.clone(), headers, body });
                let answer = {
                    let mut routes = routes.lock().unwrap();
                    let found = routes.iter_mut().find(|(r, used)| r.matches(&method, &path) && (r.times == 0 || *used < r.times));
                    found.map(|(r, used)| {
                        *used += 1;
                        r.clone()
                    })
                };
                let (status, body, content_type) = match answer {
                    Some(r) => (r.status, r.body, r.content_type),
                    None => (404, format!("{{\"statusCode\":404,\"message\":\"No test route for {method} {path}\"}}"), "application/json".to_string()),
                };
                let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = stream.flush();
            }
        });
        TestServer { base, seen }
    }

    /// A profile pointing at this server (its API under /api).
    pub fn profile(&self) -> Profile {
        Profile { name: "test".into(), api_url: format!("{}/api", self.base), site_url: self.base.clone() }
    }

    /// A client signed in with a session token, talking to this server.
    pub fn client(&self) -> Client {
        Client::with_token(self.profile(), "test-session-token")
    }

    /// Everything received so far.
    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The last request to a path (without the query).
    pub fn last(&self, method: &str, path: &str) -> Option<Seen> {
        self.requests().into_iter().rev().find(|s| s.method.eq_ignore_ascii_case(method) && s.path() == path)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::client::Req;
    use super::*;

    #[test]
    fn requests_carry_z3ds_name_and_the_sign_in() {
        let server = TestServer::start(vec![Route::json("GET", "/api/auth/me", json!({ "user": { "email": "a@b.c", "paymentPlan": "creator" } })), Route::json("POST", "/api/3d/quote", json!({ "credits": 42 }))]);
        let client = server.client();
        assert_eq!(client.get("/auth/me").unwrap()["user"]["paymentPlan"], "creator");
        client.post("/3d/quote", Req::body(json!({ "engine": "n25" })).key("k-1")).unwrap();
        let me = server.last("GET", "/api/auth/me").unwrap();
        assert_eq!(me.header("x-zetta-client"), Some("z3d"));
        assert_eq!(me.header("authorization"), Some("Bearer test-session-token"));
        let quote = server.last("POST", "/api/3d/quote").unwrap();
        assert_eq!(quote.json()["engine"], "n25");
        assert_eq!(quote.header("idempotency-key"), Some("k-1"));
        let missing = client.get("/nope").unwrap_err();
        assert_eq!(missing.code, "NOT_FOUND");
    }
}
