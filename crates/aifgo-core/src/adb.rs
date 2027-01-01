use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use image::RgbImage;

use crate::device::{Device, DeviceError, Touch, TouchSource};
use crate::geom::{pt, Point};
use crate::runner::{Clock, SystemClock};
use crate::vision::{SCRIPT_H, SCRIPT_W};

const TIMEOUT: Duration = Duration::from_secs(15);
const BLUESTACKS_MAC: &str = "/Applications/BlueStacks.app/Contents/MacOS/hd-adb";
const BLUESTACKS_WIN: &str = r"C:\Program Files\BlueStacks_nxt\HD-Adb.exe";

/// BlueStacks 可以裝在別的磁碟，所以先查安裝程式留下的位置，再用預設路徑。
#[cfg(windows)]
fn bluestacks_dirs() -> Vec<PathBuf> {
    ["SOFTWARE\\BlueStacks_nxt", "SOFTWARE\\BlueStacks_nxt_cn"]
        .iter()
        .filter_map(|k| windows_registry::LOCAL_MACHINE.open(k).ok()?.get_string("InstallDir").ok())
        .map(PathBuf::from)
        .collect()
}

/// 建立 adb 指令。桌面 App 沒有主控台，不隱藏的話每次執行都會閃出黑色視窗。
fn adb_command(adb: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(adb);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// 依序尋找：`AIFGO_ADB`、PATH、Android SDK、BlueStacks 內附版本。
pub fn find_adb() -> Result<PathBuf, DeviceError> {
    if let Some(p) = std::env::var_os("AIFGO_ADB").map(PathBuf::from) {
        return if p.is_file() { Ok(p) } else { Err(DeviceError::AdbNotFound) };
    }
    let exe = if cfg!(windows) { "adb.exe" } else { "adb" };
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join(exe)).collect())
        .unwrap_or_default();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(home) = std::env::var_os(var) {
            candidates.push(Path::new(&home).join("platform-tools").join(exe));
        }
    }
    candidates.push(BLUESTACKS_MAC.into());
    #[cfg(windows)]
    candidates.extend(bluestacks_dirs().into_iter().map(|d| d.join("HD-Adb.exe")));
    candidates.push(BLUESTACKS_WIN.into());
    candidates.into_iter().find(|p| p.is_file()).ok_or(DeviceError::AdbNotFound)
}

/// 執行 adb 並回傳 (stdout, stderr, 是否成功)，逾時會終止程序。
fn exec(adb: &Path, args: &[&str]) -> Result<(Vec<u8>, String, bool), DeviceError> {
    let label = args.join(" ");
    let mut child = adb_command(adb)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DeviceError::Command(format!("{label}: {e}")))?;
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        out.read_to_end(&mut b).map(|_| b)
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        String::from_utf8_lossy(&b).trim().to_string()
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DeviceError::Timeout(label));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(DeviceError::Command(format!("{label}: {e}"))),
        }
    };
    let stdout = out_t
        .join()
        .expect("stdout reader")
        .map_err(|e| DeviceError::Command(format!("{label}: {e}")))?;
    Ok((stdout, err_t.join().expect("stderr reader"), status.success()))
}

fn parse_devices(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| !l.starts_with("List of devices"))
        .skip(1)
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            match (it.next(), it.next()) {
                (Some(serial), Some("device")) => Some(serial.to_string()),
                _ => None,
            }
        })
        .collect()
}

/// 已連線且可用的裝置序號。
pub fn list_devices(adb: &Path) -> Result<Vec<String>, DeviceError> {
    let (out, err, ok) = exec(adb, &["devices"])?;
    if !ok {
        return Err(DeviceError::Command(err));
    }
    Ok(parse_devices(&String::from_utf8_lossy(&out)))
}

/// 從 `dumpsys window` 的 mCurrentFocus 取出套件名稱。
fn parse_focus(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.contains("mCurrentFocus=Window{"))?;
    let token = line.split_whitespace().find(|t| t.contains('/'))?;
    Some(token.split('/').next()?.to_string())
}

/// `screencap` 的原始輸出：寬、高、格式（新版多一個色域），接著是 RGBA。
fn parse_raw(b: &[u8]) -> Option<RgbImage> {
    let word = |i: usize| Some(u32::from_le_bytes(b.get(i * 4..i * 4 + 4)?.try_into().ok()?));
    let (w, h, format) = (word(0)?, word(1)?, word(2)?);
    let size = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let header = b.len().checked_sub(size)?;
    if !matches!(header, 12 | 16) || !matches!(format, 1 | 2) || size == 0 {
        return None;
    }
    let rgb = b[header..].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    RgbImage::from_raw(w, h, rgb)
}

pub struct AdbDevice {
    adb: PathBuf,
    serial: String,
}

impl AdbDevice {
    /// 連線到裝置。`serial` 含冒號時（例如 `127.0.0.1:5555`）會先執行 `adb connect`。
    pub fn connect(adb: PathBuf, serial: &str) -> Result<Self, DeviceError> {
        if serial.contains(':') {
            exec(&adb, &["connect", serial])?;
        }
        if !list_devices(&adb)?.iter().any(|s| s == serial) {
            return Err(DeviceError::Command(format!("裝置 {serial} 沒有連線或尚未授權")));
        }
        Ok(Self { adb, serial: serial.to_string() })
    }

    /// 除錯用：adb 與模擬器的版本、解析度。查不到的項目寫「未知」。
    pub fn describe(&self) -> String {
        let text = |r: Result<Vec<u8>, DeviceError>| {
            let s = r.map(|b| String::from_utf8_lossy(&b).trim().replace(['\r', '\n'], " ")).unwrap_or_default();
            if s.is_empty() { "未知".to_string() } else { s }
        };
        let version = text(exec(&self.adb, &["version"]).map(|r| r.0));
        let android = text(self.run(&["shell", "getprop ro.build.version.release"]));
        let size = text(self.run(&["shell", "wm size; wm density"]));
        format!("裝置 {}\nadb：{}（{version}）\nAndroid {android}，{size}", self.serial, self.adb.display())
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, DeviceError> {
        let mut full = vec!["-s", self.serial.as_str()];
        full.extend_from_slice(args);
        let (out, err, ok) = exec(&self.adb, &full)?;
        // BlueStacks 關閉 ADB 選項時，會直接中斷未允許的 shell 指令
        if err.contains("error: closed") || out.starts_with(b"error: closed") {
            return Err(DeviceError::ControlDisabled);
        }
        if !ok {
            return Err(DeviceError::Command(format!("{}: {err}", args.join(" "))));
        }
        Ok(out)
    }
}

impl Device for AdbDevice {
    fn screenshot(&mut self) -> Result<RgbImage, DeviceError> {
        // 原始格式省下裝置端的 PNG 壓縮，快一倍以上
        if let Some(img) = parse_raw(&self.run(&["exec-out", "screencap"])?) {
            return Ok(img);
        }
        let png = self.run(&["exec-out", "screencap", "-p"])?;
        image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map(|i| i.to_rgb8())
            .map_err(|e| DeviceError::BadImage(e.to_string()))
    }

    fn tap(&mut self, x: u32, y: u32) -> Result<(), DeviceError> {
        self.run(&["shell", &format!("input tap {x} {y}")]).map(|_| ())
    }

    fn swipe(&mut self, from: (u32, u32), to: (u32, u32), ms: u32) -> Result<(), DeviceError> {
        let cmd = format!("input swipe {} {} {} {} {ms}", from.0, from.1, to.0, to.1);
        self.run(&["shell", &cmd]).map(|_| ())
    }

    fn foreground_package(&mut self) -> Result<Option<String>, DeviceError> {
        let out = self.run(&["shell", "dumpsys window | grep mCurrentFocus"])?;
        Ok(parse_focus(&String::from_utf8_lossy(&out)))
    }

    fn check_control(&mut self) -> Result<(), DeviceError> {
        // 不帶參數只會印出說明；某些版本會回傳非 0，這不代表被拒絕
        match self.run(&["shell", "input"]) {
            Err(DeviceError::Command(_)) | Ok(_) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

// ---- 讀取使用者觸控 ----

#[derive(Debug, Clone, PartialEq)]
struct TouchPanel {
    path: String,
    max_x: i32,
    max_y: i32,
}

/// 從 `getevent -p` 找出第一個多點觸控裝置。
fn parse_panel(text: &str) -> Option<TouchPanel> {
    let max = |l: &str| l.split("max ").nth(1)?.split(',').next()?.trim().parse::<i32>().ok();
    let (mut path, mut x) = (String::new(), None);
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("add device ").and_then(|l| l.split(": ").nth(1)) {
            path = p.trim().to_string();
            x = None;
        }
        let l = line.trim().trim_start_matches("ABS (0003):").trim();
        if l.starts_with("0035 ") {
            x = max(l);
        } else if l.starts_with("0036 ") {
            if let (Some(max_x), Some(max_y)) = (x, max(l)) {
                return (max_x > 0 && max_y > 0).then_some(TouchPanel { path, max_x, max_y });
            }
        }
    }
    None
}

/// 新版 Android 標示 `Viewport INTERNAL`；Android 9（Windows 版 BlueStacks）沒有標示，取主螢幕那一行。
fn parse_rotation(text: &str) -> Option<u8> {
    let find = |tag: &str| text.lines().find(|l| l.contains(tag));
    let l = find("Viewport INTERNAL").or_else(|| find("Viewport: displayId=0,"))?;
    l.split("orientation=").nth(1)?.chars().next()?.to_digit(10).map(|d| d as u8)
}

/// 觸控面板座標以裝置原始方向回報，需依螢幕旋轉換算。
fn panel_to_script(p: &TouchPanel, rotation: u8, x: i32, y: i32) -> Point {
    let (nx, ny) = (x as f64 / p.max_x as f64, y as f64 / p.max_y as f64);
    let (sx, sy) = match rotation {
        1 => (ny, 1.0 - nx),
        2 => (1.0 - nx, 1.0 - ny),
        3 => (1.0 - ny, nx),
        _ => (nx, ny),
    };
    pt((sx * SCRIPT_W as f64) as i32, (sy * SCRIPT_H as f64) as i32)
}

/// 把 getevent 的事件組成觸控。只追蹤第一根手指。
struct TouchParser {
    panel: TouchPanel,
    rotation: u8,
    slot: i32,
    x: i32,
    y: i32,
    pressed: bool,
    down: Option<(Duration, Point)>,
}

impl TouchParser {
    fn new(panel: TouchPanel, rotation: u8) -> Self {
        Self { panel, rotation, slot: 0, x: 0, y: 0, pressed: false, down: None }
    }

    fn line(&mut self, line: &str, now: Duration) -> Option<Touch> {
        let mut it = line.rsplit(']').next()?.split_whitespace();
        let hex = |s: Option<&str>| u32::from_str_radix(s?, 16).ok();
        let (kind, code, value) = (hex(it.next())?, hex(it.next())?, hex(it.next())? as i32);
        match (kind, code) {
            (3, 0x2f) => self.slot = value,
            (3, 0x35) if self.slot == 0 => self.x = value,
            (3, 0x36) if self.slot == 0 => self.y = value,
            (3, 0x39) if self.slot == 0 => self.pressed = value != -1,
            (1, 0x14a) => self.pressed = value != 0,
            (0, 0) => {
                let p = panel_to_script(&self.panel, self.rotation, self.x, self.y);
                match (self.pressed, self.down) {
                    (true, None) => self.down = Some((now, p)),
                    (false, Some((at, from))) => {
                        self.down = None;
                        return Some(Touch { at, held: now.saturating_sub(at), from, to: p });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        None
    }
}

pub struct AdbTouches {
    child: Child,
    rx: Receiver<Touch>,
}

impl AdbTouches {
    pub fn start(dev: &AdbDevice, clock: SystemClock) -> Result<Self, DeviceError> {
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        let panel = parse_panel(&text(dev.run(&["shell", "getevent -p"])?))
            .ok_or_else(|| DeviceError::Command("這台裝置不允許讀取觸控，無法錄製示範".into()))?;
        let rotation = parse_rotation(&text(dev.run(&["shell", "dumpsys input | grep Viewport"])?))
            .ok_or_else(|| DeviceError::Command("無法判斷螢幕方向".into()))?;
        // -tt 讓裝置端逐行輸出，不會累積在緩衝區。Windows 版 BlueStacks 內附的舊版 adb 不認得，但它本來就是逐行輸出
        let tty: &[&str] = if dev.run(&["shell", "-tt", "true"]).is_ok() { &["-tt"] } else { &[] };
        let mut child = adb_command(&dev.adb)
            .args(["-s", &dev.serial, "shell"])
            .args(tty)
            .arg(format!("getevent -t {}", panel.path))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| DeviceError::Command(e.to_string()))?;
        let out = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut parser = TouchParser::new(panel, rotation);
            for line in out.lines().map_while(Result::ok) {
                if let Some(t) = parser.line(&line, clock.now()) {
                    if tx.send(t).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self { child, rx })
    }
}

impl TouchSource for AdbTouches {
    fn poll(&mut self) -> Result<Vec<Touch>, DeviceError> {
        let mut v = vec![];
        loop {
            match self.rx.try_recv() {
                Ok(t) => v.push(t),
                Err(TryRecvError::Empty) => return Ok(v),
                Err(TryRecvError::Disconnected) if v.is_empty() => {
                    return Err(DeviceError::Command("讀取觸控的連線中斷".into()))
                }
                Err(TryRecvError::Disconnected) => return Ok(v),
            }
        }
    }
}

impl Drop for AdbTouches {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: &str = "add device 1: /dev/input/event2\n  name:     \"BlueStacks Virtual Touch\"\n  events:\n    KEY (0001): 0110  0111  0112  014a \n    ABS (0003): 002f  : value 0, min 0, max 15, fuzz 0, flat 0, resolution 0\n                0035  : value 0, min 0, max 32767, fuzz 0, flat 0, resolution 0\n                0036  : value 0, min 0, max 32767, fuzz 0, flat 0, resolution 0\nadd device 2: /dev/input/event0\n";

    #[test]
    fn turns_portrait_panel_events_into_landscape_taps() {
        let panel = parse_panel(PANEL).unwrap();
        assert_eq!(panel, TouchPanel { path: "/dev/input/event2".into(), max_x: 32767, max_y: 32767 });
        let mut p = TouchParser::new(panel, 1);
        let ms = Duration::from_millis;
        // 畫面右下方：x=75%、y=80% -> 面板 X=20%、Y=75%
        let down = ["[ 1.0] 0003 0039 00000001", "[ 1.0] 0003 0035 00001999", "[ 1.0] 0003 0036 00005fff", "[ 1.0] 0000 0000 00000000\r"];
        assert!(down.iter().all(|l| p.line(l, ms(100)).is_none()));
        assert!(p.line("[ 1.1] 0003 0039 ffffffff", ms(180)).is_none());
        let t = p.line("[ 1.1] 0000 0000 00000000", ms(180)).unwrap();
        assert_eq!((t.at, t.held), (ms(100), ms(80)));
        let q = t.as_tap().unwrap();
        assert!((q.x - 1920).abs() < 3 && (q.y - 1152).abs() < 3, "{q:?}");
    }

    #[test]
    fn swipes_and_long_presses_are_not_taps() {
        let t = Touch { at: Duration::ZERO, held: Duration::from_millis(100), from: pt(0, 0), to: pt(0, 90) };
        assert_eq!(t.as_tap(), None);
        assert_eq!(Touch { to: pt(3, 3), held: Duration::from_secs(1), ..t }.as_tap(), None);
        assert_eq!(Touch { to: pt(3, 3), ..t }.as_tap(), Some(pt(0, 0)));
    }

    #[test]
    fn reads_rotation() {
        assert_eq!(parse_rotation("  Viewport INTERNAL: displayId=0, port=0, orientation=1, logicalFrame=[0]"), Some(1));
        // Android 9 的實機輸出
        let pie = "      Viewport: displayId=0, orientation=3, logicalFrame=[0, 0, 1920, 1080]\n      Viewports:\n        ViewportInternal:\n          Viewport: displayId=0, orientation=3, uniqueId=''\n        ViewportVirtual:\n";
        assert_eq!(parse_rotation(pie), Some(3));
        assert_eq!(parse_rotation("  ViewportInternal:\n  Viewport: displayId=2, orientation=1"), None);
        assert_eq!(parse_rotation(""), None);
    }

    #[test]
    fn parses_raw_screencap_and_rejects_others() {
        let mut b: Vec<u8> = [2u32, 1, 1, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
        b.extend([1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(parse_raw(&b).unwrap().into_raw(), [1, 2, 3, 4, 5, 6]);
        assert!(parse_raw(&b[..19]).is_none());
        assert!(parse_raw(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[test]
    fn parses_device_list_and_skips_unusable() {
        let t = "* daemon started successfully\nList of devices attached\n127.0.0.1:5555\tdevice\nabc\tunauthorized\nx\toffline\n\n";
        assert_eq!(parse_devices(t), vec!["127.0.0.1:5555"]);
    }

    #[test]
    fn parses_focused_package() {
        let t = "  mCurrentFocus=Window{afb0493 u0 com.aniplex.fategrandorder/jp.delightworks.Fgo.player.AndroidPlugin}";
        assert_eq!(parse_focus(t).as_deref(), Some("com.aniplex.fategrandorder"));
        assert_eq!(parse_focus("  mCurrentFocus=null"), None);
    }
}
