//! A local HTTP server for tests of clients whose services need keys: `aes-assets`' image-to-3D
//! clients and `aes-agent`'s LLM clients include it through `#[path]`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

/// One request as the server saw it.
#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("a JSON body")
    }
}

/// What the server answers: status, content type, body.
pub type Response = (u16, &'static str, Vec<u8>);

/// Answers `n` requests, one per connection, with `answer(request, base URL)`. Returns the base
/// URL and a channel that yields each request after it is answered.
pub fn serve(
    n: usize,
    mut answer: impl FnMut(&Request, &str) -> Response + Send + 'static,
) -> (String, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let at = base.clone();
    thread::spawn(move || {
        for _ in 0..n {
            let (stream, _) = listener.accept().unwrap();
            let mut r = BufReader::new(stream);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut words = line.split_whitespace();
            let (method, path) = (words.next().unwrap().to_string(), words.next().unwrap().to_string());
            let mut headers = vec![];
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let Some((k, v)) = h.trim_end().split_once(": ") else { break };
                headers.push((k.to_string(), v.to_string()));
            }
            let len = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length"));
            let mut req_body = vec![0; len.map_or(0, |(_, v)| v.parse().unwrap())];
            r.read_exact(&mut req_body).unwrap();
            let mut stream = r.into_inner();
            let req = Request { method, path, headers, body: req_body };
            let (status, kind, body) = answer(&req, &at);
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            tx.send(req).unwrap();
        }
    });
    (base, rx)
}
