#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use aifgo_ai::{AiConfig, Model, Provider, Vision};
use aifgo_core::adb::{find_adb, AdbDevice, AdbTouches};
use aifgo_core::journal::{self, Logged};
use aifgo_core::lesson::Watch;
use aifgo_core::profile::Outline;
use aifgo_core::record::{record, Demo};
use aifgo_core::script::Script;
use aifgo_core::templates::Templates;
use aifgo_core::vision::Frame;
use aifgo_core::{screens, Device, Event, Journal, Lesson, Profile, Rules, RunConfig, Runner, Server, SystemClock};
use base64::Engine;
use image::{codecs::jpeg::JpegEncoder, imageops, RgbImage};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

const PREVIEW_EVERY: Duration = Duration::from_millis(700);

/// 執行中的工作；`None` 代表閒置。
#[derive(Default)]
struct Job(Mutex<Option<Arc<AtomicBool>>>);

/// 供除錯的紀錄，只存在這台電腦。
struct Logs {
    root: PathBuf,
    app: Journal,
    /// 執行中的工作。
    job: Mutex<Journal>,
}

static LOGS: OnceLock<Logs> = OnceLock::new();

fn log_app(text: impl AsRef<str>) {
    if let Some(l) = LOGS.get() {
        l.app.write(text);
    }
}

fn start_logs(root: PathBuf) {
    let app = Journal::app(&root);
    app.write(format!("AiFGO {} 啟動，{}", env!("CARGO_PKG_VERSION"), journal::system()));
    let _ = LOGS.set(Logs { root, app, job: Mutex::default() });
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(l) = LOGS.get() {
            let text = format!("程式內部錯誤：{info}");
            l.app.try_write(&text);
            if let Ok(job) = l.job.try_lock() {
                job.try_write(&text);
            }
        }
        default(info);
    }));
}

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
    /// 出發前的檢查確定模型不能看圖時的原因。
    no_vision: Option<String>,
    /// 不是正常結束，介面會提示可以匯出錯誤紀錄。
    failed: bool,
}

impl Finished {
    fn fail(message: String) -> Self {
        Self { message, failed: true, ..Default::default() }
    }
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
    kind: &'static str,
    server: Server,
    work: impl FnOnce(&AppHandle, Arc<AtomicBool>, &Journal) -> Finished + Send + 'static,
) -> Result<(), String> {
    let mut slot = job.0.lock().unwrap();
    if slot.is_some() {
        return Err("已經在執行中".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *slot = Some(cancel.clone());
    drop(slot);
    std::thread::spawn(move || {
        let log = LOGS.get().map(|l| Journal::job(&l.root, kind)).unwrap_or_default();
        log.write(format!("AiFGO {}，{}", env!("CARGO_PKG_VERSION"), journal::system()));
        let current = |j: Journal| {
            if let Some(l) = LOGS.get() {
                *l.job.lock().unwrap_or_else(|e| e.into_inner()) = j;
            }
        };
        current(log.clone());
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app, cancel, &log)))
            .unwrap_or_else(|_| Finished::fail("程式內部錯誤".into()));
        log.write(format!("結束（{}）：{}", if done.failed { "異常" } else { "正常" }, done.message));
        log.finish(!done.failed, Some(server));
        current(Journal::default());
        *app.state::<Job>().0.lock().unwrap() = None;
        let _ = app.emit("finished", done);
    });
    Ok(())
}

fn event_sink(app: &AppHandle, log: &Journal) -> impl FnMut(Event) + Send + 'static {
    let ui = app.clone();
    let log = log.clone();
    let mut last_preview: Option<Instant> = None;
    move |e: Event| {
        match &e {
            Event::Log(m) => log.write(m),
            Event::Warn(m) => log.warn(m),
            Event::Screen(s) => log.write(format!("畫面：{}", s.map_or("認不出來", |s| s.label()))),
            Event::Stats(_) | Event::Frame(_) => {}
        }
        let _ = match e {
            Event::Log(m) | Event::Warn(m) => ui.emit("log", m),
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
    journal::hide(&ai.key);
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
    let profile_name = profile.clone();
    let profile = profile.map(|n| Profile::load(&profile_path(&app, &n)?)).transpose()?;
    let name = profile_name.unwrap_or_else(|| "（手動腳本）".into());
    spawn_job(app, job, "run", config.server, move |app, cancel, log| {
        let fail = Finished::fail;
        log.write(format!("打法：{name}\n設定：{config:?}"));
        if let Some(a) = &ai {
            log.write(format!("AI：{:?} {}", a.provider, a.model));
        }
        if let Some(text) = profile.as_ref().and_then(|p| serde_json::to_string_pretty(p).ok()) {
            log.attach("profile.json", &text);
        }
        let dev = match find_adb().and_then(|adb| AdbDevice::connect(adb, &serial)) {
            Ok(d) => d,
            Err(e) => return fail(e.to_string()),
        };
        log.write(dev.describe());
        let dev = Logged::new(dev, log.clone());
        // 只有注意事項需要 AI；在任何點擊之前確認它能看圖
        let (ui, journal) = (app.clone(), log.clone());
        let say = move |m: String| {
            journal.write(&m);
            drop(ui.emit("log", m));
        };
        let ai = match aifgo_ai::ready(profile.as_ref(), || ai.map(with_key).transpose(), &cancel, say) {
            Ok(ai) => ai,
            Err(_) if cancel.load(Ordering::Relaxed) => {
                return Finished { message: aifgo_core::StopReason::Cancelled.message(), ..Default::default() }
            }
            Err(e) => return Finished { no_vision: e.no_vision, ..fail(e.message) },
        };
        let clock = Box::new(SystemClock::default());
        match Runner::new(Box::new(dev), clock, config, profile, cancel, Box::new(event_sink(app, log))) {
            Ok(r) => {
                let (reason, runs) = r.with_ai(ai).run();
                Finished { message: reason.message(), runs: Some(runs), failed: !reason.expected(), ..Default::default() }
            }
            Err(e) => fail(e.message()),
        }
    })
}

// ---- 示範 ----

fn profile_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("profiles"))
}

/// Windows 保留給裝置的檔名，加上副檔名也不能用。
fn reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let port = |p| base.strip_prefix(p).is_some_and(|n: &str| n.chars().count() == 1 && n.contains(|c| "123456789¹²³".contains(c)));
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || port("COM") || port("LPT")
}

/// 名稱直接當檔名，所以不接受會跳出資料夾的字元。
fn profile_path(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    if name.trim().is_empty() || name.starts_with('.') || name.chars().count() > 60 || name.contains(bad) {
        return Err("名稱不可空白，也不可包含 / \\ : * ? \" < > |".into());
    }
    if cfg!(windows) && reserved(name) {
        return Err(format!("Windows 不允許使用「{}」當名稱，請換一個", name.trim()));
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

/// 錄製示範。只截圖與讀取觸控，不會點擊遊戲。
#[tauri::command]
fn start_demo(app: AppHandle, job: State<'_, Job>, serial: String, server: Server, name: String) -> Result<(), String> {
    let path = profile_path(&app, &name)?;
    if path.exists() {
        return Err("已經有同名的打法，請換一個名稱".into());
    }
    spawn_job(app, job, "demo", server, move |app, cancel, log| {
        log.write(format!("示範：{}（{server:?}）", name.trim()));
        match demo_blocking(app, &serial, server, &cancel, log).and_then(|d| {
            d.profile.save(&path)?;
            Ok(d)
        }) {
            Ok(d) => {
                log.write(format!("腳本：{}，色卡順序：{}", d.profile.script, d.profile.color_order));
                for w in d.warnings {
                    log.write(format!("注意：{w}"));
                    let _ = app.emit("log", format!("注意：{w}"));
                }
                Finished { message: format!("已學會「{}」", name.trim()), profile: Some(name.trim().into()), ..Default::default() }
            }
            Err(message) => Finished { failed: !cancel.load(Ordering::Relaxed), message, ..Default::default() },
        }
    })
}

fn demo_blocking(app: &AppHandle, serial: &str, server: Server, cancel: &AtomicBool, log: &Journal) -> Result<Demo, String> {
    let mut sink = event_sink(app, log);
    let clock = SystemClock::default();
    let dev = find_adb().and_then(|adb| AdbDevice::connect(adb, serial)).map_err(|e| e.to_string())?;
    log.write(dev.describe());
    let mut touches = Logged::new(AdbTouches::start(&dev, clock).map_err(|e| e.to_string())?, log.clone());
    let mut dev = Logged::new(dev, log.clone());
    sink(Event::Log("開始錄製，請到 BlueStacks 從關卡列表自己打一場".into()));
    record(&mut dev, &mut touches, &clock, server, None, cancel, &mut sink).map_err(|e| e.message())
}

/// 請 AI 整理說明。只回傳結果，使用者確認後才由 `apply_rules` 套用。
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
async fn list_models(ai: AiConfig) -> Result<Vec<Model>, String> {
    tauri::async_runtime::spawn_blocking(move || aifgo_ai::list_models(&with_key(ai)?)).await.map_err(|e| e.to_string())?
}

/// 傳一張色塊圖，確認模型能不能看圖。
#[tauri::command]
async fn test_vision(ai: AiConfig) -> Result<Vision, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let name = format!("{:?} {}", ai.provider, ai.model);
        let result = aifgo_ai::test_vision(with_key(ai)?);
        log_app(format!("看圖測試 {name}：{result:?}"));
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---- 錯誤紀錄 ----

/// 介面上的錯誤也寫進紀錄。
#[tauri::command]
fn report(message: String) {
    log_app(format!("介面：{}", message.chars().take(2000).collect::<String>()));
}

/// 把紀錄壓縮到「下載」資料夾並開啟位置。不會上傳，由使用者自己傳給開發者。
#[tauri::command]
async fn export_logs(app: AppHandle) -> Result<String, String> {
    let dir = app.path().download_dir().or_else(|_| app.path().desktop_dir()).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let logs = LOGS.get().ok_or("這次沒有建立紀錄，請重新開啟 AiFGO")?;
        log_app("匯出紀錄");
        let out = dir.join(journal::export_name(env!("CARGO_PKG_VERSION")));
        journal::export(&logs.root, &out).map_err(|e| format!("無法匯出到 {}：{e}", out.display()))?;
        reveal(&out);
        Ok(out.display().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 在檔案總管或 Finder 選取檔案。打不開也沒關係，介面會顯示位置。
fn reveal(path: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer 有自己的參數格式，整段要照原樣傳
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
}

/// 介面重新載入後，用來恢復「執行中」的狀態。
#[tauri::command]
fn is_running(job: State<'_, Job>) -> bool {
    job.0.lock().unwrap().is_some()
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
        .setup(|app| {
            start_logs(app.path().app_log_dir()?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            check_device,
            start,
            stop,
            is_running,
            start_demo,
            list_profiles,
            get_profile,
            update_profile,
            save_outline,
            delete_profile,
            interpret,
            apply_rules,
            set_ai_key,
            list_models,
            test_vision,
            report,
            export_logs
        ])
        .build(tauri::generate_context!())
        .expect("無法啟動 AiFGO")
        .run(|_, e| {
            // 有這一行，才分得出是使用者關閉還是當掉
            if let tauri::RunEvent::Exit = e {
                log_app("關閉");
            }
        });
}

#[cfg(test)]
mod tests {
    use super::reserved;

    #[test]
    fn rejects_windows_device_names_only() {
        for bad in ["CON", "nul", " Aux ", "com1", "LPT9", "COM¹", "con.90+", "prn .x"] {
            assert!(reserved(bad), "{bad}");
        }
        for ok in ["CONAN", "COM", "COM0", "COM10", "90+ 弓階", "a.con", "LPTX"] {
            assert!(!reserved(ok), "{ok}");
        }
    }
}
