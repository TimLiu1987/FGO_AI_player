//! 追蹤目前第幾波、第幾回合。刷關與示範錄製共用。

use image::GrayImage;

use crate::locations as loc;
use crate::screens::MIN_SCORE;
use crate::templates::{Templates, Tpl};
use crate::vision::{match_best, threshold, Frame};

const WHITE: u8 = 171;

struct Battle {
    wave: usize,
    turn: usize,
    count: GrayImage,
}

#[derive(Default)]
pub struct StageTracker {
    battle: Option<Battle>,
    master_x: Option<i32>,
}

/// 至少同時有白色與背景，才算讀得到數字。
fn readable(s: &GrayImage) -> bool {
    s.pixels().any(|p| p.0[0] > 0) && s.pixels().any(|p| p.0[0] == 0)
}

impl StageTracker {
    /// 每個回合開始時呼叫一次。回傳 `false` 代表讀不到波數，假設仍在同一波。
    pub fn next_turn(&mut self, frame: &Frame, t: &Templates) -> bool {
        let x = *self.master_x.get_or_insert_with(|| {
            frame
                .find(t.get(Tpl::BattleMenu), loc::BATTLE_MENU, MIN_SCORE)
                .map_or(loc::MASTER_X_DEFAULT, |m| m.region.center().x)
        });
        let r = loc::stage_count(x);
        let count = threshold(&frame.crop(r), WHITE);
        let Some(b) = self.battle.as_mut() else {
            self.battle = Some(Battle { wave: 0, turn: 0, count });
            return true;
        };
        if !readable(&count) {
            b.turn += 1;
            return false;
        }
        // 容許 3 像素的位移
        let same = readable(&b.count)
            && match_best(&threshold(&frame.crop(r.pad(6)), WHITE), &b.count).is_some_and(|m| m.0 >= MIN_SCORE);
        if same {
            b.turn += 1;
        } else {
            *b = Battle { wave: b.wave + 1, turn: 0, count };
        }
        true
    }

    /// (波, 回合)，皆從 0 起算；不在戰鬥中為 `None`。
    pub fn current(&self) -> Option<(usize, usize)> {
        self.battle.as_ref().map(|b| (b.wave, b.turn))
    }

    /// 結束這場戰鬥；回傳原本是否在戰鬥中。
    pub fn finish(&mut self) -> bool {
        self.battle.take().is_some()
    }

    /// 御主技能按鈕的 x 座標。
    pub fn master_x(&self) -> i32 {
        self.master_x.unwrap_or(loc::MASTER_X_DEFAULT)
    }
}
