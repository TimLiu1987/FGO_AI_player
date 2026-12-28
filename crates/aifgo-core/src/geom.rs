/// 腳本座標（2560x1440）上的一點。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// 腳本座標（2560x1440）上的矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub const fn pt(x: i32, y: i32) -> Point {
    Point { x, y }
}

pub const fn rg(x: i32, y: i32, w: i32, h: i32) -> Region {
    Region { x, y, w, h }
}

impl Region {
    pub const fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }

    /// 以 `c` 為中心、寬高為兩倍半徑的矩形。
    pub const fn around(c: Point, rx: i32, ry: i32) -> Self {
        rg(c.x - rx, c.y - ry, rx * 2, ry * 2)
    }

    pub const fn pad(&self, d: i32) -> Self {
        rg(self.x - d, self.y - d, self.w + d * 2, self.h + d * 2)
    }

    pub const fn center(&self) -> Point {
        pt(self.x + self.w / 2, self.y + self.h / 2)
    }
}
