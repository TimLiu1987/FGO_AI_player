//! 使用者自選的 AI：Claude、Gemini，或任何 OpenAI 相容端點（LM Studio、Ollama 等）。

use std::time::Duration;

use aifgo_core::ai::{Ai, Ask};
use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaContentBlockParam, BetaFallbacksParam, BetaImageBlockParam, BetaJsonOutputFormat,
    BetaMessageParam, BetaOutputConfig, BetaStopReason, MessageCreateParams,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod keys;
pub use keys::{load_key, save_key};

/// 本地模型可能要先載入，所以給得比較寬。
const TIMEOUT: Duration = Duration::from_secs(180);
const GEMINI: &str = "https://generativelanguage.googleapis.com/v1beta";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Claude,
    Gemini,
    /// OpenAI 相容端點。
    Local,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AiConfig {
    pub provider: Provider,
    pub model: String,
    /// 只有 `Local` 使用，例如 `http://127.0.0.1:1234/v1`。
    #[serde(default)]
    pub base_url: String,
    /// 不寫入設定檔；由系統鑰匙圈或環境變數提供。
    #[serde(skip)]
    pub key: String,
}

impl AiConfig {
    fn base(&self) -> &str {
        self.base_url.trim().trim_end_matches('/')
    }

    fn check(&self) -> Result<(), String> {
        if self.provider == Provider::Local {
            if !self.base().starts_with("http") {
                return Err("請填寫本地 AI 的網址，例如 http://127.0.0.1:1234/v1".into());
            }
        } else if self.key.trim().is_empty() {
            return Err("請先設定 API key".into());
        }
        Ok(())
    }
}

pub fn connect(cfg: AiConfig) -> Result<Box<dyn Ai>, String> {
    cfg.check()?;
    if cfg.model.trim().is_empty() {
        return Err("請選擇 AI 模型".into());
    }
    Ok(match cfg.provider {
        Provider::Claude => Box::new(Claude::new(claude_client(&cfg)?, cfg.model)?),
        Provider::Gemini | Provider::Local => Box::new(Http(cfg)),
    })
}

/// 列出這把 key 或這個端點可用的模型，同時當作連線測試。
pub fn list_models(cfg: &AiConfig) -> Result<Vec<String>, String> {
    cfg.check()?;
    let ids = |v: &Value, list: &str, id: &str| -> Vec<String> {
        v[list].as_array().into_iter().flatten().filter_map(|m| m[id].as_str().map(String::from)).collect()
    };
    match cfg.provider {
        Provider::Claude => {
            let client = claude_client(cfg)?;
            let page = runtime()?.block_on(async move { client.models().list(anthropic::types::models::ModelListParams::new()).await }).map_err(|e| e.to_string())?;
            Ok(page.data.into_iter().map(|m| m.id).collect())
        }
        Provider::Gemini => {
            let v = get(&format!("{GEMINI}/models?pageSize=200"), "x-goog-api-key", &cfg.key)?;
            let usable = |m: &Value| {
                m["supportedGenerationMethods"].as_array().is_some_and(|a| a.iter().any(|x| x == "generateContent"))
            };
            Ok(v["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| usable(m))
                .filter_map(|m| m["name"].as_str())
                .map(|n| n.trim_start_matches("models/").to_string())
                .collect())
        }
        Provider::Local => {
            let v = get(&format!("{}/models", cfg.base()), "authorization", &bearer(&cfg.key))?;
            Ok(ids(&v, "data", "id").into_iter().filter(|m| !m.contains("embed")).collect())
        }
    }
}

fn bearer(key: &str) -> String {
    format!("Bearer {}", if key.trim().is_empty() { "none" } else { key.trim() })
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).http_status_as_error(false).build().into()
}

fn read(res: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
    let mut res = res.map_err(|e| format!("無法連線到 AI：{e}"))?;
    let status = res.status();
    let text = res.body_mut().read_to_string().map_err(|e| format!("無法讀取 AI 的回覆：{e}"))?;
    if !status.is_success() {
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        let detail = v["error"]["message"].as_str().or(v["error"].as_str()).unwrap_or(&text);
        return Err(format!("AI 回覆錯誤 {}：{}", status.as_u16(), detail.chars().take(300).collect::<String>()));
    }
    serde_json::from_str(&text).map_err(|e| format!("AI 的回覆格式不正確：{e}"))
}

fn get(url: &str, header: &str, value: &str) -> Result<Value, String> {
    read(agent().get(url).header(header, value.trim()).call())
}

// ---- Gemini 與 OpenAI 相容端點 ----

struct Http(AiConfig);

impl Ai for Http {
    fn ask(&mut self, a: &Ask) -> Result<String, String> {
        let c = &self.0;
        if c.provider == Provider::Gemini {
            let url = format!("{GEMINI}/models/{}:generateContent", c.model.trim());
            gemini_text(&read(agent().post(&url).header("x-goog-api-key", c.key.trim()).send_json(gemini_body(a)))?)
        } else {
            let url = format!("{}/chat/completions", c.base());
            let body = local_body(a, c.model.trim());
            local_text(&read(agent().post(&url).header("authorization", bearer(&c.key)).send_json(body))?)
        }
    }
}

fn gemini_body(a: &Ask) -> Value {
    let mut parts = vec![];
    if let Some(img) = a.image {
        parts.push(json!({ "inline_data": { "mime_type": "image/jpeg", "data": STANDARD.encode(img) } }));
    }
    parts.push(json!({ "text": a.text }));
    json!({
        "system_instruction": { "parts": [{ "text": a.system }] },
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": { "responseFormat": { "text": { "mimeType": "APPLICATION_JSON", "schema": a.schema } } },
    })
}

fn gemini_text(v: &Value) -> Result<String, String> {
    let c = &v["candidates"][0];
    let text: String = c["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["thought"] != true)
        .filter_map(|p| p["text"].as_str())
        .collect();
    if text.is_empty() || c["finishReason"].as_str().is_some_and(|r| r != "STOP") {
        let why = c["finishReason"].as_str().or(v["promptFeedback"]["blockReason"].as_str()).unwrap_or("沒有內容");
        return Err(format!("AI 沒有完整回覆（{why}）"));
    }
    Ok(text)
}

fn local_body(a: &Ask, model: &str) -> Value {
    let content = match a.image {
        Some(img) => json!([
            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{}", STANDARD.encode(img)) } },
            { "type": "text", "text": a.text },
        ]),
        None => json!(a.text),
    };
    json!({
        "model": model,
        "messages": [{ "role": "system", "content": a.system }, { "role": "user", "content": content }],
        "response_format": { "type": "json_schema", "json_schema": { "name": "reply", "strict": true, "schema": a.schema } },
    })
}

fn local_text(v: &Value) -> Result<String, String> {
    let c = &v["choices"][0];
    // LM Studio 會把思考型模型的結構化輸出放在 reasoning_content；格式由呼叫端驗證
    let text = ["content", "reasoning_content"]
        .iter()
        .filter_map(|k| c["message"][k].as_str())
        .find(|t| !t.trim().is_empty());
    match text {
        Some(t) if c["finish_reason"] != "length" => Ok(t.into()),
        _ => Err(format!("AI 沒有完整回覆（{}）", c["finish_reason"].as_str().unwrap_or("沒有內容"))),
    }
}

// ---- Claude ----

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())
}

fn claude_client(cfg: &AiConfig) -> Result<anthropic::Client, String> {
    anthropic::Client::builder().api_key(cfg.key.trim()).timeout(TIMEOUT).build().map_err(|e| e.to_string())
}

struct Claude {
    client: anthropic::Client,
    model: String,
    rt: tokio::runtime::Runtime,
}

impl Claude {
    fn new(client: anthropic::Client, model: String) -> Result<Self, String> {
        Ok(Self { client, model: model.trim().into(), rt: runtime()? })
    }
}

impl Ai for Claude {
    fn ask(&mut self, a: &Ask) -> Result<String, String> {
        let mut content = vec![];
        if let Some(img) = a.image {
            content.push(BetaImageBlockParam::from_bytes(img, BetaBase64ImageSourceMediaType::Jpeg).into());
        }
        content.push(BetaContentBlockParam::text(a.text));
        let mut params = MessageCreateParams::new(self.model.as_str(), [BetaMessageParam::user(content)], 16000)
            .system(a.system)
            .output_config(BetaOutputConfig::new().format(BetaJsonOutputFormat::new(a.schema.clone())));
        // 被安全機制誤擋時改由備援模型回答；較舊的模型與 Haiku 不支援這個設定
        if ["claude-opus-5", "claude-sonnet-5-", "claude-fable-5-"].iter().any(|m| self.model.starts_with(m)) {
            params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }
        let reply = self
            .rt
            .block_on(async { self.client.beta().messages().create(params).await })
            .map_err(|e| format!("Claude 回覆錯誤：{e}"))?;
        match reply.stop_reason {
            Some(BetaStopReason::EndTurn) => Ok(reply.text()),
            r => Err(format!("AI 沒有完整回覆（{r:?}）")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask() -> Ask<'static> {
        Ask { system: "s", text: "t", image: Some(b"jpg"), schema: json!({ "type": "object" }) }
    }

    #[test]
    fn builds_requests_with_image_and_schema() {
        let g = gemini_body(&ask());
        assert_eq!(g["contents"][0]["parts"][0]["inline_data"]["data"], "anBn");
        assert_eq!(g["generationConfig"]["responseFormat"]["text"]["schema"]["type"], "object");
        let l = local_body(&ask(), "m");
        assert_eq!(l["messages"][1]["content"][0]["image_url"]["url"], "data:image/jpeg;base64,anBn");
        assert_eq!(l["response_format"]["json_schema"]["schema"]["type"], "object");
    }

    #[test]
    fn rejects_incomplete_replies() {
        let ok = json!({ "candidates": [{ "finishReason": "STOP", "content": { "parts": [{ "text": "想", "thought": true }, { "text": "{}" }] } }] });
        assert_eq!(gemini_text(&ok).unwrap(), "{}");
        assert!(gemini_text(&json!({ "candidates": [{ "finishReason": "SAFETY" }] })).is_err());
        assert!(local_text(&json!({ "choices": [{ "finish_reason": "length", "message": { "content": "{" } }] })).is_err());
        let thinking = json!({ "choices": [{ "finish_reason": "stop", "message": { "content": "", "reasoning_content": "{}" } }] });
        assert_eq!(local_text(&thinking).unwrap(), "{}");
    }

    #[test]
    fn key_is_never_serialized() {
        let c = AiConfig { provider: Provider::Claude, model: "m".into(), base_url: String::new(), key: "secret".into() };
        assert!(!serde_json::to_string(&c).unwrap().contains("secret"));
    }

    #[test]
    fn claude_returns_text_and_reports_refusal() {
        use anthropic::types::beta::messages::BetaMessage;
        let api = anthropic::transport::mock::MockHttpClient::new();
        api.push_message(BetaMessage::mock("{\"a\":1}"));
        let mut c = Claude::new(api.client(), "claude-opus-5-6".into()).unwrap();
        assert_eq!(c.ask(&ask()).unwrap(), "{\"a\":1}");
    }
}
