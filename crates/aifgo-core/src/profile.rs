//! 示範學到的內容。存成單一 JSON 檔，圖片以 base64 PNG 內嵌。

use std::io::Cursor;
use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{GrayImage, ImageFormat};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

use crate::lesson::{Lesson, Rules, Watch};
use crate::locations as loc;
use crate::templates::{Server, Templates, Tpl};
use crate::vision::{match_best, Frame, Match};

const TITLE_MIN: f32 = 0.87;
const FACE_MIN: f32 = 0.8;
/// 助戰與隊伍成員允許的位移（腳本座標）。
const SLACK: i32 = 12;

/// 灰階小圖。
#[derive(Clone, PartialEq)]
pub struct Thumb(pub GrayImage);

impl std::fmt::Debug for Thumb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Thumb({}x{})", self.0.width(), self.0.height())
    }
}

impl Serialize for Thumb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut png = Cursor::new(Vec::new());
        self.0.write_to(&mut png, ImageFormat::Png).map_err(serde::ser::Error::custom)?;
        s.serialize_str(&STANDARD.encode(png.into_inner()))
    }
}

impl<'de> Deserialize<'de> for Thumb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let png = STANDARD.decode(String::deserialize(d)?).map_err(D::Error::custom)?;
        let img = image::load_from_memory_with_format(&png, ImageFormat::Png).map_err(D::Error::custom)?;
        Ok(Self(img.to_luma8()))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupportPick {
    pub servant: Thumb,
    pub ce: Thumb,
    /// 示範時點選的職階分頁（腳本座標）。
    pub class_tab: Option<(i32, i32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub server: Server,
    pub script: String,
    pub color_order: String,
    /// 關卡名稱。`None` 時改點列表最上方。
    pub quest: Option<Thumb>,
    pub support: Option<SupportPick>,
    /// 隊伍六人的頭像；沒錄到時為空。
    pub party: Vec<Thumb>,
    #[serde(default = "yes")]
    pub same_servant: bool,
    #[serde(default = "yes")]
    pub same_craft_essence: bool,
    #[serde(default = "yes")]
    pub same_party: bool,
    #[serde(default)]
    pub watch: Vec<Watch>,
    /// 原始示範，讓使用者不必重錄就能重新整理規則。
    #[serde(default)]
    pub lesson: Lesson,
    /// 使用者已確認口說整理出的規則。
    #[serde(default)]
    pub reviewed: bool,
}

fn yes() -> bool {
    true
}

impl Profile {
    /// 有口說內容，但還沒整理或確認。
    pub fn needs_review(&self) -> bool {
        !self.reviewed && !self.lesson.spoken.is_empty()
    }

    /// 套用使用者確認過的規則。
    pub fn apply(&mut self, r: &Rules) {
        self.script = r.script(&self.lesson).to_string();
        self.same_servant = r.same_servant;
        self.same_craft_essence = r.same_craft_essence;
        self.same_party = r.same_party;
        self.watch = r.watch.clone();
        self.reviewed = true;
    }

    /// 目前畫面上符合示範的助戰。
    pub fn find_support(&self, frame: &Frame, t: &Templates) -> Option<Match> {
        let pick = self.support.as_ref()?;
        support_rows(frame, t).into_iter().find(|b| {
            (!self.same_servant || similar(frame, &pick.servant, loc::support_servant(b.region)))
                && (!self.same_craft_essence || similar(frame, &pick.ce, loc::support_ce(b.region)))
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("無法讀取 {}：{e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("設定檔損毀 {}：{e}", path.display()))
    }

    /// 先寫暫存檔再取代，避免中斷時留下半個檔案。
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let fail = |e: std::io::Error| format!("無法儲存 {}：{e}", path.display());
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(fail)?;
        std::fs::rename(&tmp, path).map_err(fail)
    }

    /// 在關卡列表中找示範的關卡，回傳名稱位置。
    pub fn find_quest(&self, frame: &Frame) -> Option<Match> {
        let r = loc::QUEST_LIST;
        let area = crate::geom::Region { x: 1560 - SLACK, w: 640 + SLACK * 2, ..r };
        frame.find(&self.quest.as_ref()?.0, area, TITLE_MIN)
    }

    /// 隊伍與示範相同。助戰那一格可能因對方設定而不同，所以容許一格不符。
    pub fn party_matches(&self, frame: &Frame) -> bool {
        if !self.same_party || self.party.is_empty() {
            return true;
        }
        let same = self
            .party
            .iter()
            .enumerate()
            .filter(|(i, t)| similar(frame, t, loc::party_member(*i)))
            .count();
        same + 1 >= self.party.len()
    }
}

/// 純色圖（例如空的隊伍格）沒有特徵可比對，改為要求兩邊都是純色。
fn similar(frame: &Frame, t: &Thumb, r: crate::geom::Region) -> bool {
    let area = frame.crop(r.pad(SLACK));
    let flat = |g: &GrayImage| {
        let (lo, hi) = g.pixels().fold((255u8, 0u8), |(l, h), p| (l.min(p.0[0]), h.max(p.0[0])));
        hi.saturating_sub(lo) < 12
    };
    if flat(&t.0) {
        return flat(&frame.crop(r));
    }
    match_best(&area, &t.0).is_some_and(|m| m.0 >= FACE_MIN)
}

/// 助戰列表中每一列的「編成確認」按鈕。
pub fn support_rows(frame: &Frame, t: &Templates) -> Vec<Match> {
    frame.find_rows(t.get(Tpl::SupportRow), loc::SUPPORT_ROWS, 0.8)
}
