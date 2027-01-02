//! 16:9 畫面的座標（2560x1440）。數值參考 FGA（MIT）。

use crate::geom::{pt, rg, Point, Region};

pub const MENU: Region = rg(2100, 1200, 460, 240);
/// 最上方關卡列。刻意避開右側的獎勵縮圖與「i」按鈕。
pub const MENU_FIRST_QUEST: Point = pt(1850, 440);
/// 隊伍確認畫面左上的「Starting Member」。
pub const PARTY: Region = rg(40, 200, 480, 100);
pub const START_QUEST: Point = pt(2400, 1350);

/// 關卡列右側「i」按鈕的搜尋範圍。
pub const QUEST_INFO: Region = rg(2360, 184, 104, 1256);
pub const QUEST_LIST: Region = rg(1240, 190, 1230, 1010);
pub const QUEST_SWIPE: (Point, Point) = (pt(1860, 1040), pt(1860, 780));

/// 由「i」按鈕的位置推算整列與關卡名稱的位置。
pub fn quest_row(info: Region) -> Region {
    rg(1240, info.y - 188, 1230, 280)
}
pub fn quest_title(info: Region) -> Region {
    rg(1560, info.y - 160, 640, 60)
}

/// 助戰列右側「編成確認」按鈕的搜尋範圍。
pub const SUPPORT_ROWS: Region = rg(2100, 340, 370, 1100);
pub const SUPPORT_LIST: Region = rg(90, 340, 2320, 1090);
pub const SUPPORT_CLASSES: Region = rg(100, 200, 1420, 116);
pub const SUPPORT_SWIPE: (Point, Point) = (pt(1200, 1200), pt(1200, 820));
pub const SUPPORT_REFRESH: Point = pt(1860, 260);

/// 一般確認視窗底部的「confirmation」與右側的「是」。
pub const CONFIRM: Region = rg(1040, 1170, 480, 90);
pub const CONFIRM_YES: Point = pt(1677, 1127);

pub fn support_row(button: Region) -> Region {
    rg(90, button.y - 40, 2320, 390)
}
/// 只取頭像中不會被等級、星數、圖示蓋住的部分。
pub fn support_servant(button: Region) -> Region {
    rg(140, button.y + 32, 220, 132)
}
pub fn support_ce(button: Region) -> Region {
    rg(160, button.y + 228, 200, 76)
}

/// 隊伍確認畫面第 i 位（0..6）的頭像。
pub fn party_member(i: usize) -> Region {
    rg([132, 532, 932, 1360, 1760, 2160][i], 430, 200, 230)
}

pub const STAMINA: Region = rg(600, 200, 300, 300);
/// AP 回復清單中道具名稱的範圍，不含圖示與持有數量。
pub const RECOVERY_NAMES: Region = rg(880, 220, 400, 927);
/// 使用道具的確認視窗：第一行文字，以及右側的按鈕。
pub const RECOVERY_CONFIRM: Region = rg(780, 370, 720, 130);
pub const RECOVERY_OK: Region = rg(1420, 1060, 520, 130);
/// 不會隨清單捲動的標題與說明。
pub const RECOVERY_TITLE: Region = rg(900, 68, 760, 124);
/// 名稱的中心在這個高度內，整列才會完整露出。
pub const RECOVERY_VISIBLE: std::ops::Range<i32> = 266..950;
pub const RECOVERY_SWIPE: (Point, Point) = (pt(1200, 880), pt(1200, 480));
/// 有數量滑桿的確認視窗：標題、果實名稱、「の果実の消費数：」與兩個按鈕。台版的位置相同。
pub const FRUIT_TITLE: Region = rg(952, 100, 656, 80);
pub const FRUIT_NAME: Region = rg(880, 220, 400, 110);
pub const FRUIT_COUNT: Region = rg(1040, 690, 500, 96);
pub const FRUIT_OK: Region = rg(1420, 1100, 520, 140);
pub const FRUIT_CANCEL: Region = rg(660, 1100, 440, 140);
/// 由「消費数：」的右端推算一位數與後面的「個」。兩位數的間隔不同，不會符合。
pub fn fruit_digit(label: Region) -> Region {
    rg(label.x + label.w + 4, label.y + 2, 40, 56).pad(4)
}
pub fn fruit_unit(label: Region) -> Region {
    rg(label.x + label.w + 44, label.y, 56, 60).pad(4)
}
pub const INVENTORY_FULL: Region = rg(1000, 860, 560, 190);
pub const OUT_OF_PODS: Region = rg(1168, 1088, 219, 72);
pub const INTERLUDE_END: Region = rg(765, 1080, 230, 90);
pub const INTERLUDE_CLOSE: Point = pt(881, 1125);
pub const RETRY: Region = rg(1300, 1000, 700, 300);
pub const WITHDRAW: Region = rg(400, 540, 1800, 333);
pub const STORY_SKIP: Region = rg(2240, 20, 300, 120);
pub const STORY_SKIP_TAP: Point = pt(2360, 80);
pub const STORY_SKIP_YES: Point = pt(1600, 1100);

pub const SUPPORT: Region = rg(0, 0, 200, 400);
pub const SUPPORT_FIRST: Point = pt(1280, 500);

pub const RESULT: Region = rg(100, 300, 700, 200);
pub const RESULT_NEXT: Point = pt(1600, 1350);
pub const BOND: Region = rg(2000, 600, 120, 400);
pub const BOND10: Region = rg(1050, 1216, 33, 28);
pub const CE_DETAILS: Region = rg(0, 512, 135, 115);
pub const CE_DETAILS_CLOSE: Point = pt(80, 60);
pub const MASTER_EXP: Region = rg(1280, 350, 400, 110);
pub const MASTER_LEVEL_UP: Region = rg(1990, 160, 250, 270);
pub const RANK_UP: Region = rg(1550, 730, 220, 340);
pub const MAT_REWARDS: Region = rg(2080, 1220, 280, 130);
pub const QUEST_REWARD: Region = rg(1630, 140, 370, 250);
pub const FRIEND_REQUEST: Region = rg(1880, 150, 100, 94);
pub const FRIEND_REQUEST_REJECT: Point = pt(600, 1200);
pub const REPEAT: Region = rg(1400, 1000, 800, 300);
pub const CENTER: Point = pt(1280, 720);

pub const BATTLE: Region = rg(2105, 1259, 336, 116);
pub const ATTACK: Point = pt(2300, 1200);
pub const SKILL_USE: Region = rg(1070, 320, 420, 85);
pub const SKILL_OK: Point = pt(1680, 850);
/// 選目標視窗的標題與右上角 ✕。
pub const TARGET_TITLE: Region = rg(920, 320, 740, 130);
pub const TARGET_CLOSE: Point = pt(2196, 304);
/// 角色狀態視窗的兩個分頁與右上角 ✕。
pub const STATUS_TAB: Region = rg(450, 90, 364, 100);
pub const EFFECTS_TAB: Region = rg(980, 90, 308, 100);
pub const STATUS_CLOSE: Region = rg(2110, 60, 132, 132);
pub const CLOSE_EXTRA: Point = pt(2260, 940);
pub const BATTLE_MENU: Region = rg(2160, 360, 400, 80);
/// 找不到戰鬥選單時的預設 x。
pub const MASTER_X_DEFAULT: i32 = 2262;
/// 換人視窗中六名成員所在的範圍。
pub const ORDER_CHANGE_AREA: Region = rg(90, 400, 2380, 600);
pub const ORDER_CHANGE_OK: Point = pt(1280, 1260);

/// 從者技能 0..9（A1..C3）。
pub fn servant_skill(i: usize) -> Point {
    pt([148, 324, 500, 784, 960, 1136, 1418, 1594, 1770][i], 1158)
}

/// 技能目標 0..3。
pub fn skill_target(i: usize) -> Point {
    pt(1280 + [-580, 0, 660][i], 880)
}

pub fn master_open(x: i32) -> Point {
    pt(x, 640)
}

pub fn master_skill(x: i32, i: usize) -> Point {
    pt(x + [-562, -382, -222][i], 620)
}

/// 場上三人的更換位置 0..3，後排為 3..6。
pub fn order_member(i: usize) -> Point {
    pt(1280 + [-1000, -600, -200, 200, 600, 1000][i], 700)
}

pub fn enemy(i: usize) -> Point {
    pt([90, 570, 1050][i], 80)
}

pub fn stage_count(x: i32) -> Region {
    rg(x - 638, 23, 33, 53)
}

pub fn card(i: usize) -> Point {
    pt(1280 + [-980, -530, 20, 520, 1070][i], 1000)
}

pub fn np(i: usize) -> Point {
    [pt(1000, 220), pt(1300, 400), pt(1740, 400)][i]
}

/// 點選寶具後，關閉可能出現的無法使用提示。
pub const NP_WARNING_CLOSE: Point = pt(2260, 540);

/// 寶具卡可點的範圍。
pub fn np_box(i: usize) -> Region {
    rg([610, 1070, 1540][i], 100, 450, 510)
}
pub const CARDS_BACK: Region = rg(2260, 1315, 300, 125);
pub const COMMAND_SPELL: Point = pt(2120, 160);

/// 卡片上的臉部，避開上方的狀態圖示與下方的顏色文字。
fn face(left: i32, top: i32) -> Region {
    rg(left + 54, top + 26, 180, 138)
}
pub fn card_face(i: usize) -> Region {
    face([104, 616, 1126, 1642, 2162][i], 816)
}
/// 寶具 2 沒有實機畫面，取左右兩張的中間。
pub fn np_face(i: usize) -> Region {
    face([672, 1134, 1596][i], 216)
}

pub fn card_type(i: usize) -> Region {
    rg(512 * i as i32, 1060, 512, 200)
}

pub fn card_affinity(i: usize) -> Region {
    rg(1280 + [-985, -470, 41, 554, 1068][i], 590, 250, 260)
}

pub fn card_stun(i: usize) -> Region {
    rg(512 * i as i32, 930, 248, 188)
}
