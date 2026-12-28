//! 內建辨識圖。先找伺服器專用版本，再用共用版本。圖檔來自 FGA（MIT）。

use std::collections::HashMap;

use image::GrayImage;
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};

use crate::vision::to_gray;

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

pub struct Templates(HashMap<Tpl, GrayImage>);

impl Templates {
    pub fn load(server: Server) -> Self {
        Self(
            Tpl::ALL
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
        )
    }

    pub fn get(&self, t: Tpl) -> &GrayImage {
        &self.0[&t]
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
