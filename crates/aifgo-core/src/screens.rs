//! 判斷目前在哪個畫面。

use serde::Serialize;

use crate::geom::Region;
use crate::locations as loc;
use crate::templates::{Templates, Tpl};
use crate::vision::{Frame, Match};

pub const MIN_SCORE: f32 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    /// 體力不足對話框，含聖晶石選項。
    Stamina,
    /// 敗北後的撤退對話框，含聖晶石復活選項。
    Withdraw,
    InventoryFull,
    Retry,
    /// 技能的選目標視窗。背後的 Attack 仍看得到。
    SelectTarget,
    /// 點到從者頭像時打開的角色狀態視窗。
    ServantStatus,
    Battle,
    Menu,
    Bond,
    Result,
    Drops,
    QuestReward,
    Support,
    /// 出發前的隊伍確認。
    Party,
    Repeat,
    OutOfPods,
    InterludeEnd,
    StorySkip,
    FriendRequest,
    /// 一般確認視窗。背後的畫面仍可能露出來，不可當成那個畫面操作。
    Confirm,
    /// 使用果實的數量視窗。
    FruitCount,
    Bond10,
    CeDetails,
    RankUp,
}

impl Screen {
    pub fn label(self) -> &'static str {
        match self {
            Screen::Stamina => "體力不足",
            Screen::Withdraw => "戰鬥敗北",
            Screen::InventoryFull => "持有數已滿",
            Screen::Retry => "連線重試",
            Screen::SelectTarget => "選擇技能目標",
            Screen::ServantStatus => "角色狀態",
            Screen::Battle => "戰鬥中（可行動）",
            Screen::Menu => "關卡列表",
            Screen::Bond => "羈絆結算",
            Screen::Result => "戰鬥結果",
            Screen::Drops => "掉落物",
            Screen::QuestReward => "關卡報酬",
            Screen::Support => "選擇助戰",
            Screen::Party => "隊伍確認",
            Screen::Repeat => "連續出擊",
            Screen::OutOfPods => "次數已用完",
            Screen::InterludeEnd => "幕間結束",
            Screen::StorySkip => "劇情",
            Screen::FriendRequest => "好友申請",
            Screen::Confirm => "確認視窗",
            Screen::FruitCount => "選擇果實數量",
            Screen::Bond10 => "羈絆禮裝",
            Screen::CeDetails => "禮裝詳細",
            Screen::RankUp => "強化完成",
        }
    }
}

/// 判斷順序：會花費資源的對話框最優先。
const RULES: &[(Screen, Tpl, Region, f32)] = &[
    (Screen::Stamina, Tpl::Stamina, loc::STAMINA, MIN_SCORE),
    (Screen::Withdraw, Tpl::Withdraw, loc::WITHDRAW, MIN_SCORE),
    (Screen::InventoryFull, Tpl::InventoryFull, loc::INVENTORY_FULL, MIN_SCORE),
    (Screen::Retry, Tpl::Retry, loc::RETRY, MIN_SCORE),
    (Screen::Battle, Tpl::Battle, loc::BATTLE, MIN_SCORE),
    (Screen::Repeat, Tpl::Repeat, loc::REPEAT, MIN_SCORE),
    (Screen::OutOfPods, Tpl::Close, loc::OUT_OF_PODS, MIN_SCORE),
    (Screen::InterludeEnd, Tpl::Close, loc::INTERLUDE_END, MIN_SCORE),
    (Screen::FriendRequest, Tpl::FriendRequest, loc::FRIEND_REQUEST, MIN_SCORE),
    (Screen::Confirm, Tpl::Confirm, loc::CONFIRM, MIN_SCORE),
    (Screen::Menu, Tpl::Menu, loc::MENU, MIN_SCORE),
    (Screen::Bond, Tpl::Bond, loc::BOND, MIN_SCORE),
    (Screen::Result, Tpl::Result, loc::RESULT, MIN_SCORE),
    (Screen::Result, Tpl::MasterLevelUp, loc::MASTER_LEVEL_UP, MIN_SCORE),
    (Screen::Result, Tpl::MasterExp, loc::MASTER_EXP, MIN_SCORE),
    (Screen::Drops, Tpl::MatRewards, loc::MAT_REWARDS, MIN_SCORE),
    (Screen::QuestReward, Tpl::QuestReward, loc::QUEST_REWARD, MIN_SCORE),
    (Screen::Support, Tpl::SupportScreen, loc::SUPPORT, 0.85),
    (Screen::Party, Tpl::Party, loc::PARTY, 0.85),
    (Screen::StorySkip, Tpl::StorySkip, loc::STORY_SKIP, MIN_SCORE),
    (Screen::Bond10, Tpl::Bond10, loc::BOND10, MIN_SCORE),
    (Screen::CeDetails, Tpl::CeDetails, loc::CE_DETAILS, MIN_SCORE),
    (Screen::RankUp, Tpl::RankUp, loc::RANK_UP, MIN_SCORE),
];

/// 蓋在戰鬥指令畫面上的視窗。
fn dialog(frame: &Frame, t: &Templates) -> Option<(Screen, Match)> {
    let d = t.dialogs.as_ref()?;
    let target = d.select_target(frame).map(|m| (Screen::SelectTarget, m));
    target.or_else(|| d.servant_status(frame).map(|m| (Screen::ServantStatus, m)))
}

/// 使用體力回復道具的視窗。捲動後的清單沒有聖晶石，所以另外看標題。
fn recovery(frame: &Frame, t: &Templates) -> Option<(Screen, Match)> {
    let r = t.recovery.as_ref()?;
    if let Some(m) = r.count_dialog(frame) {
        return Some((Screen::FruitCount, m));
    }
    let m = r.list_title(frame)?;
    // 清單可能露在確認視窗後面
    frame.find(t.get(Tpl::Confirm), loc::CONFIRM, MIN_SCORE).is_none().then_some((Screen::Stamina, m))
}

pub fn detect(frame: &Frame, t: &Templates) -> Option<(Screen, Match)> {
    if let Some(found) = recovery(frame, t) {
        return Some(found);
    }
    RULES.iter().find_map(|&(s, tpl, r, min)| {
        let over = if s == Screen::Battle { dialog(frame, t) } else { None };
        over.or_else(|| frame.find(t.get(tpl), r, min).map(|m| (s, m)))
    })
}

/// 被視窗蓋住的戰鬥指令畫面不算 `Battle`。
pub fn is_screen(frame: &Frame, t: &Templates, screen: Screen) -> bool {
    let over = || dialog(frame, t).map(|d| d.0);
    let asking = || recovery(frame, t).map(|d| d.0);
    match screen {
        Screen::FruitCount => asking() == Some(screen),
        Screen::Stamina if asking() == Some(screen) => true,
        // 數量視窗也有相同的底部文字，但不是一般確認視窗
        Screen::Confirm if asking() == Some(Screen::FruitCount) => false,
        Screen::SelectTarget | Screen::ServantStatus => over() == Some(screen),
        _ => {
            RULES
                .iter()
                .filter(|r| r.0 == screen)
                .any(|&(_, tpl, r, min)| frame.find(t.get(tpl), r, min).is_some())
                && (screen != Screen::Battle || over().is_none())
        }
    }
}

/// 每個樣板的最佳分數，供校正與除錯。
pub fn scores(frame: &Frame, t: &Templates) -> Vec<(Screen, Tpl, f32)> {
    RULES
        .iter()
        .map(|&(s, tpl, r, _)| (s, tpl, frame.best(t.get(tpl), r).map_or(0.0, |m| m.score)))
        .collect()
}
