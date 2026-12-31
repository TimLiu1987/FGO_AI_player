//! 戰鬥腳本。語法與 FGA 的 Skill Command 相容（支援常用子集）。
//!
//! - `a`..`i` 從者技能、`j`..`l` 御主技能，後面可接目標 `1`..`3`
//! - `x13` 換人（前排 1 換後排 3）、`t2` 指定敵人
//! - `4`..`6` 寶具、`n1` 寶具前先出幾張卡、`0` 不做任何事
//! - `[BBB]` 寫在回合最後：指令卡要湊的組合，寶具也算一張；`[BBB>BAQ]` 代表湊不到再試下一組
//! - `[S]` 寫在回合最後：指令卡優先選和寶具同一位從者的，可以和組合並用
//! - `,` 下一回合、`,#,` 下一波

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::Combo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Servant { skill: usize, target: Option<usize> },
    Master { skill: usize, target: Option<usize> },
    OrderChange { front: usize, back: usize },
    Enemy(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turn {
    pub actions: Vec<Action>,
    pub nps: Vec<usize>,
    pub cards_before_np: usize,
    pub combo: Combo,
    /// 指令卡優先選和（第一個）寶具同一位從者的。
    pub np_servant: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    waves: Vec<Vec<Turn>>,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("第 {wave} 波第 {turn} 回合：{msg}")]
pub struct ScriptError {
    pub wave: usize,
    pub turn: usize,
    pub msg: String,
}

impl Script {
    pub fn parse(text: &str) -> Result<Self, ScriptError> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let mut waves = Vec::new();
        for (w, wave) in text.split(",#,").enumerate() {
            let mut turns = Vec::new();
            for (t, turn) in wave.split(',').enumerate() {
                turns.push(parse_turn(turn).map_err(|msg| ScriptError { wave: w + 1, turn: t + 1, msg })?);
            }
            waves.push(turns);
        }
        Ok(Self { waves })
    }

    pub fn set(&mut self, wave: usize, turn: usize, t: Turn) {
        if self.waves.len() <= wave {
            self.waves.resize(wave + 1, vec![]);
        }
        let w = &mut self.waves[wave];
        if w.len() <= turn {
            w.resize(turn + 1, Turn::default());
        }
        w[turn] = t;
    }

    pub fn is_empty(&self) -> bool {
        self.waves.is_empty()
    }

    /// 從 0 起算。腳本沒寫到的回合回傳空白，只出卡。
    pub fn turn(&self, wave: usize, turn: usize) -> Turn {
        self.waves.get(wave).and_then(|w| w.get(turn)).cloned().unwrap_or_default()
    }
}

impl Action {
    pub fn label(&self) -> String {
        let target = |t: Option<usize>| t.map_or(String::new(), |t| format!("，目標 {}", t + 1));
        match *self {
            Self::Servant { skill, target: t } => format!("從者 {} 技能 {}{}", skill / 3 + 1, skill % 3 + 1, target(t)),
            Self::Master { skill, target: t } => format!("御主技能 {}{}", skill + 1, target(t)),
            Self::OrderChange { front, back } => format!("換人：前排 {} ↔ 後排 {}", front + 1, back + 1),
            Self::Enemy(i) => format!("鎖定敵人 {}", i + 1),
        }
    }
}

impl std::fmt::Display for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&turn_text(self))
    }
}

impl Turn {
    /// 只接受單一回合。
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.contains([',', '#']) {
            return Err("只能寫一個回合".into());
        }
        Ok(Script::parse(text).map_err(|e| e.to_string())?.turn(0, 0))
    }
}

impl std::fmt::Display for Script {
    /// 輸出可再次解析的腳本文字。空白回合寫成 `0`。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let waves: Vec<String> = self
            .waves
            .iter()
            .map(|w| {
                let turns: Vec<String> = w.iter().map(turn_text).collect();
                if turns.is_empty() { "0".into() } else { turns.join(",") }
            })
            .collect();
        f.write_str(&waves.join(",#,"))
    }
}

fn turn_text(t: &Turn) -> String {
    let letter = |i: usize| (b'a' + i as u8) as char;
    let target = |t: Option<usize>| t.map(|t| (t + 1).to_string()).unwrap_or_default();
    let mut s = String::new();
    for a in &t.actions {
        s += &match *a {
            Action::Servant { skill, target: t } => format!("{}{}", letter(skill), target(t)),
            Action::Master { skill, target: t } => format!("{}{}", letter(skill + 9), target(t)),
            Action::OrderChange { front, back } => format!("x{}{}", front + 1, back + 1),
            Action::Enemy(i) => format!("t{}", i + 1),
        };
    }
    if !t.nps.is_empty() {
        if t.cards_before_np > 0 {
            s += &format!("n{}", t.cards_before_np);
        }
        for n in &t.nps {
            s += &(n + 4).to_string();
        }
    }
    if s.is_empty() {
        s.push('0');
    }
    if !t.combo.is_empty() {
        s += &format!("[{}]", t.combo);
    }
    if t.np_servant {
        s += "[S]";
    }
    s
}

fn digit(c: Option<char>, min: u32, max: u32, what: &str) -> Result<usize, String> {
    c.and_then(|c| c.to_digit(10))
        .filter(|d| (min..=max).contains(d))
        .map(|d| (d - min) as usize)
        .ok_or_else(|| format!("{what}必須是 {min} 到 {max}"))
}

fn parse_turn(s: &str) -> Result<Turn, String> {
    let mut out = Turn::default();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        let is_action = matches!(c, 'a'..='l' | 'x' | 't');
        if is_action && (!out.nps.is_empty() || out.cards_before_np > 0) {
            return Err(format!("「{c}」必須寫在寶具之前"));
        }
        match c {
            'a'..='l' => {
                let i = c as usize - 'a' as usize;
                let target = it.next_if(|c| matches!(c, '1'..='3')).map(|c| c as usize - '1' as usize);
                if it.peek().is_some_and(|c| matches!(c, '(' | '7' | '8')) {
                    return Err("尚未支援特殊目標或多重目標".into());
                }
                out.actions.push(if i < 9 {
                    Action::Servant { skill: i, target }
                } else {
                    Action::Master { skill: i - 9, target }
                });
            }
            'x' => {
                let front = digit(it.next(), 1, 3, "換人的前排位置")?;
                let back = digit(it.next(), 1, 3, "換人的後排位置")?;
                out.actions.push(Action::OrderChange { front, back });
            }
            't' => out.actions.push(Action::Enemy(digit(it.next(), 1, 3, "敵人位置")?)),
            '4'..='6' => {
                let np = c as usize - '4' as usize;
                if out.nps.contains(&np) {
                    return Err(format!("寶具「{c}」重複"));
                }
                out.nps.push(np);
            }
            'n' => {
                if !out.nps.is_empty() {
                    return Err("「n」必須寫在寶具之前".into());
                }
                out.cards_before_np = digit(it.next(), 1, 2, "寶具前的出卡數")? + 1;
            }
            '0' => {}
            '[' => {
                let mut inside = String::new();
                loop {
                    match it.next().ok_or("「[」後面少了「]」")? {
                        ']' => break,
                        c => inside.push(c),
                    }
                }
                if it.peek().is_some_and(|&c| c != '[') {
                    return Err("[ ] 要放在回合最後".into());
                }
                if inside.is_empty() {
                    return Err("[ ] 裡要寫指令卡組合，例如 [BBB]".into());
                }
                if inside.eq_ignore_ascii_case("s") {
                    if out.np_servant {
                        return Err("[S] 只能寫一個".into());
                    }
                    out.np_servant = true;
                } else {
                    if !out.combo.is_empty() {
                        return Err("指令卡組合只能寫一個，例如 [BBB>BAQ]".into());
                    }
                    out.combo = Combo::try_from(inside)?;
                }
            }
            'o' => return Err("不支援使用令咒".into()),
            _ => return Err(format!("看不懂「{c}」")),
        }
    }
    if out.nps.len() + out.cards_before_np > 3 {
        return Err("寶具與寶具前的卡片合計不能超過 3 張".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_three_wave_script() {
        let s = Script::parse("ab2c,#,\n x13 j1 t2 n1 5 ,#, 4,6").unwrap();
        let t = s.turn(0, 0);
        assert_eq!(
            t.actions,
            vec![
                Action::Servant { skill: 0, target: None },
                Action::Servant { skill: 1, target: Some(1) },
                Action::Servant { skill: 2, target: None },
            ]
        );
        let t = s.turn(1, 0);
        assert_eq!(t.actions[0], Action::OrderChange { front: 0, back: 2 });
        assert_eq!(t.actions[1], Action::Master { skill: 0, target: Some(0) });
        assert_eq!(t.actions[2], Action::Enemy(1));
        assert_eq!((t.nps.clone(), t.cards_before_np), (vec![1], 1));
        assert_eq!(s.turn(2, 0).nps, vec![0]);
        assert_eq!(s.turn(2, 1).nps, vec![2]);
        assert_eq!(s.turn(9, 9), Turn::default());
    }

    #[test]
    fn text_round_trips() {
        let text = "ab2c,#,x13j1t2n15,0,#,46";
        let s = Script::parse(text).unwrap();
        assert_eq!(s.to_string(), text);
        assert_eq!(Script::parse(&s.to_string()).unwrap(), s);
    }

    #[test]
    fn card_combos_round_trip() {
        let text = "abc24[BBB],#,abch14[BBB],#,f2de2gj5[BBB>BAQ]";
        let s = Script::parse(text).unwrap();
        assert_eq!(s.to_string(), text);
        assert_eq!(s.turn(2, 0).combo.0.len(), 2);
        assert_eq!((s.turn(0, 0).nps, s.turn(0, 0).actions.len()), (vec![0], 3));
        for (text, shown) in [("abc[bbb]", "abc[BBB]"), ("[BBB]", "0[BBB]"), ("0[aaa > abq]", "0[AAA>ABQ]"), ("n14[QQQ],a", "n14[QQQ],a")] {
            let s = Script::parse(text).unwrap();
            assert_eq!(s.to_string(), shown);
            assert_eq!(Script::parse(shown).unwrap(), s);
        }
        for bad in ["4[BB]", "4[BBBB]", "4[BBX]", "4[]", "4[BBB>]", "4[BBB", "4BBB]", "[BBB]4", "4[BBB][AAA]", "a[Ct]"] {
            let e = Script::parse(bad).unwrap_err();
            println!("{bad}: {e}");
        }
        assert!(Script::parse("a[Ct]").unwrap_err().msg.contains("指令卡組合「Ct」"));
    }

    #[test]
    fn np_servant_round_trips() {
        for (text, shown) in [("a4[S]", "a4[S]"), ("4[s][bbb>baq],5", "4[BBB>BAQ][S],5"), ("n14[BBB][S]", "n14[BBB][S]"), ("[S]", "0[S]")] {
            let s = Script::parse(text).unwrap();
            assert!(s.turn(0, 0).np_servant && !s.turn(0, 1).np_servant);
            assert_eq!(s.to_string(), shown);
            assert_eq!(Script::parse(shown).unwrap(), s);
        }
        for bad in ["4[S][S]", "[S]4", "4[S", "4[SS]", "4[S][BBB][AAA]", "4[BBB]S"] {
            assert!(Script::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn empty_script_is_cards_only() {
        assert_eq!(Script::parse("").unwrap().turn(0, 0), Turn::default());
    }

    #[test]
    fn rejects_bad_input_with_position() {
        let e = Script::parse("a,#,4,z").unwrap_err();
        assert_eq!((e.wave, e.turn), (2, 2));
        for bad in ["x4", "x14", "t9", "4a", "44", "o", "n245", "a(12)", "n3", "4n1"] {
            assert!(Script::parse(bad).is_err(), "{bad}");
        }
    }
}
