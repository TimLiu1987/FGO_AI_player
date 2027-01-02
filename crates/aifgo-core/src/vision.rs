//! 灰階樣板比對（等同 OpenCV 的 TM_CCOEFF_NORMED）。

use image::{imageops, GrayImage, Luma, RgbImage};

use crate::device::DeviceError;
use crate::geom::{pt, Point, Region};

/// 樣板圖的基準尺寸。
pub const IMAGE_W: u32 = 1280;
pub const IMAGE_H: u32 = 720;
/// 腳本座標尺寸。
pub const SCRIPT_W: u32 = 2560;
pub const SCRIPT_H: u32 = 1440;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub score: f32,
    /// 腳本座標。
    pub region: Region,
}

/// 一張已縮放到 1280x720 的灰階畫面。
pub struct Frame {
    gray: GrayImage,
    device_size: (u32, u32),
}

pub fn to_gray(img: &RgbImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b] = img.get_pixel(x, y).0;
        // 與 OpenCV 相同的 BT.601 權重
        Luma([((299 * r as u32 + 587 * g as u32 + 114 * b as u32 + 500) / 1000) as u8])
    })
}

impl Frame {
    pub fn new(shot: &RgbImage) -> Result<Self, DeviceError> {
        let (w, h) = shot.dimensions();
        if h == 0 || (w as f64 / h as f64 - 16.0 / 9.0).abs() > 0.01 {
            return Err(DeviceError::UnsupportedSize(w, h));
        }
        let gray = to_gray(shot);
        let gray = if (w, h) == (IMAGE_W, IMAGE_H) {
            gray
        } else {
            imageops::resize(&gray, IMAGE_W, IMAGE_H, imageops::FilterType::Triangle)
        };
        Ok(Self { gray, device_size: (w, h) })
    }

    pub fn to_device(&self, p: Point) -> (u32, u32) {
        let conv = |v: i32, script: u32, dev: u32| {
            let v = v.clamp(0, script as i32 - 1) as u64;
            (v * dev as u64 / script as u64) as u32
        };
        (conv(p.x, SCRIPT_W, self.device_size.0), conv(p.y, SCRIPT_H, self.device_size.1))
    }

    /// 裁切腳本座標區域，回傳影像與左上角（影像座標）。超出畫面的部分會被裁掉。
    fn crop_at(&self, r: Region) -> (GrayImage, i32, i32) {
        let x0 = (r.x / 2).clamp(0, IMAGE_W as i32);
        let y0 = (r.y / 2).clamp(0, IMAGE_H as i32);
        let x1 = ((r.x + r.w) / 2).clamp(x0, IMAGE_W as i32);
        let y1 = ((r.y + r.h) / 2).clamp(y0, IMAGE_H as i32);
        let img = imageops::crop_imm(&self.gray, x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
            .to_image();
        (img, x0, y0)
    }

    pub fn crop(&self, r: Region) -> GrayImage {
        self.crop_at(r).0
    }

    /// 區域內的最佳比對結果；樣板比區域大時為 `None`。
    pub fn best(&self, template: &GrayImage, r: Region) -> Option<Match> {
        let (area, x0, y0) = self.crop_at(r);
        let (score, x, y) = match_best(&area, template)?;
        let o = pt((x0 + x as i32) * 2, (y0 + y as i32) * 2);
        Some(Match {
            score,
            region: Region { x: o.x, y: o.y, w: template.width() as i32 * 2, h: template.height() as i32 * 2 },
        })
    }

    /// 由上到下找出區域內每一個符合的位置，彼此至少相隔一個樣板高度。
    pub fn find_rows(&self, template: &GrayImage, r: Region, min_score: f32) -> Vec<Match> {
        let (area, x0, y0) = self.crop_at(r);
        let Some(m) = Matcher::new(&area, template) else { return vec![] };
        let mut rows: Vec<_> = (0..=m.max_y).map(|y| m.best_in(0..=m.max_x, y..=y)).collect();
        let sep = template.height();
        let mut out = vec![];
        while let Some(&(score, x, y)) = rows.iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
            if score < min_score {
                break;
            }
            out.push(Match {
                score,
                region: Region {
                    x: (x0 + x as i32) * 2,
                    y: (y0 + y as i32) * 2,
                    w: template.width() as i32 * 2,
                    h: sep as i32 * 2,
                },
            });
            rows.retain(|r| r.2.abs_diff(y) >= sep);
        }
        out.sort_by_key(|m| m.region.y);
        out
    }

    pub fn find(&self, template: &GrayImage, r: Region, min_score: f32) -> Option<Match> {
        self.best(template, r).filter(|m| m.score >= min_score)
    }

    /// 比對一行文字：整體之外，每個字也都要符合，避免只差一個字時仍有高分。
    pub fn find_text(&self, template: &GrayImage, r: Region, min_score: f32) -> Option<Match> {
        let m = self.find(template, r, min_score)?;
        let found = self.crop(m.region);
        let (w, h) = template.dimensions();
        // 一個字大約和行高同寬
        let n = (w as f32 / h as f32).round().max(1.0) as u32;
        let part = |img: &GrayImage, i: u32| imageops::crop_imm(img, w * i / n, 0, w / n, h).to_image();
        (0..n).all(|i| match_best(&part(&found, i), &part(template, i)).is_some_and(|s| s.0 >= min_score)).then_some(m)
    }

    /// 和樣板差不多亮。相似度不受亮度影響，變暗的選項要另外判斷。
    pub fn is_lit(&self, template: &GrayImage, m: &Match) -> bool {
        let mean = |g: &GrayImage| g.pixels().map(|p| p.0[0] as f32).sum::<f32>() / g.len().max(1) as f32;
        mean(&self.crop(m.region)) >= mean(template) * 0.8
    }
}

/// 樣板兩邊都大於這個尺寸才值得先做半解析度粗篩。
const COARSE_MIN_SIDE: u32 = 24;
const COARSE_CANDIDATES: usize = 16;

/// 最佳比對位置，回傳 (分數, x, y)。
///
/// 較大的樣板會先在半解析度找出候選位置，再以原尺寸精算；回傳的分數一定是原尺寸的分數。
pub fn match_best(img: &GrayImage, tpl: &GrayImage) -> Option<(f32, u32, u32)> {
    let m = Matcher::new(img, tpl)?;
    if tpl.width().min(tpl.height()) < COARSE_MIN_SIDE || m.positions() < 256 {
        return Some(m.best_in(0..=m.max_x, 0..=m.max_y));
    }
    let (small_img, small_tpl) = (half(img), half(tpl));
    let Some(coarse) = Matcher::new(&small_img, &small_tpl) else {
        return Some(m.best_in(0..=m.max_x, 0..=m.max_y));
    };
    let mut found: Vec<(f32, usize, usize)> = (0..=coarse.max_y)
        .flat_map(|y| (0..=coarse.max_x).map(move |x| (x, y)))
        .map(|(x, y)| (coarse.score(x, y), x, y))
        .collect();
    found.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    found
        .iter()
        .take(COARSE_CANDIDATES)
        .map(|&(_, x, y)| {
            let near = |v: usize, max: usize| (v * 2).saturating_sub(2).min(max)..=(v * 2 + 2).min(max);
            m.best_in(near(x, m.max_x), near(y, m.max_y))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

fn half(img: &GrayImage) -> GrayImage {
    GrayImage::from_fn(img.width() / 2, img.height() / 2, |x, y| {
        let p = |dx, dy| img.get_pixel(x * 2 + dx, y * 2 + dy).0[0] as u32;
        Luma([((p(0, 0) + p(1, 0) + p(0, 1) + p(1, 1) + 2) / 4) as u8])
    })
}

struct Matcher<'a> {
    img: &'a [u8],
    tpl: &'a [u8],
    iw: usize,
    tw: usize,
    th: usize,
    max_x: usize,
    max_y: usize,
    t_sum: f64,
    t_var: f64,
    /// 積分圖：像素和與平方和。
    sum: Vec<u64>,
    sq: Vec<u64>,
}

impl<'a> Matcher<'a> {
    /// 樣板比影像大時為 `None`。
    fn new(img: &'a GrayImage, tpl: &'a GrayImage) -> Option<Self> {
        let (iw, ih) = (img.width() as usize, img.height() as usize);
        let (tw, th) = (tpl.width() as usize, tpl.height() as usize);
        if tw == 0 || th == 0 || tw > iw || th > ih {
            return None;
        }
        let (ip, tp) = (img.as_raw().as_slice(), tpl.as_raw().as_slice());
        let t_sum: u64 = tp.iter().map(|&v| v as u64).sum();
        let t_sq: u64 = tp.iter().map(|&v| (v as u64).pow(2)).sum();
        let stride = iw + 1;
        let mut sum = vec![0u64; stride * (ih + 1)];
        let mut sq = vec![0u64; stride * (ih + 1)];
        for y in 0..ih {
            let (mut row, mut row_sq) = (0u64, 0u64);
            for x in 0..iw {
                let v = ip[y * iw + x] as u64;
                row += v;
                row_sq += v * v;
                sum[(y + 1) * stride + x + 1] = sum[y * stride + x + 1] + row;
                sq[(y + 1) * stride + x + 1] = sq[y * stride + x + 1] + row_sq;
            }
        }
        Some(Self {
            img: ip,
            tpl: tp,
            iw,
            tw,
            th,
            max_x: iw - tw,
            max_y: ih - th,
            t_sum: t_sum as f64,
            t_var: t_sq as f64 - (t_sum as f64).powi(2) / (tw * th) as f64,
            sum,
            sq,
        })
    }

    fn positions(&self) -> usize {
        (self.max_x + 1) * (self.max_y + 1)
    }

    fn window(&self, t: &[u64], x: usize, y: usize) -> f64 {
        let s = self.iw + 1;
        let (x1, y1) = (x + self.tw, y + self.th);
        (t[y1 * s + x1] + t[y * s + x] - t[y * s + x1] - t[y1 * s + x]) as f64
    }

    fn score(&self, x: usize, y: usize) -> f32 {
        let n = (self.tw * self.th) as f64;
        let s = self.window(&self.sum, x, y);
        let var = self.window(&self.sq, x, y) - s * s / n;
        let denom = (var * self.t_var).sqrt();
        // 純色區塊沒有可比對的特徵
        if denom.is_nan() || denom < 1.0 {
            return 0.0;
        }
        let mut dot = 0u64;
        for (a, b) in self.img[y * self.iw + x..].chunks(self.iw).zip(self.tpl.chunks_exact(self.tw)) {
            // 一列最多 1280 × 255²，不會溢位；用 `sum` 的話，開發版的溢位檢查會讓這裡慢好幾倍
            let row = a[..self.tw].iter().zip(b).fold(0u32, |sum, (&p, &q)| sum.wrapping_add(p as u32 * q as u32));
            dot += row as u64;
        }
        ((dot as f64 - s * self.t_sum / n) / denom) as f32
    }

    fn best_in(
        &self,
        xs: std::ops::RangeInclusive<usize>,
        ys: std::ops::RangeInclusive<usize>,
    ) -> (f32, u32, u32) {
        ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
            .map(|(x, y)| (self.score(x, y), x as u32, y as u32))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .expect("範圍不為空")
    }
}

/// 比對一小段文字的寬度與間隔（影像座標）。一個字約 18 px。
const PART_W: u32 = 16;
const PART_STEP: usize = 4;
/// 變化遠小於整行文字的段落視為底色；數值是相對於整行變異數的比例。
const PART_FLAT: f64 = 0.1;

/// 兩行同尺寸的文字逐段比對，回傳最不像的一段有多像（1 是相同）。
///
/// 和 [`Frame::find_text`] 不同，文字以外可以有空白：兩邊都是底色算相同，只有一邊有字算不同。
pub fn worst_part(a: &GrayImage, b: &GrayImage) -> f32 {
    let (w, h) = a.dimensions();
    if (w, h) != b.dimensions() || w < PART_W {
        return 0.0;
    }
    // 從 x 起寬 w 的變異數與共變異數
    let stats = |x: u32, w: u32| {
        let (mut sa, mut sb, mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (x, y) in (0..h).flat_map(|y| (x..x + w).map(move |x| (x, y))) {
            let (p, q) = (a.get_pixel(x, y).0[0] as f64, b.get_pixel(x, y).0[0] as f64);
            (sa, sb, aa, bb, ab) = (sa + p, sb + q, aa + p * p, bb + q * q, ab + p * q);
        }
        let n = (w * h) as f64;
        (aa / n - (sa / n).powi(2), bb / n - (sb / n).powi(2), ab / n - sa * sb / n / n)
    };
    let (va, vb, _) = stats(0, w);
    if va < 1.0 || vb < 1.0 {
        return 0.0;
    }
    // 先把 b 的對比調成和 a 相同
    let (gain, flat) = ((va / vb).sqrt(), va * PART_FLAT);
    (0..=w - PART_W)
        .step_by(PART_STEP)
        .map(|x| {
            let (pa, pb, ab) = stats(x, PART_W);
            ((2.0 * ab * gain + flat) / (pa + pb * gain * gain + flat)) as f32
        })
        .fold(1.0, f32::min)
}

/// 二值化，用來去掉戰鬥場景背景只留下白色數字。
pub fn threshold(img: &GrayImage, level: u8) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        Luma([if img.get_pixel(x, y).0[0] > level { 255 } else { 0 }])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32) -> GrayImage {
        let mut s = 12345u32;
        GrayImage::from_fn(w, h, |_, _| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            Luma([(s >> 24) as u8])
        })
    }

    #[test]
    fn finds_exact_position_even_with_brightness_change() {
        let img = noise(120, 80);
        let mut tpl = imageops::crop_imm(&img, 37, 21, 20, 16).to_image();
        for p in tpl.pixels_mut() {
            p.0[0] = p.0[0] / 2 + 40;
        }
        let (score, x, y) = match_best(&img, &tpl).unwrap();
        assert!(score > 0.99, "{score}");
        assert_eq!((x, y), (37, 21));
    }

    /// 粗篩不能漏掉真正的位置，包含奇數位移、雜訊與亮度變化。
    #[test]
    fn coarse_search_agrees_with_exhaustive_search() {
        use crate::templates::{Server, Templates, Tpl};
        let t = Templates::load(Server::Jp);
        for k in [Tpl::Menu, Tpl::Repeat, Tpl::Retry, Tpl::Withdraw, Tpl::Result, Tpl::Battle, Tpl::Stamina] {
            let tpl = t.get(k);
            for (ox, oy) in [(10, 10), (31, 17), (44, 23), (57, 40)] {
                let mut img = noise(tpl.width() + 90, tpl.height() + 60);
                for (x, y, p) in tpl.enumerate_pixels() {
                    let q = img.get_pixel_mut(ox + x, oy + y);
                    q.0[0] = ((p.0[0] as u32 * 9 + q.0[0] as u32) / 10) as u8;
                }
                let m = Matcher::new(&img, tpl).unwrap();
                let full = m.best_in(0..=m.max_x, 0..=m.max_y);
                assert_eq!(match_best(&img, tpl).unwrap(), full, "{k:?} {ox},{oy}");
                assert_eq!((full.1, full.2), (ox, oy));
            }
        }
    }

    #[test]
    fn unrelated_and_flat_images_score_low() {
        let tpl = imageops::crop_imm(&noise(200, 200), 150, 150, 20, 16).to_image();
        assert!(match_best(&imageops::crop_imm(&noise(200, 200), 0, 0, 100, 100).to_image(), &tpl).unwrap().0 < 0.5);
        assert_eq!(match_best(&GrayImage::new(50, 50), &tpl).unwrap().0, 0.0);
        assert!(match_best(&GrayImage::new(5, 5), &tpl).is_none());
    }

    #[test]
    fn rejects_non_16_9_and_scales_points() {
        assert!(Frame::new(&RgbImage::new(1080, 1920)).is_err());
        let f = Frame::new(&RgbImage::new(1920, 1080)).unwrap();
        assert_eq!(f.to_device(pt(2560, 1440)), (1919, 1079));
        assert_eq!(f.to_device(pt(1280, 720)), (960, 540));
    }
}
