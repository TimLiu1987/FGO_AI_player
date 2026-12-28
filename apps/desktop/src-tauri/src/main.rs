#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aifgo_ai::{AiConfig, Provider};
use aifgo_core::adb::{find_adb, AdbDevice, AdbTouches};
use aifgo_core::lesson::Watch;
use aifgo_core::profile::Outline;
use aifgo_core::record::{record, Demo};
use aifgo_core::script::Script;
use aifgo_core::speech::{find_helper, Listener, Narration};
use aifgo_core::templates::Templates;
use aifgo_core::vision::Frame;
use aifgo_core::{screens, Device, Event, Lesson, Profile, Rules, RunConfig, Runner, Server, SystemClock};
use base64::Engine;
use image::{codecs::jpeg::JpegEncoder, imageops, RgbImage};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

const PREVIEW_EVERY: Duration = Duration::from_millis(700);

/// 執行中的工作；`None` 代表閒置。
#[derive(Default)]
struct Job(Mutex<Option<Arc<AtomicBool>>>);

#[derive(Serialize)]
struct DeviceStatus {
    package: Option<String>,
    server: Option<Server>,
    screen: Option<&'static str>,
    control_error: Option<String>,
    preview: String,
}

#[derive(Clone, Default, Serialize)]
struct Finished {
    message: String,
    /// 刷關才有。
    runs: Option<u32>,
    /// 剛錄好的示範。
    profile: Option<String>,
}

fn preview(shot: &RgbImage) -> String {
    let small = imageops::thumbnail(shot, 960, 540);
    let mut jpg = Vec::new();
    match JpegEncoder::new_with_quality(&mut jpg, 75).encode_image(&small) {
        Ok(()) => format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpg)),
        Err(_) => String::new(),
    }
}

fn check_blocking(serial: &str) -> Result<DeviceStatus, aifgo_core::DeviceError> {
    let mut dev = AdbDevice::connect(find_adb()?, serial)?;
    let package = dev.foreground_package()?;
    let server = package.as_deref().and_then(Server::from_package);
    let shot = dev.screenshot()?;
    let frame = Frame::new(&shot)?;
    let screen = screens::detect(&frame, &Templates::load(server.unwrap_or(Server::Jp))).map(|(s, _)| s.label());
    Ok(DeviceStatus {
        package,
        server,
        screen,
        control_error: dev.check_control().err().map(|e| e.to_string()),
        preview: preview(&shot),
    })
}

#[tauri::command]
async fn check_device(serial: String) -> Result<DeviceStatus, String> {
    tauri::async_runtime::spawn_blocking(move || check_blocking(&serial))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// 在背景執行一項工作，同時間只能有一項。即使 panic 也會回報結束，避免介面停在執行中。
fn spawn_job(
    app: AppHandle,
    job: State<'_, Job>,
    work: impl FnOnce(&AppHandle, Arc<AtomicBool>) -> Finished + Send + 'static,
) -> Result<(), String> {
    let mut slot = job.0.lock().unwrap();
    if slot.is_some() {
        return Err("已經在執行中".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *slot = Some(cancel.clone());
    drop(slot);
    std::thread::spawn(move || {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app, cancel)))
            .unwrap_or_else(|_| Finished { message: "程式內部錯誤".into(), ..Default::default() });
        *app.state::<Job>().0.lock().unwrap() = None;
        let _ = app.emit("finished", done);
    });
    Ok(())
}

fn event_sink(app: &AppHandle) -> impl FnMut(Event) + Send + 'static {
    let ui = app.clone();
    let mut last_preview: Option<Instant> = None;
    move |e: Event| {
        let _ = match e {
            Event::Log(m) => ui.emit("log", m),
            Event::Screen(s) => ui.emit("screen", s.map(|s| s.label())),
            Event::Stats(s) => ui.emit("stats", s),
            Event::Frame(f) => {
                if last_preview.is_some_and(|t| t.elapsed() < PREVIEW_EVERY) {
                    return;
                }
                last_preview = Some(Instant::now());
                ui.emit("frame", preview(&f))
            }
        };
    }
}

fn with_key(mut ai: AiConfig) -> Result<AiConfig, String> {
    ai.key = aifgo_ai::load_key(ai.provider)?;
    Ok(ai)
}

#[tauri::command]
fn start(
    app: AppHandle,
    job: State<'_, Job>,
    serial: String,
    config: RunConfig,
    profile: Option<String>,
    ai: Option<AiConfig>,
) -> Result<(), String> {
    let profile = profile.map(|n| Profile::load(&profile_path(&app, &n)?)).transpose()?;
    // 只有注意事項需要 AI
    let needs_ai = profile.as_ref().is_some_and(|p| !p.watch.is_empty());
    let ai = ai.filter(|_| needs_ai).map(|a| aifgo_ai::connect(with_key(a)?)).transpose()?;
    spawn_job(app, job, move |app, cancel| {
        let fail = |message: String| Finished { message, ..Default::default() };
        let dev = match find_adb().and_then(|adb| AdbDevice::connect(adb, &serial)) {
            Ok(d) => d,
            Err(e) => return fail(e.to_string()),
        };
        let clock = Box::new(SystemClock::default());
        match Runner::new(Box::new(dev), clock, config, profile, cancel, Box::new(event_sink(app))) {
            Ok(r) => {
                let (reason, runs) = r.with_ai(ai).run();
                Finished { message: reason.message(), runs: Some(runs), profile: None }
            }
            Err(e) => fail(e.message()),
        }
    })
}

// ---- 示範 ----

fn profile_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("profiles"))
}

/// 名稱直接當檔名，所以不接受會跳出資料夾的字元。
fn profile_path(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    if name.trim().is_empty() || name.starts_with('.') || name.chars().count() > 60 || name.contains(bad) {
        return Err("名稱不可空白，也不可包含 / \\ : * ? \" < > |".into());
    }
    Ok(profile_dir(app)?.join(format!("{}.json", name.trim())))
}

#[derive(Serialize)]
struct ProfileView {
    server: Server,
    script: String,
    color_order: String,
    has_support: bool,
    needs_review: bool,
    same_servant: bool,
    same_craft_essence: bool,
    same_party: bool,
    watch: Vec<Watch>,
    lesson: Lesson,
    /// 可能是重複點擊的步驟。
    repeated: Vec<usize>,
    /// 腳本和大綱產生的不同。
    script_edited: bool,
}

impl From<Profile> for ProfileView {
    fn from(p: Profile) -> Self {
        Self {
            needs_review: p.needs_review(),
            repeated: p.lesson.repeated_taps(),
            script_edited: p.script_edited(),
            server: p.server,
            script: p.script,
            color_order: p.color_order,
            has_support: p.support.is_some(),
            same_servant: p.same_servant,
            same_craft_essence: p.same_craft_essence,
            same_party: p.same_party,
            watch: p.watch,
            lesson: p.lesson,
        }
    }
}

#[tauri::command]
fn list_profiles(app: AppHandle) -> Result<Vec<String>, String> {
    let Ok(dir) = std::fs::read_dir(profile_dir(&app)?) else { return Ok(vec![]) };
    let mut v: Vec<String> = dir
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
        .collect();
    v.sort();
    Ok(v)
}

#[tauri::command]
fn get_profile(app: AppHandle, name: String) -> Result<ProfileView, String> {
    Ok(Profile::load(&profile_path(&app, &name)?)?.into())
}

#[tauri::command]
fn update_profile(app: AppHandle, name: String, script: String, color_order: String) -> Result<ProfileView, String> {
    Script::parse(&script).map_err(|e| e.to_string())?;
    let path = profile_path(&app, &name)?;
    let mut p = Profile::load(&path)?;
    p.script = script;
    p.color_order = color_order;
    p.save(&path)?;
    Ok(p.into())
}

/// 儲存使用者編輯的教學大綱。
#[tauri::command]
fn save_outline(app: AppHandle, name: String, outline: Outline) -> Result<ProfileView, String> {
    let path = profile_path(&app, &name)?;
    let mut p = Profile::load(&path)?;
    p.edit(outline)?;
    p.save(&path)?;
    Ok(p.into())
}

#[tauri::command]
fn delete_profile(app: AppHandle, name: String) -> Result<(), String> {
    std::fs::remove_file(profile_path(&app, &name)?).map_err(|e| format!("無法刪除：{e}"))
}

/// 錄製示範。只截圖、讀取觸控與收音，不會點擊遊戲。
#[tauri::command]
fn start_demo(
    app: AppHandle,
    job: State<'_, Job>,
    serial: String,
    server: Server,
    name: String,
    voice: bool,
) -> Result<(), String> {
    let path = profile_path(&app, &name)?;
    if path.exists() {
        return Err("已經有同名的打法，請換一個名稱".into());
    }
    spawn_job(app, job, move |app, cancel| {
        match demo_blocking(app, &serial, server, voice, &cancel).and_then(|d| {
            d.profile.save(&path)?;
            Ok(d)
        }) {
            Ok(d) => {
                for w in d.warnings {
                    let _ = app.emit("log", format!("注意：{w}"));
                }
                Finished { message: format!("已學會「{}」", name.trim()), runs: None, profile: Some(name.trim().into()) }
            }
            Err(message) => Finished { message, ..Default::default() },
        }
    })
}

fn demo_blocking(app: &AppHandle, serial: &str, server: Server, voice: bool, cancel: &AtomicBool) -> Result<Demo, String> {
    let mut sink = event_sink(app);
    let clock = SystemClock::default();
    let mut dev = find_adb().and_then(|adb| AdbDevice::connect(adb, serial)).map_err(|e| e.to_string())?;
    let mut listener = None;
    if voice {
        let helper = find_helper().ok_or("這個版本不支援口說，請取消勾選後再示範")?;
        let cancelled = || cancel.load(Ordering::Relaxed);
        listener = Some(Listener::start(&helper, clock, &cancelled, &mut |m| sink(Event::Log(m)))?);
    }
    let mut touches = AdbTouches::start(&dev, clock).map_err(|e| e.to_string())?;
    sink(Event::Log("開始錄製，請到 BlueStacks 從關卡列表自己打一場".into()));
    let voice = listener.as_mut().map(|l| l as &mut dyn Narration);
    record(&mut dev, &mut touches, &clock, server, voice, None, cancel, &mut sink).map_err(|e| e.message())
}

/// 請 AI 整理口說內容。只回傳結果，使用者確認後才由 `apply_rules` 套用。
#[tauri::command]
async fn interpret(app: AppHandle, name: String, ai: AiConfig) -> Result<Rules, String> {
    let path = profile_path(&app, &name)?;
    tauri::async_runtime::spawn_blocking(move || {
        let p = Profile::load(&path)?;
        p.lesson.interpret(aifgo_ai::connect(with_key(ai)?)?.as_mut())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn apply_rules(app: AppHandle, name: String, rules: Rules) -> Result<(), String> {
    let path = profile_path(&app, &name)?;
    let mut p = Profile::load(&path)?;
    p.apply(&rules);
    p.save(&path)
}

// ---- AI 設定 ----

/// API key 只會從介面寫入，不會再讀回介面。
#[tauri::command]
fn set_ai_key(provider: Provider, key: String) -> Result<(), String> {
    aifgo_ai::save_key(provider, &key)
}

#[tauri::command]
async fn list_models(ai: AiConfig) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || aifgo_ai::list_models(&with_key(ai)?)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn stop(job: State<'_, Job>) {
    if let Some(c) = job.0.lock().unwrap().as_ref() {
        c.store(true, Ordering::Relaxed);
    }
}

fn main() {
    tauri::Builder::default()
        .manage(Job::default())
        .invoke_handler(tauri::generate_handler![
            check_device,
            start,
            stop,
            start_demo,
            list_profiles,
            get_profile,
            update_profile,
            save_outline,
            delete_profile,
            interpret,
            apply_rules,
            set_ai_key,
            list_models
        ])
        .run(tauri::generate_context!())
        .expect("無法啟動 AiFGO");
}
