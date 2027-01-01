//! API key 存在系統的金鑰儲存區（macOS 鑰匙圈或 Windows 認證管理員），不寫進設定檔。

use keyring::{Entry, Error};

use crate::Provider;

fn entry(p: Provider) -> Result<Entry, String> {
    let name = match p {
        Provider::Claude => "claude",
        Provider::Gemini => "gemini",
        Provider::Local => "local",
    };
    Entry::new("app.aifgo.ai", name).map_err(|e| format!("無法使用系統的金鑰儲存區：{e}"))
}

/// 沒有存過時回傳空字串。
pub fn load_key(p: Provider) -> Result<String, String> {
    match entry(p)?.get_password() {
        Ok(k) => Ok(k),
        Err(Error::NoEntry) => Ok(String::new()),
        Err(e) => Err(format!("無法讀取 API key：{e}")),
    }
}

/// 空字串代表刪除。
pub fn save_key(p: Provider, key: &str) -> Result<(), String> {
    let e = entry(p)?;
    let r = if key.trim().is_empty() {
        match e.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            r => r,
        }
    } else {
        e.set_password(key.trim())
    };
    r.map_err(|e| format!("無法儲存 API key：{e}"))
}
