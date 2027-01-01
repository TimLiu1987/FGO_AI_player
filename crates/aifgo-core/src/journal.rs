//! 供除錯的紀錄。每項工作（刷關、示範）各存一個資料夾，邊執行邊寫入，程式當掉也留得住。
//!
//! 只存在使用者的電腦，由使用者自己匯出並傳給開發者。寫入失敗時忽略，不影響刷關。

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use chrono::Local;
use image::{codecs::jpeg::JpegEncoder, imageops, RgbImage};
use zip::write::SimpleFileOptions;

use crate::device::{Device, DeviceError, Touch, TouchSource};
use crate::screens;
use crate::templates::{Server, Templates};
use crate::vision::Frame;

const LOG: &str = "log.txt";
/// 沒有出錯的工作才有這個檔案；當掉的工作來不及寫，所以會算成出錯。
const OK_MARK: &str = "ok";
/// 保留最近幾項工作。
const KEEP_JOBS: usize = 20;
/// 每項工作保留最近幾張畫面、最近幾次點擊與最近幾次警告當下的畫面。分開計算，不會互相擠掉。
const KEEP_RECENT: usize = 8;
const KEEP_TAPS: usize = 12;
const KEEP_WARNINGS: usize = 6;
/// 實測 60 張戰鬥截圖，降到 40 時辨識結果都相同，分數最多低 0.005，大小約為 75 的六成。
const QUALITY: u8 = 40;
/// 除了最近一項工作，匯出時再附上幾項出錯的工作。
const EXPORT_FAILED: usize = 2;
const APP_LOG_MAX: u64 = 1 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- 遮蔽 ----

static SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 之後寫入的紀錄都會遮掉這段文字，例如 API key。
pub fn hide(secret: &str) {
    let secret = secret.trim();
    let mut all = lock(&SECRETS);
    // 太短的字會誤遮其他內容
    if secret.len() >= 6 && !all.iter().any(|s| s == secret) {
        all.push(secret.into());
    }
}

/// 路徑裡的使用者名稱通常是本名，所以家目錄寫成 `~`。
fn redact(text: &str, home: Option<&str>) -> String {
    let mut out = text.to_string();
    for s in lock(&SECRETS).iter() {
        out = out.replace(s, "***");
    }
    if let Some(home) = home.filter(|h| h.len() > 3) {
        for form in [home.replace('\\', "\\\\"), home.to_string(), home.replace('\\', "/")] {
            out = out.replace(&form, "~");
        }
    }
    out
}

fn home() -> Option<String> {
    std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok()
}

// ---- 紀錄 ----

struct Inner {
    dir: PathBuf,
    file: File,
    home: Option<String>,
    /// 最近兩張畫面（檔名用的時間、JPEG）；較新的在後。
    shots: VecDeque<(String, Vec<u8>)>,
    last: Option<RgbImage>,
    /// 各種要保留的畫面時間。同一張畫面只存一個檔案，都不需要時才刪除。
    kept: [VecDeque<String>; 3],
}

/// 保留畫面的原因，也是 `Inner::kept` 的索引。
#[derive(Clone, Copy)]
enum Why {
    Recent,
    Tap,
    Warning,
}

impl Why {
    fn max(self) -> usize {
        [KEEP_RECENT, KEEP_TAPS, KEEP_WARNINGS][self as usize]
    }
}

impl Inner {
    fn write(&mut self, text: &str) {
        let now = Local::now().format("%H:%M:%S%.3f");
        // 一行一筆，換行的內容縮排
        let text = redact(text, self.home.as_deref()).replace('\n', "\n    ");
        let _ = writeln!(self.file, "{now} {text}");
    }

    /// 保留一張截圖，回傳它的時間。`before` 是那之後又截了幾張圖。
    fn keep(&mut self, why: Why, before: usize) -> Option<String> {
        let (at, jpg) = &self.shots[self.shots.len().checked_sub(before + 1)?];
        let (at, file) = (at.clone(), |at: &str| self.dir.join(format!("{at}.jpg")));
        if !self.kept.iter().any(|k| k.contains(&at)) {
            fs::write(file(&at), jpg).ok()?;
        }
        let list = &mut self.kept[why as usize];
        // 同一張畫面連續點擊（例如選三張卡）只算一次
        if !list.contains(&at) {
            list.push_back(at.clone());
        }
        let old = if list.len() > why.max() { list.pop_front() } else { None };
        if let Some(old) = old.filter(|o| !self.kept.iter().any(|k| k.contains(o))) {
            let _ = fs::remove_file(file(&old));
        }
        Some(at)
    }

    /// 寫一筆紀錄，並註明當下的截圖。
    fn write_with_shot(&mut self, text: &str, why: Why, before: usize) {
        let shot = self.keep(why, before).map(|at| format!("（截圖 {at}）")).unwrap_or_default();
        self.write(&format!("{text}{shot}"));
    }
}

/// 一份紀錄。複製後仍寫到同一份。
#[derive(Clone, Default)]
pub struct Journal(Option<Arc<Mutex<Inner>>>);

impl Journal {
    fn open(dir: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = OpenOptions::new().create(true).append(true).open(dir.join(name))?;
        Ok(Self(Some(Arc::new(Mutex::new(Inner {
            dir: dir.into(),
            file,
            home: home(),
            shots: VecDeque::new(),
            last: None,
            kept: Default::default(),
        })))))
    }

    /// 整個程式共用的紀錄，太大時換新檔並保留前一份。
    pub fn app(root: &Path) -> Self {
        let path = root.join("app.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > APP_LOG_MAX) {
            let _ = fs::rename(&path, root.join("app.old.log"));
        }
        Self::open(root, "app.log").unwrap_or_default()
    }

    /// 開始一項工作，並清掉太舊的紀錄。無法建立時，回傳什麼都不寫的紀錄。
    pub fn job(root: &Path, kind: &str) -> Self {
        let old = jobs(root);
        for dir in old.iter().skip(KEEP_JOBS - 1) {
            let _ = fs::remove_dir_all(dir);
        }
        let stamp = Local::now().format("%Y%m%d-%H%M%S%3f");
        Self::open(&root.join(format!("{stamp}-{kind}")), LOG).unwrap_or_default()
    }

    fn with(&self, f: impl FnOnce(&mut Inner)) {
        if let Some(m) = &self.0 {
            f(&mut lock(m));
        }
    }

    pub fn write(&self, text: impl AsRef<str>) {
        self.with(|i| i.write(text.as_ref()));
    }

    /// 沒有停止，但可能有問題的情況。另外保留當下的畫面，不會被後面的畫面擠掉。
    pub fn warn(&self, text: impl AsRef<str>) {
        self.with(|i| i.write_with_shot(&format!("警告：{}", text.as_ref()), Why::Warning, 0));
    }

    /// 給 panic hook 用：正在寫入時發生 panic 也不會卡死。
    pub fn try_write(&self, text: &str) {
        let Some(m) = &self.0 else { return };
        match m.try_lock() {
            Ok(mut i) => i.write(text),
            Err(TryLockError::Poisoned(p)) => p.into_inner().write(text),
            Err(TryLockError::WouldBlock) => {}
        }
    }

    /// 在這項工作的資料夾附上一個文字檔。
    pub fn attach(&self, name: &str, text: &str) {
        self.with(|i| {
            let _ = fs::write(i.dir.join(name), redact(text, i.home.as_deref()));
        });
    }

    fn shot(&self, img: &RgbImage) {
        self.with(|i| {
            let Some(jpg) = jpeg(&imageops::thumbnail(img, 1280, 720), QUALITY) else { return };
            i.shots.push_back((Local::now().format("%H%M%S%.3f").to_string(), jpg));
            if i.shots.len() > 2 {
                i.shots.pop_front();
            }
            i.keep(Why::Recent, 0);
            i.last = Some(img.clone());
        });
    }

    /// 記下一次操作，並保留當下的畫面。
    fn tapped(&self, text: &str, before: usize) {
        self.with(|i| i.write_with_shot(text, Why::Tap, before));
    }

    /// 工作結束。出錯時多記一份最後畫面的辨識分數，方便判斷是不是認錯畫面。
    pub fn finish(&self, ok: bool, server: Option<Server>) {
        self.with(|i| {
            if ok {
                let _ = fs::write(i.dir.join(OK_MARK), "");
            }
            let Some(last) = i.last.take() else { return };
            if let Some(jpg) = jpeg(&last, 85) {
                let _ = fs::write(i.dir.join("last.jpg"), jpg);
            }
            if ok {
                return;
            }
            match Frame::new(&last) {
                Ok(frame) => {
                    let mut v = screens::scores(&frame, &Templates::load(server.unwrap_or(Server::Jp)));
                    v.sort_by(|a, b| b.2.total_cmp(&a.2));
                    let top: Vec<_> = v.iter().take(6).map(|(s, _, score)| format!("{} {score:.3}", s.label())).collect();
                    i.write(&format!("最後畫面的辨識分數：{}", top.join("、")));
                }
                Err(e) => i.write(&format!("最後畫面無法辨識：{e}")),
            }
        });
    }
}

fn jpeg(img: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut b = Vec::new();
    JpegEncoder::new_with_quality(&mut b, quality).encode_image(img).ok()?;
    Some(b)
}

/// 工作的資料夾，新的在前。只認得自己建立的名稱，不會動到其他資料夾。
fn jobs(root: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().as_bytes();
        name.len() > 19 && name[8] == b'-' && name[18] == b'-' && name[..18].iter().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()) && p.join(LOG).is_file()
    };
    let mut v: Vec<_> = fs::read_dir(root).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).filter(ours).collect();
    v.sort();
    v.reverse();
    v
}

/// 匯出檔的檔名，帶版本與時間。
pub fn export_name(version: &str) -> String {
    format!("AiFGO-log-{version}-{}.zip", Local::now().format("%Y%m%d-%H%M%S"))
}

/// 把最近一項工作、最近出錯的工作與程式紀錄壓成一個 zip。回傳包含幾項工作。
pub fn export(root: &Path, out: &Path) -> io::Result<usize> {
    let all = jobs(root);
    let failed = all.iter().skip(1).filter(|d| !d.join(OK_MARK).exists()).take(EXPORT_FAILED);
    let picked: Vec<_> = all.iter().take(1).chain(failed).collect();
    let mut zip = zip::ZipWriter::new(File::create(out)?);
    let mut add = |path: &Path| -> io::Result<()> {
        let name = path.strip_prefix(root).map_err(io::Error::other)?.to_string_lossy().replace('\\', "/");
        // 執行中的工作會刪掉較舊的畫面，讀不到就略過
        let Ok(bytes) = fs::read(path) else { return Ok(()) };
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(&bytes)
    };
    for name in ["app.log", "app.old.log"] {
        add(&root.join(name))?;
    }
    for dir in &picked {
        for e in fs::read_dir(dir)? {
            add(&e?.path())?;
        }
    }
    zip.finish()?;
    Ok(picked.len())
}

/// 作業系統與版本。
pub fn system() -> String {
    #[cfg(windows)]
    let version = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok().map(|k| {
        let get = |n| k.get_string(n).unwrap_or_default();
        format!("{} build {}", get("DisplayVersion"), get("CurrentBuild"))
    });
    #[cfg(not(windows))]
    let version = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    format!("{} {} {}", std::env::consts::OS, version.unwrap_or_default(), std::env::consts::ARCH)
}

// ---- 裝置 ----

/// 把對裝置的操作、錯誤與畫面都記下來。
pub struct Logged<D> {
    dev: D,
    log: Journal,
    shots: u32,
    total: Duration,
    slowest: Duration,
    package: Option<String>,
}

impl<D> Logged<D> {
    pub fn new(dev: D, log: Journal) -> Self {
        Self { dev, log, shots: 0, total: Duration::ZERO, slowest: Duration::ZERO, package: None }
    }
}

impl<D> Logged<D> {
    fn note<T>(&self, what: &str, r: Result<T, DeviceError>) -> Result<T, DeviceError> {
        if let Err(e) = &r {
            self.log.write(format!("錯誤：{what}：{e}"));
        }
        r
    }
}

impl<D: Device> Device for Logged<D> {
    fn screenshot(&mut self) -> Result<RgbImage, DeviceError> {
        let start = Instant::now();
        let r = self.dev.screenshot();
        let took = start.elapsed();
        let img = self.note("截圖", r)?;
        self.shots += 1;
        self.total += took;
        self.slowest = self.slowest.max(took);
        self.log.shot(&img);
        Ok(img)
    }

    fn tap(&mut self, x: u32, y: u32) -> Result<(), DeviceError> {
        self.log.tapped(&format!("點擊 {x},{y}"), 0);
        let r = self.dev.tap(x, y);
        self.note("點擊", r)
    }

    fn swipe(&mut self, from: (u32, u32), to: (u32, u32), ms: u32) -> Result<(), DeviceError> {
        self.log.tapped(&format!("滑動 {from:?} → {to:?}，{ms} ms"), 0);
        let r = self.dev.swipe(from, to, ms);
        self.note("滑動", r)
    }

    fn foreground_package(&mut self) -> Result<Option<String>, DeviceError> {
        let r = self.dev.foreground_package();
        let p = self.note("查詢前景 App", r)?;
        if p != self.package {
            self.log.write(format!("前景 App：{}", p.as_deref().unwrap_or("未知")));
            self.package.clone_from(&p);
        }
        Ok(p)
    }

    fn check_control(&mut self) -> Result<(), DeviceError> {
        let r = self.dev.check_control();
        self.note("檢查點擊權限", r)
    }
}

impl<D> Drop for Logged<D> {
    fn drop(&mut self) {
        if self.shots > 0 {
            let avg = self.total / self.shots;
            self.log.write(format!("截圖 {} 張，平均 {} ms，最慢 {} ms", self.shots, avg.as_millis(), self.slowest.as_millis()));
        }
    }
}

impl<T: TouchSource> TouchSource for Logged<T> {
    fn poll(&mut self) -> Result<Vec<Touch>, DeviceError> {
        let r = self.dev.poll();
        let touches = self.note("讀取觸控", r)?;
        for t in &touches {
            // 讀取觸控前剛截過圖，點擊當下看到的是再前一張
            self.log.tapped(&format!("你的點擊 {},{} → {},{}，按住 {} ms", t.from.x, t.from.y, t.to.x, t.to.y, t.held.as_millis()), 1);
        }
        Ok(touches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        fail: bool,
    }

    impl Device for Fake {
        fn screenshot(&mut self) -> Result<RgbImage, DeviceError> {
            if self.fail {
                return Err(DeviceError::Timeout("exec-out screencap".into()));
            }
            Ok(RgbImage::new(1920, 1080))
        }
        fn tap(&mut self, _: u32, _: u32) -> Result<(), DeviceError> {
            Ok(())
        }
        fn swipe(&mut self, _: (u32, u32), _: (u32, u32), _: u32) -> Result<(), DeviceError> {
            Ok(())
        }
        fn foreground_package(&mut self) -> Result<Option<String>, DeviceError> {
            Ok(Some("game".into()))
        }
        fn check_control(&mut self) -> Result<(), DeviceError> {
            Ok(())
        }
    }

    /// 每個測試用自己的暫存資料夾，結束時刪除。
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("aifgo-journal-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn count(dir: &Path, end: &str) -> usize {
        fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(end)).count()
    }

    #[test]
    fn keeps_taps_warnings_errors_and_only_the_latest_frames() {
        let t = Temp::new("frames");
        let log = Journal::job(&t.0, "run");
        let mut dev = Logged::new(Fake { fail: false }, log.clone());
        for i in 0..KEEP_RECENT as u32 + 3 {
            dev.screenshot().unwrap();
            if i == 0 {
                dev.tap(11, 22).unwrap();
                dev.tap(33, 44).unwrap();
            }
            if i == 1 {
                log.warn("認不出卡片");
            }
            // 檔名到毫秒
            std::thread::sleep(Duration::from_millis(2));
        }
        dev.dev.fail = true;
        assert!(dev.screenshot().is_err());
        drop(dev);
        log.finish(false, None);

        let dir = jobs(&t.0).remove(0);
        let text = fs::read_to_string(dir.join(LOG)).unwrap();
        for want in ["點擊 11,22（截圖 ", "點擊 33,44（截圖 ", "警告：認不出卡片（截圖 ", "錯誤：截圖：adb 指令逾時", "截圖 11 張", "最後畫面的辨識分數"] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        // 點擊和警告當下的畫面不會隨舊畫面刪掉；同一張畫面只存一次。另外還有 last.jpg
        assert_eq!(count(&dir, ".jpg"), KEEP_RECENT + 1 + 1 + 1);
        // 紀錄裡註明的截圖都找得到
        for at in text.split("（截圖 ").skip(1).map(|t| t.split('）').next().unwrap()) {
            assert!(dir.join(format!("{at}.jpg")).is_file(), "{at}");
        }
        assert!(!dir.join(OK_MARK).exists());
    }

    #[test]
    fn many_taps_do_not_push_out_warnings() {
        let t = Temp::new("rings");
        let log = Journal::job(&t.0, "run");
        let mut dev = Logged::new(Fake { fail: false }, log.clone());
        for i in 0..40 {
            dev.screenshot().unwrap();
            if i == 0 {
                log.warn("早期的警告");
            }
            dev.tap(1, 1).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        let dir = jobs(&t.0).remove(0);
        // 最近的畫面同時也是點擊的畫面，不重複存
        assert_eq!(count(&dir, ".jpg"), KEEP_TAPS + 1);
        let text = fs::read_to_string(dir.join(LOG)).unwrap();
        let at = text.split("早期的警告（截圖 ").nth(1).unwrap().split('）').next().unwrap();
        assert!(dir.join(format!("{at}.jpg")).is_file());
    }

    #[test]
    fn hides_keys_and_the_home_folder() {
        hide("sk-journal-test-key");
        hide("abc");
        let home = Some(r"C:\Users\王小明");
        let text = r#"key=sk-journal-test-key C:\Users\王小明\a "C:\\Users\\王小明\\b" C:/Users/王小明/c abc"#;
        assert_eq!(redact(text, home), r#"key=*** ~\a "~\\b" ~/c abc"#);
    }

    #[test]
    fn exports_the_latest_job_and_recent_failures() {
        let t = Temp::new("export");
        Journal::app(&t.0).write("啟動");
        // 由舊到新；false 是出錯
        for (i, ok) in [false, false, false, true, true].into_iter().enumerate() {
            let log = Journal::job(&t.0, &format!("run{i}"));
            log.write("x");
            log.finish(ok, None);
            std::thread::sleep(Duration::from_millis(3));
        }
        let out = t.0.join("out.zip");
        assert_eq!(export(&t.0, &out).unwrap(), 3);
        let zip = zip::ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.iter().any(|n| n == "app.log"));
        for (job, want) in [("run0", false), ("run1", true), ("run2", true), ("run3", false), ("run4", true)] {
            assert_eq!(names.iter().any(|n| n.ends_with(&format!("{job}/log.txt"))), want, "{job} {names:?}");
        }
    }

    #[test]
    fn deletes_only_its_own_old_jobs() {
        let t = Temp::new("prune");
        for i in 0..KEEP_JOBS + 2 {
            let dir = t.0.join(format!("20270101-{:09}-run", i));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(LOG), "").unwrap();
        }
        let other = t.0.join("我的備份");
        fs::create_dir_all(&other).unwrap();
        let _log = Journal::job(&t.0, "run");
        assert_eq!(jobs(&t.0).len(), KEEP_JOBS);
        assert!(other.is_dir());
        assert!(!t.0.join("20270101-000000000-run").exists());
    }
}
