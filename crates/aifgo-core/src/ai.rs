//! AI 供應商的共同介面。實作在 `aifgo-ai`。

use serde_json::Value;

pub struct Ask<'a> {
    pub system: &'a str,
    pub text: &'a str,
    /// JPEG。
    pub image: Option<&'a [u8]>,
    /// 回覆必須符合的 JSON Schema。
    pub schema: Value,
}

pub trait Ai: Send {
    /// 回傳 JSON 文字；內容仍由呼叫端驗證。
    fn ask(&mut self, ask: &Ask) -> Result<String, String>;
}
