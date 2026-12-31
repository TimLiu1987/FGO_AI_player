//! 一次示範教了什麼：操作步驟、補充說明，以及 AI 從中整理出的規則。

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ai::{Ai, Ask};
use crate::cards::Combo;
use crate::script::{Action, Script, Turn};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Action(Action),
    Np { slot: usize, cards_before: usize },
    /// 指令卡每回合隨機，只作為參考。
    Cards,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// 示範開始後的秒數。
    pub at: f32,
    /// 戰鬥中的 (波, 回合)，從 0 起算。
    pub turn: Option<(usize, usize)>,
    pub item: Option<Item>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spoken {
    pub start: f32,
    pub end: f32,
    pub text: String,
    /// 玩家自己打的或改過的句子。`false` 是舊版打法檔裡自動辨識的原文，可能有錯字。
    #[serde(default)]
    pub edited: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    pub steps: Vec<Step>,
    pub spoken: Vec<Spoken>,
    /// 重播時略過的步驟編號，由小到大、不重複。
    #[serde(default)]
    pub skipped: Vec<usize>,
    /// 各回合的指令卡偏好；沒列出的回合不指定。
    #[serde(default)]
    pub cards: Vec<TurnCards>,
}

/// 某一回合的指令卡偏好。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCards {
    /// 和 [`Step::turn`] 一樣從 0 起算。
    pub wave: usize,
    pub turn: usize,
    pub combo: Combo,
    /// 優先選和寶具同一位從者的卡。
    #[serde(default)]
    pub np_servant: bool,
}

impl TurnCards {
    pub(crate) fn is_empty(&self) -> bool {
        self.combo.is_empty() && !self.np_servant
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    BeforeSkills,
    BeforeAttack,
}

/// 重播時要請 AI 看畫面確認的事。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    /// 從 1 起算；0 代表每一波／每一回合。
    pub wave: usize,
    pub turn: usize,
    pub when: When,
    pub instruction: String,
    /// 依據的是哪一句說明。使用者自己加的，或說明改過之後，沒有依據。
    pub said: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub step: usize,
    /// 依據的是哪一句說明。
    pub said: usize,
}

/// 玩家對指令卡顏色的偏好。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardRule {
    /// 從 1 起算；0 代表每一波／每一回合。
    pub wave: usize,
    pub turn: usize,
    pub combo: Combo,
    /// 依據的是哪一句說明。
    pub said: usize,
}

/// 規則的波與回合從 1 起算，0 代表全部；實際的波與回合從 0 起算。
fn covers(rule: (usize, usize), at: (usize, usize)) -> bool {
    [(rule.0, at.0), (rule.1, at.1)].iter().all(|&(r, n)| r == 0 || r == n + 1)
}

impl Watch {
    pub fn applies(&self, wave: usize, turn: usize, when: When) -> bool {
        self.when == when && covers((self.wave, self.turn), (wave, turn))
    }
}

impl Default for Rules {
    /// 照示範的操作重播，不限助戰。
    fn default() -> Self {
        Self {
            summary: String::new(),
            skip_steps: vec![],
            same_servant: false,
            same_craft_essence: false,
            same_party: true,
            watch: vec![],
            cards: vec![],
            unclear: vec![],
        }
    }
}

/// AI 對說明的理解。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub summary: String,
    /// 要略過的步驟。
    pub skip_steps: Vec<Skip>,
    pub same_servant: bool,
    pub same_craft_essence: bool,
    pub same_party: bool,
    pub watch: Vec<Watch>,
    #[serde(default)]
    pub cards: Vec<CardRule>,
    /// 看不懂或做不到的要求，要讓使用者知道。
    pub unclear: Vec<String>,
}

const TEACH: &str = "你是 Fate/Grand Order 周回助手。玩家示範了一場戰鬥，再打字補充說明。\
你會收到依時間排列的操作步驟與說明，說明的時間代表它在示範中的位置。請把說明整理成重播時要遵守的規則。

- 說明可能有同音錯字（例如「樹戰」是「助戰」、「重者」是「從者」），請依遊戲用語與前後操作修正。
- 標示「（玩家已改正）」的說明是玩家親自打的文字，請照字面理解。
- 「這個」「剛剛那個」指的是說明當下或前一個操作，用時間判斷。
- skip_steps：只列出玩家說按錯、不需要、可以忽略的操作。step 是操作編號，said 是作為依據的說明編號。\
玩家沒有評論的操作一律保留，不可列入。大多數操作都應該保留。
- 標示「（已略過）」的操作本來就不會執行，不必再列入 skip_steps。
- same_servant / same_craft_essence：預設 false。只有玩家明確說助戰一定要某位從者或某張禮裝時才改成 true。
- same_party：預設 true。只有玩家明確說隊伍不重要時才改成 false。
- watch：需要在重播時看畫面才能判斷的事，例如寶具有沒有充滿、敵人血量。instruction 要寫成完整、獨立看得懂的指示，\
包含條件與該做的事。wave、turn 從 1 起算，0 代表每一波或每一回合。施放技能前判斷用 before_skills，\
技能放完、攻擊前判斷用 before_attack。said 是作為依據的說明編號。程式本來就會照步驟重播，單純「這個一定要放」不必列入。
- cards：玩家對指令卡顏色的偏好，例如「湊三紅卡」「三 B」「三色卡」。combo 是依序嘗試的組合，寶具也算一張：\
BBB＝三紅（Buster）、AAA＝三藍（Arts）、QQQ＝三綠（Quick）；BBB>BAQ＝先三紅，湊不到就三色，AAA>ABQ、QQQ>QAB 類推。\
wave、turn 從 1 起算，0 代表每一波或每一回合。said 是作為依據的說明編號。這類偏好只放 cards，不必放 watch。\
玩家希望指令卡優先選和寶具同一位從者的，不要放 watch 或 cards，改在 unclear 寫：\
「請在教學大綱中，該回合的指令卡旁勾選『優先選和寶具同一位從者的卡』」。\
只說「隨意」不用填；「第一張放寶具」已經在操作步驟裡，不必填，也不必列入 unclear。
- unclear：看不懂、互相矛盾、或這些規則表達不了的要求。使用蘋果、令咒、聖晶石的要求一律放這裡，程式不會執行。
- 沒提到的事不要自行補充。summary 與 instruction 用繁體中文。

範例（只示範格式，不要照抄內容）：操作 3 之後說明 0 是「剛剛那個案錯了」，操作 7 之前說明 1 是「第二波要看敵人剩多少血，超過五萬就多開一號從者的第二個技能」。
skip_steps 是 [{\"step\":3,\"said\":0}]，操作 7 不列入。\
watch 是 [{\"wave\":2,\"turn\":0,\"when\":\"before_skills\",\"instruction\":\"如果敵人血量超過 5 萬，先多開 1 號從者的第 2 個技能，再照原定操作進行\",\"said\":1}]。\
兩句都沒提到指令卡，所以 cards 是 []。";

fn object(props: serde_json::Value) -> serde_json::Value {
    let required: Vec<_> = props.as_object().into_iter().flatten().map(|(k, _)| k.clone()).collect();
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

impl Lesson {
    /// 由步驟組出腳本，不含 `skipped` 中的步驟。
    pub fn script(&self) -> Script {
        let mut s = Script::default();
        let mut open: Option<((usize, usize), Turn)> = None;
        for (i, step) in self.steps.iter().enumerate() {
            let Some(at) = step.turn else { continue };
            if open.as_ref().is_none_or(|o| o.0 != at) {
                if let Some(((w, t), turn)) = open.replace((at, self.cards_at(at))) {
                    s.set(w, t, turn);
                }
            }
            let Some((_, turn)) = open.as_mut().filter(|_| !self.skipped.contains(&i)) else { continue };
            match step.item {
                Some(Item::Action(a)) => turn.actions.push(a),
                Some(Item::Np { slot, cards_before }) => {
                    if turn.nps.is_empty() {
                        turn.cards_before_np = cards_before;
                    }
                    turn.nps.push(slot);
                }
                _ => {}
            }
        }
        if let Some(((w, t), turn)) = open {
            s.set(w, t, turn);
        }
        s
    }

    /// 只有指令卡偏好的回合。
    fn cards_at(&self, (wave, turn): (usize, usize)) -> Turn {
        let c = self.cards.iter().find(|c| (c.wave, c.turn) == (wave, turn));
        c.map_or_else(Turn::default, |c| Turn { combo: c.combo.clone(), np_servant: c.np_servant, ..Default::default() })
    }

    /// 示範中有的回合，依序且不重複。
    pub(crate) fn turns(&self) -> Vec<(usize, usize)> {
        let mut v: Vec<_> = self.steps.iter().filter_map(|s| s.turn).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// 把指令卡規則展開到示範中的回合。多條重疊時，指定得較明確的優先；沒提到的回合維持原設定。
    pub(crate) fn cards_with(&self, rules: &[CardRule]) -> Vec<TurnCards> {
        self.turns()
            .into_iter()
            .map(|at| {
                let matching = rules.iter().filter(|r| covers((r.wave, r.turn), at));
                let rule = matching.max_by_key(|r| ((r.wave > 0) as u8 + (r.turn > 0) as u8, r.wave > 0));
                let old = self.cards_at(at);
                let combo = rule.map_or(old.combo, |r| r.combo.clone());
                TurnCards { wave: at.0, turn: at.1, combo, np_servant: old.np_servant }
            })
            .filter(|c| !c.is_empty())
            .collect()
    }

    /// 找出重複點擊的技能步驟。玩家常在動畫中多點幾下，同一回合的同一個技能只留一次：
    /// 有目標的優先，條件相同時留最後一次。
    pub fn repeated_taps(&self) -> Vec<usize> {
        let mut repeated = vec![];
        let mut turn = None;
        // (是否為御主技能, 技能), 保留的步驟, 有沒有目標
        let mut kept: Vec<((bool, usize), usize, bool)> = vec![];
        for (i, step) in self.steps.iter().enumerate() {
            if step.turn != turn {
                turn = step.turn;
                kept.clear();
            }
            let (key, aimed) = match step.item {
                Some(Item::Action(Action::Servant { skill, target })) => ((false, skill), target.is_some()),
                Some(Item::Action(Action::Master { skill, target })) => ((true, skill), target.is_some()),
                // 換人後，同一格可能是另一位從者
                Some(Item::Action(Action::OrderChange { .. })) => {
                    kept.clear();
                    continue;
                }
                _ => continue,
            };
            match kept.iter_mut().find(|k| k.0 == key) {
                Some(k) if k.2 && !aimed => repeated.push(i),
                Some(k) => {
                    repeated.push(k.1);
                    *k = (key, i, aimed);
                }
                None => kept.push((key, i, aimed)),
            }
        }
        repeated.sort_unstable();
        repeated
    }

    pub(crate) fn can_skip(&self, i: usize) -> bool {
        self.steps.get(i).is_some_and(|s| matches!(s.item, Some(Item::Action(_) | Item::Np { .. })))
    }

    /// 操作與說明依時間合併成一份逐字稿。
    pub fn timeline(&self) -> String {
        let steps = self.steps.iter().enumerate().map(|(i, s)| {
            let turn = s.turn.map_or(String::new(), |(w, t)| format!("第 {} 波第 {} 回合 ", w + 1, t + 1));
            let name = if self.can_skip(i) { format!("操作 {i}：") } else { String::new() };
            let skipped = if self.skipped.contains(&i) { "（已略過）" } else { "" };
            (s.at, format!("[{:.1}s] {name}{turn}{}{skipped}", s.at, s.text))
        });
        let spoken = self.spoken.iter().enumerate().map(|(i, s)| {
            let edited = if s.edited { "（玩家已改正）" } else { "" };
            (s.start, format!("[{:.1}–{:.1}s] 說明 {i}：「{}」{edited}", s.start, s.end, s.text))
        });
        let mut lines: Vec<_> = steps.chain(spoken).collect();
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        lines.into_iter().map(|l| l.1).collect::<Vec<_>>().join("\n")
    }

    /// 請 AI 把說明整理成規則。結果要先給使用者確認才能使用。
    pub fn interpret(&self, ai: &mut dyn Ai) -> Result<Rules, String> {
        let int = || json!({ "type": "integer" });
        let text = || json!({ "type": "string" });
        let flag = || json!({ "type": "boolean" });
        let list = |items: serde_json::Value| json!({ "type": "array", "items": items });
        let watch = object(json!({
            "wave": int(), "turn": int(),
            "when": { "type": "string", "enum": ["before_skills", "before_attack"] },
            "instruction": text(), "said": int(),
        }));
        let skip = object(json!({ "step": int(), "said": int() }));
        let card = object(json!({
            "wave": int(), "turn": int(),
            "combo": { "type": "string", "enum": ["BBB", "AAA", "QQQ", "BBB>BAQ", "AAA>ABQ", "QQQ>QAB"] },
            "said": int(),
        }));
        let schema = object(json!({
            "summary": text(), "skip_steps": list(skip),
            "same_servant": flag(), "same_craft_essence": flag(), "same_party": flag(),
            "watch": list(watch), "cards": list(card), "unclear": list(text()),
        }));
        let reply = ai.ask(&Ask { system: TEACH, text: &self.timeline(), image: None, schema })?;
        let mut rules: Rules = parse(&reply)?;
        rules.skip_steps.retain(|k| !self.skipped.contains(&k.step));
        rules.skip_steps.sort_by_key(|k| k.step);
        rules.skip_steps.dedup_by_key(|k| k.step);
        // 每條規則都要有使用者寫的說明佐證，避免模型自行刪掉或加上動作
        let Rules { skip_steps, watch, cards, unclear, .. } = &mut rules;
        skip_steps.retain(|k| {
            let ok = self.can_skip(k.step) && k.said < self.spoken.len();
            if !ok {
                let what = self.steps.get(k.step).map_or("不存在的操作", |s| &s.text);
                unclear.push(format!("AI 想略過「{what}」，但說明裡找不到依據，所以保留"));
            }
            ok
        });
        watch.retain(|w| {
            let ok = !w.instruction.trim().is_empty() && w.said.is_some_and(|s| s < self.spoken.len());
            if !ok {
                unclear.push(format!("AI 想加入「{}」，但說明裡找不到依據，所以不採用", w.instruction));
            }
            ok
        });
        cards.retain(|c| {
            let ok = !c.combo.is_empty()
                && c.said < self.spoken.len()
                && self.turns().iter().any(|&at| covers((c.wave, c.turn), at));
            if !ok {
                unclear.push(format!("AI 想讓指令卡湊「{}」，但說明裡找不到依據，或沒有對應的回合，所以不採用", c.combo));
            }
            ok
        });
        Ok(rules)
    }
}

/// 有些模型會在 JSON 外包 Markdown 或思考內容。
fn parse<T: serde::de::DeserializeOwned>(reply: &str) -> Result<T, String> {
    let body = reply.rsplit("</think>").next().unwrap_or(reply);
    let json = body.find('{').zip(body.rfind('}')).and_then(|(a, b)| body.get(a..=b)).unwrap_or(body);
    serde_json::from_str(json).map_err(|e| format!("AI 的回覆格式不正確：{e}"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Advice {
    Follow,
    Change(Turn),
    Stop,
}

const ADVISE: &str = "你是 Fate/Grand Order 周回助手，正在重播玩家示範過的打法。\
圖片是目前的戰鬥畫面。請依玩家交代的注意事項，決定這回合要不要調整。

畫面：左下是三名前排從者，由左到右為 1、2、3 號。每人有三個技能圖示，變暗並顯示數字代表冷卻中。\
頭像下方的 NP 百分比達到 100% 才能放寶具。上方是敵人與血量。

操作寫法（依序連寫，不加空白或逗號）：
a b c＝1 號從者的三個技能，d e f＝2 號，g h i＝3 號；j k l＝御主技能；技能後接 1–3 指定我方目標。
4 5 6＝1、2、3 號從者的寶具；n1、n2 寫在寶具前，代表先出幾張指令卡。
[BBB]＝指令卡要湊的顏色偏好（B、A、Q），寫在最後；不用調整就不寫，會沿用原定的。
[S]＝指令卡優先選和寶具同一位從者的，寫在最後，可和 [BBB] 並用；不寫也會沿用原定的。
x13＝前排 1 換後排 3；t1 t2 t3＝鎖定敵人。0＝不放技能與寶具，只出指令卡。

decision：
- follow：照原定操作。條件不成立、或看不清楚但不影響時用這個。
- change：改用 turn 的操作。turn 要寫出接下來的完整操作，不只是差異。
- stop：注意事項要求停下，或看畫面後無法安全判斷。
不要使用冷卻中的技能。turn 在非 change 時留空字串。reason 用一句繁體中文說明看到什麼。";

/// 請 AI 看畫面，依注意事項決定接下來的操作。
pub fn advise(ai: &mut dyn Ai, jpeg: &[u8], notes: &[&Watch], plan: &Turn, when: When) -> Result<(Advice, String), String> {
    #[derive(Deserialize)]
    struct Reply {
        decision: String,
        turn: String,
        reason: String,
    }
    let schema = object(json!({
        "reason": { "type": "string" },
        "decision": { "type": "string", "enum": ["follow", "change", "stop"] },
        "turn": { "type": "string" },
    }));
    let now = match when {
        When::BeforeSkills => "這回合剛開始，還沒放技能。",
        When::BeforeAttack => "這回合的技能已經放完，準備攻擊。",
    };
    let notes: Vec<_> = notes.iter().map(|w| format!("- {}", w.instruction)).collect();
    let text = format!("{now}\n接下來原定的操作：{plan}\n玩家交代的注意事項：\n{}", notes.join("\n"));
    let r: Reply = parse(&ai.ask(&Ask { system: ADVISE, text: &text, image: Some(jpeg), schema })?)?;
    let advice = match r.decision.as_str() {
        "follow" => Advice::Follow,
        "stop" => Advice::Stop,
        "change" => Advice::Change(Turn::parse(&r.turn).map_err(|e| format!("AI 建議的操作「{}」無法執行：{e}", r.turn))?),
        d => return Err(format!("AI 回覆了未知的決定「{d}」")),
    };
    Ok((advice, r.reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Canned(&'static str, String);
    impl Ai for Canned {
        fn ask(&mut self, a: &Ask) -> Result<String, String> {
            self.1 = a.text.into();
            Ok(self.0.into())
        }
    }

    fn lesson() -> Lesson {
        let step = |at, turn, item, text: &str| Step { at, turn, item, text: text.into() };
        let act = |skill| Some(Item::Action(Action::Servant { skill, target: None }));
        Lesson {
            steps: vec![
                step(1.0, None, None, "選擇關卡"),
                step(10.0, Some((0, 0)), act(0), "從者 1 技能 1"),
                step(12.0, Some((0, 0)), act(1), "從者 1 技能 2"),
                step(20.0, Some((0, 0)), Some(Item::Np { slot: 0, cards_before: 1 }), "寶具 1"),
                step(40.0, Some((1, 0)), Some(Item::Cards), "出卡"),
            ],
            spoken: vec![Spoken { start: 12.5, end: 13.0, text: "剛剛那個按錯了，看寶具有沒有滿".into(), edited: false }],
            skipped: vec![],
            cards: vec![],
        }
    }

    #[test]
    fn skipped_steps_leave_the_script() {
        let script = |skipped| Lesson { skipped, ..lesson() }.script().to_string();
        assert_eq!(script(vec![]), "abn14,#,0");
        assert_eq!(script(vec![2]), "an14,#,0");
        assert_eq!(script(vec![1, 2, 3]), "0,#,0");
    }

    /// 由每回合的腳本文字組出步驟。
    fn tapped(turns: &[&str]) -> Lesson {
        let mut l = Lesson::default();
        for (wave, text) in turns.iter().enumerate() {
            let t = Turn::parse(text).unwrap();
            let nps = t.nps.iter().map(|&slot| Item::Np { slot, cards_before: 0 });
            for item in t.actions.into_iter().map(Item::Action).chain(nps) {
                let at = l.steps.len() as f32;
                l.steps.push(Step { at, turn: Some((wave, 0)), item: Some(item), text: String::new() });
            }
        }
        l
    }

    #[test]
    fn repeated_taps_count_once() {
        let clean = |turns: &[&str]| {
            let mut l = tapped(turns);
            l.skipped = l.repeated_taps();
            (l.script().to_string(), l.skipped)
        };
        assert_eq!(tapped(&["abbccc24", "abch14", "f2deeee2gj5"]).script().to_string(), "abbccc24,#,abch14,#,f2deeee2gj5");
        let (script, skipped) = clean(&["abbccc24", "abch14", "f2deeee2gj5"]);
        assert_eq!(script, "abc24,#,abch14,#,f2de2gj5");
        assert_eq!(skipped, [1, 3, 4, 14, 15, 16]);
        // 有目標的優先，否則取最後一次
        assert_eq!(clean(&["a2a"]), ("a2".into(), vec![1]));
        assert_eq!(clean(&["a2a3a"]), ("a3".into(), vec![0, 2]));
        assert_eq!(clean(&["aba"]), ("ba".into(), vec![0]));
        assert_eq!(clean(&["jja"]), ("ja".into(), vec![0]));
        // 換人後重新計算
        assert_eq!(clean(&["aax13a"]), ("ax13a".into(), vec![0]));
        // 不同回合互不影響
        assert_eq!(clean(&["a", "a"]), ("a,#,a".into(), vec![]));
    }

    #[test]
    fn timeline_marks_edits_and_skips() {
        let mut l = lesson();
        assert!(!l.timeline().contains("已略過") && !l.timeline().contains("已改正"));
        l.skipped = vec![2];
        l.spoken[0].edited = true;
        let text = l.timeline();
        assert!(text.contains("從者 1 技能 2（已略過）") && text.contains("沒有滿」（玩家已改正）"), "{text}");
        assert_eq!(text.matches("已略過").count(), 1);
    }

    #[test]
    fn interpret_ignores_already_skipped_steps_and_requires_a_basis() {
        let reply = r#"{"summary":"","skip_steps":[{"step":1,"said":0},{"step":2,"said":9}],"same_servant":true,"same_craft_essence":true,"same_party":true,"watch":[{"wave":0,"turn":0,"when":"before_attack","instruction":"沒有依據","said":null}],"unclear":[]}"#;
        let r = Lesson { skipped: vec![2], ..lesson() }.interpret(&mut Canned(reply, String::new())).unwrap();
        assert_eq!(r.skip_steps, [Skip { step: 1, said: 0 }]);
        assert!(r.watch.is_empty());
        assert_eq!(r.unclear.len(), 1, "{:?}", r.unclear);
    }

    #[test]
    fn interprets_narration_and_rejects_unskippable_steps() {
        let mut ai = Canned(
            "<think>{嗯}</think>```json\n{\"summary\":\"s\",\"skip_steps\":[{\"step\":2,\"said\":0},{\"step\":0,\"said\":0},{\"step\":3,\"said\":7}],\"same_servant\":true,\"same_craft_essence\":false,\"same_party\":true,\"watch\":[{\"wave\":3,\"turn\":0,\"when\":\"before_attack\",\"instruction\":\"確認寶具\",\"said\":0},{\"wave\":0,\"turn\":0,\"when\":\"before_attack\",\"instruction\":\"自己加的\",\"said\":1}],\"unclear\":[]}\n```",
            String::new(),
        );
        let r = lesson().interpret(&mut ai).unwrap();
        assert_eq!(r.skip_steps.iter().map(|k| k.step).collect::<Vec<_>>(), [2]);
        assert_eq!((r.watch.len(), r.unclear.len()), (1, 3));
        assert!(!r.same_craft_essence);
        // 說明排在它所指的操作之後
        let (step, said) = (ai.1.find("操作 2").unwrap(), ai.1.find("按錯").unwrap());
        assert!(step < said && said < ai.1.find("操作 3").unwrap());
        let w = &r.watch[0];
        assert!(w.applies(2, 5, When::BeforeAttack));
        assert!(!w.applies(1, 0, When::BeforeAttack) && !w.applies(2, 0, When::BeforeSkills));
    }

    #[test]
    fn card_combos_join_the_script() {
        let mut l = tapped(&["abbccc24", "abch14", "f2deeee2gj5"]);
        l.skipped = l.repeated_taps();
        let set = |wave, combo: &str| TurnCards { wave, turn: 0, combo: Combo::try_from(combo.to_string()).unwrap(), np_servant: wave == 1 };
        l.cards = vec![set(0, "BBB"), set(1, "BBB"), set(2, "BBB>BAQ")];
        assert_eq!(l.script().to_string(), "abc24[BBB],#,abch14[BBB][S],#,f2de2gj5[BBB>BAQ]");
    }

    #[test]
    fn card_rules_need_a_basis_and_a_demonstrated_turn() {
        let rule = |wave, turn, said| format!(r#"{{"wave":{wave},"turn":{turn},"combo":"BBB>BAQ","said":{said}}}"#);
        let reply = format!(
            r#"{{"summary":"","skip_steps":[],"same_servant":true,"same_craft_essence":true,"same_party":true,"watch":[],"cards":[{},{},{},{}],"unclear":[]}}"#,
            rule(0, 1, 0),
            rule(0, 0, 5),
            rule(3, 0, 0),
            rule(1, 2, 0)
        );
        let r = lesson().interpret(&mut Canned(Box::leak(reply.into_boxed_str()), String::new())).unwrap();
        assert_eq!((r.cards.len(), r.unclear.len()), (1, 3), "{:?}", r.unclear);
        assert_eq!((r.cards[0].wave, r.cards[0].combo.to_string()), (0, "BBB>BAQ".into()));
    }

    #[test]
    fn advice_only_accepts_one_valid_turn() {
        let ask = |s| advise(&mut Canned(s, String::new()), &[], &[], &Turn::default(), When::BeforeSkills);
        let r = ask(r#"{"reason":"r","decision":"change","turn":"e4"}"#).unwrap();
        assert_eq!(r.0, Advice::Change(Turn::parse("e4").unwrap()));
        assert_eq!(ask(r#"{"reason":"r","decision":"follow","turn":""}"#).unwrap().0, Advice::Follow);
        for bad in ["a,b", "a,#,b", "z", "買石頭"] {
            let s: &'static str = Box::leak(format!(r#"{{"reason":"","decision":"change","turn":"{bad}"}}"#).into_boxed_str());
            assert!(ask(s).is_err(), "{bad}");
        }
        assert!(ask("抱歉").is_err());
    }
}
