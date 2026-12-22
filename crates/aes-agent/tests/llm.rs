//! The HTTP clients against a local server that records each request.

use aesthetic_plusplus_agent::{Anthropic, LlmClient, Message, OpenAiCompatible, Part, Role};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

/// Answers one connection per reply (status, extra header lines, body), then stops.
/// Returns its URL and, once done, each request as its lowercased head and its JSON body.
fn serve(replies: Vec<(u16, &'static str, &'static str)>) -> (String, JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        replies
            .into_iter()
            .map(|(status, headers, reply)| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    head += &line.to_lowercase();
                }
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                    .unwrap_or(0);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
                (head, serde_json::from_slice(&body).unwrap())
            })
            .collect()
    });
    (url, handle)
}

fn claude(url: String) -> Anthropic {
    Anthropic::new(anthropic::Client::builder().api_key("key").base_url(url).build().unwrap()).unwrap()
}

fn conversation() -> Vec<Message> {
    vec![
        Message { role: Role::User, parts: vec![Part::Text("a brief".into())] },
        Message { role: Role::Assistant, parts: vec![Part::Text("a program".into())] },
        Message { role: Role::User, parts: vec![Part::Text("findings".into()), Part::Png(vec![1, 2, 3])] },
    ]
}

const CLAUDE_OK: &str = r#"{"id": "msg_1", "model": "claude-opus-5-5", "content": [{"type": "thinking", "thinking": "", "signature": "s"},
    {"type": "text", "text": "hello "}, {"type": "text", "text": "world"}],
    "stop_reason": "end_turn", "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "output_tokens": 3}}"#;

#[test]
fn claude_requests_carry_the_api_version_fallbacks_and_images_and_replies_keep_only_text() {
    let (url, server) = serve(vec![(200, "", CLAUDE_OK)]);
    let reply = claude(url).send("the system", &conversation()).unwrap();
    assert_eq!((reply.text.as_str(), reply.input_tokens, reply.output_tokens), ("hello world", 15, 3));

    let (head, body) = server.join().unwrap().remove(0);
    for line in [
        "post /v1/messages",
        "authorization: bearer key",
        "anthropic-version: 2026-10-21",
        "anthropic-beta: server-side-fallback-2026-07-01",
        "content-type: application/json",
    ] {
        assert!(head.contains(line), "{line} missing from\n{head}");
    }
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["system"], "the system");
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["output_config"]["effort"], "high");
    assert_eq!(body["fallbacks"], "default");
    assert!(body.get("temperature").is_none() && body.get("top_p").is_none());
    let roles: Vec<&str> = body["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    let image = &body["messages"][2]["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["source"]["media_type"], "image/png");
    assert_eq!(image["source"]["data"], "AQID");
}

#[test]
fn a_refusal_is_an_error() {
    let refusal = r#"{"id": "msg_1", "model": "claude-opus-5-5", "content": [], "stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"},
        "usage": {"input_tokens": 1, "output_tokens": 0}}"#;
    let (url, _server) = serve(vec![(200, "", refusal)]);
    let err = claude(url).send("s", &conversation()).unwrap_err();
    assert!(err.starts_with("refused"), "{err}");
}

#[test]
fn an_overloaded_server_is_tried_again_after_its_retry_after() {
    let overloaded = r#"{"type": "error", "error": {"type": "overloaded_error"}}"#;
    let (url, server) = serve(vec![(529, "retry-after: 0\r\n", overloaded), (200, "", CLAUDE_OK)]);
    assert_eq!(claude(url).send("s", &conversation()).unwrap().text, "hello world");
    assert_eq!(server.join().unwrap().len(), 2);
}

#[test]
fn a_bad_request_is_not_tried_again() {
    let bad = r#"{"type": "error", "error": {"type": "invalid_request_error", "message": "no"}}"#;
    let (url, server) = serve(vec![(400, "", bad)]);
    let err = claude(url).send("s", &conversation()).unwrap_err();
    assert!(err.starts_with("400") && err.contains("invalid_request_error"), "{err}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn openai_compatible_requests_put_the_system_first_and_images_in_data_urls() {
    let ok = r#"{"choices": [{"message": {"role": "assistant", "content": "a reply"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 7, "completion_tokens": 2}}"#;
    let (url, server) = serve(vec![(200, "", ok)]);
    let client = OpenAiCompatible { base_url: url, api_key: Some("key".into()), model: "small".into() };
    let reply = client.send("the system", &conversation()).unwrap();
    assert_eq!((reply.text.as_str(), reply.input_tokens, reply.output_tokens), ("a reply", 7, 2));

    let (head, body) = server.join().unwrap().remove(0);
    assert!(head.contains("post /v1/chat/completions ") && head.contains("authorization: bearer key"), "{head}");
    let messages = body["messages"].as_array().unwrap();
    assert_eq!((&messages[0]["role"], &messages[0]["content"]), (&"system".into(), &"the system".into()));
    assert_eq!(messages[2]["content"], "a program");
    assert_eq!(messages[3]["content"][1]["image_url"]["url"], "data:image/png;base64,AQID");
}
