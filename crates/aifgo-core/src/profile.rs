//! 示範學到的內容。存成單一 JSON 檔，圖片以 base64 PNG 內嵌。

use std::io::Cursor;
use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{imageops, GrayImage, ImageFormat};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

use crate::lesson::{Lesson, Rules, Spoken, TurnCards, Watch};
use crate::locations as loc;
use crate::script::Script;
use crate::templates::{Server, Templates, Tpl};
use crate::vision::{match_best, worst_part, Frame, Match};

const TITLE_MIN: f32 = 0.87;
/// 關卡名稱最不像的一段至少要多像，用來分辨只差一個字的關卡。
/// 實測（含合成的半像素位移）：同一關最低 0.88，只差一個字最高 0.76（台版的極級與初級）。
const TITLE_PART_MIN: f32 = 0.82;
const FACE_MIN: f32 = 0.8;
/// 同一位從者在隊伍畫面的頭像，是助戰列表的幾倍大（實機量測）。
const PARTY_SCALE: f32 = 1.31;
/// 隊伍格子的分數至少要這麼高，才可能是助戰。
/// 實測：正確的一格日版 0.98、台版 0.95；其他格日版最高 0.40、台版最高 0.72。
const SUPPORT_SLOT_MIN: f32 = 0.8;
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
    /// 使用者已確認依說明整理出的規則。
    #[serde(default)]
    pub reviewed: bool,
}

/// 使用者編輯過的教學大綱。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    /// `edited` 由 [`Profile::edit`] 比對舊內容決定，這裡填的值不採用。
    pub spoken: Vec<Spoken>,
    pub skipped: Vec<usize>,
    pub cards: Vec<TurnCards>,
    pub same_servant: bool,
    pub same_craft_essence: bool,
    pub same_party: bool,
    pub watch: Vec<Watch>,
    /// 使用者確認照這份大綱刷，不用 AI 整理。
    pub confirmed: bool,
}

fn yes() -> bool {
    true
}

impl Profile {
    /// 有說明，但還沒整理或確認。
    pub fn needs_review(&self) -> bool {
        !self.reviewed && !self.lesson.spoken.is_empty()
    }

    /// 套用使用者確認過的規則。
    pub fn apply(&mut self, r: &Rules) {
        let skips = r.skip_steps.iter().map(|k| k.step).filter(|&i| self.lesson.can_skip(i));
        let skipped = self.lesson.skipped.iter().copied().chain(skips).collect();
        self.set_plan(skipped, self.lesson.cards_with(&r.cards));
        self.same_servant = r.same_servant;
        self.same_craft_essence = r.same_craft_essence;
        self.same_party = r.same_party;
        self.watch = r.watch.clone();
        self.reviewed = true;
    }

    /// 套用使用者編輯的大綱。內容有誤時回傳錯誤，不做任何改變。
    pub fn edit(&mut self, o: Outline) -> Result<(), String> {
        if let Some(i) = o.skipped.iter().find(|&&i| !self.lesson.can_skip(i)) {
            return Err(match self.lesson.steps.get(*i) {
                Some(s) => format!("「{}」不能略過", s.text),
                None => format!("沒有編號 {i} 的操作"),
            });
        }
        let turns = self.lesson.turns();
        for (i, c) in o.cards.iter().enumerate() {
            let name = format!("第 {} 波第 {} 回合", c.wave + 1, c.turn + 1);
            if !turns.contains(&(c.wave, c.turn)) {
                return Err(format!("示範中沒有{name}，不能指定指令卡"));
            }
            if o.cards[..i].iter().any(|d| (d.wave, d.turn) == (c.wave, c.turn)) {
                return Err(format!("{name}的指令卡重複指定"));
            }
        }
        let mut watch = o.watch;
        for w in &mut watch {
            w.instruction = w.instruction.trim().into();
            if w.instruction.is_empty() {
                return Err("注意事項不可空白".into());
            }
            // 編輯只能保留原有的依據
            w.said = w.said.filter(|&s| self.watch.iter().any(|old| old.said == Some(s)));
        }
        let old = &self.lesson.spoken;
        let same = |a: &Spoken, b: &Spoken| (a.start, a.end, a.text.trim()) == (b.start, b.end, b.text.trim());
        let mut spoken = o.spoken;
        spoken.retain_mut(|s| {
            s.text = s.text.trim().into();
            // 找不到相同的舊句子，就是改過或新增的
            s.edited = old.iter().find(|b| same(s, b)).is_none_or(|b| b.edited);
            !s.text.is_empty()
        });
        spoken.sort_by(|a, b| a.start.total_cmp(&b.start));
        let changed = spoken.len() != old.len() || !spoken.iter().zip(old).all(|(a, b)| same(a, b));
        if changed {
            // 說明編號可能變了，舊規則也可能是依錯字整理的
            watch.iter_mut().for_each(|w| w.said = None);
            self.reviewed = false;
        }
        self.reviewed |= o.confirmed;
        self.lesson.spoken = spoken;
        self.set_plan(o.skipped, o.cards);
        self.same_servant = o.same_servant;
        self.same_craft_essence = o.same_craft_essence;
        self.same_party = o.same_party;
        self.watch = watch;
        Ok(())
    }

    /// 略過的步驟或指令卡偏好真的改變時才重新產生腳本，否則保留使用者手改的腳本。
    fn set_plan(&mut self, mut skipped: Vec<usize>, mut cards: Vec<TurnCards>) {
        skipped.sort_unstable();
        skipped.dedup();
        cards.retain(|c| !c.is_empty());
        cards.sort_by_key(|c| (c.wave, c.turn));
        if skipped != self.lesson.skipped || cards != self.lesson.cards {
            self.lesson.skipped = skipped;
            self.lesson.cards = cards;
            self.script = self.lesson.script().to_string();
        }
    }

    /// 腳本和大綱產生的不同，代表使用者手動改過。
    pub fn script_edited(&self) -> bool {
        Script::parse(&self.script).ok() != Some(self.lesson.script())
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
        let title = &self.quest.as_ref()?.0;
        // 只差一個字的關卡整體分數可能更高，所以每一列都要逐段比對
        let part = |m: &Match| worst_part(title, &frame.crop(m.region));
        let rows = frame.find_rows(title, area, TITLE_MIN).into_iter().map(|m| (part(&m), m));
        rows.filter(|r| r.0 >= TITLE_PART_MIN).max_by(|a, b| a.0.total_cmp(&b.0)).map(|r| r.1)
    }

    /// 示範的隊伍中，每一格像助戰的程度。
    pub fn support_slot_scores(&self) -> Vec<f32> {
        let Some(pick) = &self.support else { return vec![] };
        let list = &pick.servant.0;
        let scaled = |v: u32| (v as f32 * PARTY_SCALE).round() as u32;
        let list = imageops::resize(list, scaled(list.width()), scaled(list.height()), imageops::FilterType::Triangle);
        // 只取兩張圖都有的臉部，避開上方的職階文字
        let face = |t: &Thumb| imageops::crop_imm(&t.0, 5, 15, 90, 55).to_image();
        self.party.iter().map(|t| match_best(&list, &face(t)).map_or(0.0, |m| m.0)).collect()
    }

    /// 示範的隊伍中可能是助戰的格子。自己也帶同一位從者時會有多格；完全認不出來時是全部。
    pub fn support_slots(&self) -> Vec<usize> {
        let scores = self.support_slot_scores();
        let slots: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] >= SUPPORT_SLOT_MIN).collect();
        if slots.is_empty() { (0..self.party.len()).collect() } else { slots }
    }

    /// 隊伍中和示範不同、必須停下的位置（從 0 起算）；空的代表可以出發。
    /// 助戰只有一位，所以可能是助戰的格子中容許一格不符，其餘都要相符。
    pub fn party_mismatch(&self, frame: &Frame) -> Vec<usize> {
        if !self.same_party {
            return vec![];
        }
        let differs = |i: &usize| !similar(frame, &self.party[*i], loc::party_member(*i));
        let mut wrong: Vec<usize> = (0..self.party.len()).filter(differs).collect();
        let support = self.support_slots();
        if wrong.iter().filter(|i| support.contains(i)).count() <= 1 {
            wrong.retain(|i| !support.contains(i));
        }
        wrong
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::Combo;
    use crate::lesson::{CardRule, Item, Skip, Step, When};
    use crate::script::Action;

    fn said(start: f32, text: &str) -> Spoken {
        Spoken { start, end: start + 1.0, text: text.into(), edited: false }
    }

    fn note(instruction: &str, said: Option<usize>) -> Watch {
        Watch { wave: 0, turn: 0, when: When::BeforeSkills, instruction: instruction.into(), said }
    }

    /// 已確認的打法：進場、技能 a、b、c。
    fn profile() -> Profile {
        let mut steps = vec![Step { at: 1.0, turn: None, item: None, text: "記住關卡".into() }];
        for skill in 0..3 {
            let item = Some(Item::Action(Action::Servant { skill, target: None }));
            steps.push(Step { at: 10.0 + skill as f32, turn: Some((0, 0)), item, text: format!("技能 {skill}") });
        }
        let lesson = Lesson { steps, spoken: vec![said(10.0, "開三季"), said(12.0, "紅顏膜")], ..Default::default() };
        Profile {
            server: Server::Jp,
            script: lesson.script().to_string(),
            color_order: "BAQ".into(),
            quest: None,
            support: None,
            party: vec![],
            same_servant: true,
            same_craft_essence: true,
            same_party: true,
            watch: vec![note("看寶具", Some(1))],
            lesson,
            reviewed: true,
        }
    }

    fn outline(p: &Profile) -> Outline {
        Outline {
            spoken: p.lesson.spoken.clone(),
            skipped: p.lesson.skipped.clone(),
            cards: p.lesson.cards.clone(),
            same_servant: p.same_servant,
            same_craft_essence: p.same_craft_essence,
            same_party: p.same_party,
            watch: p.watch.clone(),
            confirmed: false,
        }
    }

    #[test]
    fn unchanged_outline_changes_nothing() {
        let mut p = profile();
        p.lesson.spoken[0].text = " 開三季 ".into();
        p.script = "abc4".into();
        let before = p.clone();
        p.edit(outline(&p)).unwrap();
        assert_eq!(p.lesson.spoken[0].text, "開三季");
        p.lesson.spoken[0].text = " 開三季 ".into();
        assert_eq!(p, before);
        assert!(p.script_edited());
    }

    #[test]
    fn corrected_words_need_review_again() {
        let mut p = profile();
        let mut o = outline(&p);
        o.spoken[0].text = " 開三技 ".into();
        o.spoken.push(said(5.0, "先說一句"));
        o.spoken.push(said(6.0, "  "));
        p.edit(o).unwrap();
        let got: Vec<_> = p.lesson.spoken.iter().map(|s| (s.text.as_str(), s.edited)).collect();
        assert_eq!(got, [("先說一句", true), ("開三技", true), ("紅顏膜", false)]);
        assert!(p.needs_review());
        assert_eq!(p.watch, [note("看寶具", None)]);

        // 沒有再改說明：維持未確認，已改正的標記也保留；過時的依據不可帶回來
        let mut o = outline(&p);
        o.same_party = false;
        o.spoken[1].edited = false;
        o.watch[0].said = Some(1);
        p.edit(o).unwrap();
        assert!(p.needs_review() && !p.same_party && p.lesson.spoken[1].edited);
        assert_eq!(p.watch[0].said, None);

        p.edit(Outline { confirmed: true, ..outline(&p) }).unwrap();
        assert!(p.reviewed);
        // 改說明的同時確認
        let mut o = Outline { confirmed: true, ..outline(&p) };
        o.spoken.remove(0);
        p.edit(o).unwrap();
        assert!(p.reviewed && p.lesson.spoken.len() == 2);
    }

    #[test]
    fn script_is_rebuilt_only_when_skips_change() {
        let mut p = profile();
        p.script = "abc4".into();
        let mut o = outline(&p);
        o.watch = vec![note(" 自己加的 ", None)];
        p.edit(o).unwrap();
        assert_eq!((p.script.as_str(), p.watch[0].instruction.as_str(), p.reviewed), ("abc4", "自己加的", true));

        p.edit(Outline { skipped: vec![3, 1, 3], ..outline(&p) }).unwrap();
        assert_eq!((p.script.as_str(), p.lesson.skipped.as_slice(), p.reviewed), ("b", &[1, 3][..], true));
        assert!(!p.script_edited());

        // AI 規則併入原有的略過；沒有新的略過時保留手改的腳本
        let rules = |step| Rules { skip_steps: vec![Skip { step, said: 0 }], ..Default::default() };
        p.script = "b4".into();
        p.apply(&rules(1));
        assert_eq!(p.script, "b4");
        p.apply(&rules(0));
        assert_eq!((p.script.as_str(), p.lesson.skipped.len()), ("b4", 2), "進場步驟不能略過");
        p.apply(&rules(2));
        assert_eq!((p.script.as_str(), p.lesson.skipped.as_slice()), ("0", &[1, 2, 3][..]));
    }

    fn combo(text: &str) -> Combo {
        Combo::try_from(text.to_string()).unwrap()
    }

    fn cards(wave: usize, turn: usize, text: &str) -> TurnCards {
        TurnCards { wave, turn, combo: combo(text), np_servant: false }
    }

    /// 兩波，第二波有兩回合；每回合一個技能。
    fn longer() -> Profile {
        let mut p = profile();
        for (i, at) in [(1, 0), (1, 1)].into_iter().enumerate() {
            let item = Some(Item::Action(Action::Servant { skill: 3 + i, target: None }));
            p.lesson.steps.push(Step { at: 50.0 + i as f32, turn: Some(at), item, text: String::new() });
        }
        p.script = p.lesson.script().to_string();
        p
    }

    #[test]
    fn outline_sets_card_combos() {
        let mut p = longer();
        assert_eq!(p.script, "abc,#,d,e");
        p.edit(Outline { cards: vec![cards(1, 1, "BBB>BAQ"), cards(1, 0, ""), cards(0, 0, "BBB")], ..outline(&p) }).unwrap();
        assert_eq!(p.script, "abc[BBB],#,d,e[BBB>BAQ]");
        assert_eq!(p.lesson.cards, [cards(0, 0, "BBB"), cards(1, 1, "BBB>BAQ")]);
        assert!(p.reviewed);

        // 沒有改變時保留手改的腳本
        p.script = "abc4[AAA],#,d,e".into();
        p.edit(outline(&p)).unwrap();
        assert_eq!(p.script, "abc4[AAA],#,d,e");
        assert!(p.script_edited());

        let before = p.clone();
        for bad in [vec![cards(2, 0, "BBB")], vec![cards(0, 1, "BBB")], vec![cards(0, 0, "BBB"), cards(0, 0, "AAA")]] {
            assert!(p.edit(Outline { cards: bad, same_party: false, ..outline(&p) }).is_err());
            assert_eq!(p, before);
        }
        p.edit(Outline { cards: vec![], ..outline(&p) }).unwrap();
        assert_eq!(p.script, "abc,#,d,e");
    }

    #[test]
    fn outline_keeps_the_np_servant_preference() {
        let mut p = longer();
        let marked = |c: TurnCards| TurnCards { np_servant: true, ..c };
        let want = [marked(cards(0, 0, "BBB")), marked(cards(1, 1, ""))];
        p.edit(Outline { cards: want.to_vec(), ..outline(&p) }).unwrap();
        assert_eq!(p.script, "abc[BBB][S],#,d,e[S]");
        assert!(p.lesson.cards == want && !p.script_edited());
        // AI 重新整理組合時保留勾選
        let rule = CardRule { wave: 0, turn: 0, combo: combo("QQQ"), said: 0 };
        p.apply(&Rules { cards: vec![rule], ..Default::default() });
        assert_eq!(p.script, "abc[QQQ][S],#,d[QQQ],e[QQQ][S]");

        // 存檔再讀回；舊檔沒有這個欄位
        let mut v = serde_json::to_value(&p).unwrap();
        assert_eq!(serde_json::from_value::<Profile>(v.clone()).unwrap(), p);
        for c in v["lesson"]["cards"].as_array_mut().unwrap() {
            c.as_object_mut().unwrap().remove("np_servant");
        }
        let old: Profile = serde_json::from_value(v).unwrap();
        assert!(old.lesson.cards.iter().all(|c| !c.np_servant));
    }

    #[test]
    fn card_rules_cover_matching_turns_and_keep_the_rest() {
        let rule = |wave, turn, text| CardRule { wave, turn, combo: combo(text), said: 0 };
        let apply = |p: &mut Profile, cards| p.apply(&Rules { cards, ..Default::default() });
        let mut p = longer();
        p.edit(Outline { cards: vec![cards(0, 0, "QQQ")], ..outline(&p) }).unwrap();
        apply(&mut p, vec![rule(2, 0, "BBB")]);
        assert_eq!(p.script, "abc[QQQ],#,d[BBB],e[BBB]");
        // 不論順序，指定得較明確的優先
        apply(&mut p, vec![rule(2, 2, "BBB>BAQ"), rule(2, 0, "QQQ"), rule(0, 1, "BBB"), rule(0, 0, "AAA")]);
        assert_eq!(p.script, "abc[BBB],#,d[QQQ],e[BBB>BAQ]");
        // 沒有新規則：設定與手改的腳本都保留
        p.script = "a".into();
        apply(&mut p, vec![]);
        assert_eq!((p.script.as_str(), p.lesson.cards.len()), ("a", 3));
    }

    #[test]
    fn invalid_outline_leaves_profile_untouched() {
        let mut p = profile();
        let before = p.clone();
        let mut o = outline(&p);
        o.spoken.clear();
        o.same_party = false;
        assert!(p.edit(Outline { skipped: vec![1, 0], ..o.clone() }).is_err());
        assert!(p.edit(Outline { skipped: vec![1, 99], ..o.clone() }).is_err());
        assert!(p.edit(Outline { skipped: vec![1], watch: vec![note("  ", None)], ..o }).is_err());
        assert_eq!(p, before);
    }

    #[test]
    fn reads_files_saved_before_outlines() {
        let p = profile();
        let mut v = serde_json::to_value(&p).unwrap();
        v["lesson"].as_object_mut().unwrap().remove("skipped");
        v["lesson"].as_object_mut().unwrap().remove("cards");
        for s in v["lesson"]["spoken"].as_array_mut().unwrap() {
            s.as_object_mut().unwrap().remove("edited");
        }
        v["watch"][0]["said"] = 0.into();
        let old: Profile = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(old.lesson, p.lesson);
        assert_eq!(old.watch[0].said, Some(0));
    }

    /// 舊版打法檔裡的句子是自動辨識的原文（edited=false），要能照常載入、編輯與存檔。
    #[test]
    fn old_sentences_can_be_loaded_and_edited() {
        let mut v = serde_json::to_value(profile()).unwrap();
        v["reviewed"] = false.into();
        v["lesson"]["spoken"] = serde_json::json!([
            { "start": 10.25, "end": 11.5, "text": "樹戰不重要", "edited": false },
            { "start": 12.0, "end": 13.0, "text": "剛剛那個按錯了", "edited": false },
        ]);
        let mut p: Profile = serde_json::from_str(&v.to_string()).unwrap();
        assert!(p.needs_review());
        assert_eq!(serde_json::to_value(&p).unwrap(), v);

        let mut o = outline(&p);
        o.spoken[0].text = "助戰不重要".into();
        p.edit(o).unwrap();
        assert!(p.needs_review());
        v["lesson"]["spoken"][0]["text"] = "助戰不重要".into();
        v["lesson"]["spoken"][0]["edited"] = true.into();
        v["watch"][0]["said"] = serde_json::Value::Null;
        assert_eq!(serde_json::to_value(&p).unwrap(), v);

        p.edit(Outline { confirmed: true, ..outline(&p) }).unwrap();
        assert!(!p.needs_review());
        assert_eq!(p.script, "abc");
    }
}
