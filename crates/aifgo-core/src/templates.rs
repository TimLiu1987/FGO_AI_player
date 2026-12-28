//! 內建辨識圖。先找伺服器專用版本，再用共用版本。圖檔來自 FGA（MIT）。

use std::collections::HashMap;

use image::GrayImage;
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};

use crate::geom::Point;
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

/// 戰鬥中會蓋在指令畫面上的視窗，截自日版實機。
pub struct BattleDialogs {
    /// 「対象を選択してください」。
    target: GrayImage,
    /// 「ステータス」與「状態変化」。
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
            // 切換分頁後，文字與底色的明暗會對調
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

/// 使用金蘋果需要的辨識圖，截自日版實機。
#[derive(Clone)]
pub struct GoldApple {
    /// 清單中的「黄金の果実」。
    name: GrayImage,
    /// 確認視窗的「黄金の果実を1個」。
    confirm: GrayImage,
    /// 確認視窗的「決定」。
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
        let ok = f.find_text(&self.ok, loc::RECOVERY_OK, APPLE_MIN)?;
        f.is_lit(&self.ok, &ok).then(|| ok.region.center())
    }

    pub fn images(&self) -> [&GrayImage; 3] {
        [&self.name, &self.confirm, &self.ok]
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
