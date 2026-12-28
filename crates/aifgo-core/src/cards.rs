//! 指令卡辨識與排序。

use serde::Serialize;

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

/// 解析 `BAQ` 這種色卡優先順序。
pub fn parse_colors(s: &str) -> Result<[CardType; 3], String> {
    let v: Vec<CardType> = s
        .trim()
        .chars()
        .map(|c| match c.to_ascii_uppercase() {
            'B' => Ok(CardType::Buster),
            'A' => Ok(CardType::Arts),
            'Q' => Ok(CardType::Quick),
            _ => Err(format!("色卡順序只能使用 B、A、Q，看不懂「{c}」")),
        })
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

    #[test]
    fn validates_color_order() {
        for bad in ["", "BA", "BBA", "BAX", "BAQB"] {
            assert!(parse_colors(bad).is_err(), "{bad}");
        }
    }
}
