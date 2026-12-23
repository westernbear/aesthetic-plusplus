//! The HTTP clients against a local server that records each request.

use aesthetic_plusplus_agent::{
    Anthropic, Endpoint, Gemini, LlmClient, Message, OpenAiCompatible, OpenAiResponses, Part, Provider, Role,
};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener};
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
                // Closing before the client has read the reply can reset the connection on
                // Windows; the client then asks again and gets the next reply.
                stream.shutdown(Shutdown::Write).unwrap();
                let _ = reader.read_to_end(&mut vec![]);
                let parsed = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
                (head, parsed)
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

#[test]
fn openai_compatible_keeps_the_path_of_its_base_url_and_check_fails_on_a_bad_key() {
    let ok = r#"{"choices": [{"message": {"role": "assistant", "content": "a reply", "refusal": ""}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 4, "completion_tokens": 5}}"#;
    let (url, server) = serve(vec![(200, "", ok), (404, "", "{}"), (401, "", r#"{"error":"unauthorized"}"#)]);
    let client = OpenAiCompatible { base_url: format!("{url}/api/v1/"), api_key: Some("k".into()), model: "m".into() };
    let reply = client.send("sys", &conversation()).unwrap();
    assert_eq!((reply.text.as_str(), reply.input_tokens, reply.output_tokens), ("a reply", 4, 5));
    client.check().unwrap();
    let err = client.check().unwrap_err();
    assert!(err.contains("HTTP 401"), "{err}");

    let reqs = server.join().unwrap();
    assert!(reqs[0].0.contains("post /api/v1/chat/completions "), "{}", reqs[0].0);
    assert!(reqs[1].0.contains("get /api/v1/models "), "{}", reqs[1].0);
    assert!(reqs[2].0.contains("get /api/v1/models "), "{}", reqs[2].0);
}

#[test]
fn openai_responses_sends_instructions_and_images_and_skips_reasoning() {
    let ok = r#"{"status": "completed", "output": [
        {"type": "reasoning", "summary": []},
        {"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": "hello "},
            {"type": "output_text", "text": "world"}
        ]}
    ], "usage": {"input_tokens": 11, "output_tokens": 6}}"#;
    let refused = r#"{"status": "completed", "output": [
        {"type": "message", "role": "assistant", "content": [{"type": "refusal", "refusal": "policy"}]}
    ]}"#;
    let truncated = r#"{"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": []}"#;
    let (url, server) =
        serve(vec![(200, "", ok), (200, "", refused), (200, "", truncated), (200, "", r#"{"data":[]}"#)]);
    let client = OpenAiResponses { base_url: format!("{url}/v1"), api_key: Some("k".into()), model: "gpt-5".into() };

    let reply = client.send("the system", &conversation()).unwrap();
    assert_eq!((reply.text.as_str(), reply.input_tokens, reply.output_tokens), ("hello world", 11, 6));
    assert!(client.send("s", &conversation()).unwrap_err().starts_with("refused"), "refusal should fail");
    assert!(client.send("s", &conversation()).unwrap_err().contains("max_output_tokens"));
    client.check().unwrap();

    let reqs = server.join().unwrap();
    assert!(
        reqs[0].0.contains("post /v1/responses ") && reqs[0].0.contains("authorization: bearer k"),
        "{}",
        reqs[0].0
    );
    assert_eq!(reqs[0].1["instructions"], "the system");
    assert_eq!(reqs[0].1["input"][2]["content"][0]["type"], "input_text");
    assert_eq!(reqs[0].1["input"][2]["content"][1]["type"], "input_image");
    assert_eq!(reqs[0].1["input"][2]["content"][1]["image_url"], "data:image/png;base64,AQID");
    assert!(reqs[3].0.contains("get /v1/models "), "{}", reqs[3].0);
}

#[test]
fn gemini_sends_system_instruction_and_inline_png_and_skips_thoughts() {
    let ok = r#"{"candidates": [{"content": {"role": "model", "parts": [
        {"text": "hidden thought", "thought": true},
        {"text": "hello "},
        {"text": "gemini"}
    ]}, "finishReason": "STOP"}],
    "usageMetadata": {"promptTokenCount": 9, "candidatesTokenCount": 4, "thoughtsTokenCount": 3}}"#;
    let blocked = r#"{"candidates": [{"content": {"parts": []}, "finishReason": "SAFETY"}]}"#;
    let (url, server) = serve(vec![(200, "", ok), (200, "", blocked), (200, "", r#"{"models":[]}"#)]);
    let client =
        Gemini { base_url: format!("{url}/v1beta"), api_key: Some("gkey".into()), model: "gemini-2.5-pro".into() };

    let reply = client.send("the system", &conversation()).unwrap();
    assert_eq!((reply.text.as_str(), reply.input_tokens, reply.output_tokens), ("hello gemini", 9, 7));
    assert!(client.send("s", &conversation()).unwrap_err().starts_with("refused"));
    client.check().unwrap();

    let reqs = server.join().unwrap();
    assert!(
        reqs[0].0.contains("post /v1beta/models/gemini-2.5-pro:generatecontent ")
            && reqs[0].0.contains("x-goog-api-key: gkey"),
        "{}",
        reqs[0].0
    );
    assert_eq!(reqs[0].1["systemInstruction"]["parts"][0]["text"], "the system");
    assert_eq!(reqs[0].1["contents"][1]["role"], "model");
    assert_eq!(reqs[0].1["contents"][2]["parts"][1]["inlineData"]["mimeType"], "image/png");
    assert_eq!(reqs[0].1["contents"][2]["parts"][1]["inlineData"]["data"], "AQID");
    assert!(reqs[2].0.contains("get /v1beta/models?pagesize=1 "), "{}", reqs[2].0);
}

fn endpoint(provider: &str) -> Endpoint {
    Endpoint { provider: provider.parse().unwrap(), model: Some("m".into()), base_url: None, api_key_env: None }
}

#[test]
fn an_endpoint_says_what_it_is_missing() {
    assert!("unknown".parse::<Provider>().unwrap_err().contains("openai-compatible"));
    let missing = |e: Endpoint| e.client(|_| None).err().unwrap();
    assert!(missing(Endpoint { model: None, ..endpoint("ollama") }).contains("needs a model"));
    assert!(missing(endpoint("openai")).contains("OPENAI_API_KEY"));
    assert!(missing(endpoint("openai-compatible")).contains("needs a base URL"));
    assert!(missing(Endpoint { api_key_env: Some("MINE".into()), ..endpoint("ollama") }).contains("`MINE`"));
    assert!(endpoint("ollama").client(|_| None).is_ok());
}

#[test]
fn an_endpoint_sends_only_the_key_meant_for_it() {
    let ok = r#"{"choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}]}"#;
    let (url, server) = serve(vec![(200, "", ok); 3]);
    let env = |k: &str| match k {
        "GROQ_BASE_URL" => Some(url.clone()),
        "GROQ_API_KEY" => Some("groq".into()),
        "OPENAI_API_KEY" => Some("openai".into()),
        "MINE" => Some("mine".into()),
        _ => None,
    };
    let named = Some("MINE".to_owned());
    for e in [
        endpoint("groq"),
        Endpoint { api_key_env: named, ..endpoint("groq") },
        Endpoint { base_url: Some(url.clone()), ..endpoint("openai-compatible") },
    ] {
        assert_eq!(e.client(env).unwrap().send("s", &conversation()).unwrap().text, "ok");
    }
    let heads: Vec<String> = server.join().unwrap().into_iter().map(|(head, _)| head).collect();
    assert!(heads[0].contains("authorization: bearer groq"), "{}", heads[0]);
    assert!(heads[1].contains("authorization: bearer mine"), "{}", heads[1]);
    assert!(!heads[2].contains("authorization"), "{}", heads[2]);
}
