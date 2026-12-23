//! LLM HTTP clients and provider endpoint configuration.

use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaCacheControlEphemeral, BetaContentBlockParam, BetaEffortLevel,
    BetaFallbacksParam, BetaImageBlockParam, BetaMessageParam, BetaOutputConfig, BetaStopReason,
    BetaThinkingConfigAdaptive, MessageCreateParams,
};
use anthropic::types::models::ModelListParams;
use base64::Engine as _;
use serde_json::{Value, json};
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Png(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// A model behind an HTTP API. `Err` covers transport failures and refusals.
pub trait LlmClient {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String>;

    /// A free request, so a missing credential or a dead endpoint fails before any work.
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Claude over the Messages API through the official SDK. The SDK is async and `LlmClient` is
/// not, so each call blocks on a one-thread runtime of its own.
/// - Adaptive thinking at `effort`, and top-level `cache_control` so repair turns read the
///   conversation so far from the cache.
/// - Server-side fallback is on (`server-side-fallback-2026-07-01`, `fallbacks: "default"`).
///   A refusal still comes back as `stop_reason: "refusal"`, and is an error here.
/// - The SDK's API version rejects `temperature`, `top_p` and `top_k`. LLM output is not
///   reproducible; determinism starts at the IR.
/// - The SDK tries a rate limit, an overload or a dropped connection again twice.
pub struct Anthropic {
    client: anthropic::Client,
    runtime: tokio::runtime::Runtime,
    pub model: String,
    /// Claude Opus 5.5 defaults to `medium`; program writing wants `high`.
    pub effort: BetaEffortLevel,
}

impl Anthropic {
    /// `claude-opus-5-5` at `high` effort through `client`.
    pub fn new(client: anthropic::Client) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        Ok(Self { client, runtime, model: "claude-opus-5-5".into(), effort: BetaEffortLevel::High })
    }

    /// The client `anthropic::Client::from_env` builds: `ANTHROPIC_API_KEY`, else
    /// `ANTHROPIC_AUTH_TOKEN`, else a login saved by `ant auth login`, at `ANTHROPIC_BASE_URL`
    /// when it is set.
    pub fn from_env() -> Result<Self, String> {
        Self::new(anthropic::Client::from_env().map_err(|e| e.to_string())?)
    }
}

/// A reply longer than this is cut off and comes back as an error. A program fits in far
/// fewer, thinking included.
const MAX_TOKENS: i64 = 16_000;

impl LlmClient for Anthropic {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let messages = messages.iter().map(|m| {
            let content: Vec<BetaContentBlockParam> = m
                .parts
                .iter()
                .map(|p| match p {
                    Part::Text(t) => BetaContentBlockParam::text(t),
                    Part::Png(png) => BetaImageBlockParam::from_bytes(png, BetaBase64ImageSourceMediaType::Png).into(),
                })
                .collect();
            match m.role {
                Role::User => BetaMessageParam::user(content),
                Role::Assistant => BetaMessageParam::assistant(content),
            }
        });
        let params = MessageCreateParams::new(self.model.as_str(), messages, MAX_TOKENS)
            .system(system)
            .thinking(BetaThinkingConfigAdaptive::new())
            .output_config(BetaOutputConfig::new().effort(self.effort.clone()))
            .cache_control(BetaCacheControlEphemeral::new())
            .add_beta("server-side-fallback-2026-07-01")
            .fallbacks(BetaFallbacksParam::Default);
        let call = self.client.beta().messages().create(&params);
        let r = self.runtime.block_on(async { call.await }).map_err(|e| e.to_string())?;
        match r.stop_reason {
            Some(BetaStopReason::Refusal) => return Err(format!("refused: {:?}", r.stop_details)),
            Some(BetaStopReason::MaxTokens) => return Err(format!("the reply ran past {MAX_TOKENS} tokens")),
            _ => {}
        }
        // A non-streaming reply leaves out what a declined model wrote before its fallback,
        // so every text block is the answer; `text()` skips thinking blocks.
        let u = &r.usage;
        let input =
            u.input_tokens + u.cache_creation_input_tokens.unwrap_or(0) + u.cache_read_input_tokens.unwrap_or(0);
        Ok(Reply { text: r.text(), input_tokens: input as u64, output_tokens: u.output_tokens as u64 })
    }

    fn check(&self) -> Result<(), String> {
        let list = self.client.models().list(ModelListParams::new().limit(1));
        self.runtime.block_on(async { list.await }).map(drop).map_err(|e| e.to_string())
    }
}

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", BASE64.encode(png))
}

fn role(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(timeout)).build().into()
}

/// POSTs `body` as JSON and reads JSON back. A rate limit, an overload or a dropped
/// connection is tried again twice, after the server's `retry-after` or else 1 then 2 seconds.
fn post(url: &str, headers: &[(&str, String)], body: &Value) -> Result<Value, String> {
    let agent = http_agent(Duration::from_secs(600));
    let (mut failure, mut wait) = (String::new(), None);
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(wait.take().unwrap_or(1 << (attempt - 1))));
        }
        let mut request = agent.post(url);
        for (k, v) in headers {
            request = request.header(*k, v);
        }
        let mut response = match request.send_json(body) {
            Ok(r) => r,
            Err(e) => {
                failure = format!("{url}: {e}");
                continue;
            }
        };
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().map_err(|e| format!("{url}: {e}"))?;
        if (200..300).contains(&status) {
            return serde_json::from_str(&text).map_err(|e| format!("{url}: {e}"));
        }
        failure = format!("{url}: HTTP {status}: {text}");
        if !matches!(status, 408 | 429 | 500..=599) {
            break;
        }
        wait = response.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
    }
    Err(failure)
}

/// `check` for the APIs that list models at `url`. A proxy that serves completions alone has
/// no such list, so 404 and 405 pass.
fn probe(url: &str, headers: &[(&str, String)]) -> Result<(), String> {
    let mut request = http_agent(Duration::from_secs(30)).get(url);
    for (k, v) in headers {
        request = request.header(*k, v);
    }
    let mut response = request.call().map_err(|e| format!("{url}: {e}"))?;
    let status = response.status().as_u16();
    if matches!(status, 200..=299 | 404 | 405) {
        return Ok(());
    }
    let text = response.body_mut().read_to_string().unwrap_or_default();
    Err(format!("{url}: HTTP {status}: {text}"))
}

/// `path` of an OpenAI-style API. A `base_url` without a path (`http://localhost:8000`) gets
/// `/v1`; one with a path (`https://openrouter.ai/api/v1`) is taken as it is.
fn openai_url(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let bare = !base.split_once("://").map_or(base, |(_, rest)| rest).contains('/');
    format!("{base}{}{path}", if bare { "/v1" } else { "" })
}

fn bearer(api_key: &Option<String>) -> Vec<(&'static str, String)> {
    api_key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect()
}

/// The OpenAI Chat Completions API, which most hosts and local servers speak:
/// `POST {base_url}/chat/completions`, PNG parts as `image_url` data URLs.
pub struct OpenAiCompatible {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl LlmClient for OpenAiCompatible {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let content = |parts: &[Part]| -> Value {
            let texts: Option<Vec<&str>> =
                parts.iter().map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
            match texts {
                Some(texts) => texts.join("\n\n").into(),
                None => parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(t) => json!({"type": "text", "text": t}),
                        Part::Png(png) => json!({"type": "image_url", "image_url": {"url": data_url(png)}}),
                    })
                    .collect(),
            }
        };
        let mut all = vec![json!({"role": "system", "content": system})];
        all.extend(messages.iter().map(|m| json!({"role": role(m.role), "content": content(&m.parts)})));
        // ponytail: no max_tokens; the server fills the model's context, which differs by model.
        let body = json!({"model": self.model, "messages": all});
        let r = post(&openai_url(&self.base_url, "/chat/completions"), &bearer(&self.api_key), &body)?;
        let choice = &r["choices"][0];
        // Some hosts send an empty refusal with every reply.
        if let Some(refusal) = choice["message"]["refusal"].as_str().filter(|s| !s.is_empty()) {
            return Err(format!("refused: {refusal}"));
        }
        if choice["finish_reason"] == "length" {
            return Err("the reply ran past the model's context".into());
        }
        let text = choice["message"]["content"].as_str().ok_or_else(|| format!("no reply text in {r}"))?.to_owned();
        let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
        Ok(Reply { text, input_tokens: n("prompt_tokens"), output_tokens: n("completion_tokens") })
    }

    fn check(&self) -> Result<(), String> {
        probe(&openai_url(&self.base_url, "/models"), &bearer(&self.api_key))
    }
}

/// The OpenAI Responses API: `POST {base_url}/responses`.
pub struct OpenAiResponses {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl LlmClient for OpenAiResponses {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let part = |r: Role, p: &Part| match p {
            Part::Text(t) if r == Role::Assistant => json!({"type": "output_text", "text": t}),
            Part::Text(t) => json!({"type": "input_text", "text": t}),
            Part::Png(png) => json!({"type": "input_image", "image_url": data_url(png)}),
        };
        let input: Vec<Value> = messages
            .iter()
            .map(|m| {
                let content: Vec<Value> = m.parts.iter().map(|p| part(m.role, p)).collect();
                json!({"role": role(m.role), "content": content})
            })
            .collect();
        let body = json!({"model": self.model, "instructions": system, "input": input});
        let r = post(&openai_url(&self.base_url, "/responses"), &bearer(&self.api_key), &body)?;
        if r["status"] == "incomplete" {
            return Err(format!("the reply is incomplete: {}", r["incomplete_details"]["reason"]));
        }
        let mut text = String::new();
        // Reasoning items are not the answer, whatever they hold.
        for item in r["output"].as_array().into_iter().flatten().filter(|item| item["type"] == "message") {
            for part in item["content"].as_array().into_iter().flatten() {
                if let Some(refusal) = part["refusal"].as_str() {
                    return Err(format!("refused: {refusal}"));
                }
                text += part["text"].as_str().unwrap_or_default();
            }
        }
        if text.is_empty() {
            return Err(format!("no reply text in {r}"));
        }
        let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
        Ok(Reply { text, input_tokens: n("input_tokens"), output_tokens: n("output_tokens") })
    }

    fn check(&self) -> Result<(), String> {
        probe(&openai_url(&self.base_url, "/models"), &bearer(&self.api_key))
    }
}

/// Google's Gemini API: `POST {base_url}/models/{model}:generateContent`.
pub struct Gemini {
    /// With the version: `https://generativelanguage.googleapis.com/v1beta`.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl Gemini {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        self.api_key.iter().map(|k| ("x-goog-api-key", k.clone())).collect()
    }
}

impl LlmClient for Gemini {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let part = |p: &Part| match p {
            Part::Text(t) => json!({"text": t}),
            Part::Png(png) => json!({"inlineData": {"mimeType": "image/png", "data": BASE64.encode(png)}}),
        };
        let contents: Vec<Value> = messages
            .iter()
            .map(|m| {
                let role = if m.role == Role::User { "user" } else { "model" };
                json!({"role": role, "parts": m.parts.iter().map(part).collect::<Vec<_>>()})
            })
            .collect();
        let body = json!({"systemInstruction": {"parts": [{"text": system}]}, "contents": contents});
        let r = post(&self.url(&format!("/models/{}:generateContent", self.model)), &self.headers(), &body)?;
        if let Some(reason) = r["promptFeedback"]["blockReason"].as_str() {
            return Err(format!("refused: {reason}"));
        }
        let candidate = &r["candidates"][0];
        match candidate["finishReason"].as_str() {
            None | Some("STOP") => {}
            Some("MAX_TOKENS") => return Err("the reply ran past the model's output limit".into()),
            Some(reason) => return Err(format!("refused: {reason}")),
        }
        let text: String = candidate["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["thought"] != true)
            .filter_map(|part| part["text"].as_str())
            .collect();
        if text.is_empty() {
            return Err(format!("no reply text in {r}"));
        }
        let n = |k: &str| r["usageMetadata"][k].as_u64().unwrap_or(0);
        Ok(Reply {
            text,
            input_tokens: n("promptTokenCount"),
            output_tokens: n("candidatesTokenCount") + n("thoughtsTokenCount"),
        })
    }

    fn check(&self) -> Result<(), String> {
        probe(&self.url("/models?pageSize=1"), &self.headers())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Wire {
    Anthropic,
    OpenAiChat,
    OpenAiResponses,
    Gemini,
}

/// A row of `PROVIDERS`.
#[derive(Debug, PartialEq, Eq)]
struct Preset {
    name: &'static str,
    wire: Wire,
    /// None: the user gives one.
    base_url: Option<&'static str>,
    base_url_env: Option<&'static str>,
    /// The first that is set wins. `base_url` takes no request without one, unless it is empty.
    key_envs: &'static [&'static str],
}

const fn hosted(
    name: &'static str,
    wire: Wire,
    base_url: &'static str,
    base_url_env: &'static str,
    key_envs: &'static [&'static str],
) -> Preset {
    Preset { name, wire, base_url: Some(base_url), base_url_env: Some(base_url_env), key_envs }
}

const PROVIDERS: &[Preset] = &[
    // The SDK reads its own variables and saved logins.
    Preset { name: "anthropic", wire: Wire::Anthropic, base_url: None, base_url_env: None, key_envs: &[] },
    hosted("openai", Wire::OpenAiChat, "https://api.openai.com/v1", "OPENAI_BASE_URL", &["OPENAI_API_KEY"]),
    hosted(
        "openai-responses",
        Wire::OpenAiResponses,
        "https://api.openai.com/v1",
        "OPENAI_BASE_URL",
        &["OPENAI_API_KEY"],
    ),
    hosted(
        "gemini",
        Wire::Gemini,
        "https://generativelanguage.googleapis.com/v1beta",
        "GEMINI_BASE_URL",
        &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
    ),
    hosted(
        "openrouter",
        Wire::OpenAiChat,
        "https://openrouter.ai/api/v1",
        "OPENROUTER_BASE_URL",
        &["OPENROUTER_API_KEY"],
    ),
    hosted("deepseek", Wire::OpenAiChat, "https://api.deepseek.com/v1", "DEEPSEEK_BASE_URL", &["DEEPSEEK_API_KEY"]),
    hosted("xai", Wire::OpenAiChat, "https://api.x.ai/v1", "XAI_BASE_URL", &["XAI_API_KEY"]),
    hosted("groq", Wire::OpenAiChat, "https://api.groq.com/openai/v1", "GROQ_BASE_URL", &["GROQ_API_KEY"]),
    hosted("together", Wire::OpenAiChat, "https://api.together.xyz/v1", "TOGETHER_BASE_URL", &["TOGETHER_API_KEY"]),
    hosted("ollama", Wire::OpenAiChat, "http://localhost:11434/v1", "OLLAMA_BASE_URL", &[]),
    // No key variable of its own: `OPENAI_API_KEY` must not go to whatever server this names.
    Preset { name: "openai-compatible", wire: Wire::OpenAiChat, base_url: None, base_url_env: None, key_envs: &[] },
];

/// A named LLM endpoint, parsed from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider(&'static Preset);

impl Provider {
    pub fn names() -> impl Iterator<Item = &'static str> {
        PROVIDERS.iter().map(|p| p.name)
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.name)
    }
}

impl FromStr for Provider {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        PROVIDERS.iter().find(|p| p.name == s).map(Provider).ok_or_else(|| {
            format!("unknown provider `{s}`; expected one of {}", Self::names().collect::<Vec<_>>().join(", "))
        })
    }
}

/// Which `LlmClient` to build. What is None comes from the provider's own environment
/// variables, then its defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub provider: Provider,
    /// Only `anthropic` has a default: model names go stale.
    pub model: Option<String>,
    pub base_url: Option<String>,
    /// The environment variable that holds the API key. The key itself stays out of argv.
    pub api_key_env: Option<String>,
}

impl Endpoint {
    /// `env` reads an environment variable. The Anthropic SDK reads its own from the process.
    pub fn client(&self, env: impl Fn(&str) -> Option<String>) -> Result<Box<dyn LlmClient>, String> {
        let preset = self.provider.0;
        let read = |k: &str| env(k).filter(|v| !v.trim().is_empty());
        let named_key = match &self.api_key_env {
            Some(k) => Some(read(k).ok_or_else(|| format!("environment variable `{k}` is unset or empty"))?),
            None => None,
        };
        if preset.wire == Wire::Anthropic {
            let mut builder = anthropic::ClientBuilder::from_env();
            if let Some(key) = named_key {
                builder = builder.api_key(key);
            }
            if let Some(url) = &self.base_url {
                builder = builder.base_url(url);
            }
            let mut client = Anthropic::new(builder.build().map_err(|e| e.to_string())?)?;
            if let Some(model) = &self.model {
                client.model.clone_from(model);
            }
            return Ok(Box::new(client));
        }

        let name = preset.name;
        let model = self.model.clone().ok_or_else(|| format!("provider `{name}` needs a model"))?;
        let api_key = named_key.or_else(|| preset.key_envs.iter().find_map(|k| read(k)));
        let base_url = match self.base_url.clone().or_else(|| read(preset.base_url_env?)) {
            Some(url) => url,
            // A server of the user's own may take no key; the provider's does not.
            None if api_key.is_none() && !preset.key_envs.is_empty() => {
                return Err(format!("provider `{name}` needs an API key in {}", preset.key_envs.join(" or ")));
            }
            None => preset.base_url.ok_or_else(|| format!("provider `{name}` needs a base URL"))?.to_owned(),
        };
        Ok(match preset.wire {
            Wire::OpenAiResponses => Box::new(OpenAiResponses { base_url, api_key, model }),
            Wire::Gemini => Box::new(Gemini { base_url, api_key, model }),
            _ => Box::new(OpenAiCompatible { base_url, api_key, model }),
        })
    }
}
