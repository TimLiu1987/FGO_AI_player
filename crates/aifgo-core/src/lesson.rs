//! 一次示範教了什麼：操作步驟、口說內容，以及 AI 從中整理出的規則。

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ai::{Ai, Ask};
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
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    pub steps: Vec<Step>,
    pub spoken: Vec<Spoken>,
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
    /// 依據的是哪一句口說。
    pub said: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub step: usize,
    /// 依據的是哪一句口說。
    pub said: usize,
}

impl Watch {
    pub fn applies(&self, wave: usize, turn: usize, when: When) -> bool {
        self.when == when && [(self.wave, wave), (self.turn, turn)].iter().all(|&(w, n)| w == 0 || w == n + 1)
    }
}

impl Default for Rules {
    /// 完全照示範重播。
    fn default() -> Self {
        Self {
            summary: String::new(),
            skip_steps: vec![],
            same_servant: true,
            same_craft_essence: true,
            same_party: true,
            watch: vec![],
            unclear: vec![],
        }
    }
}

/// AI 對口說內容的理解。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub summary: String,
    /// 要略過的步驟。
    pub skip_steps: Vec<Skip>,
    pub same_servant: bool,
    pub same_craft_essence: bool,
    pub same_party: bool,
    pub watch: Vec<Watch>,
    /// 聽不懂或做不到的要求，要讓使用者知道。
    pub unclear: Vec<String>,
}

impl Rules {
    pub fn script(&self, lesson: &Lesson) -> Script {
        lesson.script(&self.skip_steps.iter().map(|k| k.step).collect::<Vec<_>>())
    }
}

const TEACH: &str = "你是 Fate/Grand Order 周回助手。玩家示範了一場戰鬥，同時口頭說明。\
你會收到依時間排列的操作步驟與語音辨識文字。請把口頭說明整理成重播時要遵守的規則。

- 語音辨識會有同音錯字（例如「樹戰」是「助戰」、「重者」是「從者」），請依遊戲用語與前後操作修正。
- 「這個」「剛剛那個」指的是說話當下或前一個操作，用時間判斷。
- skip_steps：只列出玩家說按錯、不需要、可以忽略的操作。step 是操作編號，said 是作為依據的口說編號。\
玩家沒有評論的操作一律保留，不可列入。大多數操作都應該保留。
- same_servant / same_craft_essence / same_party：預設 true。只有玩家明確說助戰從者、禮裝或隊伍不重要時才改成 false。
- watch：需要在重播時看畫面才能判斷的事，例如寶具有沒有充滿、敵人血量。instruction 要寫成完整、獨立看得懂的指示，\
包含條件與該做的事。wave、turn 從 1 起算，0 代表每一波或每一回合。施放技能前判斷用 before_skills，\
技能放完、攻擊前判斷用 before_attack。said 是作為依據的口說編號。程式本來就會照步驟重播，單純「這個一定要放」不必列入。
- unclear：聽不懂、互相矛盾、或這些規則表達不了的要求。使用蘋果、令咒、聖晶石的要求一律放這裡，程式不會執行。
- 沒提到的事不要自行補充。summary 與 instruction 用繁體中文。

範例（只示範格式，不要照抄內容）：操作 3 之後口說 0 是「剛剛那個案錯了」，操作 7 之前口說 1 是「第二波要看敵人剩多少血，超過五萬就多開一號從者的第二個技能」。
skip_steps 是 [{\"step\":3,\"said\":0}]，操作 7 不列入。\
watch 是 [{\"wave\":2,\"turn\":0,\"when\":\"before_skills\",\"instruction\":\"如果敵人血量超過 5 萬，先多開 1 號從者的第 2 個技能，再照原定操作進行\",\"said\":1}]。";

fn object(props: serde_json::Value) -> serde_json::Value {
    let required: Vec<_> = props.as_object().into_iter().flatten().map(|(k, _)| k.clone()).collect();
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

impl Lesson {
    /// 由步驟組出腳本，略過 `skip` 中的步驟。
    pub fn script(&self, skip: &[usize]) -> Script {
        let mut s = Script::default();
        let mut open: Option<((usize, usize), Turn)> = None;
        for (i, step) in self.steps.iter().enumerate() {
            let Some(at) = step.turn else { continue };
            if open.as_ref().is_none_or(|o| o.0 != at) {
                if let Some(((w, t), turn)) = open.replace((at, Turn::default())) {
                    s.set(w, t, turn);
                }
            }
            let Some((_, turn)) = open.as_mut().filter(|_| !skip.contains(&i)) else { continue };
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

    fn can_skip(&self, i: usize) -> bool {
        self.steps.get(i).is_some_and(|s| matches!(s.item, Some(Item::Action(_) | Item::Np { .. })))
    }

    /// 操作與口說依時間合併成一份逐字稿。
    pub fn timeline(&self) -> String {
        let steps = self.steps.iter().enumerate().map(|(i, s)| {
            let turn = s.turn.map_or(String::new(), |(w, t)| format!("第 {} 波第 {} 回合 ", w + 1, t + 1));
            let name = if self.can_skip(i) { format!("操作 {i}：") } else { String::new() };
            (s.at, format!("[{:.1}s] {name}{turn}{}", s.at, s.text))
        });
        let spoken = self
            .spoken
            .iter()
            .enumerate()
            .map(|(i, s)| (s.start, format!("[{:.1}–{:.1}s] 口說 {i}：「{}」", s.start, s.end, s.text)));
        let mut lines: Vec<_> = steps.chain(spoken).collect();
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        lines.into_iter().map(|l| l.1).collect::<Vec<_>>().join("\n")
    }

    /// 請 AI 把口說整理成規則。結果要先給使用者確認才能使用。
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
        let schema = object(json!({
            "summary": text(), "skip_steps": list(skip),
            "same_servant": flag(), "same_craft_essence": flag(), "same_party": flag(),
            "watch": list(watch), "unclear": list(text()),
        }));
        let reply = ai.ask(&Ask { system: TEACH, text: &self.timeline(), image: None, schema })?;
        let mut rules: Rules = parse(&reply)?;
        rules.skip_steps.sort_by_key(|k| k.step);
        rules.skip_steps.dedup_by_key(|k| k.step);
        // 每條規則都要有使用者的原話佐證，避免模型自行刪掉或加上動作
        let Rules { skip_steps, watch, unclear, .. } = &mut rules;
        skip_steps.retain(|k| {
            let ok = self.can_skip(k.step) && k.said < self.spoken.len();
            if !ok {
                let what = self.steps.get(k.step).map_or("不存在的操作", |s| &s.text);
                unclear.push(format!("AI 想略過「{what}」，但找不到你說過的依據，所以保留"));
            }
            ok
        });
        watch.retain(|w| {
            let ok = !w.instruction.trim().is_empty() && w.said < self.spoken.len();
            if !ok {
                unclear.push(format!("AI 想加入「{}」，但找不到你說過的依據，所以不採用", w.instruction));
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
            spoken: vec![Spoken { start: 12.5, end: 13.0, text: "剛剛那個按錯了，看寶具有沒有滿".into() }],
        }
    }

    #[test]
    fn skipped_steps_leave_the_script() {
        let l = lesson();
        assert_eq!(l.script(&[]).to_string(), "abn14,#,0");
        assert_eq!(l.script(&[2]).to_string(), "an14,#,0");
        assert_eq!(l.script(&[1, 2, 3]).to_string(), "0,#,0");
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
        // 口說排在它所指的操作之後
        let (step, said) = (ai.1.find("操作 2").unwrap(), ai.1.find("按錯").unwrap());
        assert!(step < said && said < ai.1.find("操作 3").unwrap());
        let w = &r.watch[0];
        assert!(w.applies(2, 5, When::BeforeAttack));
        assert!(!w.applies(1, 0, When::BeforeAttack) && !w.applies(2, 0, When::BeforeSkills));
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
