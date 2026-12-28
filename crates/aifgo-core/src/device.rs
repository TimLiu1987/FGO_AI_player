use std::time::Duration;

use image::RgbImage;
use thiserror::Error;

use crate::geom::Point;

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("找不到 adb。請安裝 Android platform-tools，或安裝 BlueStacks。")]
    AdbNotFound,
    #[error("模擬器拒絕點擊指令。請在 BlueStacks 的「設定 → 進階」開啟 Android Debug Bridge (ADB)，再重試。")]
    ControlDisabled,
    #[error("adb 指令失敗：{0}")]
    Command(String),
    #[error("adb 指令逾時：{0}")]
    Timeout(String),
    #[error("無法解讀截圖：{0}")]
    BadImage(String),
    #[error("畫面為 {0}x{1}，目前只支援橫向 16:9（例如 1920x1080）。")]
    UnsupportedSize(u32, u32),
}

/// 一台可以截圖與點擊的裝置。之後的 Android 無障礙服務與 iOS WebDriverAgent 也會實作這個介面。
pub trait Device: Send {
    fn screenshot(&mut self) -> Result<RgbImage, DeviceError>;
    /// 以裝置實際像素點擊。
    fn tap(&mut self, x: u32, y: u32) -> Result<(), DeviceError>;
    /// 以裝置實際像素滑動。
    fn swipe(&mut self, from: (u32, u32), to: (u32, u32), ms: u32) -> Result<(), DeviceError>;
    /// 前景 App 的套件名稱；無法判斷時為 `None`。
    fn foreground_package(&mut self) -> Result<Option<String>, DeviceError>;
    /// 在不點擊畫面的前提下，確認裝置接受點擊指令。
    fn check_control(&mut self) -> Result<(), DeviceError>;
}

/// 使用者的一次觸控（按下到放開），座標為腳本座標。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    /// 按下的時間，與錄製時使用的 `Clock` 同一時間軸。
    pub at: Duration,
    pub held: Duration,
    pub from: Point,
    pub to: Point,
}

impl Touch {
    /// 短按才算點擊；滑動與長按回傳 `None`。
    pub fn as_tap(&self) -> Option<Point> {
        let moved = (self.from.x - self.to.x).abs().max((self.from.y - self.to.y).abs());
        (moved < 40 && self.held < Duration::from_millis(800)).then_some(self.from)
    }
}

/// 讀取使用者自己在裝置上的觸控。
pub trait TouchSource: Send {
    /// 取出上次呼叫之後完成的觸控。
    fn poll(&mut self) -> Result<Vec<Touch>, DeviceError>;
}
