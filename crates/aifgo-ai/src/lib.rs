//! 使用者自選的 AI：Claude、Gemini，或任何 OpenAI 相容端點（LM Studio、Ollama 等）。

use std::collections::HashMap;
use std::io::ErrorKind;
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
mod retry;
mod vision;
pub use keys::{load_key, save_key};
pub use vision::{ready, test_vision, NotReady, Vision};

/// 本地模型可能要先載入，所以給得比較寬。
const TIMEOUT: Duration = Duration::from_secs(180);
/// 補充查詢只是輔助，不可拖慢讀取清單。
const EXTRA_TIMEOUT: Duration = Duration::from_secs(3);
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
    /// 不寫入設定檔；由系統的金鑰儲存區或環境變數提供。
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
    Ok(Box::new(Client::new(cfg)?))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Model {
    pub id: String,
    /// 能不能看圖，來自供應商的標示或推測；`None` 是不知道。以 [`test_vision`] 的結果為準。
    pub vision: Option<bool>,
}

/// 列出這把 key 或這個端點可用的模型，同時當作連線測試。
pub fn list_models(cfg: &AiConfig) -> Result<Vec<Model>, String> {
    cfg.check()?;
    match cfg.provider {
        Provider::Claude => claude_models(&claude_client(cfg)?),
        Provider::Gemini => {
            let v = get(&format!("{GEMINI}/models?pageSize=1000"), "x-goog-api-key", &cfg.key).map_err(|f| f.hide(&cfg.key).explain())?;
            Ok(gemini_models(&v))
        }
        Provider::Local => {
            let v = get(&format!("{}/models", cfg.base()), "authorization", &bearer(&cfg.key)).map_err(|f| f.hide(&cfg.key).explain())?;
            let ids: Vec<&str> = items(&v["data"]).filter_map(|m| m["id"].as_str()).filter(|m| !m.contains("embed")).collect();
            let sees = local_vision(cfg, &ids);
            Ok(ids.iter().map(|&id| Model { id: id.into(), vision: sees.get(id).copied() }).collect())
        }
    }
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn claude_models(client: &anthropic::Client) -> Result<Vec<Model>, String> {
    // 預設一頁只有 20 筆，1000 是上限
    let params = anthropic::types::models::ModelListParams::new().limit(1000);
    let page = runtime()?.block_on(async { client.models().list(params).await }).map_err(|e| claude_failure(&e).explain())?;
    let sees = |m: &anthropic::types::models::ModelInfo| m.capabilities.as_ref().is_none_or(|c| c.image_input.supported);
    Ok(page.data.into_iter().map(|m| Model { vision: Some(sees(&m)), id: m.id }).collect())
}

/// Gemini 的清單沒有輸入類型，只能從名稱判斷。
fn gemini_models(v: &Value) -> Vec<Model> {
    // 產生語音、圖片、影片、音樂，或即時對話、嵌入、操作電腦等專用模型，都不適合
    const SPECIAL: [&str; 12] =
        ["tts", "image", "imagen", "audio", "live", "embedding", "veo", "lyria", "aqa", "banana", "computer", "robotics"];
    items(&v["models"])
        .filter(|m| items(&m["supportedGenerationMethods"]).any(|x| x == "generateContent"))
        .filter_map(|m| m["name"].as_str())
        .map(|n| n.trim_start_matches("models/"))
        .filter(|n| !n.split('-').any(|part| SPECIAL.contains(&part)))
        .map(|n| Model { id: n.into(), vision: n.starts_with("gemini-").then_some(true) })
        .collect()
}

/// 向 LM Studio 或 Ollama 查哪些模型能看圖。OpenAI 相容的清單沒有這項資訊；查不到就不列入。
fn local_vision(cfg: &AiConfig, ids: &[&str]) -> HashMap<String, bool> {
    let root = cfg.base().trim_end_matches("/v1");
    let auth = bearer(&cfg.key);
    // 不跟隨轉址，只連使用者填的主機
    let http: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(EXTRA_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let get = |path: &str| read(http.get(format!("{root}{path}")).header("authorization", &auth).call()).unwrap_or_default();
    let mut found = HashMap::new();

    for m in items(&get("/api/v1/models")["models"]) {
        let Some(vision) = m["capabilities"]["vision"].as_bool() else { continue };
        // 已載入的模型可能用另一個名稱
        let loaded = items(&m["loaded_instances"]).filter_map(|i| i["id"].as_str());
        found.extend(m["key"].as_str().into_iter().chain(loaded).map(|id| (id.to_string(), vision)));
    }
    if !found.is_empty() {
        return found;
    }
    for m in items(&get("/api/v0/models")["data"]) {
        if let (Some(id), Some(kind)) = (m["id"].as_str(), m["type"].as_str()) {
            found.insert(id.into(), kind == "vlm");
        }
    }
    // 先確認是 Ollama，才逐一詢問
    if !found.is_empty() || !get("/api/version")["version"].is_string() {
        return found;
    }
    for &id in ids {
        let reply = http.post(format!("{root}/api/show")).header("authorization", &auth).send_json(json!({ "model": id }));
        match read(reply) {
            Ok(v) => drop(found.insert(id.into(), items(&v["capabilities"]).any(|c| c == "vision"))),
            Err(Failure { status: None, .. }) => break,
            Err(_) => {}
        }
    }
    found
}

/// 沒有得到回覆的原因。
struct Failure {
    /// 連線失敗或回覆不完整時為 `None`。
    status: Option<u16>,
    /// 連線中斷或逾時。
    offline: bool,
    /// 供應商要求至少等多久再試。
    retry_after: Option<Duration>,
    message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { status: None, offline: false, retry_after: None, message }
    }
}

impl Failure {
    /// 暫時的問題，等一下再試可能就好了。529 是 Claude 的過載狀態。
    fn temporary(&self) -> bool {
        self.offline || matches!(self.status, Some(429 | 500 | 502 | 503 | 504 | 529))
    }

    /// 有些伺服器會在錯誤訊息裡重複收到的 key。
    fn hide(mut self, key: &str) -> Self {
        if !key.trim().is_empty() {
            self.message = self.message.replace(key.trim(), "***");
        }
        self
    }

    /// 給使用者看的原因與建議，後面保留原始訊息。
    fn explain(&self) -> String {
        let hint = match self.status {
            Some(429) => "用量可能已達上限，請稍後再試，或查看供應商的用量限制",
            Some(500..=599) => "AI 供應商暫時忙線，不是設定的問題，請稍後再試或換一個模型",
            Some(401 | 403) => "API key 無效或沒有權限，請檢查 API key",
            // Gemini 的 key 有誤時回覆 400
            Some(400) if self.message.to_lowercase().contains("api key") => "API key 無效或沒有權限，請檢查 API key",
            Some(404) => "找不到這個模型，請檢查模型名稱；使用本地 AI 時也請檢查網址",
            _ if self.offline => "連不上 AI，或太久沒有回覆，請檢查網路；使用本地 AI 時請確認它已啟動、網址正確",
            _ => return self.message.clone(),
        };
        format!("{hint}。（{}）", self.message)
    }
}

/// 整理說明、刷關與看圖測試都走這裡。
enum Client {
    Claude(Claude),
    Http(AiConfig),
}

impl Client {
    fn new(cfg: AiConfig) -> Result<Self, String> {
        cfg.check()?;
        if cfg.model.trim().is_empty() {
            return Err("請選擇 AI 模型".into());
        }
        Ok(match cfg.provider {
            Provider::Claude => Self::Claude(Claude::new(claude_client(&cfg)?, cfg.model)?),
            Provider::Gemini | Provider::Local => Self::Http(cfg),
        })
    }

    fn model(&self) -> &str {
        match self {
            Self::Claude(c) => &c.model,
            Self::Http(c) => c.model.trim(),
        }
    }

    /// 問一次。`limit` 是最多等多久，由 [`retry`] 指定；沒有指定時，Claude 的 SDK 會自己很快地重試兩次。
    fn send(&self, a: &Ask, limit: Option<Duration>) -> Result<String, Failure> {
        match self {
            Self::Claude(c) => c.send(a, limit),
            Self::Http(c) => send_http(c, a, limit.unwrap_or(TIMEOUT)).map_err(|f| f.hide(&c.key)),
        }
    }
}

impl Ai for Client {
    fn ask(&mut self, a: &Ask) -> Result<String, String> {
        self.send(a, None).map_err(|f| f.explain())
    }
}

fn bearer(key: &str) -> String {
    format!("Bearer {}", if key.trim().is_empty() { "none" } else { key.trim() })
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into()
}

fn http_failure(what: &str, e: ureq::Error) -> Failure {
    use ureq::Error::*;
    let offline = match &e {
        // 憑證或格式有誤，再試也一樣
        Io(e) => !matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::InvalidInput),
        Timeout(_) | HostNotFound | ConnectionFailed | BodyStalled | Protocol(_) => true,
        _ => false,
    };
    Failure { offline, ..format!("{what}：{e}").into() }
}

fn read(res: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Failure> {
    let mut res = res.map_err(|e| http_failure("無法連線到 AI", e))?;
    let status = res.status();
    let retry_after = res.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok()).map(Duration::from_secs);
    let text = res.body_mut().read_to_string().map_err(|e| http_failure("無法讀取 AI 的回覆", e))?;
    if !status.is_success() {
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        let detail = v["error"]["message"].as_str().or(v["error"].as_str()).unwrap_or(&text);
        let message = format!("AI 回覆錯誤 {}：{}", status.as_u16(), detail.chars().take(300).collect::<String>());
        return Err(Failure { status: Some(status.as_u16()), retry_after, ..message.into() });
    }
    Ok(serde_json::from_str(&text).map_err(|e| format!("AI 的回覆格式不正確：{e}"))?)
}

fn get(url: &str, header: &str, value: &str) -> Result<Value, Failure> {
    read(agent(TIMEOUT).get(url).header(header, value.trim()).call())
}

// ---- Gemini 與 OpenAI 相容端點 ----

fn send_http(c: &AiConfig, a: &Ask, timeout: Duration) -> Result<String, Failure> {
    let agent = agent(timeout);
    Ok(if c.provider == Provider::Gemini {
        let url = format!("{GEMINI}/models/{}:generateContent", c.model.trim());
        gemini_text(&read(agent.post(&url).header("x-goog-api-key", c.key.trim()).send_json(gemini_body(a)))?)?
    } else {
        let url = format!("{}/chat/completions", c.base());
        let body = local_body(a, c.model.trim());
        local_text(&read(agent.post(&url).header("authorization", bearer(&c.key)).send_json(body))?)?
    })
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

fn claude_failure(e: &anthropic::CallError) -> Failure {
    use anthropic::CallError::*;
    let retry_after = if let Api(e) = e { e.retry_after() } else { None };
    Failure {
        status: e.status().map(|s| s.as_u16()),
        offline: matches!(e, Timeout(_) | Connection(_)),
        retry_after,
        message: format!("Claude 回覆錯誤：{e}"),
    }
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

    fn send(&self, a: &Ask, limit: Option<Duration>) -> Result<String, Failure> {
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
        let mut call = self.client.beta().messages().create(params);
        if let Some(t) = limit {
            // 由 `retry` 重試，不和 SDK 的重試疊加
            call = call.timeout(t).max_retries(0);
        }
        let reply = self.rt.block_on(async { call.await }).map_err(|e| claude_failure(&e))?;
        match reply.stop_reason {
            Some(BetaStopReason::EndTurn) => Ok(reply.text()),
            r => Err(format!("AI 沒有完整回覆（{r:?}）").into()),
        }
    }
}

/// 測試用的本機假伺服器。
#[cfg(test)]
mod fake {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    pub struct Server {
        url: String,
        paths: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        /// 狀態碼 0 代表直接斷線；內容的 `retry_after` 會放到標頭。
        pub fn start(reply: impl Fn(&str, &Value) -> (u16, Value) + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1", listener.local_addr().unwrap());
            let paths = Arc::new(Mutex::new(vec![]));
            let seen = paths.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut head = vec![];
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        head.push(line.to_lowercase());
                    }
                    let Some(path) = head.first().and_then(|l| l.split(' ').nth(1)) else { continue };
                    let length = head.iter().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |n| n.trim().parse().unwrap());
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    seen.lock().unwrap().push(path.to_string());
                    let (status, v) = reply(path, &serde_json::from_slice(&body).unwrap_or_default());
                    if status == 0 {
                        continue;
                    }
                    let after = v["retry_after"].as_u64().map_or(String::new(), |s| format!("retry-after: {s}\r\n"));
                    let v = v.to_string();
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\n{after}content-length: {}\r\nconnection: close\r\n\r\n{v}", v.len());
                }
            });
            Self { url, paths }
        }

        pub fn config(&self, model: &str) -> AiConfig {
            AiConfig { provider: Provider::Local, model: model.into(), base_url: self.url.clone(), key: String::new() }
        }

        pub fn paths(&self) -> Vec<String> {
            self.paths.lock().unwrap().clone()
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
    fn errors_say_what_to_do_and_never_show_the_key() {
        let explain = |status: u16, message: &'static str| {
            let s = fake::Server::start(move |_, _| (status, json!({ "error": { "message": message } })));
            let cfg = AiConfig { key: "sk-secret".into(), ..s.config("m") };
            let listed = list_models(&cfg).unwrap_err();
            let asked = connect(cfg).unwrap().ask(&ask()).unwrap_err();
            assert_eq!(listed, asked);
            assert!(!asked.contains("sk-secret"), "{asked}");
            asked
        };
        for (status, message, hint) in [
            (503, "high demand", "不是設定的問題"),
            (529, "overloaded", "不是設定的問題"),
            (429, "quota", "用量可能已達上限"),
            (401, "bad key", "請檢查 API key"),
            (400, "API key not valid", "請檢查 API key"),
            (404, "no model", "請檢查模型名稱"),
        ] {
            let e = explain(status, message);
            assert!(e.contains(hint) && e.contains(message) && e.contains(&status.to_string()), "{e}");
        }
        assert_eq!(explain(400, "wrong key sk-secret"), "AI 回覆錯誤 400：wrong key ***");
        assert!(explain(0, "").contains("請檢查網路"));
    }

    #[test]
    fn claude_returns_text_and_reports_refusal() {
        use anthropic::types::beta::messages::BetaMessage;
        let api = anthropic::transport::mock::MockHttpClient::new();
        api.push_message(BetaMessage::mock("{\"a\":1}"));
        let mut c = Client::Claude(Claude::new(api.client(), "claude-opus-5-6".into()).unwrap());
        assert_eq!(c.ask(&ask()).unwrap(), "{\"a\":1}");
    }

    fn model(id: &str, vision: impl Into<Option<bool>>) -> Model {
        Model { id: id.into(), vision: vision.into() }
    }

    #[test]
    fn claude_models_use_image_capability() {
        // SDK 會檢查整份回覆，所以每個欄位都要有
        let caps = |image: bool| {
            let no = json!({ "supported": false });
            json!({
                "batch": no, "citations": no, "code_execution": no, "structured_outputs": no, "pdf_input": no,
                "image_input": { "supported": image },
                "context_management": { "supported": false, "clear_thinking_20251015": null, "clear_tool_uses_20250919": null, "compact_20260112": null },
                "effort": { "supported": false, "high": no, "low": no, "max": no, "medium": no, "xhigh": null },
                "thinking": { "supported": false, "types": { "adaptive": no, "enabled": no } },
            })
        };
        let info = |id: &str, capabilities: Value| {
            json!({ "type": "model", "id": id, "display_name": id, "created_at": "2026-01-01T00:00:00Z", "capabilities": capabilities,
                "deprecated_at": null, "lifecycle": "active", "line": null, "max_input_tokens": null, "max_tokens": null, "retires_at": null })
        };
        let api = anthropic::transport::mock::MockHttpClient::new();
        api.push_json(
            200,
            json!({ "has_more": false, "first_id": "a", "last_id": "c", "data": [
                info("a", caps(true)),
                info("b", caps(false)),
                info("c", Value::Null),
            ] }),
        );
        assert_eq!(claude_models(&api.client()).unwrap(), [model("a", true), model("b", false), model("c", true)]);
        assert!(api.last_request().query_pairs().contains(&("limit".into(), "1000".into())));
    }

    #[test]
    fn gemini_models_are_judged_by_name() {
        let m = |name: &str, method: &str| json!({ "name": format!("models/{name}"), "supportedGenerationMethods": [method] });
        let v = json!({ "models": [
            m("gemini-2.5-flash", "generateContent"),
            m("gemini-2.5-flash-preview-tts", "generateContent"),
            m("gemma-3-27b-it", "generateContent"),
            m("gemini-2.5-flash-image", "generateContent"),
            m("gemini-2.5-flash-native-audio-latest", "generateContent"),
            m("gemini-3-flash-live-preview", "generateContent"),
            m("gemini-embedding-001", "generateContent"),
            m("gemini-old", "embedContent"),
            // 只比對完整片段
            m("gemini-9-lively", "generateContent"),
        ] });
        assert_eq!(gemini_models(&v), [model("gemini-2.5-flash", true), model("gemma-3-27b-it", None), model("gemini-9-lively", true)]);
        assert!(gemini_models(&json!({})).is_empty());
    }

    fn local_models(reply: impl Fn(&str, &Value) -> (u16, Value) + Send + 'static) -> (Vec<Model>, Vec<String>) {
        let server = fake::Server::start(move |path, body| match path {
            "/v1/models" => (200, json!({ "data": [{ "id": "a" }, { "id": "b" }, { "id": "text-embed" }] })),
            _ => reply(path, body),
        });
        let models = list_models(&server.config("")).unwrap();
        (models, server.paths())
    }

    #[test]
    fn local_vision_comes_from_lm_studio() {
        let (models, paths) = local_models(|_, _| {
            (200, json!({ "models": [
                { "key": "b", "capabilities": { "vision": false } },
                { "key": "other", "capabilities": { "vision": true }, "loaded_instances": [{ "id": "a" }] },
            ] }))
        });
        assert_eq!(models, [model("a", true), model("b", false)]);
        assert_eq!(paths, ["/v1/models", "/api/v1/models"]);

        // 舊版；LM Studio 對不認得的路徑會回 200 和錯誤訊息
        let (models, paths) = local_models(|path, _| match path {
            "/api/v0/models" => (200, json!({ "data": [{ "id": "a", "type": "llm" }, { "id": "b", "type": "vlm" }] })),
            _ => (200, json!({ "error": "Unexpected endpoint" })),
        });
        assert_eq!(models, [model("a", false), model("b", true)]);
        assert_eq!(paths.len(), 3);
    }

    #[test]
    fn local_vision_comes_from_ollama() {
        let (models, paths) = local_models(|path, body| match path {
            "/api/version" => (200, json!({ "version": "0.12.0" })),
            "/api/show" if body["model"] == "b" => (200, json!({ "capabilities": ["completion", "vision"] })),
            _ => (404, json!({ "error": "not found" })),
        });
        assert_eq!(models, [model("a", None), model("b", true)]);
        assert_eq!(paths.iter().filter(|p| *p == "/api/show").count(), 2);
    }

    #[test]
    fn unknown_local_server_still_lists_models() {
        let (models, paths) = local_models(|_, _| (404, json!({})));
        assert_eq!(models, [model("a", None), model("b", None)]);
        assert!(!paths.iter().any(|p| p == "/api/show"));
    }
}
