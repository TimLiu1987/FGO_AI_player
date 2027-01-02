//! 內建辨識圖。先找伺服器專用版本，再用共用版本。圖檔來自 FGA（MIT），部分截自實機。

use std::collections::HashMap;

use image::GrayImage;
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};

use crate::geom::{Point, Region};
use crate::locations as loc;
use crate::screens::MIN_SCORE;
use crate::vision::{to_gray, Frame, Match};

/// 會用掉道具，所以比一般畫面嚴格。
const APPLE_MIN: f32 = 0.9;

static ASSETS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/assets/templates");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Server {
    Jp,
    Tw,
}

impl Server {
    pub fn packages(self) -> &'static [&'static str] {
        match self {
            Server::Jp => &["com.aniplex.fategrandorder"],
            Server::Tw => &["com.komoe.fgomycard", "com.xiaomeng.fategrandorder"],
        }
    }

    pub fn from_package(pkg: &str) -> Option<Self> {
        [Server::Jp, Server::Tw].into_iter().find(|s| s.packages().contains(&pkg))
    }

    fn dir(self) -> &'static str {
        match self {
            Server::Jp => "jp",
            Server::Tw => "tw",
        }
    }
}

macro_rules! templates {
    ($($name:ident => $file:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Tpl { $($name),+ }
        impl Tpl {
            pub const ALL: &'static [Tpl] = &[$(Tpl::$name),+];
            fn file(self) -> &'static str { match self { $(Tpl::$name => $file),+ } }
        }
    };
}

templates! {
    Battle => "battle.png",
    Menu => "menu.png",
    Stamina => "stamina.png",
    Bond => "bond.png",
    Bond10 => "bond10.png",
    CeDetails => "ce_details.png",
    StorySkip => "storyskip.png",
    Withdraw => "withdraw.png",
    SupportScreen => "support_screen.png",
    Party => "party.png",
    Confirm => "confirm.png",
    QuestInfo => "quest_info.png",
    SupportRow => "support_row.png",
    FriendRequest => "support_extra.png",
    MasterLevelUp => "master_lvl_up.png",
    MasterExp => "master_exp.png",
    RankUp => "rank_up.png",
    Result => "result.png",
    MatRewards => "mat_rewards.png",
    QuestReward => "questreward.png",
    Repeat => "repeat.png",
    Retry => "retry.png",
    Close => "close.png",
    InventoryFull => "inven_full.png",
    SkillUse => "skill_use.png",
    BattleMenu => "battle_menu.png",
    Buster => "buster.png",
    Arts => "art.png",
    Quick => "quick.png",
    Weak => "weak.png",
    Resist => "resist.png",
    Stun => "stun.png",
    StunBuster => "stun_buster.png",
    StunArts => "stun_arts.png",
    StunQuick => "stun_quick.png",
    Immobilized => "immobilized.png",
}

pub struct Templates {
    images: HashMap<Tpl, GrayImage>,
    /// 沒有素材的伺服器為 `None`。
    pub dialogs: Option<BattleDialogs>,
    pub recovery: Option<Recovery>,
}

impl Templates {
    pub fn load(server: Server) -> Self {
        Self {
            images: Tpl::ALL
                .iter()
                .map(|&t| {
                    let file = [server.dir(), "common"]
                        .iter()
                        .find_map(|d| ASSETS.get_file(format!("{d}/{}", t.file())))
                        .unwrap_or_else(|| panic!("內建樣板遺失：{}", t.file()));
                    let img = image::load_from_memory(file.contents()).expect("內建樣板損毀");
                    (t, to_gray(&img.to_rgb8()))
                })
                .collect(),
            dialogs: BattleDialogs::load(server),
            recovery: Recovery::load(server),
        }
    }

    pub fn get(&self, t: Tpl) -> &GrayImage {
        &self.images[&t]
    }
}

/// 不是每個伺服器都有的圖。
fn optional(server: Server, name: &str) -> Option<GrayImage> {
    let file = ASSETS.get_file(format!("{}/{name}.png", server.dir()))?;
    Some(image::load_from_memory(file.contents()).expect("內建樣板損毀").to_luma8())
}

/// 戰鬥中會蓋在指令畫面上的視窗，截自各伺服器的實機。
pub struct BattleDialogs {
    /// 「対象を選択してください」；台版為「請選擇對象」。
    target: GrayImage,
    /// 「ステータス」與「状態変化」；台版為「狀態數值」與「狀態變化」。
    tabs: [GrayImage; 2],
    close: GrayImage,
}

impl BattleDialogs {
    fn load(server: Server) -> Option<Self> {
        let get = |name| optional(server, name);
        Some(Self {
            target: get("select_target")?,
            tabs: [get("status_tab")?, get("effects_tab")?],
            close: get("window_close")?,
        })
    }

    /// 選目標視窗的標題。
    pub fn select_target(&self, f: &Frame) -> Option<Match> {
        f.find_text(&self.target, loc::TARGET_TITLE, MIN_SCORE)
    }

    /// 角色狀態視窗的 ✕。兩個分頁的文字也都要認得出來。
    pub fn servant_status(&self, f: &Frame) -> Option<Match> {
        let close = f.find(&self.close, loc::STATUS_CLOSE, MIN_SCORE)?;
        let shown = |tab: &GrayImage, area| {
            // 切換分頁後，文字與底色的明暗會對調。台版只拍到選取「狀態數值」的畫面，另一種未實測
            let mut swapped = tab.clone();
            image::imageops::invert(&mut swapped);
            [tab, &swapped].iter().any(|t| f.find(t, area, MIN_SCORE).is_some())
        };
        (shown(&self.tabs[0], loc::STATUS_TAB) && shown(&self.tabs[1], loc::EFFECTS_TAB)).then_some(close)
    }

    /// 選目標標題、兩個分頁、✕。
    pub fn images(&self) -> [&GrayImage; 4] {
        [&self.target, &self.tabs[0], &self.tabs[1], &self.close]
    }
}

/// 使用金蘋果需要的辨識圖，截自各伺服器的實機。
#[derive(Clone)]
pub struct GoldApple {
    /// 清單中的「黄金の果実」；台版為「黃金果實」。
    name: GrayImage,
    /// 確認視窗的「黄金の果実を1個」；台版為「消耗1個黃金果」，最後一個字超出搜尋範圍。
    confirm: GrayImage,
    /// 確認視窗的「決定」；台版為「確定」。
    ok: GrayImage,
}

impl GoldApple {
    /// 沒有素材的伺服器為 `None`。
    pub fn load(server: Server) -> Option<Self> {
        let get = |name| optional(server, name);
        Some(Self { name: get("gold_apple")?, confirm: get("gold_apple_confirm")?, ok: get("gold_apple_ok")? })
    }

    /// AP 回復清單中的金蘋果，以及能不能用（0 個時會變暗）。
    pub fn in_list(&self, f: &Frame) -> Option<(Point, bool)> {
        let m = f.find_text(&self.name, loc::RECOVERY_NAMES, APPLE_MIN)?;
        Some((m.region.center(), f.is_lit(&self.name, &m)))
    }

    /// 確定是「使用 1 個金蘋果」的確認視窗時，回傳「決定」的位置。
    pub fn ok_button(&self, f: &Frame) -> Option<Point> {
        f.find_text(&self.confirm, loc::RECOVERY_CONFIRM, APPLE_MIN)?;
        self.lit_ok(f, loc::RECOVERY_OK)
    }

    /// 可以按的「決定」。
    fn lit_ok(&self, f: &Frame, area: Region) -> Option<Point> {
        let ok = f.find_text(&self.ok, area, APPLE_MIN)?;
        f.is_lit(&self.ok, &ok).then(|| ok.region.center())
    }

    pub fn images(&self) -> [&GrayImage; 3] {
        [&self.name, &self.confirm, &self.ok]
    }
}

/// 可以自動使用的體力回復道具。依回復量由少到多排列，也就是使用順序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fruit {
    Copper,
    Blue,
    Silver,
    Gold,
}

impl Fruit {
    pub const ALL: [Fruit; 4] = [Fruit::Copper, Fruit::Blue, Fruit::Silver, Fruit::Gold];

    pub fn name(self) -> &'static str {
        match self {
            Fruit::Copper => "銅蘋果",
            Fruit::Blue => "藍蘋果",
            Fruit::Silver => "銀蘋果",
            Fruit::Gold => "金蘋果",
        }
    }
}

/// AP 回復清單與確認視窗的辨識圖，截自各伺服器的實機。
pub struct Recovery {
    /// 清單的標題「AP回復」與下一行說明。台版只取說明「消耗道具恢復AP」，因為標題在確認視窗後面仍看得到。
    title: GrayImage,
    /// 名稱，順序同 [`Fruit::ALL`]。
    names: [GrayImage; 4],
    /// 沒有數量滑桿的確認視窗，只有金蘋果的素材。
    gold: GoldApple,
    /// 有數量滑桿的確認視窗。
    count_title: GrayImage,
    label: GrayImage,
    unit: GrayImage,
    cancel: GrayImage,
    /// 1–9，截自「消費数：N個」。
    ///
    /// 台版的字型和日版不同，不能共用。台版的 7 和 8 沒有拍到這一行，改用同一個視窗「恢復後AP」的數字
    /// （1–6 用同樣的做法，和這一行相符 0.98 以上），未經實機驗證；9 沒有素材，遇到時讀不出來，會停止。
    digits: Vec<(u32, GrayImage)>,
}

impl Recovery {
    fn load(server: Server) -> Option<Self> {
        let get = |name: &str| optional(server, name);
        let digit = |n: u32| Some((n, get(&format!("fruit_digit_{n}"))?));
        let gold = GoldApple::load(server)?;
        Some(Self {
            title: get("recovery_title")?,
            names: [get("copper_fruit")?, get("blue_fruit")?, get("silver_fruit")?, gold.name.clone()],
            gold,
            count_title: get("fruit_count_title")?,
            label: get("fruit_count_label")?,
            unit: get("fruit_count_unit")?,
            cancel: get("fruit_cancel")?,
            digits: (1..=9).filter_map(digit).collect(),
        })
    }

    /// 清單的標題。捲動後看不到聖晶石時，靠它認出清單。
    pub fn list_title(&self, f: &Frame) -> Option<Match> {
        f.find(&self.title, loc::RECOVERY_TITLE, MIN_SCORE)
    }

    /// 清單中整列都露出來的果實，以及能不能用（0 個時會變暗）。
    pub fn in_list(&self, f: &Frame, fruit: Fruit) -> Option<(Point, bool)> {
        let name = self.name(fruit);
        let m = f.find_text(name, loc::RECOVERY_NAMES, APPLE_MIN)?;
        let p = m.region.center();
        loc::RECOVERY_VISIBLE.contains(&p.y).then(|| (p, f.is_lit(name, &m)))
    }

    /// 有數量滑桿的確認視窗。
    pub fn count_dialog(&self, f: &Frame) -> Option<Match> {
        f.find(&self.count_title, loc::FRUIT_TITLE, MIN_SCORE)
    }

    /// 數量視窗上的果實是不是 `fruit`。
    pub fn asks_about(&self, f: &Frame, fruit: Fruit) -> bool {
        self.count_dialog(f).is_some() && f.find_text(self.name(fruit), loc::FRUIT_NAME, APPLE_MIN).is_some()
    }

    /// 「消費数：N個」的 N。只認得有素材的一位數；兩位數會重新置中，「個」不在預期的位置，所以是 `None`。
    pub fn count(&self, f: &Frame) -> Option<u32> {
        let label = f.find_text(&self.label, loc::FRUIT_COUNT, APPLE_MIN)?.region;
        f.find(&self.unit, loc::fruit_unit(label), APPLE_MIN)?;
        let read = |(n, t): &(u32, GrayImage)| Some((*n, f.find(t, loc::fruit_digit(label), APPLE_MIN)?.score));
        self.digits.iter().filter_map(read).max_by(|a, b| a.1.total_cmp(&b.1)).map(|d| d.0)
    }

    /// 確定視窗問的是 `fruit`，數量讀得出來，而且能按決定時，回傳數量與「決定」的位置。
    pub fn confirm(&self, f: &Frame, fruit: Fruit) -> Option<(u32, Point)> {
        if self.count_dialog(f).is_none() {
            return if fruit == Fruit::Gold { self.gold.ok_button(f).map(|p| (1, p)) } else { None };
        }
        if !self.asks_about(f, fruit) {
            return None;
        }
        Some((self.count(f)?, self.gold.lit_ok(f, loc::FRUIT_OK)?))
    }

    pub fn cancel_button(&self, f: &Frame) -> Option<Point> {
        self.count_dialog(f)?;
        let m = f.find(&self.cancel, loc::FRUIT_CANCEL, APPLE_MIN)?;
        f.is_lit(&self.cancel, &m).then(|| m.region.center())
    }

    pub fn name(&self, fruit: Fruit) -> &GrayImage {
        &self.names[fruit as usize]
    }

    pub fn digits(&self) -> &[(u32, GrayImage)] {
        &self.digits
    }

    /// 清單標題、數量視窗標題、「の果実の消費数：」、「個」、「キャンセル」、「決定」。
    /// 台版依序為「消耗道具恢復AP」、「消耗果實恢復AP」、「果實的消耗數：」、「個」、「取消」、「確定」。
    pub fn images(&self) -> [&GrayImage; 6] {
        [&self.title, &self.count_title, &self.label, &self.unit, &self.cancel, &self.gold.ok]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_exists_for_both_servers() {
        for s in [Server::Jp, Server::Tw] {
            let t = Templates::load(s);
            for &k in Tpl::ALL {
                assert!(t.get(k).width() > 5);
            }
        }
    }
}
