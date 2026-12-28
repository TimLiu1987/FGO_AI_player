//! 從使用者的示範（點擊 + 畫面）推導出可重播的設定。
//!
//! 這裡只有判讀邏輯，不碰裝置。每拿到一張新畫面，就把「上一張到這一張之間」的點擊
//! 一起交給 [`Learner::step`]。

use std::collections::VecDeque;

use crate::cards::{self, Card, CardType};
use crate::geom::{Point, Region};
use crate::lesson::{Item, Lesson, Step};
use crate::locations as loc;
use crate::profile::{support_rows, Profile, SupportPick, Thumb};
use crate::screens::{detect, Screen, MIN_SCORE};
use crate::script::Action;
use crate::stage::StageTracker;
use crate::templates::{Server, Templates, Tpl};
use crate::vision::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// 還沒進戰鬥。
    Setup,
    /// 可以放技能。
    Command,
    /// 按下 Attack，卡片還沒出現。
    Dealing,
    /// 選卡中。
    Cards,
    /// 攻擊動畫，等下一回合或結算。
    Animating,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LearnError {
    StartedInBattle,
    MissedBattle,
    Defeated,
}

impl LearnError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::StartedInBattle => "示範要從關卡列表開始，請回到關卡列表再重新示範",
            Self::MissedBattle => "沒有錄到戰鬥過程，請重新示範",
            Self::Defeated => "示範的戰鬥敗北，請重新示範",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Face(usize),
    Np(usize),
}

pub struct Learner {
    server: Server,
    tpl: Templates,
    phase: Phase,
    last: Option<(Option<Screen>, Frame)>,
    stage: StageTracker,
    steps: Vec<Step>,
    /// 正在處理的點擊時間（示範開始後的秒數）。
    now: f32,
    quest: Option<Thumb>,
    support: Option<SupportPick>,
    class_tab: Option<(i32, i32)>,
    party: Vec<Thumb>,
    // 目前回合
    actions: Vec<(f32, Action)>,
    /// 最近一個動作還可以接目標或換人。
    open: bool,
    /// 最近一個技能點擊後拍到幾張畫面。
    open_frames: u32,
    /// 最新畫面上有選目標視窗。
    choosing: bool,
    /// 目標是在選目標視窗上點的。
    target_sure: bool,
    /// 正在看角色狀態視窗。
    viewing: bool,
    master_open: bool,
    swap: (Option<usize>, Option<usize>),
    hand: Vec<Card>,
    picks: Vec<(f32, Pick)>,
    /// 選卡階段連續看到戰鬥指令畫面／看不到卡片的張數。
    back_frames: u32,
    gone_frames: u32,
    samples: Vec<(Vec<Card>, Vec<usize>)>,
    notes: Vec<String>,
    warnings: Vec<String>,
}

impl Learner {
    pub fn new(server: Server) -> Self {
        Self {
            server,
            tpl: Templates::load(server),
            phase: Phase::Setup,
            last: None,
            stage: StageTracker::default(),
            steps: vec![],
            now: 0.0,
            quest: None,
            support: None,
            class_tab: None,
            party: vec![],
            actions: vec![],
            open: false,
            open_frames: 0,
            choosing: false,
            target_sure: false,
            viewing: false,
            master_open: false,
            swap: (None, None),
            hand: vec![],
            picks: vec![],
            back_frames: 0,
            gone_frames: 0,
            samples: vec![],
            notes: vec![],
            warnings: vec![],
        }
    }

    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// 取出要顯示給使用者的紀錄。
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub fn screen(&self) -> Option<Screen> {
        self.last.as_ref().and_then(|l| l.0)
    }

    /// 處理上一張畫面之後的點擊（秒數與位置），再處理新畫面。
    pub fn step(&mut self, taps: Vec<(f32, Point)>, frame: Frame) -> Result<(), LearnError> {
        let mut queue = VecDeque::from(taps);
        self.drain(&mut queue);
        let screen = detect(&frame, &self.tpl).map(|f| f.0);
        let before = self.phase;
        self.observe(screen, &frame)?;
        self.last = Some((screen, frame));
        // 畫面剛變成可操作：剩下的點擊發生在上一張之後，屬於新階段
        if self.phase != before {
            self.drain(&mut queue);
        }
        Ok(())
    }

    fn drain(&mut self, queue: &mut VecDeque<(f32, Point)>) {
        while matches!(self.phase, Phase::Setup | Phase::Command | Phase::Cards) {
            let Some((at, p)) = queue.pop_front() else { return };
            self.now = at;
            if self.viewing && self.phase != Phase::Setup {
                // 看角色狀態時的點擊都不算；點 ✕ 之後就回到原本的畫面
                self.viewing = !loc::STATUS_CLOSE.pad(20).contains(p);
                continue;
            }
            match self.phase {
                Phase::Setup => self.setup_tap(p),
                Phase::Command => self.command_tap(p),
                _ => self.card_tap(p),
            }
        }
    }

    // ---- 畫面 ----

    fn observe(&mut self, screen: Option<Screen>, frame: &Frame) -> Result<(), LearnError> {
        if screen == Some(Screen::Withdraw) {
            return Err(LearnError::Defeated);
        }
        self.open_frames += 1;
        self.choosing = screen == Some(Screen::SelectTarget);
        if screen == Some(Screen::ServantStatus) {
            self.viewing = true;
            return Ok(());
        }
        // 切換分頁的瞬間可能認不出來，看到其他畫面才算關閉
        if screen.is_some() {
            self.viewing = false;
        }
        let ended = matches!(
            screen,
            Some(Screen::Result | Screen::Bond | Screen::Drops | Screen::QuestReward | Screen::Repeat | Screen::Menu)
        );
        match self.phase {
            Phase::Setup => match screen {
                Some(Screen::Party) => {
                    self.party = (0..6).map(|i| Thumb(frame.crop(loc::party_member(i)))).collect();
                }
                Some(Screen::Battle) => {
                    if self.support.is_none() && self.party.is_empty() {
                        return Err(LearnError::StartedInBattle);
                    }
                    if self.quest.is_none() {
                        self.warn("沒有錄到關卡，重播時會點列表最上方的關卡");
                    }
                    if self.support.is_none() {
                        self.warn("沒有錄到助戰，重播時請改用其他助戰設定");
                    }
                    self.begin_turn(frame);
                }
                Some(Screen::Result) if self.support.is_some() || !self.party.is_empty() => {
                    return Err(LearnError::MissedBattle);
                }
                _ => {}
            },
            Phase::Command | Phase::Dealing | Phase::Cards | Phase::Animating if ended => {
                if self.phase == Phase::Cards {
                    self.commit();
                }
                self.phase = Phase::Done;
            }
            // 也接受沒讀到 Attack 點擊、卡片卻已出現的情況
            Phase::Command | Phase::Dealing | Phase::Cards
                if self.phase != Phase::Command || screen.is_none() =>
            {
                if screen == Some(Screen::Battle) {
                    self.back_frames += 1;
                    // 剛按下 Attack 的前幾張仍會看到指令畫面
                    if self.gone_frames >= 4 {
                        self.commit();
                        self.begin_turn(frame);
                    } else if self.back_frames >= 4 {
                        self.back_to_command();
                    }
                    return Ok(());
                }
                self.back_frames = 0;
                let hand = cards::read_cards(frame, &self.tpl);
                let known = hand.iter().filter(|c| c.kind.is_some() || c.stunned).count();
                if known >= 3 {
                    self.gone_frames = 0;
                    self.viewing = false;
                    self.phase = Phase::Cards;
                    if self.picks.is_empty() {
                        self.hand = hand;
                    }
                } else if self.phase == Phase::Cards {
                    self.gone_frames += 1;
                }
            }
            Phase::Animating if screen == Some(Screen::Battle) => self.begin_turn(frame),
            _ => {}
        }
        Ok(())
    }

    fn begin_turn(&mut self, frame: &Frame) {
        if !self.stage.next_turn(frame, &self.tpl) {
            self.warn("有回合讀不到波數，請確認腳本的分波位置");
        }
        self.phase = Phase::Command;
        self.actions.clear();
        self.open = false;
        self.master_open = false;
        self.clear_cards();
        let (w, t) = self.at();
        self.note(format!("第 {} 波第 {} 回合", w + 1, t + 1));
    }

    fn at(&self) -> (usize, usize) {
        self.stage.current().unwrap_or_default()
    }

    fn clear_cards(&mut self) {
        self.hand.clear();
        self.picks.clear();
        self.back_frames = 0;
        self.gone_frames = 0;
    }

    fn back_to_command(&mut self) {
        self.clear_cards();
        self.phase = Phase::Command;
    }

    /// 回合結束，寫入腳本。
    fn commit(&mut self) {
        let turn = Some(self.at());
        let picks = std::mem::take(&mut self.picks);
        let is_np = |p: &(f32, Pick)| matches!(p.1, Pick::Np(_));
        let cards_before = picks.iter().take_while(|p| !is_np(p)).count();
        if picks[cards_before..].iter().skip_while(|p| is_np(p)).any(is_np) {
            self.warn("有回合把指令卡夾在兩個寶具之間，重播時寶具會連續施放");
        }
        for (at, a) in std::mem::take(&mut self.actions) {
            self.steps.push(Step { at, turn, item: Some(Item::Action(a)), text: a.label() });
        }
        for &(at, p) in &picks {
            let item = match p {
                Pick::Np(slot) => Item::Np { slot, cards_before },
                Pick::Face(_) => Item::Cards,
            };
            self.steps.push(Step { at, turn, item: Some(item), text: self.pick_label(p) });
        }
        if picks.is_empty() {
            self.steps.push(Step { at: self.now, turn, item: Some(Item::Cards), text: "出卡".into() });
        }
        let faces: Vec<_> = picks.iter().filter_map(|p| if let Pick::Face(i) = p.1 { Some(i) } else { None }).collect();
        if !self.hand.is_empty() && !faces.is_empty() {
            self.samples.push((std::mem::take(&mut self.hand), faces));
        }
        self.phase = Phase::Animating;
    }

    // ---- 點擊 ----

    fn setup_tap(&mut self, p: Point) {
        let Some((Some(screen), frame)) = &self.last else { return };
        match screen {
            Screen::Menu if loc::QUEST_LIST.contains(p) => {
                let rows = frame.find_rows(self.tpl.get(Tpl::QuestInfo), loc::QUEST_INFO, MIN_SCORE);
                let title = rows
                    .iter()
                    .find(|i| loc::quest_row(i.region).contains(p))
                    .map(|i| loc::quest_title(i.region))
                    // 名稱被上方標題列遮住就不能用
                    .filter(|t| t.y >= loc::QUEST_LIST.y);
                self.quest = title.map(|t| Thumb(frame.crop(t)));
                self.support = None;
                self.class_tab = None;
                self.setup_step(if self.quest.is_some() { "記住關卡" } else { "看不清楚關卡名稱" });
            }
            Screen::Support if loc::SUPPORT_CLASSES.contains(p) => self.class_tab = Some((p.x, p.y)),
            Screen::Support => {
                let row = support_rows(frame, &self.tpl)
                    .into_iter()
                    .find(|b| loc::support_row(b.region).contains(p) && !b.region.contains(p));
                let Some(row) = row else { return };
                let (servant, ce) = (loc::support_servant(row.region), loc::support_ce(row.region));
                if ce.y + ce.h > 1430 || servant.y < loc::SUPPORT_LIST.y {
                    self.note("助戰沒有完整顯示，請捲動到完整顯示再選");
                    return;
                }
                self.support = Some(SupportPick {
                    servant: Thumb(frame.crop(servant)),
                    ce: Thumb(frame.crop(ce)),
                    class_tab: self.class_tab,
                });
                self.setup_step("記住助戰的從者與禮裝");
            }
            _ => {}
        }
    }

    fn setup_step(&mut self, text: &str) {
        self.note(text);
        self.steps.push(Step { at: self.now, turn: None, item: None, text: text.into() });
    }

    fn command_tap(&mut self, p: Point) {
        let hit = |c: Point, rx, ry| Region::around(c, rx, ry).contains(p);
        // 技能使用確認視窗
        if let Some((_, frame)) = &self.last {
            if self.open && frame.find(self.tpl.get(Tpl::SkillUse), loc::SKILL_USE, MIN_SCORE).is_some() {
                if !hit(loc::SKILL_OK, 260, 90) {
                    self.cancel_skill();
                }
                // 按下決定才會出現選目標視窗，從這裡重新計算
                self.open_frames = 0;
                return;
            }
        }
        if self.open {
            let is_master_3 = matches!(self.actions.last(), Some((_, Action::Master { skill: 2, .. })));
            if is_master_3 {
                if hit(loc::ORDER_CHANGE_OK, 280, 90) {
                    if let (Some(front), Some(back)) = self.swap {
                        self.actions.pop();
                        self.push(Action::OrderChange { front, back }, false);
                    }
                    return;
                }
                if let Some(i) = (0..6).find(|&i| hit(loc::order_member(i), 190, 300)) {
                    if i < 3 { self.swap.0 = Some(i) } else { self.swap.1 = Some(i - 3) }
                }
            }
            if self.choosing && hit(loc::TARGET_CLOSE, 100, 100) {
                self.cancel_skill();
                return;
            }
            // 截圖有間隔，手快時可能沒拍到視窗：先記下來，之後以視窗上的點擊為準
            let maybe = self.choosing || self.open_frames < 2 || self.tpl.dialogs.is_none();
            if let Some(i) = (0..3).find(|&i| maybe && hit(loc::skill_target(i), 180, 220)) {
                let sure = self.choosing && !self.target_sure;
                let label = match self.actions.last_mut() {
                    Some((_, Action::Servant { target, .. } | Action::Master { target, .. }))
                        if target.is_none() || sure =>
                    {
                        let changed = *target != Some(i);
                        *target = Some(i);
                        changed
                    }
                    _ => false,
                };
                self.target_sure |= self.choosing;
                if label && !is_master_3 {
                    self.note(format!("　→ 目標 {}", i + 1));
                }
                return;
            }
            if self.choosing {
                return;
            }
            if is_master_3 && loc::ORDER_CHANGE_AREA.contains(p) {
                return;
            }
        }
        let mx = self.stage.master_x();
        if hit(loc::ATTACK, 180, 180) {
            self.open = false;
            self.clear_cards();
            self.phase = Phase::Dealing;
        } else if let Some(i) = (0..9).find(|&i| hit(loc::servant_skill(i), 80, 90)) {
            self.push(Action::Servant { skill: i, target: None }, true);
        } else if hit(loc::master_open(mx), 110, 110) {
            self.master_open = !self.master_open;
        } else if let Some(i) = (0..3).find(|&i| self.master_open && hit(loc::master_skill(mx, i), 85, 90)) {
            self.master_open = false;
            self.push(Action::Master { skill: i, target: None }, true);
        } else if let Some(i) = (0..3).find(|&i| hit(loc::enemy(i), 230, 130)) {
            self.push(Action::Enemy(i), false);
        } else if hit(loc::COMMAND_SPELL, 110, 110) {
            self.warn("示範中點了令咒；程式不會使用令咒，重播時會略過");
        }
    }

    fn push(&mut self, a: Action, open: bool) {
        self.note(a.label());
        self.actions.push((self.now, a));
        self.open = open;
        self.open_frames = 0;
        self.choosing = false;
        self.target_sure = false;
        self.swap = (None, None);
    }

    fn cancel_skill(&mut self) {
        self.actions.pop();
        self.open = false;
        self.note("取消技能");
    }

    fn card_tap(&mut self, p: Point) {
        if loc::CARDS_BACK.contains(p) {
            self.back_to_command();
            return;
        }
        let pick = if let Some(i) = (0..3).find(|&i| loc::np_box(i).contains(p)) {
            Pick::Np(i)
        } else if (620..1310).contains(&p.y) {
            Pick::Face((p.x / 512).clamp(0, 4) as usize)
        } else {
            return;
        };
        if self.picks.iter().any(|p| p.1 == pick) {
            return;
        }
        self.picks.push((self.now, pick));
        if self.picks.len() == 3 {
            let text: Vec<String> = self.picks.iter().map(|p| self.pick_label(p.1)).collect();
            self.note(format!("出卡：{}", text.join("、")));
            self.commit();
        }
    }

    fn pick_label(&self, p: Pick) -> String {
        match p {
            Pick::Np(i) => format!("寶具 {}", i + 1),
            Pick::Face(i) => match self.hand.get(i).and_then(|c| c.kind) {
                Some(k) => format!("{k:?} 指令卡"),
                None => format!("第 {} 張指令卡", i + 1),
            },
        }
    }

    fn note(&mut self, s: impl Into<String>) {
        self.notes.push(s.into());
    }

    fn warn(&mut self, s: &str) {
        if !self.warnings.iter().any(|w| w == s) {
            self.warnings.push(s.into());
        }
    }

    /// 完成後取得設定與需要使用者留意的事項。
    pub fn finish(mut self) -> (Profile, Vec<String>) {
        let colors = infer_colors(&self.samples);
        let mut lesson = Lesson { steps: std::mem::take(&mut self.steps), ..Default::default() };
        lesson.skipped = lesson.repeated_taps();
        if !lesson.skipped.is_empty() {
            let n = lesson.skipped.len();
            self.warn(&format!("同一回合重複點的技能只保留一次，略過了 {n} 次點擊；可在 App 的教學大綱勾回來"));
        }
        let profile = Profile {
            server: self.server,
            script: lesson.script().to_string(),
            color_order: colors.iter().map(|c| format!("{c:?}").remove(0)).collect(),
            quest: self.quest,
            support: self.support,
            party: self.party,
            same_servant: false,
            same_craft_essence: false,
            same_party: true,
            watch: vec![],
            lesson,
            reviewed: false,
        };
        (profile, self.warnings)
    }
}

/// 找出最能解釋使用者選卡的色卡順序；分不出來時維持 BAQ。
pub fn infer_colors(samples: &[(Vec<Card>, Vec<usize>)]) -> [CardType; 3] {
    use CardType::{Arts as A, Buster as B, Quick as Q};
    let score = |colors: &[CardType; 3]| {
        samples
            .iter()
            .map(|(hand, picked)| {
                let kind = |i: usize| hand.iter().find(|c| c.slot == i).and_then(|c| c.kind);
                let ideal = cards::order(hand, colors);
                ideal.iter().zip(picked).filter(|(&a, &b)| kind(a).is_some() && kind(a) == kind(b)).count()
            })
            .sum::<usize>()
    };
    let mut best = ([B, A, Q], 0);
    for c in [[B, A, Q], [B, Q, A], [A, B, Q], [A, Q, B], [Q, A, B], [Q, B, A]] {
        let s = score(&c);
        if s > best.1 {
            best = (c, s);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::Affinity;
    use CardType::*;

    #[test]
    fn infers_color_preference_from_picks() {
        let hand = |k: [CardType; 5]| -> Vec<Card> {
            k.iter()
                .enumerate()
                .map(|(slot, &k)| Card { slot, kind: Some(k), stunned: false, affinity: Affinity::Normal })
                .collect()
        };
        assert_eq!(infer_colors(&[]), [Buster, Arts, Quick]);
        let arts_first = [
            (hand([Buster, Arts, Quick, Arts, Buster]), vec![1, 3, 2]),
            (hand([Quick, Buster, Arts, Quick, Buster]), vec![2, 0, 3]),
        ];
        assert_eq!(infer_colors(&arts_first), [Arts, Quick, Buster]);
    }
}
