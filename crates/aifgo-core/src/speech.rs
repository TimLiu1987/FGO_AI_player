//! 示範時的口說內容。辨識由平台輔助程式在本機完成，這裡只收文字。

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use serde::Deserialize;

use crate::lesson::Spoken;
use crate::runner::{Clock, SystemClock};

pub trait Narration: Send {
    /// 新辨識完成的句子，時間以 `Clock` 的時間軸表示。
    fn poll(&mut self) -> Result<Vec<Spoken>, String>;
    /// 停止收音，取回剩下的句子。
    fn finish(&mut self) -> Result<Vec<Spoken>, String>;
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    /// 收到第一段聲音，時間從這裡起算。
    Ready,
    Status { message: String },
    Text { start: f32, end: f32, text: String },
    Error { message: String },
}

enum Msg {
    Ready(Duration),
    Status(String),
    Text(Spoken),
    Error(String),
}

/// 透過 `aifgo-speech` 收音。關閉它的 stdin 代表停止收音。
pub struct Listener {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Msg>,
    base: f32,
}

/// 輔助程式與主程式放在同一個資料夾。
pub fn find_helper() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name("aifgo-speech");
    p.is_file().then_some(p)
}

impl Listener {
    /// 等到真的開始收音才回傳。第一次使用可能要下載辨識模型。
    pub fn start(
        helper: &Path,
        clock: SystemClock,
        cancelled: &dyn Fn() -> bool,
        status: &mut dyn FnMut(String),
    ) -> Result<Self, String> {
        let mut child = Command::new(helper)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("無法啟動語音辨識：{e}"))?;
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let msg = match serde_json::from_str(&line) {
                    Ok(Line::Ready) => Msg::Ready(clock.now()),
                    Ok(Line::Status { message }) => Msg::Status(message),
                    Ok(Line::Text { start, end, text }) => Msg::Text(Spoken { start, end, text, edited: false }),
                    Ok(Line::Error { message }) => Msg::Error(message),
                    Err(_) => continue,
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
        });
        let mut me = Self { child, stdin, rx, base: 0.0 };
        let deadline = clock.now() + Duration::from_secs(300);
        loop {
            if cancelled() {
                return Err("已手動停止".into());
            }
            match me.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::Ready(at)) => {
                    me.base = at.as_secs_f32();
                    return Ok(me);
                }
                Ok(Msg::Status(s)) => status(s),
                Ok(Msg::Error(e)) => return Err(e),
                Ok(Msg::Text(_)) => {}
                Err(RecvTimeoutError::Timeout) if clock.now() < deadline => {}
                Err(_) => return Err("語音辨識沒有啟動".into()),
            }
        }
    }

    fn shift(&self, s: Spoken) -> Spoken {
        Spoken { start: s.start + self.base, end: s.end + self.base, ..s }
    }
}

impl Narration for Listener {
    fn poll(&mut self) -> Result<Vec<Spoken>, String> {
        let mut v = vec![];
        loop {
            match self.rx.try_recv() {
                Ok(Msg::Text(s)) => v.push(self.shift(s)),
                Ok(Msg::Error(e)) => return Err(e),
                Ok(_) => {}
                Err(TryRecvError::Empty) => return Ok(v),
                Err(TryRecvError::Disconnected) if v.is_empty() => return Err("語音辨識意外結束".into()),
                Err(TryRecvError::Disconnected) => return Ok(v),
            }
        }
    }

    fn finish(&mut self) -> Result<Vec<Spoken>, String> {
        self.stdin = None;
        let mut v = vec![];
        loop {
            match self.rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Msg::Text(s)) => v.push(self.shift(s)),
                Ok(Msg::Error(e)) => return Err(e),
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(v),
                Err(RecvTimeoutError::Timeout) => return Err("語音辨識沒有正常結束".into()),
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
