//! 刷關時的 AI：暫時性的錯誤會自動重試，等待時隨時可以停止。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aifgo_core::ai::{Ai, Ask};
use aifgo_core::runner::StopReason;

use crate::{Client, Failure, Provider, TIMEOUT};

const POLL: Duration = Duration::from_millis(100);
/// 供應商要求等更久時，最多等這麼久就再試。
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// 時間快用完時，最後一次仍留這麼久等回覆。
const MIN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
pub struct Retry {
    /// 第一次的間隔；之後每次加倍，最長是它的 10 倍。
    pub first: Duration,
    /// 出發前的檢查，從開始到放棄的總時間。
    pub before: Duration,
    /// 戰鬥中每次詢問的總時間。玩家回合沒有時限，所以可以等久一點。
    pub battle: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self { first: Duration::from_secs(3), before: Duration::from_secs(120), battle: Duration::from_secs(300) }
    }
}

impl Retry {
    /// 第 `n` 次重試前要等多久，從 1 起算：3、6、12、24、30、30… 秒。
    fn wait(&self, n: u32, retry_after: Option<Duration>) -> Duration {
        let wait = self.first.saturating_mul(1 << (n - 1).min(8)).min(self.first * 10);
        wait.max(retry_after.unwrap_or_default().min(MAX_RETRY_AFTER))
    }
}

pub struct Patient {
    client: Arc<Client>,
    cancel: Arc<AtomicBool>,
    log: Box<dyn FnMut(String) + Send>,
    retry: Retry,
}

impl Patient {
    pub fn new(client: Client, cancel: Arc<AtomicBool>, log: impl FnMut(String) + Send + 'static, retry: Retry) -> Self {
        Self { client: Arc::new(client), cancel, log: Box::new(log), retry }
    }

    /// 重試到成功、遇到不是暫時性的錯誤，或超過 `limit` 為止。
    pub fn send(&mut self, a: &Ask, limit: Duration) -> Result<String, Failure> {
        let start = Instant::now();
        // 本地模型第一次可能要先載入
        let local = matches!(&*self.client, Client::Http(c) if c.provider == Provider::Local);
        let mut timeout = if local { TIMEOUT } else { limit.min(TIMEOUT) };
        let mut n = 1;
        loop {
            let f = match self.ask_once(a, timeout) {
                Ok(text) => return Ok(text),
                Err(f) => f,
            };
            let wait = self.retry.wait(n, f.retry_after);
            if !f.temporary() || start.elapsed() + wait > limit {
                return Err(f);
            }
            let why = match f.status {
                Some(429) => "AI 用量可能已達上限（429）".into(),
                Some(s) => format!("AI 忙線（{s}）"),
                None => "AI 連線中斷或逾時".to_string(),
            };
            (self.log)(format!("{why}，{} 秒後重試（第 {n} 次）", wait.as_secs_f32().ceil()));
            let end = Instant::now() + wait;
            while let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
                self.check_cancel()?;
                std::thread::sleep(left.min(POLL));
            }
            timeout = limit.saturating_sub(start.elapsed()).clamp(MIN_TIMEOUT, TIMEOUT);
            n += 1;
        }
    }

    /// 另開執行緒，等待回覆時也能停止。停止後不理會遲來的回覆。
    fn ask_once(&self, a: &Ask, timeout: Duration) -> Result<String, Failure> {
        self.check_cancel()?;
        let (tx, rx) = channel();
        let client = self.client.clone();
        let (system, text, image, schema) =
            (a.system.to_string(), a.text.to_string(), a.image.map(<[u8]>::to_vec), a.schema.clone());
        std::thread::spawn(move || {
            let ask = Ask { system: &system, text: &text, image: image.as_deref(), schema };
            let _ = tx.send(client.send(&ask, Some(timeout)));
        });
        loop {
            self.check_cancel()?;
            match rx.recv_timeout(POLL) {
                Ok(reply) => return reply,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("程式內部錯誤".to_string().into()),
            }
        }
    }

    fn check_cancel(&self) -> Result<(), Failure> {
        if self.cancel.load(Ordering::Relaxed) { Err(StopReason::Cancelled.message().into()) } else { Ok(()) }
    }
}

impl Ai for Patient {
    fn ask(&mut self, a: &Ask) -> Result<String, String> {
        self.send(a, self.retry.battle).map_err(|f| f.explain())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::fake::Server;

    const MS: Duration = Duration::from_millis(1);
    const RETRY: Retry = Retry { first: MS, before: MS, battle: Duration::from_secs(20) };

    fn ask() -> Ask<'static> {
        Ask { system: "s", text: "t", image: None, schema: json!({}) }
    }

    fn patient(s: &Server, retry: Retry) -> Patient {
        Patient::new(Client::new(s.config("m")).unwrap(), Arc::default(), |_| {}, retry)
    }

    /// 先依序回覆 `errors`，之後都成功。回傳結果與詢問次數。
    fn after(errors: &'static [u16], retry: Retry) -> (Result<String, String>, usize) {
        let left = std::sync::Mutex::new(errors.iter());
        let s = Server::start(move |_, _| match left.lock().unwrap().next() {
            Some(&status) => (status, json!({ "error": "e" })),
            None => (200, json!({ "choices": [{ "finish_reason": "stop", "message": { "content": "{}" } }] })),
        });
        (patient(&s, retry).ask(&ask()), s.paths().len())
    }

    #[test]
    fn waits_longer_each_time_and_respects_the_server() {
        let secs = Duration::from_secs;
        let r = Retry::default();
        assert_eq!([1, 2, 3, 4, 5, 6, 99].map(|n| r.wait(n, None)), [3, 6, 12, 24, 30, 30, 30].map(secs));
        assert_eq!([0, 2, 20, 3600].map(|s| r.wait(1, Some(secs(s)))), [3, 3, 20, 60].map(secs));
        let s = Server::start(|_, _| (429, json!({ "error": "e", "retry_after": 7 })));
        let f = patient(&s, RETRY).send(&ask(), MS).unwrap_err();
        assert_eq!((f.status, f.retry_after), (Some(429), Some(secs(7))));
    }

    #[test]
    fn retries_only_temporary_errors() {
        // 0 是斷線
        let (reply, asked) = after(&[429, 500, 502, 503, 504, 529, 0], RETRY);
        assert_eq!((reply, asked), (Ok("{}".into()), 8));
        for status in [400, 401, 403, 404, 422] {
            let (reply, asked) = after(Vec::leak(vec![status]), RETRY);
            assert!(reply.is_err() && asked == 1, "{status}");
        }
        // 格式不正確
        let s = Server::start(|_, _| (200, Value::Null));
        assert!(patient(&s, RETRY).ask(&ask()).is_err() && s.paths().len() == 1);
    }

    #[test]
    fn gives_up_after_the_limit() {
        let s = Server::start(|_, _| (503, json!({ "error": "busy" })));
        let start = Instant::now();
        let e = patient(&s, Retry { battle: MS * 100, ..RETRY }).ask(&ask()).unwrap_err();
        assert!(e.contains("busy") && e.contains("忙線") && s.paths().len() > 1, "{e}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn can_be_stopped_while_waiting() {
        // 一個卡在等回覆，一個卡在等重試
        let slow = Server::start(|_, _| {
            std::thread::sleep(Duration::from_secs(10));
            (200, json!({}))
        });
        let busy = Server::start(|_, _| (503, json!({})));
        for s in [slow, busy] {
            let mut p = patient(&s, Retry { battle: Duration::from_secs(300), ..Retry::default() });
            let cancel = p.cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(MS * 300);
                cancel.store(true, Ordering::Relaxed);
            });
            let start = Instant::now();
            assert_eq!(p.ask(&ask()), Err(StopReason::Cancelled.message()));
            assert!(start.elapsed() < Duration::from_secs(2));
            assert_eq!(s.paths().len(), 1);
        }
    }

    #[test]
    fn claude_is_not_retried_twice() {
        let api = anthropic::transport::mock::MockHttpClient::new();
        for _ in 0..3 {
            api.push_json(529, json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } }));
        }
        let c = Client::Claude(crate::Claude::new(api.client(), "claude-x".into()).unwrap());
        // 時限很短，只問一次；SDK 自己不重試
        let f = Patient::new(c, Arc::default(), |_| {}, Retry::default()).send(&ask(), MS).unwrap_err();
        assert!(f.status == Some(529) && f.temporary() && api.requests().len() == 1);
    }
}
