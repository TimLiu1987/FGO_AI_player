//! 實際傳一張圖，確認模型看不看得懂。名稱與供應商的資料都可能不準，有些本地伺服器還會默默忽略圖片。

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use aifgo_core::ai::{Ai, Ask};
use aifgo_core::runner::StopReason;
use aifgo_core::Profile;
use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};
use serde::Serialize;
use serde_json::{json, Value};

use crate::retry::{Patient, Retry};
use crate::{AiConfig, Client, Failure};

const COLORS: [(&str, [u8; 3]); 7] = [
    ("red", [255, 0, 0]),
    ("green", [0, 200, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("purple", [128, 0, 128]),
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", content = "reason", rename_all = "snake_case")]
pub enum Vision {
    Yes,
    No(String),
    /// 測試本身失敗，不能判斷。
    Failed(String),
}

/// 只試一次，不讓介面等太久；出發前會再測一次。
pub fn test_vision(cfg: AiConfig) -> Vision {
    match Client::new(cfg) {
        Ok(c) => look(c.model(), |a| c.send(a, None)),
        Err(e) => Vision::Failed(e),
    }
}

/// 兩個不同的顏色。每次隨機，沒看到圖的模型很難猜中。
fn pick() -> (usize, usize) {
    let n = COLORS.len();
    let r = RandomState::new().hash_one(0) as usize;
    let left = r % n;
    (left, (left + 1 + r / n % (n - 1)) % n)
}

fn look(model: &str, send: impl FnOnce(&Ask) -> Result<String, Failure>) -> Vision {
    let (left, right) = pick();
    let img = RgbImage::from_fn(256, 128, |x, _| Rgb(COLORS[if x < 128 { left } else { right }].1));
    let mut jpeg = vec![];
    if let Err(e) = JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&img) {
        return Vision::Failed(e.to_string());
    }
    let names: Vec<&str> = COLORS.iter().map(|c| c.0).chain(["none"]).collect();
    let color = json!({ "type": "string", "enum": names });
    let reply = send(&Ask {
        system: "你會看到一張測試圖片，只回答看到的顏色。",
        text: "圖片的左半邊和右半邊各是什麼顏色？看不到圖片時，兩邊都回答 none。",
        image: Some(&jpeg),
        schema: json!({
            "type": "object",
            "properties": { "left": color, "right": color },
            "required": ["left", "right"],
            "additionalProperties": false,
        }),
    });
    let text = match reply {
        Ok(t) => t,
        Err(f) if refuses_image(&f, model) => return Vision::No(f.message),
        Err(f) => return Vision::Failed(f.explain()),
    };
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    match (v["left"].as_str(), v["right"].as_str()) {
        (Some(l), Some(r)) if l == COLORS[left].0 && r == COLORS[right].0 => Vision::Yes,
        (Some(_), Some(_)) => Vision::No("AI 沒有答對測試圖片的顏色".into()),
        _ => Vision::Failed("AI 沒有照要求的格式回答".into()),
    }
}

/// 供應商明確表示不收圖片。同樣的狀態碼也可能是 key 或模型名稱有誤，所以要看訊息；模型名稱本身的字不算。
fn refuses_image(f: &Failure, model: &str) -> bool {
    let text = f.message.to_lowercase().replace(&model.to_lowercase(), "");
    matches!(f.status, Some(400 | 404 | 415 | 422)) && ["image", "vision", "modalit", "multimodal"].iter().any(|w| text.contains(w))
}

/// 出發前的檢查沒有通過。
#[derive(Debug, PartialEq)]
pub struct NotReady {
    pub message: String,
    /// 確定模型不能看圖時的原因；測試本身失敗時是 `None`。
    pub no_vision: Option<String>,
}

impl From<String> for NotReady {
    fn from(message: String) -> Self {
        Self { message, no_vision: None }
    }
}

/// 出發前的檢查：打法有注意事項時，確認 AI 真的能看圖，再回傳連線。沒有注意事項時完全不碰 AI 與 key。
/// 回傳的連線在忙線時會自動重試並寫到 `log`，等待時也會隨 `cancel` 停下。
pub fn ready(
    profile: Option<&Profile>,
    cfg: impl FnOnce() -> Result<Option<AiConfig>, String>,
    cancel: &Arc<AtomicBool>,
    log: impl FnMut(String) + Send + 'static,
) -> Result<Option<Box<dyn Ai>>, NotReady> {
    ready_with(profile, cfg, cancel, log, Retry::default())
}

fn ready_with(
    profile: Option<&Profile>,
    cfg: impl FnOnce() -> Result<Option<AiConfig>, String>,
    cancel: &Arc<AtomicBool>,
    mut log: impl FnMut(String) + Send + 'static,
    retry: Retry,
) -> Result<Option<Box<dyn Ai>>, NotReady> {
    // 還沒確認說明的打法本來就不能刷，由刷關流程說明原因
    if !profile.is_some_and(|p| !p.watch.is_empty() && !p.needs_review()) {
        return Ok(None);
    }
    let stop = |why: String| format!("沒有出發：這個打法有注意事項，{why}");
    let cfg = cfg().map_err(&stop)?.ok_or_else(|| stop("請先在「AI 設定」選擇供應商和能看圖的模型".into()))?;
    let client = Client::new(cfg).map_err(&stop)?;
    let model = client.model().to_string();
    log(format!("正在確認「{model}」能不能看圖…"));

    let mut ai = Patient::new(client, cancel.clone(), log, retry);
    let vision = look(&model, |a| ai.send(a, retry.before));
    if cancel.load(Ordering::Relaxed) {
        return Err(StopReason::Cancelled.message().into());
    }
    match vision {
        Vision::Yes => Ok(Some(Box::new(ai))),
        Vision::No(e) => Err(NotReady {
            message: stop(format!("但「{model}」不能看圖。請改選可以看圖的模型，或刪除大綱裡的注意事項。（{e}）")),
            no_vision: Some(e),
        }),
        Vision::Failed(e) => {
            Err(stop(format!("但無法確認「{model}」能不能看圖。{e}")).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use base64::{engine::general_purpose::STANDARD, Engine};

    use aifgo_core::lesson::{advise, Advice, When};
    use aifgo_core::script::Turn;

    use super::*;
    use crate::fake::Server;

    const QUICK: Retry =
        Retry { first: Duration::from_millis(5), before: Duration::from_millis(100), battle: Duration::from_millis(200) };

    fn chat(content: Value) -> (u16, Value) {
        (200, json!({ "choices": [{ "finish_reason": "stop", "message": { "content": content.to_string() } }] }))
    }

    /// 真的解開收到的圖片來回答。
    fn sees(_: &str, body: &Value) -> (u16, Value) {
        let url = body["messages"][1]["content"][0]["image_url"]["url"].as_str().unwrap();
        let img = image::load_from_memory(&STANDARD.decode(url.split_once(',').unwrap().1).unwrap()).unwrap().to_rgb8();
        let name = |x| {
            let p = img.get_pixel(x, 64).0;
            let far = |c: &[u8; 3]| c.iter().zip(p).map(|(a, b)| a.abs_diff(b) as u32).sum::<u32>();
            COLORS.iter().min_by_key(|c| far(&c.1)).unwrap().0
        };
        chat(json!({ "left": name(40), "right": name(210) }))
    }

    fn result(reply: impl Fn(&str, &Value) -> (u16, Value) + Send + 'static) -> Vision {
        test_vision(Server::start(reply).config("my-image-model"))
    }

    fn error(status: u16, message: &'static str) -> Vision {
        result(move |_, _| (status, json!({ "error": { "message": message } })))
    }

    #[test]
    fn picks_two_different_colors() {
        for _ in 0..200 {
            let (l, r) = pick();
            assert!(l != r && l < COLORS.len() && r < COLORS.len());
        }
    }

    #[test]
    fn vision_test_has_three_results() {
        for _ in 0..5 {
            assert_eq!(result(sees), Vision::Yes);
        }
        // 默默忽略圖片
        assert!(matches!(result(|_, _| chat(json!({ "left": "none", "right": "none" }))), Vision::No(_)));
        assert!(matches!(error(400, "Image input modality is not enabled for models/my-image-model"), Vision::No(_)));
        assert!(matches!(error(404, "No endpoints found that support image input"), Vision::No(_)));

        for (status, message) in [
            (400, "API key not valid"),
            (400, "JSON mode is not enabled for models/my-image-model"),
            (401, "bad key"),
            (403, "image input is not allowed for this key"),
            (404, "my-image-model is not found"),
            (429, "image quota exceeded"),
            (500, "image input failed"),
        ] {
            assert!(matches!(error(status, message), Vision::Failed(_)), "{status} {message}");
        }
        assert!(matches!(result(|_, _| chat(json!("紅色"))), Vision::Failed(_)));
        let offline = AiConfig { base_url: "http://127.0.0.1:1/v1".into(), ..Server::start(sees).config("m") };
        assert!(matches!(test_vision(offline), Vision::Failed(_)));
    }

    #[test]
    fn claude_errors_are_classified_too() {
        let test = |status: u16, message: &str| {
            let api = anthropic::transport::mock::MockHttpClient::new();
            api.push_json(status, json!({ "type": "error", "error": { "type": "invalid_request_error", "message": message } }));
            let c = Client::Claude(crate::Claude::new(api.client(), "claude-x".into()).unwrap());
            look(c.model(), |a| c.send(a, None))
        };
        assert!(matches!(test(400, "claude-x does not support image input"), Vision::No(_)));
        assert!(matches!(test(401, "invalid x-api-key"), Vision::Failed(_)));
    }

    fn profile(watch: bool) -> Profile {
        let watch = if watch { json!([{ "wave": 0, "turn": 0, "when": "before_skills", "instruction": "看寶具", "said": null }]) } else { json!([]) };
        let v = json!({ "server": "jp", "script": "", "color_order": "BAQ", "quest": null, "support": null, "party": [], "watch": watch });
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn no_notes_means_no_ai() {
        let go = Arc::new(AtomicBool::new(false));
        let never = || panic!("不應讀取 AI 設定");
        assert!(ready(None, never, &go, |_| panic!()).unwrap().is_none());
        assert!(ready(Some(&profile(false)), never, &go, |_| panic!()).unwrap().is_none());
    }

    #[test]
    fn notes_require_a_model_that_sees() {
        let go = Arc::new(AtomicBool::new(false));
        let p = profile(true);
        let run = |s: &Server| ready_with(Some(&p), || Ok(Some(s.config("my-model"))), &go, |_| {}, QUICK).map(|ai| ai.is_some());
        assert_eq!(run(&Server::start(sees)), Ok(true));
        let blind = run(&Server::start(|_, _| (400, json!({ "error": "no image support" })))).unwrap_err();
        assert!(blind.message.contains("請改選可以看圖的模型") && blind.no_vision.unwrap().contains("no image support"));
        let failed = run(&Server::start(|_, _| (429, json!({})))).unwrap_err();
        assert!(failed.message.contains("無法確認") && failed.no_vision.is_none());
        assert_eq!(ready(Some(&p), || Ok(None), &go, |_| {}).err().unwrap().no_vision, None);
    }

    #[test]
    fn waiting_for_the_test_can_be_stopped() {
        let slow = Server::start(|_, _| {
            std::thread::sleep(Duration::from_secs(5));
            (500, json!({}))
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            c.store(true, Ordering::Relaxed);
        });
        let start = std::time::Instant::now();
        assert!(ready(Some(&profile(true)), || Ok(Some(slow.config("m"))), &cancel, |_| {}).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_busy_model_is_retried_before_departure_and_in_battle() {
        // 看圖測試與戰鬥中的詢問，各忙線兩次
        let asked = Mutex::new(0);
        let server = Server::start(move |path, body| {
            let mut n = asked.lock().unwrap();
            *n += 1;
            match *n {
                3 => sees(path, body),
                6 => chat(json!({ "reason": "寶具滿了", "decision": "follow", "turn": "" })),
                _ => (503, json!({ "error": { "message": "high demand" } })),
            }
        });
        let logs = Arc::new(Mutex::new(vec![]));
        let sink = logs.clone();
        let p = profile(true);
        let say = move |m| sink.lock().unwrap().push(m);
        let go = Arc::new(AtomicBool::new(false));
        let roomy = Retry { before: Duration::from_secs(20), battle: Duration::from_secs(20), ..QUICK };
        let mut ai = ready_with(Some(&p), || Ok(Some(server.config("m"))), &go, say, roomy).map_err(|e| e.message).unwrap().unwrap();
        assert_eq!(server.paths().len(), 3);
        let (advice, _) = advise(ai.as_mut(), b"jpg", &[&p.watch[0]], &Turn::default(), When::BeforeSkills).unwrap();
        assert!(matches!(advice, Advice::Follow));
        assert_eq!(server.paths().len(), 6);
        let logs = logs.lock().unwrap();
        let busy = |n| format!("AI 忙線（503），1 秒後重試（第 {n} 次）");
        assert_eq!(logs[1..], [busy(1), busy(2), busy(1), busy(2)]);
    }

    #[test]
    fn a_model_that_stays_busy_stops_the_departure() {
        let server = Server::start(|_, _| (503, json!({ "error": { "message": "high demand" } })));
        let go = Arc::new(AtomicBool::new(false));
        let e = ready_with(Some(&profile(true)), || Ok(Some(server.config("m"))), &go, |_| {}, QUICK).err().unwrap();
        assert!(e.message.contains("不是設定的問題") && e.message.contains("high demand") && e.no_vision.is_none(), "{}", e.message);
        assert!(server.paths().len() > 1);
    }
}
