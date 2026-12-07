//! Мінімальний клієнт Claude Messages API зі стрімінгом (SSE).
//!
//! Офіційного Rust SDK немає, тому працюємо через HTTP напряму.
//! Блоки відповіді (включно з `thinking` і його `signature`) зберігаємо як є і
//! повертаємо в історію без змін: так вимагає API для адаптивного мислення.

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
pub const FAST_MODEL: &str = "claude-haiku-5-5";

/// Моделі, для яких вмикаємо серверний fallback при відмові (`stop_reason = refusal`).
const FALLBACK_MODELS: &[&str] = &["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2", "claude-fable-5-1", "claude-opus-5"];

#[derive(Clone)]
pub struct ClaudeClient {
    http: reqwest::Client,
    api_key: String,
    url: String,
}

impl std::fmt::Debug for ClaudeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Ключ ніколи не потрапляє в логи.
        f.debug_struct("ClaudeClient").field("api_key", &"<приховано>").finish()
    }
}

#[derive(Clone, Debug)]
pub struct MessageRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub max_tokens: u32,
    /// low | medium | high | xhigh | max
    pub effort: String,
}

#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.cache_read_input_tokens += o.cache_read_input_tokens;
        self.cache_creation_input_tokens += o.cache_creation_input_tokens;
    }

    fn merge_json(&mut self, v: &Value) {
        let g = |k: &str| v.get(k).and_then(Value::as_u64);
        if let Some(x) = g("input_tokens") {
            self.input_tokens = x;
        }
        if let Some(x) = g("output_tokens") {
            self.output_tokens = x;
        }
        if let Some(x) = g("cache_read_input_tokens") {
            self.cache_read_input_tokens = x;
        }
        if let Some(x) = g("cache_creation_input_tokens") {
            self.cache_creation_input_tokens = x;
        }
    }

    /// Приблизна вартість у доларах (ціни за 1M токенів з офіційної сторінки, грудень 2026).
    pub fn cost_usd(&self, model: &str) -> f64 {
        let (inp, out) = match model {
            m if m.starts_with("claude-fable-5-2") => (8.0, 40.0),
            m if m.starts_with("claude-opus-5-5") => (4.0, 20.0),
            m if m.starts_with("claude-sonnet-5") => (2.0, 10.0),
            m if m.starts_with("claude-haiku-5-5") => (0.10, 0.50),
            _ => (5.0, 25.0),
        };
        let cache_read = inp * 0.05;
        let cache_write = inp * 1.25;
        (self.input_tokens as f64 * inp
            + self.output_tokens as f64 * out
            + self.cache_read_input_tokens as f64 * cache_read
            + self.cache_creation_input_tokens as f64 * cache_write)
            / 1e6
    }
}

#[derive(Clone, Debug)]
pub struct MessageResponse {
    /// Усі блоки відповіді в тому вигляді, в якому їх треба повернути в історію.
    pub content: Vec<Value>,
    pub stop_reason: String,
    pub usage: Usage,
}

/// Події під час стрімінгу — для живого показу в UI.
#[derive(Clone, Debug)]
pub enum StreamEvent {
    Text(String),
    Thinking(String),
    ToolUseStart { id: String, name: String },
}

impl ClaudeClient {
    pub fn new(api_key: impl Into<String>) -> Result<ClaudeClient> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(60 * 30))
            .build()?;
        Ok(ClaudeClient { http, api_key: api_key.into(), url: API_URL.to_string() })
    }

    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    fn body(&self, req: &MessageRequest) -> Value {
        let mut body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "stream": true,
            // Автоматичне кешування префікса: інструменти, system і попередні кроки агента.
            "cache_control": {"type": "ephemeral"},
            "system": [{"type": "text", "text": req.system}],
            "messages": req.messages,
            "thinking": {"type": "adaptive", "display": "summarized"},
            "output_config": {"effort": req.effort},
        });
        if !req.tools.is_empty() {
            body["tools"] = Value::Array(req.tools.clone());
        }
        if FALLBACK_MODELS.contains(&req.model.as_str()) {
            body["fallbacks"] = json!("default");
        }
        body
    }

    /// Перевірка ключа: легкий запит до Models API.
    pub async fn verify_key(&self) -> Result<()> {
        let url = self.url.replace("/v1/messages", "/v1/models?limit=1");
        let r = self.http.get(url).header("x-api-key", &self.api_key).header("anthropic-version", API_VERSION).send().await?;
        match r.status().as_u16() {
            200 => Ok(()),
            401 => bail!("ключ не прийнято (401). Перевір, чи правильно скопійовано ключ."),
            403 => bail!("доступ заборонено (403)."),
            s => bail!("неочікувана відповідь API: {s}"),
        }
    }

    /// Надсилає запит зі стрімінгом. Повторює запит при 429/5xx до 3 разів.
    pub async fn stream(&self, req: &MessageRequest, mut on_event: impl FnMut(StreamEvent)) -> Result<MessageResponse> {
        let body = self.body(req);
        let mut attempt = 0;
        let resp = loop {
            attempt += 1;
            let mut rb = self
                .http
                .post(&self.url)
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", API_VERSION)
                .header("content-type", "application/json");
            if body.get("fallbacks").is_some() {
                rb = rb.header("anthropic-beta", "server-side-fallback-2026-07-01");
            }
            let r = rb.json(&body).send().await?;
            let status = r.status().as_u16();
            if status == 200 {
                break r;
            }
            let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
            let text = r.text().await.unwrap_or_default();
            let retriable = status == 429 || status == 529 || status >= 500;
            if retriable && attempt < 4 {
                let wait = retry_after.unwrap_or(2u64.pow(attempt));
                tokio::time::sleep(Duration::from_secs(wait.min(60))).await;
                continue;
            }
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or(text);
            bail!(match status {
                401 => format!("Невірний API-ключ (401): {msg}"),
                429 => format!("Перевищено ліміт запитів (429): {msg}"),
                _ => format!("Помилка API {status}: {msg}"),
            });
        };

        let mut acc = Accumulator::default();
        let mut buf = String::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            buf.push_str(&String::from_utf8_lossy(&chunk?));
            while let Some(pos) = buf.find("\n\n") {
                let raw: String = buf.drain(..pos + 2).collect();
                for line in raw.lines() {
                    if let Some(data) = line.strip_prefix("data:") {
                        let v: Value = match serde_json::from_str(data.trim()) {
                            Ok(v) => v,
                            Err(_) => continue,
                        };
                        acc.handle(&v, &mut on_event)?;
                    }
                }
            }
        }
        acc.finish()
    }
}

/// Збирає блоки з SSE-подій.
#[derive(Default)]
struct Accumulator {
    blocks: Vec<Value>,
    partial_json: Vec<String>,
    stop_reason: Option<String>,
    usage: Usage,
    done: bool,
}

impl Accumulator {
    fn handle(&mut self, v: &Value, on_event: &mut impl FnMut(StreamEvent)) -> Result<()> {
        match v["type"].as_str().unwrap_or("") {
            "message_start" => self.usage.merge_json(&v["message"]["usage"]),
            "content_block_start" => {
                let idx = v["index"].as_u64().unwrap_or(self.blocks.len() as u64) as usize;
                let block = v["content_block"].clone();
                if block["type"] == "tool_use" {
                    on_event(StreamEvent::ToolUseStart {
                        id: block["id"].as_str().unwrap_or("").into(),
                        name: block["name"].as_str().unwrap_or("").into(),
                    });
                }
                while self.blocks.len() <= idx {
                    self.blocks.push(Value::Null);
                    self.partial_json.push(String::new());
                }
                self.blocks[idx] = block;
            }
            "content_block_delta" => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                let d = &v["delta"];
                let Some(block) = self.blocks.get_mut(idx) else { return Ok(()) };
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        let t = d["text"].as_str().unwrap_or("");
                        append(block, "text", t);
                        on_event(StreamEvent::Text(t.into()));
                    }
                    "thinking_delta" => {
                        let t = d["thinking"].as_str().unwrap_or("");
                        append(block, "thinking", t);
                        on_event(StreamEvent::Thinking(t.into()));
                    }
                    "signature_delta" => {
                        append(block, "signature", d["signature"].as_str().unwrap_or(""));
                    }
                    "input_json_delta" => {
                        self.partial_json[idx].push_str(d["partial_json"].as_str().unwrap_or(""));
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                if let Some(block) = self.blocks.get_mut(idx) {
                    if block["type"] == "tool_use" {
                        let raw = &self.partial_json[idx];
                        // Порожній вхід = {}. Некоректний JSON позначаємо, щоб повернути помилку інструменту.
                        block["input"] = if raw.trim().is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(raw).unwrap_or_else(|_| json!({"__invalid_json": raw}))
                        };
                    }
                }
            }
            "message_delta" => {
                if let Some(s) = v["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(s.into());
                }
                self.usage.merge_json(&v["usage"]);
            }
            "message_stop" => self.done = true,
            "error" => bail!("Помилка під час стрімінгу: {}", v["error"]["message"].as_str().unwrap_or("невідома")),
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<MessageResponse> {
        if !self.done && self.stop_reason.is_none() {
            return Err(anyhow!("з'єднання обірвалося до завершення відповіді"));
        }
        Ok(MessageResponse {
            content: self.blocks.into_iter().filter(|b| !b.is_null()).collect(),
            stop_reason: self.stop_reason.unwrap_or_else(|| "end_turn".into()),
            usage: self.usage,
        })
    }
}

fn append(block: &mut Value, key: &str, s: &str) {
    let cur = block[key].as_str().unwrap_or("").to_string();
    block[key] = Value::String(cur + s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_stream() {
        let events = [
            json!({"type":"message_start","message":{"usage":{"input_tokens":100,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"План"}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Ріжу"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu1","name":"split_clip","input":{}}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"clip_id\":\"c3\","}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"at_sec\":4.5}"}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":50}}),
            json!({"type":"message_stop"}),
        ];
        let mut acc = Accumulator::default();
        let mut seen = vec![];
        for e in &events {
            acc.handle(e, &mut |ev| seen.push(format!("{ev:?}"))).unwrap();
        }
        let r = acc.finish().unwrap();
        assert_eq!(r.stop_reason, "tool_use");
        assert_eq!(r.content[0]["thinking"], "План");
        assert_eq!(r.content[0]["signature"], "sig");
        assert_eq!(r.content[1]["text"], "Ріжу");
        assert_eq!(r.content[2]["input"]["at_sec"], 4.5);
        assert_eq!(r.usage.input_tokens, 100);
        assert_eq!(r.usage.output_tokens, 50);
        assert!(seen.iter().any(|s| s.contains("ToolUseStart")));
    }

    #[test]
    fn body_shape() {
        let c = ClaudeClient::new("sk-ant-test").unwrap();
        let b = c.body(&MessageRequest {
            model: DEFAULT_MODEL.into(),
            system: "s".into(),
            messages: vec![],
            tools: vec![json!({"name":"x"})],
            max_tokens: 1000,
            effort: "high".into(),
        });
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert_eq!(b["fallbacks"], "default");
        assert!(b.get("temperature").is_none());
        assert!(!format!("{c:?}").contains("sk-ant"));
    }
}
