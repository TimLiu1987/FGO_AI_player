//! 指令卡辨識與排序。

use serde::{Deserialize, Serialize};

use crate::locations as loc;
use crate::screens::MIN_SCORE;
use crate::templates::{Templates, Tpl};
use crate::vision::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CardType {
    Buster,
    Arts,
    Quick,
}

impl CardType {
    fn letter(self) -> char {
        match self {
            Self::Buster => 'B',
            Self::Arts => 'A',
            Self::Quick => 'Q',
        }
    }

    fn from_letter(c: char) -> Option<Self> {
        match c.to_ascii_uppercase() {
            'B' => Some(Self::Buster),
            'A' => Some(Self::Arts),
            'Q' => Some(Self::Quick),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Affinity {
    Weak,
    Normal,
    Resist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Card {
    pub slot: usize,
    /// `None` 代表無法行動或無法辨識。
    pub kind: Option<CardType>,
    pub stunned: bool,
    pub affinity: Affinity,
}

pub fn read_cards(frame: &Frame, t: &Templates) -> Vec<Card> {
    (0..5)
        .map(|slot| {
            let has = |tpl, r| frame.find(t.get(tpl), r, MIN_SCORE).is_some();
            let stunned = [Tpl::Stun, Tpl::Immobilized, Tpl::StunBuster, Tpl::StunArts, Tpl::StunQuick]
                .into_iter()
                .any(|tpl| has(tpl, loc::card_stun(slot)));
            // 取最高分，避免依判斷順序誤認
            let kind = (!stunned)
                .then(|| {
                    [(CardType::Buster, Tpl::Buster), (CardType::Arts, Tpl::Arts), (CardType::Quick, Tpl::Quick)]
                        .into_iter()
                        .filter_map(|(k, tpl)| {
                            frame.find(t.get(tpl), loc::card_type(slot), MIN_SCORE).map(|m| (k, m.score))
                        })
                        .max_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(k, _)| k)
                })
                .flatten();
            let affinity = if kind.is_none() {
                Affinity::Normal
            } else if has(Tpl::Weak, loc::card_affinity(slot)) {
                Affinity::Weak
            } else if has(Tpl::Resist, loc::card_affinity(slot)) {
                Affinity::Resist
            } else {
                Affinity::Normal
            };
            Card { slot, kind, stunned, affinity }
        })
        .collect()
}

/// 依「克制 > 一般 > 被剋」再依色卡順序排列；無法行動的放最後。
pub fn order(cards: &[Card], colors: &[CardType; 3]) -> Vec<usize> {
    let mut v = cards.to_vec();
    v.sort_by_key(|c| match c.kind {
        None => (3, 0),
        Some(k) => (
            match c.affinity {
                Affinity::Weak => 0,
                Affinity::Normal => 1,
                Affinity::Resist => 2,
            },
            colors.iter().position(|&x| x == k).unwrap_or(3),
        ),
    });
    v.iter().map(|c| c.slot).collect()
}

/// 每回合要湊的指令卡組合，依序嘗試；空的代表不指定。文字寫成 `BBB>BAQ`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Combo(pub Vec<[CardType; 3]>);

impl Combo {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sets: Vec<String> = self.0.iter().map(|set| set.iter().map(|k| k.letter()).collect()).collect();
        f.write_str(&sets.join(">"))
    }
}

impl From<Combo> for String {
    fn from(c: Combo) -> Self {
        c.to_string()
    }
}

impl TryFrom<String> for Combo {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(Self::default());
        }
        let set = |t: &str| {
            let kinds: Option<Vec<_>> = t.chars().map(CardType::from_letter).collect();
            <[CardType; 3]>::try_from(kinds?).ok()
        };
        let sets: Option<Vec<_>> = s.split('>').map(set).collect();
        sets.map(Self).ok_or_else(|| format!("看不懂指令卡組合「{s}」，每組要寫三個 B、A、Q，例如 BBB 或 BBB>BAQ"))
    }
}

/// 決定出卡順序。`nps` 張寶具佔用組合最前面的字母，其餘字母用手上的卡湊；
/// 第一個湊得齊的組合排在前面，剩下的卡接著依 [`order`] 排列。都湊不齊時就是 [`order`] 的結果。
pub fn choose(hand: &[Card], colors: &[CardType; 3], combo: &Combo, nps: usize) -> (Vec<usize>, Option<[CardType; 3]>) {
    let rest = order(hand, colors);
    for set in &combo.0 {
        let mut picks: Vec<usize> = vec![];
        for &want in set.iter().skip(nps) {
            // 同色之中，order 已經把克制的排在前面
            let usable = |slot| hand.iter().any(|c| c.slot == slot && c.kind == Some(want) && !c.stunned);
            picks.extend(rest.iter().find(|&&s| usable(s) && !picks.contains(&s)));
        }
        if picks.len() + nps.min(3) == 3 {
            let others: Vec<_> = rest.iter().filter(|s| !picks.contains(s)).copied().collect();
            picks.extend(others);
            return (picks, Some(*set));
        }
    }
    (rest, None)
}

/// 和 [`choose`] 相同，但優先出 `mates`（和寶具同一位從者的卡）。
/// 先讓 `mates` 出得最多，再依組合、[`order`] 決定；沒有可用的 `mates` 時就是 [`choose`]。
pub fn choose_with(
    hand: &[Card],
    colors: &[CardType; 3],
    combo: &Combo,
    nps: usize,
    mates: &[usize],
) -> (Vec<usize>, Option<[CardType; 3]>) {
    let rest = order(hand, colors);
    let kind = |slot: usize| hand.iter().find(|c| c.slot == slot && !c.stunned).and_then(|c| c.kind);
    let is_mate = |slot: usize| mates.contains(&slot) && kind(slot).is_some();
    if nps >= 3 || !rest.iter().any(|&s| is_mate(s)) {
        return choose(hand, colors, combo, nps);
    }
    let sorted = |mut v: Vec<Option<CardType>>| {
        v.sort_by_key(|k| k.map(CardType::letter));
        v
    };
    let set_of = |picks: &[usize]| {
        let have = sorted(picks.iter().map(|&s| kind(s)).collect());
        combo.0.iter().position(|set| sorted(set[nps..].iter().map(|&k| Some(k)).collect()) == have)
    };
    // 最多 10 種選法，全部比一次。越前面的條件越優先
    let picks = (0u32..1 << rest.len())
        .filter(|m| m.count_ones() as usize == 3 - nps)
        .map(|m| (0..rest.len()).filter(|i| m >> i & 1 == 1).collect::<Vec<_>>())
        .min_by_key(|ranks| {
            let picks: Vec<usize> = ranks.iter().map(|&i| rest[i]).collect();
            let useless = picks.iter().filter(|&&s| kind(s).is_none()).count();
            let others = picks.iter().filter(|&&s| !is_mate(s)).count();
            (useless, others, set_of(&picks).unwrap_or(usize::MAX), ranks.clone())
        })
        .unwrap_or_default();
    let picks: Vec<usize> = picks.into_iter().map(|i| rest[i]).collect();
    let set = set_of(&picks).map(|i| combo.0[i]);
    let mut all = rest;
    // 選中的在前；兩邊都是同一位的先出，其餘維持原本順序
    all.sort_by_key(|&s| (!picks.contains(&s), !is_mate(s)));
    (all, set)
}

/// 給使用者看的組合名稱。
pub fn set_name(set: &[CardType; 3]) -> String {
    let [a, b, c] = set;
    if a == b && b == c {
        format!("三張 {a:?}")
    } else if a != b && b != c && a != c {
        "三色".into()
    } else {
        Combo(vec![*set]).to_string()
    }
}

/// 解析 `BAQ` 這種色卡優先順序。
pub fn parse_colors(s: &str) -> Result<[CardType; 3], String> {
    let v: Vec<CardType> = s
        .trim()
        .chars()
        .map(|c| CardType::from_letter(c).ok_or_else(|| format!("色卡順序只能使用 B、A、Q，看不懂「{c}」")))
        .collect::<Result<_, _>>()?;
    match v[..] {
        [a, b, c] if a != b && b != c && a != c => Ok([a, b, c]),
        _ => Err("色卡順序必須包含 B、A、Q 各一次，例如 BAQ".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_by_affinity_then_color() {
        let c = |slot, kind, affinity| Card { slot, kind, stunned: false, affinity };
        let cards = [
            c(0, Some(CardType::Quick), Affinity::Normal),
            c(1, None, Affinity::Normal),
            c(2, Some(CardType::Buster), Affinity::Resist),
            c(3, Some(CardType::Arts), Affinity::Normal),
            c(4, Some(CardType::Quick), Affinity::Weak),
        ];
        assert_eq!(order(&cards, &parse_colors("baq").unwrap()), vec![4, 3, 0, 2, 1]);
    }

    /// 每張卡兩個字：顏色（`x` 為暈眩）與相性（`+` 克制、`-` 被剋、`.` 一般）。
    fn hand(s: &str) -> Vec<Card> {
        s.split(' ')
            .enumerate()
            .map(|(slot, c)| Card {
                slot,
                kind: CardType::from_letter(c.chars().next().unwrap()),
                stunned: c.starts_with('x'),
                affinity: match &c[1..] {
                    "+" => Affinity::Weak,
                    "-" => Affinity::Resist,
                    _ => Affinity::Normal,
                },
            })
            .collect()
    }

    /// 出的卡與湊到的組合。
    fn pick(cards: &str, combo: &str, nps: usize) -> (Vec<usize>, String) {
        let combo = Combo::try_from(combo.to_string()).unwrap();
        let (v, set) = choose(&hand(cards), &parse_colors("BAQ").unwrap(), &combo, nps);
        let mut all = v.clone();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3, 4], "每張卡都要剛好出現一次");
        (v[..3 - nps].to_vec(), set.map_or(String::new(), |s| set_name(&s)))
    }

    #[test]
    fn combo_beats_affinity() {
        let three = || "三張 Buster".to_string();
        assert_eq!(pick("Q+ A. B. A. B-", "", 1), (vec![0, 2], String::new()));
        assert_eq!(pick("Q+ A. B. A. B-", "BBB", 1), (vec![2, 4], three()));
        // 同色先挑克制的
        assert_eq!(pick("B- B. Q+ B+ A.", "BBB", 1), (vec![3, 1], three()));
        assert_eq!(pick("B- B. Q+ B+ A.", "BBB", 0), (vec![3, 1, 0], three()));
        // 兩個寶具只差一張
        assert_eq!(pick("Q+ A. A. B- A.", "BBB", 2), (vec![3], three()));
        assert_eq!(pick("Q+ A. A. B- A.", "BBB", 3), (vec![], three()));
        // 其餘的卡維持原本順序，寶具放不出來時用來補足
        let combo = Combo::try_from("BBB".to_string()).unwrap();
        assert_eq!(choose(&hand("Q+ A. B. A. B-"), &parse_colors("BAQ").unwrap(), &combo, 1).0, [2, 4, 0, 1, 3]);
    }

    #[test]
    fn falls_through_combos_in_order() {
        // 只有一張 Buster：寶具當作 B，所以手上要出 A 和 Q
        assert_eq!(pick("B+ A- A. Q- Q.", "BBB>BAQ", 1), (vec![2, 4], "三色".into()));
        assert_eq!(pick("B+ A- A. Q- Q.", "BBB>BAQ", 0), (vec![0, 2, 4], "三色".into()));
        // 沒有 Quick，三色也湊不到
        assert_eq!(pick("B+ A. A. A. A.", "BBB>BAQ", 1), (vec![0, 1], String::new()));
        // 暈眩的卡不能用
        assert_eq!(pick("x. x. B. A. Q.", "BBB", 1), (vec![2, 3], String::new()));
        assert_eq!(pick("Q. A. Q. A. A.", "QQA", 1), (vec![0, 1], "QQA".into()));
    }

    /// `mates` 是和寶具同一位的卡。
    fn pick_with(cards: &str, combo: &str, nps: usize, mates: &[usize]) -> (Vec<usize>, String) {
        let combo = Combo::try_from(combo.to_string()).unwrap();
        let (v, set) = choose_with(&hand(cards), &parse_colors("BAQ").unwrap(), &combo, nps, mates);
        let mut all = v.clone();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3, 4], "每張卡都要剛好出現一次");
        (v[..3 - nps].to_vec(), set.map_or(String::new(), |s| set_name(&s)))
    }

    #[test]
    fn cards_of_the_np_servant_come_first() {
        let none = String::new;
        let hand = "Q+ A. B. A. B-";
        // 0 張：和原本相同
        for (combo, nps) in [("", 1), ("BBB", 1), ("BBB>BAQ", 2), ("", 3)] {
            assert_eq!(pick_with(hand, combo, nps, &[]), pick(hand, combo, nps));
        }
        // 1 張：另一張照原本的順序補
        assert_eq!(pick_with(hand, "", 1, &[3]), (vec![3, 0], none()));
        // 2 張剛好、3 張要挑：克制與色卡順序
        assert_eq!(pick_with(hand, "", 1, &[3, 4]), (vec![3, 4], none()));
        assert_eq!(pick_with(hand, "", 1, &[1, 2, 4]), (vec![2, 1], none()));
        // 兩個寶具只差一張
        assert_eq!(pick_with(hand, "", 2, &[1, 4]), (vec![1], none()));
        // 暈眩的卡不算
        assert_eq!(pick_with("x. A. B. Q. Q.", "", 1, &[0, 3]), (vec![3, 2], none()));
        assert_eq!(pick_with("x. A. B. Q. Q.", "", 1, &[0]), (vec![2, 1], none()));
        assert_eq!(pick_with("x. x. x. Q. A.", "", 1, &[0, 3]), (vec![3, 4], none()));
    }

    #[test]
    fn combo_only_decides_between_equal_numbers_of_np_servant_cards() {
        let three = || "三張 Buster".to_string();
        // 同一位有三張：挑湊得成的兩張
        assert_eq!(pick_with("A+ B. B- B+ Q.", "BBB", 1, &[0, 1, 2]), (vec![1, 2], three()));
        // 只有一張：用別人的卡湊
        assert_eq!(pick_with("A+ B. Q. B- Q.", "BBB", 1, &[1]), (vec![1, 3], three()));
        assert_eq!(pick_with("B+ Q. A. B- Q.", "BBB>BAQ", 1, &[2]), (vec![2, 1], "三色".into()));
        // 湊得成別人的三紅，仍優先同一位
        assert_eq!(pick_with("B. B. A. Q. A.", "BBB", 1, &[2, 3]), (vec![2, 3], String::new()));
        // 寶具放不出來時，用來補足的卡也先用同一位的
        let combo = Combo::try_from("BBB".to_string()).unwrap();
        let all = choose_with(&hand("A+ B. B- B+ Q."), &parse_colors("BAQ").unwrap(), &combo, 1, &[0, 1, 2]).0;
        assert_eq!(all, [1, 2, 0, 3, 4]);
    }

    #[test]
    fn combo_text_round_trips() {
        for text in ["", "BBB", "BBB>BAQ", "QQQ>QAB>BBA"] {
            let c = Combo::try_from(text.to_string()).unwrap();
            assert_eq!(c.to_string(), text);
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            assert_eq!(serde_json::from_str::<Combo>(&json).unwrap(), c);
        }
        assert!(serde_json::from_str::<Combo>("\"BBX\"").is_err());
    }

    #[test]
    fn validates_color_order() {
        for bad in ["", "BA", "BBA", "BAX", "BAQB"] {
            assert!(parse_colors(bad).is_err(), "{bad}");
        }
    }
}
