//! 比對指令卡與寶具卡上的人物，找出屬於同一位從者的卡。
//!
//! 寶具卡會閃白光，灰階比對會認錯；梯度的方向不受亮度與對比影響，所以用它來比。

use image::GrayImage;

use crate::geom::Region;
use crate::locations as loc;
use crate::vision::Frame;

/// 同一位通常在 0.6 以上，不同位在 0.2 以下。
const SAME: f32 = 0.5;
/// 最像的一組至少要比其他組高這麼多。
const LEAD: f32 = 0.25;
/// 比對時容許的位移（腳本座標）。卡片會上下浮動；太大會讓不同的人也對得上。
const SLACK: i32 = 12;

/// 每個像素的梯度方向；平坦處接近 0。
struct Edges {
    w: usize,
    h: usize,
    v: Vec<(f32, f32)>,
}

impl Edges {
    fn new(g: &GrayImage) -> Self {
        let (w, h) = (g.width() as usize, g.height() as usize);
        let at = |x: usize, y: usize| g.as_raw()[y.min(h - 1) * w + x.min(w - 1)] as f32;
        let v = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| {
            let dx = at(x + 1, y) - at(x.saturating_sub(1), y);
            let dy = at(x, y + 1) - at(x, y.saturating_sub(1));
            let m = dx.hypot(dy) + 6.0;
            (dx / m, dy / m)
        });
        Self { w, h, v: v.collect() }
    }

    /// 在較大的 `area` 內移動，取最高的相似度。
    fn best_in(&self, area: &Self) -> f32 {
        let mut best = 0f32;
        for oy in 0..=area.h.saturating_sub(self.h) {
            for ox in 0..=area.w.saturating_sub(self.w) {
                let (mut dot, mut a2, mut b2) = (0f32, 0f32, 0f32);
                // 隔點取樣就夠了
                for y in (0..self.h).step_by(2) {
                    let row = &area.v[(y + oy) * area.w + ox..][..self.w];
                    for (a, b) in self.v[y * self.w..][..self.w].iter().zip(row).step_by(2) {
                        dot += a.0 * b.0 + a.1 * b.1;
                        a2 += a.0 * a.0 + a.1 * a.1;
                        b2 += b.0 * b.0 + b.1 * b.1;
                    }
                }
                if a2 > 0.0 && b2 > 0.0 {
                    best = best.max(dot / (a2 * b2).sqrt());
                }
            }
        }
        best
    }
}

/// 五張指令卡彼此、以及和一張寶具卡的相似度。
#[derive(Debug, Clone, PartialEq)]
pub struct Likeness {
    pub cards: [[f32; 5]; 5],
    pub np: [f32; 5],
}

impl Likeness {
    /// `np` 是寶具的位置（0..3）。
    pub fn read(f: &Frame, np: usize) -> Self {
        let small = |r: Region| Edges::new(&f.crop(r));
        let large = |r: Region| Edges::new(&f.crop(r.pad(SLACK)));
        let faces: Vec<Edges> = (0..5).map(|i| small(loc::card_face(i))).collect();
        let np = large(loc::np_face(np));
        let mut cards = [[1.0; 5]; 5];
        for j in 1..5 {
            let other = large(loc::card_face(j));
            for i in 0..j {
                cards[i][j] = faces[i].best_in(&other);
                cards[j][i] = cards[i][j];
            }
        }
        Self { cards, np: std::array::from_fn(|i| faces[i].best_in(&np)) }
    }

    /// 併入另一個時間點的畫面。閃光只會讓分數變低，所以各取較高的。
    pub fn merge(&mut self, o: &Self) {
        let mine = self.cards.iter_mut().flatten().chain(&mut self.np);
        mine.zip(o.cards.iter().flatten().chain(&o.np)).for_each(|(a, b)| *a = a.max(*b));
    }

    /// 和寶具卡同一位從者的指令卡；認不出來時為 `None`。
    pub fn mates(&self) -> Option<Vec<usize>> {
        // 先依人物分組，再用整組的最高分，避免單張受閃光影響
        let mut groups: Vec<Vec<usize>> = vec![];
        for (i, row) in self.cards.iter().enumerate() {
            match groups.iter_mut().find(|g| g.iter().any(|&j| row[j] >= SAME)) {
                Some(g) => g.push(i),
                None => groups.push(vec![i]),
            }
        }
        let score = |g: &Vec<usize>| g.iter().map(|&i| self.np[i]).fold(0.0, f32::max);
        groups.sort_by(|a, b| score(b).total_cmp(&score(a)));
        let next = groups.get(1).map_or(0.0, score);
        let best = groups.swap_remove(0);
        let s = score(&best);
        (s >= SAME && s - next >= LEAD).then_some(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn likeness(who: [u8; 5], np: [f32; 5]) -> Likeness {
        Likeness { cards: std::array::from_fn(|i| std::array::from_fn(|j| if who[i] == who[j] { 0.9 } else { 0.1 })), np }
    }

    #[test]
    fn uses_the_whole_group() {
        // 第 2 張因閃光分數低，但和第 3 張是同一位
        let l = likeness([2, 3, 3, 1, 1], [0.1, 0.38, 0.74, 0.05, 0.0]);
        assert_eq!(l.mates(), Some(vec![1, 2]));
        assert_eq!(likeness([1; 5], [0.1, 0.7, 0.1, 0.1, 0.1]).mates(), Some(vec![0, 1, 2, 3, 4]));
    }

    #[test]
    fn gives_up_when_unsure() {
        assert_eq!(likeness([2, 3, 3, 1, 1], [0.1, 0.38, 0.4, 0.05, 0.0]).mates(), None);
        assert_eq!(likeness([2, 3, 3, 1, 1], [0.6, 0.1, 0.7, 0.0, 0.0]).mates(), None);
        // 另一張畫面看得清楚就能確定
        let mut l = likeness([2, 3, 3, 1, 1], [0.1, 0.38, 0.4, 0.05, 0.0]);
        l.merge(&likeness([2, 3, 3, 1, 1], [0.1, 0.7, 0.3, 0.05, 0.0]));
        assert_eq!(l.mates(), Some(vec![1, 2]));
    }
}
