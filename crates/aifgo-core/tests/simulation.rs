//! 用假的遊戲畫面跑完整流程。畫面由內建樣板貼在雜訊背景上組成。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use aifgo_core::geom::{Point, Region};
use aifgo_core::templates::{Fruit, GoldApple, Templates, Tpl};
use aifgo_core::cards::Combo;
use aifgo_core::lesson::{Spoken, TurnCards, Watch, When};
use aifgo_core::profile::Outline;
use aifgo_core::record::record;
use aifgo_core::{locations as loc, *};
use image::{Rgb, RgbImage};

#[derive(Clone, Default)]
struct FakeClock(Arc<Mutex<Duration>>);

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
}

const SERVERS: [Server; 2] = [Server::Jp, Server::Tw];

#[derive(Debug, Clone, Copy, PartialEq)]
enum S {
    Menu,
    Support,
    Confirm,
    Party,
    Battle,
    /// 選目標視窗，背後的 Attack 仍看得到。
    Target,
    /// 角色狀態視窗。
    Status,
    Skill,
    Cards,
    Animation,
    Result,
    Repeat,
    Stamina,
    /// 金蘋果的確認視窗。
    AppleConfirm,
    /// 可以捲動的完整回復清單。
    FruitList,
    /// 有數量滑桿的確認視窗。
    FruitCount,
    /// 「AP已滿，無法使用…果實」，只有關閉鈕。
    ApFull,
    Withdraw,
    Unknown,
    /// 只有一個樣板的畫面，點了沒有反應。
    Show(Tpl, Region),
}

struct Game {
    state: S,
    /// 時間到後自動切換到的畫面。
    next: Option<(Duration, S)>,
    wave: usize,
    picked: usize,
    np_ready: bool,
    /// 各波指令卡與寶具卡上的人物；0 是不畫。
    faces: [([u32; 5], [u32; 3]); 3],
    ap_runs: u32,
    lose: bool,
    package: &'static str,
    taps: Vec<(S, Point)>,
    swipes: u32,
    refreshes: u32,
    /// 目標關卡要捲動幾次、目標助戰要更新幾次才會出現。
    quest_after: u32,
    support_after: u32,
    party_seed: u32,
    /// 持有的金蘋果，以及每顆能再打幾場。
    apples: u32,
    apple_runs: u32,
    /// 金蘋果那一列名稱的位置。
    apple_y: i32,
    /// 確認視窗看不到品名。
    odd_confirm: bool,
    /// 吃完後回到的畫面；`None` 為原本的畫面。
    after_apple: Option<S>,
    came_from: S,
    /// 體力不足時跳出的清單。
    low_ap: S,
    /// 各種果實的持有數與每次需要的數量，順序同 `Fruit::ALL`。
    owned: [u32; 4],
    needs: [u32; 4],
    /// 使用果實後直接回到最後一波，而且體力又歸零，省下前兩波的時間。
    short_runs: bool,
    /// 清單的捲動位置（0..=MAX_SCROLL）。
    scroll: i32,
    asking: Fruit,
    /// 數量視窗上寫的是另一種果實。
    wrong_name: bool,
    dim_ok: bool,
    cancel_stuck: bool,
    /// 金蘋果也出現有數量的視窗。
    gold_count: bool,
    /// 點了果實卻說 AP 已滿。
    ap_full: bool,
    drags: Vec<(Point, Point)>,
    ate: Vec<(Fruit, u32)>,
    /// 需要選目標的技能。
    targeted: Vec<usize>,
    /// 第幾次拍到戰鬥指令畫面時，冒出角色狀態視窗。
    status_at: Option<u32>,
    battle_shots: u32,
    /// 角色狀態視窗關不掉。
    status_stuck: bool,
}

impl Default for Game {
    fn default() -> Self {
        Self {
            state: S::Menu,
            next: None,
            wave: 0,
            picked: 0,
            np_ready: true,
            faces: Default::default(),
            ap_runs: 99,
            lose: false,
            package: Server::Jp.packages()[0],
            taps: vec![],
            swipes: 0,
            refreshes: 0,
            quest_after: 0,
            support_after: 0,
            party_seed: 900,
            apples: 9,
            apple_runs: 1,
            apple_y: 550,
            odd_confirm: false,
            after_apple: None,
            came_from: S::Menu,
            low_ap: S::Stamina,
            owned: [99; 4],
            needs: [1; 4],
            short_runs: false,
            scroll: 0,
            asking: Fruit::Copper,
            wrong_name: false,
            dim_ok: false,
            cancel_stuck: false,
            gold_count: false,
            ap_full: false,
            drags: vec![],
            ate: vec![],
            targeted: vec![1],
            status_at: None,
            battle_shots: 0,
            status_stuck: false,
        }
    }
}

const QUEST_ROW: Region = Region { x: 2380, y: 700, w: 64, h: 64 };
const SUPPORT_ROWS: [i32; 3] = [428, 828, 1228];

/// 每個種子產生固定且互不相似的圖樣，代表關卡名稱或頭像。
fn pattern(img: &mut RgbImage, r: Region, seed: u32) {
    let mut s = seed.wrapping_mul(2654435761) | 1;
    for y in (r.y / 2)..((r.y + r.h) / 2) {
        for x in (r.x / 2)..((r.x + r.w) / 2) {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            if y < 720 {
                img.put_pixel(x as u32, y as u32, Rgb([(s >> 24) as u8; 3]));
            }
        }
    }
}

#[derive(Clone)]
struct FakeDevice {
    game: Arc<Mutex<Game>>,
    clock: FakeClock,
    tpl: Arc<Templates>,
}

/// 角色狀態視窗的 ✕。
const STATUS_X: Point = Point { x: 2176, y: 126 };

/// 確認視窗「決定」的位置。
const APPLE_OK: (i32, i32) = (1590, 1080);

/// 金蘋果那一列的範圍；聖晶石與銀蘋果在它的上下。
fn apple_row(y: i32) -> Region {
    Region { x: 590, y: y - 25, w: 1380, h: 260 }
}

fn paste_at(img: &mut RgbImage, tpl: &image::GrayImage, (x0, y0): (i32, i32), light: f32) {
    for (x, y, p) in tpl.enumerate_pixels() {
        img.put_pixel(x0 as u32 / 2 + x, y0 as u32 / 2 + y, Rgb([(p.0[0] as f32 * light) as u8; 3]));
    }
}

/// 完整清單由上到下的名稱位置：聖晶石、黃金、白銀、青銅、赤銅。
const MAX_SCROLL: i32 = 537;
const LIST: Region = Region { x: 590, y: 207, w: 1380, h: 942 };
fn row_y(row: i32, scroll: i32) -> i32 {
    256 + 295 * row - scroll
}
fn list_row(f: Fruit) -> i32 {
    4 - f as i32
}
const COUNT_OK: Region = Region { x: 1420, y: 1106, w: 520, h: 120 };
const COUNT_CANCEL: Region = Region { x: 620, y: 1106, w: 520, h: 120 };

fn near(p: Point, q: Point) -> bool {
    (p.x - q.x).abs() <= 4 && (p.y - q.y).abs() <= 4
}

fn inside(p: Point, r: Region) -> bool {
    p.x >= r.x && p.x < r.x + r.w && p.y >= r.y && p.y < r.y + r.h
}

/// 每張畫面共用的雜訊背景，不必每次重做。
static NOISE: LazyLock<RgbImage> = LazyLock::new(|| {
    let mut seed = 7u32;
    RgbImage::from_fn(1280, 720, |_, _| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        Rgb([60 + (seed >> 26) as u8; 3])
    })
});
/// 金蘋果的辨識圖，順序是日版、台版。
static APPLES: LazyLock<[GoldApple; 2]> = LazyLock::new(|| SERVERS.map(|s| GoldApple::load(s).unwrap()));
/// 數字 9 只有日版的素材。
static JP_NINE: LazyLock<image::GrayImage> =
    LazyLock::new(|| Templates::load(Server::Jp).recovery.unwrap().digits()[8].1.clone());

impl FakeDevice {
    fn advance(&self, g: &mut Game) {
        if let Some((at, s)) = g.next {
            if self.clock.now() >= at {
                g.state = s;
                g.next = None;
            }
        }
    }

    fn paste(&self, img: &mut RgbImage, t: Tpl, r: Region) {
        let tpl = self.tpl.get(t);
        let x0 = r.x / 2 + (r.w / 2 - tpl.width() as i32) / 2;
        let y0 = r.y / 2 + (r.h / 2 - tpl.height() as i32) / 2;
        for (x, y, p) in tpl.enumerate_pixels() {
            img.put_pixel((x0 + x as i32) as u32, (y0 + y as i32) as u32, Rgb([p.0[0]; 3]));
        }
    }
}

impl Device for FakeDevice {
    fn screenshot(&mut self) -> Result<RgbImage, DeviceError> {
        let mut g = self.game.lock().unwrap();
        self.advance(&mut g);
        if g.state == S::Battle {
            if g.status_at == Some(g.battle_shots) {
                g.state = S::Status;
            }
            g.battle_shots += 1;
        }
        let mut img = NOISE.clone();
        let apple = &APPLES[(g.package != Server::Jp.packages()[0]) as usize];
        match g.state {
            S::Menu => {
                self.paste(&mut img, Tpl::Menu, loc::MENU);
                self.paste(&mut img, Tpl::QuestInfo, QUEST_ROW);
                let seed = if g.swipes >= g.quest_after { 100 } else { 200 + g.swipes };
                pattern(&mut img, loc::quest_title(QUEST_ROW), seed);
            }
            S::Support | S::Confirm => {
                self.paste(&mut img, Tpl::SupportScreen, loc::SUPPORT);
                for (i, y) in SUPPORT_ROWS.into_iter().enumerate() {
                    let b = Region { x: 2170, y, w: 176, h: 84 };
                    self.paste(&mut img, Tpl::SupportRow, b);
                    // 第二列是目標；禮裝不同的同一位從者放在第一列當陷阱
                    let ready = g.refreshes >= g.support_after;
                    let servant = if i < 2 && ready { 300 } else { 310 + g.refreshes * 10 + i as u32 };
                    let ce = if i == 1 && ready { 400 } else { 410 + g.refreshes * 10 + i as u32 };
                    pattern(&mut img, loc::support_servant(b), servant);
                    pattern(&mut img, loc::support_ce(b), ce);
                }
                if g.state == S::Confirm {
                    self.paste(&mut img, Tpl::Confirm, loc::CONFIRM);
                }
            }
            S::Status => {
                let [_, tab, effects, close] = self.tpl.dialogs.as_ref().unwrap().images();
                paste_at(&mut img, tab, (496, 112), 1.0);
                paste_at(&mut img, effects, (1024, 112), 1.0);
                paste_at(&mut img, close, (2140, 90), 1.0);
            }
            S::Battle | S::Target => {
                self.paste(&mut img, Tpl::Battle, loc::BATTLE);
                self.paste(&mut img, Tpl::BattleMenu, loc::BATTLE_MENU);
                // 波數：第 N 波畫 N 條白線
                let r = loc::stage_count(loc::BATTLE_MENU.center().x);
                for i in 0..=g.wave as i32 {
                    for y in 0..18 {
                        let x = r.x / 2 + 2 + i * 5;
                        img.put_pixel(x as u32, (r.y / 2 + 4 + y) as u32, Rgb([255; 3]));
                        img.put_pixel((x + 1) as u32, (r.y / 2 + 4 + y) as u32, Rgb([255; 3]));
                    }
                }
                if g.state == S::Target {
                    paste_at(&mut img, self.tpl.dialogs.as_ref().unwrap().images()[0], (968, 356), 1.0);
                }
            }
            S::Cards => {
                for (i, t) in [Tpl::Quick, Tpl::Arts, Tpl::Buster, Tpl::Arts, Tpl::Buster].into_iter().enumerate() {
                    self.paste(&mut img, t, loc::card_type(i));
                }
                self.paste(&mut img, Tpl::Weak, loc::card_affinity(0));
                let (cards, nps) = g.faces[g.wave.min(2)];
                let cards = cards.into_iter().enumerate().map(|(i, who)| (loc::card_face(i), who));
                for (r, who) in cards.chain(nps.into_iter().enumerate().map(|(i, who)| (loc::np_face(i), who))) {
                    if who > 0 {
                        pattern(&mut img, r, who);
                    }
                }
            }
            S::Result => self.paste(&mut img, Tpl::Result, loc::RESULT),
            S::Repeat => self.paste(&mut img, Tpl::Repeat, loc::REPEAT),
            S::Stamina => {
                self.paste(&mut img, Tpl::Stamina, loc::STAMINA);
                let light = if g.apples > 0 { 1.0 } else { 0.45 };
                paste_at(&mut img, apple.images()[0], (912, g.apple_y), light);
            }
            S::AppleConfirm => {
                // 背後的關卡列表仍然露出 MENU
                self.paste(&mut img, Tpl::Menu, loc::MENU);
                self.paste(&mut img, Tpl::Confirm, loc::CONFIRM);
                let [_, text, ok] = apple.images();
                if !g.odd_confirm {
                    paste_at(&mut img, text, (836, 396), 1.0);
                }
                paste_at(&mut img, ok, APPLE_OK, 1.0);
            }
            S::FruitList => {
                let r = self.tpl.recovery.as_ref().unwrap();
                let before = img.clone();
                if g.scroll < 60 {
                    paste_at(&mut img, self.tpl.get(Tpl::Stamina), (640, 236 - g.scroll / 2 * 2), 1.0);
                }
                for f in Fruit::ALL {
                    let y = row_y(list_row(f), g.scroll);
                    if (100..1300).contains(&y) {
                        paste_at(&mut img, r.name(f), (912, y), if g.owned[f as usize] > 0 { 1.0 } else { 0.45 });
                    }
                }
                // 清單以外看不到
                for (x, y, p) in img.enumerate_pixels_mut() {
                    if !(LIST.y / 2..(LIST.y + LIST.h) / 2).contains(&(y as i32)) {
                        *p = *before.get_pixel(x, y);
                    }
                }
                paste_at(&mut img, r.images()[0], (904, 72), 1.0);
            }
            S::FruitCount => {
                let r = self.tpl.recovery.as_ref().unwrap();
                let [_, title, label, unit, cancel, ok] = r.images();
                let shown = if g.wrong_name { Fruit::Blue } else { g.asking };
                self.paste(&mut img, Tpl::Confirm, loc::CONFIRM);
                paste_at(&mut img, title, (956, 104), 1.0);
                paste_at(&mut img, r.name(shown), (912, 242), 1.0);
                let digits = g.needs[g.asking as usize].to_string();
                // 每多一位數，整行往兩邊各移半個字
                let wide = 20 * (digits.len() as i32 - 1);
                let end = 1066 + label.width() as i32 * 2;
                paste_at(&mut img, label, (1066 - wide, 708), 1.0);
                for (i, d) in digits.bytes().enumerate() {
                    let at = (end + 4 - wide + 40 * i as i32, 710);
                    // 0 沒有素材，不會用到
                    let t = r.digits().iter().find(|t| t.0 == (d - b'0') as u32).map_or(&*JP_NINE, |t| &t.1);
                    paste_at(&mut img, t, at, 1.0);
                }
                paste_at(&mut img, unit, (end + 44 + wide, 708), 1.0);
                paste_at(&mut img, cancel, (688, 1128), 1.0);
                paste_at(&mut img, ok, (1590, 1118), if g.dim_ok { 0.45 } else { 1.0 });
            }
            S::ApFull => {
                self.paste(&mut img, Tpl::Menu, loc::MENU);
                self.paste(&mut img, Tpl::Confirm, loc::CONFIRM);
                self.paste(&mut img, Tpl::Close, loc::OUT_OF_PODS);
            }
            S::Show(t, r) => self.paste(&mut img, t, r),
            S::Withdraw => self.paste(&mut img, Tpl::Withdraw, loc::WITHDRAW),
            S::Party => {
                self.paste(&mut img, Tpl::Party, loc::PARTY);
                for i in 0..6 {
                    pattern(&mut img, loc::party_member(i), g.party_seed + i as u32);
                }
            }
            S::Skill | S::Animation | S::Unknown => {}
        }
        Ok(img)
    }

    fn tap(&mut self, x: u32, y: u32) -> Result<(), DeviceError> {
        let p = Point { x: x as i32 * 2, y: y as i32 * 2 };
        let mut g = self.game.lock().unwrap();
        self.advance(&mut g);
        let s = g.state;
        g.taps.push((s, p));
        let after = |d: u64| self.clock.now() + Duration::from_millis(d);
        match s {
            S::Menu if near(p, loc::MENU_FIRST_QUEST) || loc::quest_row(QUEST_ROW).contains(p) => {
                g.came_from = s;
                g.state = if g.ap_runs == 0 { g.low_ap } else { S::Support };
            }
            S::Repeat if inside(p, loc::REPEAT) => {
                g.came_from = s;
                g.state = if g.ap_runs == 0 { g.low_ap } else { S::Support };
            }
            S::Stamina if g.apples > 0 && inside(p, apple_row(g.apple_y)) => {
                g.state = S::Animation;
                g.next = Some((after(600), S::AppleConfirm));
            }
            S::AppleConfirm if inside(p, Region { x: APPLE_OK.0, y: APPLE_OK.1, w: 180, h: 90 }) => {
                g.apples -= 1;
                g.ate.push((Fruit::Gold, 1));
                g.ap_runs += g.apple_runs;
                g.state = S::Animation;
                g.next = Some((after(2000), g.after_apple.unwrap_or(g.came_from)));
            }
            S::FruitList => {
                let hit = Fruit::ALL.into_iter().find(|&f| {
                    let y = row_y(list_row(f), g.scroll);
                    inside(p, LIST) && inside(p, Region { x: 590, y: y - 60, w: 1380, h: 260 })
                });
                if let Some(f) = hit.filter(|&f| g.owned[f as usize] > 0) {
                    g.asking = f;
                    g.state = S::Animation;
                    let simple = f == Fruit::Gold && !g.gold_count;
                    let to = if simple { S::AppleConfirm } else { S::FruitCount };
                    g.next = Some((after(600), if g.ap_full { S::ApFull } else { to }));
                }
            }
            S::FruitCount if inside(p, COUNT_OK) => {
                let f = g.asking;
                let n = g.needs[f as usize];
                g.owned[f as usize] -= n;
                g.ate.push((f, n));
                g.state = S::Animation;
                if g.short_runs {
                    g.wave = 2;
                    g.next = Some((after(2000), S::Battle));
                } else {
                    g.ap_runs += 1;
                    g.next = Some((after(2000), g.after_apple.unwrap_or(g.came_from)));
                }
            }
            S::FruitCount if inside(p, COUNT_CANCEL) && !g.cancel_stuck => {
                g.state = S::Animation;
                g.next = Some((after(400), S::FruitList));
            }
            S::Support if inside(p, loc::SUPPORT_CLASSES) => {}
            S::Support if near(p, loc::SUPPORT_REFRESH) => g.state = S::Confirm,
            S::Confirm if near(p, loc::CONFIRM_YES) => {
                g.refreshes += 1;
                g.state = S::Support;
            }
            S::Support => {
                g.wave = 0;
                // 只有從關卡列表進來才會經過隊伍確認；出發時才扣體力
                if g.came_from != S::Repeat {
                    g.state = S::Party;
                } else {
                    g.ap_runs -= 1;
                    g.state = S::Animation;
                    g.next = Some((after(6000), S::Battle));
                }
            }
            S::Party if near(p, loc::START_QUEST) => {
                g.ap_runs -= 1;
                g.state = S::Animation;
                g.next = Some((after(8000), S::Battle));
            }
            S::Battle if near(p, loc::ATTACK) => {
                g.state = S::Cards;
                g.picked = 0;
            }
            S::Battle if (0..9).any(|i| near(p, loc::servant_skill(i))) => {
                if g.targeted.iter().any(|&i| near(p, loc::servant_skill(i))) {
                    g.next = Some((after(600), S::Target));
                } else {
                    g.state = S::Skill;
                    g.next = Some((after(2500), S::Battle));
                }
            }
            // 沒有選目標視窗時，那個位置是從者頭像
            S::Battle if (0..3).any(|i| near(p, loc::skill_target(i))) => g.state = S::Status,
            S::Target if (0..3).any(|i| near(p, loc::skill_target(i))) => {
                g.state = S::Skill;
                g.next = Some((after(2500), S::Battle));
            }
            S::Target if near(p, loc::TARGET_CLOSE) => g.state = S::Battle,
            S::Status if near(p, STATUS_X) && !g.status_stuck => g.state = S::Battle,
            S::Cards => {
                let is_np = (0..3).any(|i| near(p, loc::np(i)));
                let is_card = (0..5).any(|i| near(p, loc::card(i)));
                if is_card || (is_np && g.np_ready) {
                    g.picked += 1;
                }
                if g.picked == 3 {
                    g.state = S::Animation;
                    g.wave += 1;
                    let to = match (g.lose, g.wave) {
                        (true, _) => S::Withdraw,
                        (_, 3) => S::Result,
                        _ => S::Battle,
                    };
                    g.next = Some((after(10_000), to));
                }
            }
            S::Result if near(p, loc::RESULT_NEXT) => g.state = S::Repeat,
            _ => {}
        }
        Ok(())
    }

    fn swipe(&mut self, from: (u32, u32), to: (u32, u32), _: u32) -> Result<(), DeviceError> {
        let mut g = self.game.lock().unwrap();
        g.swipes += 1;
        if g.state == S::FruitList {
            let [a, b] = [from, to].map(|p| Point { x: p.0 as i32 * 2, y: p.1 as i32 * 2 });
            g.drags.push((a, b));
            g.scroll = (g.scroll + a.y - b.y).clamp(0, MAX_SCROLL);
        }
        Ok(())
    }

    fn foreground_package(&mut self) -> Result<Option<String>, DeviceError> {
        Ok(Some(self.game.lock().unwrap().package.into()))
    }

    fn check_control(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
}

struct Outcome {
    reason: StopReason,
    runs: u32,
    taps: Vec<(S, Point)>,
    logs: Vec<String>,
    swipes: u32,
    refreshes: u32,
    drags: Vec<(Point, Point)>,
    ate: Vec<(Fruit, u32)>,
    ap_runs: u32,
}

fn play(setup: impl FnOnce(&mut Game), cfg: RunConfig) -> Outcome {
    play_with(setup, cfg, None)
}

fn play_with(setup: impl FnOnce(&mut Game), cfg: RunConfig, profile: Option<Profile>) -> Outcome {
    play_with_ai(setup, cfg, profile, None)
}

fn play_with_ai(
    setup: impl FnOnce(&mut Game),
    cfg: RunConfig,
    profile: Option<Profile>,
    ai: Option<FakeAi>,
) -> Outcome {
    // 示範中的技能 b 要選目標；沒有示範的腳本都不選
    let targeted = if profile.is_some() { vec![1] } else { vec![] };
    let mut game = Game { package: cfg.server.packages()[0], targeted, ..Default::default() };
    setup(&mut game);
    let game = Arc::new(Mutex::new(game));
    let clock = FakeClock::default();
    let dev = FakeDevice { game: game.clone(), clock: clock.clone(), tpl: Arc::new(Templates::load(cfg.server)) };
    let logs = Arc::new(Mutex::new(vec![]));
    let sink = logs.clone();
    let mut r = Runner::new(
        Box::new(dev),
        Box::new(clock),
        cfg,
        profile,
        Arc::new(AtomicBool::new(false)),
        Box::new(move |e| {
            if let Event::Log(m) | Event::Warn(m) = e {
                sink.lock().unwrap().push(m);
            }
        }),
    )
    .unwrap()
    .with_ai(ai.map(|a| Box::new(a) as Box<dyn Ai>));
    let (reason, runs) = r.run();
    drop(r);
    let logs = logs.lock().unwrap().clone();
    let g = game.lock().unwrap();
    let (taps, drags, ate) = (g.taps.clone(), g.drags.clone(), g.ate.clone());
    Outcome { reason, runs, taps, logs, swipes: g.swipes, refreshes: g.refreshes, drags, ate, ap_runs: g.ap_runs }
}

fn cfg() -> RunConfig {
    RunConfig { support: SupportMode::First, script: "ab,#,c4,#,56".into(), ..Default::default() }
}

fn taps_in(o: &Outcome, s: S) -> Vec<Point> {
    o.taps.iter().filter(|t| t.0 == s).map(|t| t.1).collect()
}

#[test]
fn farms_until_run_limit_on_both_servers() {
    for server in [Server::Jp, Server::Tw] {
        let o = play(|_| {}, RunConfig { max_runs: 2, server, ..cfg() });
        assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 2), "{:?}", o.logs);
        // 技能依波次各放一次：每場 3 個
        let skills = taps_in(&o, S::Battle)
            .into_iter()
            .filter(|p| (0..9).any(|i| near(*p, loc::servant_skill(i))))
            .count();
        assert_eq!(skills, 6);
        let nps = taps_in(&o, S::Cards).into_iter().filter(|p| (0..3).any(|i| near(*p, loc::np(i)))).count();
        assert_eq!(nps, 6);
        // 達到上限後不可再按連續出擊
        assert_eq!(taps_in(&o, S::Repeat).len(), 1);
    }
}

#[test]
fn stops_without_tapping_when_out_of_ap() {
    let o = play(|g| g.ap_runs = 1, RunConfig { max_runs: 5, ..cfg() });
    assert_eq!((o.reason.clone(), o.runs), (StopReason::ApEmpty, 1));
    assert!(taps_in(&o, S::Stamina).is_empty());
}

/// 兩個伺服器各跑一次，結果要相同；回傳日版的。
fn on_both(run: impl Fn(Server) -> Outcome) -> Outcome {
    let [jp, tw] = SERVERS.map(run);
    // 認不得的數量不同，所以 `OutOfSync` 只比對種類
    let why = |o: &Outcome| match &o.reason {
        StopReason::OutOfSync(_) => "OutOfSync".into(),
        r => format!("{r:?}"),
    };
    let screens = |o: &Outcome| o.taps.iter().map(|t| t.0).collect::<Vec<_>>();
    assert_eq!((why(&jp), jp.runs, &jp.ate), (why(&tw), tw.runs, &tw.ate), "{:?}", tw.logs);
    assert_eq!((screens(&jp), jp.drags.len()), (screens(&tw), tw.drags.len()));
    jp
}

/// 會用蘋果的設定，並檢查體力畫面上只點過金蘋果那一列。
fn play_with_apples(gold_apples: u32, max_runs: u32, setup: impl Fn(&mut Game)) -> (Outcome, usize) {
    let o = on_both(|server| play_with_apples_on(server, gold_apples, max_runs, &setup).0);
    let used = taps_in(&o, S::AppleConfirm).len();
    (o, used)
}

fn play_with_apples_on(server: Server, gold_apples: u32, max_runs: u32, setup: impl Fn(&mut Game)) -> (Outcome, usize) {
    let mut y = 0;
    let o = play(
        |g| {
            g.ap_runs = 1;
            setup(g);
            y = g.apple_y;
        },
        RunConfig { server, gold_apples: gold_apples.into(), max_runs, ..cfg() },
    );
    assert!(taps_in(&o, S::Stamina).iter().all(|&p| inside(p, apple_row(y))), "{:?}", o.taps);
    let ok = Region { x: APPLE_OK.0, y: APPLE_OK.1, w: 180, h: 90 };
    let used = taps_in(&o, S::AppleConfirm);
    assert!(used.iter().all(|&p| inside(p, ok)), "{used:?}");
    let used = used.len();
    assert_eq!(o.logs.iter().filter(|l| l.starts_with("使用金蘋果（")).count(), used);
    assert_eq!(o.logs.contains(&format!("共使用 {used} 顆金蘋果")), used > 0, "{:?}", o.logs);
    (o, used)
}

#[test]
fn eats_apples_up_to_the_limit() {
    // 每顆蘋果一場：本來的 1 場加上 3 顆
    let (o, used) = play_with_apples(3, 9, |g| g.apple_y = 700);
    assert!(matches!(&o.reason, StopReason::NoApple(m) if m.contains("3 顆")), "{:?}", o.logs);
    assert_eq!((o.runs, used), (4, 3), "{:?}", o.logs);
    assert!(o.logs.contains(&"使用金蘋果（第 3 顆，最多 3 顆）".to_string()));
    // 場數先到：不多吃
    let (o, used) = play_with_apples(3, 2, |_| {});
    assert_eq!((o.reason, o.runs, used), (StopReason::RunLimit, 2, 1));
}

#[test]
fn continues_from_either_entrance_after_an_apple() {
    // 從關卡列表進入；吃完可能回到原本的畫面，也可能直接到助戰
    for after in [None, Some(S::Support)] {
        let (o, used) = play_with_apples(2, 2, |g| (g.ap_runs, g.after_apple) = (0, after));
        assert_eq!((o.reason, o.runs, used), (StopReason::RunLimit, 2, 2), "{:?}", o.logs);
        let (o, used) = play_with_apples(1, 2, |g| g.after_apple = after);
        assert_eq!((o.reason, o.runs, used), (StopReason::RunLimit, 2, 1), "{:?}", o.logs);
    }
}

#[test]
fn does_not_eat_when_unsure() {
    let none = |o: &Outcome| taps_in(o, S::Stamina).is_empty();
    // 預設不使用
    let (o, used) = play_with_apples(0, 5, |_| {});
    assert!(o.reason == StopReason::ApEmpty && used == 0 && none(&o));
    // 用完時整列變暗
    let (o, used) = play_with_apples(3, 5, |g| g.apples = 1);
    assert!(matches!(&o.reason, StopReason::NoApple(m) if m.contains("用完")), "{:?}", o.logs);
    assert_eq!((o.runs, used, taps_in(&o, S::Stamina).len()), (2, 1, 1));
    // 確認視窗認不出來
    let (o, used) = play_with_apples(3, 5, |g| g.odd_confirm = true);
    assert!(matches!(o.reason, StopReason::OutOfSync(_)), "{:?}", o.logs);
    assert_eq!((o.runs, used, taps_in(&o, S::Stamina).len()), (1, 0, 1));
    // 吃完馬上又不足
    let (o, used) = play_with_apples(3, 5, |g| g.apple_runs = 0);
    assert!(matches!(&o.reason, StopReason::NoApple(m) if m.contains("還沒進入戰鬥")), "{:?}", o.logs);
    assert_eq!((o.runs, used), (1, 1));
    // 決定之後視窗沒有關閉：不再按
    let (o, used) = play_with_apples(3, 5, |g| g.after_apple = Some(S::AppleConfirm));
    assert!(matches!(o.reason, StopReason::OutOfSync(_)) && used == 1, "{:?}", o.logs);
    // 試跑
    let eat = |server| RunConfig { server, gold_apples: FruitLimit::Count(3), ..cfg() };
    let o = on_both(|server| play(|g| g.ap_runs = 0, RunConfig { dry_run: true, ..eat(server) }));
    assert!(matches!(&o.reason, StopReason::NoApple(m) if m.contains("試跑")) && none(&o), "{:?}", o.logs);
}

#[test]
fn never_presses_a_confirm_dialog_it_did_not_open() {
    let eat = |server| RunConfig { server, gold_apples: FruitLimit::Count(3), ..cfg() };
    let o = on_both(|server| play(|g| g.state = S::AppleConfirm, eat(server)));
    assert!(matches!(o.reason, StopReason::Stuck(_)) && o.taps.is_empty() && o.swipes == 0, "{:?}", o.logs);
}

/// 吃果實途中遇到「AP已滿」：只有關閉鈕，不可以按。
#[test]
fn stops_when_ap_is_already_full() {
    for f in Fruit::ALL {
        let mut limits = [0; 4];
        limits[f as usize] = 1;
        let o = play_with_fruits(limits, 3, |g| (g.ap_runs, g.ap_full) = (0, true));
        assert!(matches!(o.reason, StopReason::OutOfSync(_)) && o.ate.is_empty(), "{:?}", o.logs);
        assert!(taps_in(&o, S::ApFull).is_empty() && taps_in(&o, S::FruitList).len() == 1, "{:?}", o.taps);
    }
    // 一開始就停在這個視窗
    let o = play_with_fruits([9; 4], 3, |g| g.state = S::ApFull);
    assert!(o.reason == StopReason::QuestClosed && o.taps.is_empty() && o.ate.is_empty(), "{:?}", o.logs);
}

/// 用完整清單跑，並檢查從頭到尾沒有碰到不該碰的地方。上限順序同 `Fruit::ALL`。
fn play_with_fruits<L: Into<FruitLimit>>(limits: [L; 4], max_runs: u32, setup: impl Fn(&mut Game)) -> Outcome {
    let limits = limits.map(Into::into);
    on_both(|server| play_with_fruits_on(server, limits, max_runs, &setup))
}

fn play_with_fruits_on(server: Server, limits: [FruitLimit; 4], max_runs: u32, setup: impl Fn(&mut Game)) -> Outcome {
    let [copper_apples, blue_apples, silver_apples, gold_apples] = limits;
    let o = play(
        |g| {
            (g.ap_runs, g.low_ap) = (1, S::FruitList);
            setup(g);
        },
        RunConfig { server, copper_apples, blue_apples, silver_apples, gold_apples, max_runs, ..cfg() },
    );
    // 只點名稱：不會碰到清單外的「閉じる」「苗木交換」，也不會碰到捲軸
    let names = Region { x: 900, y: LIST.y + 40, w: 300, h: LIST.h - 200 };
    assert!(taps_in(&o, S::FruitList).iter().all(|&p| inside(p, names)), "{:?}", o.taps);
    // 數量視窗只按決定或取消，不碰滑桿與 −＋
    assert!(taps_in(&o, S::FruitCount).iter().all(|&p| inside(p, COUNT_OK) || inside(p, COUNT_CANCEL)), "{:?}", o.taps);
    // 在清單內拖曳，而且距離夠長，不會變成點擊
    assert!(o.drags.iter().all(|&(a, b)| inside(a, LIST) && inside(b, LIST) && (a.y - b.y).abs() >= 300));
    for f in Fruit::ALL {
        let used: u32 = o.ate.iter().filter(|a| a.0 == f).map(|a| a.1).sum();
        match limits[f as usize] {
            FruitLimit::Count(max) => assert!(used <= max, "{f:?} {:?}", o.ate),
            FruitLimit::Unlimited => {}
        }
        let total = o.logs.iter().find(|l| l.starts_with("共使用")).cloned().unwrap_or_default();
        assert_eq!(total.contains(&format!("{used} 顆{}", f.name())), used > 0, "{total}");
    }
    o
}

use Fruit::{Blue, Copper, Gold, Silver};

fn no_apple(o: &Outcome) -> &str {
    match &o.reason {
        StopReason::NoApple(m) => m,
        r => panic!("{r:?} {:?}", o.logs),
    }
}

#[test]
fn eats_the_smallest_fruit_first() {
    let o = play_with_fruits([1; 4], 9, |g| g.ap_runs = 0);
    assert_eq!(o.ate, [(Copper, 1), (Blue, 1), (Silver, 1), (Gold, 1)], "{:?}", o.logs);
    assert_eq!(o.runs, 4);
    assert!(Fruit::ALL.iter().all(|f| no_apple(&o).contains(f.name())), "{:?}", o.reason);
    // 清單停在任何位置都找得到。取消鈕沒反應，所以每種只走到確認視窗，不必打完一場
    for scroll in [0, 200, 400, MAX_SCROLL] {
        for f in Fruit::ALL {
            let mut limits = [0; 4];
            limits[f as usize] = 1;
            let o = play_with_fruits(limits, 1, |g| {
                (g.ap_runs, g.scroll, g.gold_count, g.cancel_stuck) = (0, scroll, true, true);
                g.needs[f as usize] = 3;
            });
            assert!(o.ate.is_empty() && taps_in(&o, S::FruitCount).len() == 1, "{scroll} {f:?} {:?}", o.logs);
        }
    }
    // 沒勾選的不用
    let o = play_with_fruits([0, 0, 2, 0], 3, |_| {});
    assert_eq!((o.reason, o.ate), (StopReason::RunLimit, vec![(Silver, 1), (Silver, 1)]));
    let o = play_with_fruits([0; 4], 3, |_| {});
    assert!(o.reason == StopReason::ApEmpty && o.drags.is_empty() && taps_in(&o, S::FruitList).is_empty());
}

#[test]
fn limits_count_fruits_not_uses() {
    let three = |g: &mut Game| g.needs = [3, 1, 1, 1];
    let o = play_with_fruits([5, 0, 1, 0], 9, three);
    assert_eq!((o.runs, &o.ate[..]), (3, &[(Copper, 3), (Silver, 1)][..]), "{:?}", o.logs);
    assert!(o.logs.contains(&"使用銅蘋果（第 1–3 顆，最多 5 顆）".to_string()));
    assert!(no_apple(&o).contains("需要 3 顆銅蘋果，超過剩餘的上限 2 顆"), "{:?}", o.reason);
    // 沒有別種可換：取消後停止
    let o = play_with_fruits([5, 0, 0, 0], 9, three);
    assert_eq!((o.runs, &o.ate[..]), (2, &[(Copper, 3)][..]));
    assert!(no_apple(&o).contains("超過剩餘的上限"));
    assert!(inside(*taps_in(&o, S::FruitCount).last().unwrap(), COUNT_CANCEL));
    // 剛好用完上限
    let o = play_with_fruits([6, 0, 0, 0], 3, three);
    assert_eq!((o.reason, o.ate), (StopReason::RunLimit, vec![(Copper, 3), (Copper, 3)]));
}

const ANY: FruitLimit = FruitLimit::Unlimited;

#[test]
fn unlimited_goes_past_99_until_the_fruit_or_runs_are_used_up() {
    let many = |g: &mut Game| (g.ap_runs, g.short_runs, g.owned, g.needs) = (0, true, [104, 99, 1, 99], [8, 1, 1, 1]);
    let few = FruitLimit::Count;
    // 銅蘋果 8 顆一次，用完 104 顆後換銀蘋果；沒勾選的藍、金蘋果不用
    let o = play_with_fruits([ANY, few(0), ANY, few(0)], 99, many);
    assert_eq!(o.ate, [vec![(Copper, 8); 13], vec![(Silver, 1)]].concat(), "{:?}", o.logs);
    assert_eq!(o.runs, 14);
    assert_eq!(no_apple(&o), "銅蘋果已經用完；銀蘋果已經用完");
    assert!(has_log(&o, "使用銅蘋果（第 97–104 顆，不限）") && has_log(&o, "使用銀蘋果（第 1 顆，不限）"));
    assert!(o.logs.contains(&"共使用 104 顆銅蘋果、1 顆銀蘋果".to_string()), "{:?}", o.logs);

    // 刷滿場數就停
    let o = play_with_fruits([ANY; 4], 2, many);
    assert_eq!((o.reason, o.runs, o.ate), (StopReason::RunLimit, 2, vec![(Copper, 8); 2]));

    // 有上限的先用到上限，再換不限的；反過來也一樣
    let o = play_with_fruits([few(8), ANY, few(0), few(0)], 3, many);
    assert_eq!((o.reason, o.ate), (StopReason::RunLimit, vec![(Copper, 8), (Blue, 1), (Blue, 1)]));
    let o = play_with_fruits([few(0), ANY, few(1), few(0)], 9, |g| {
        many(g);
        g.owned[1] = 2;
    });
    assert_eq!(o.ate, [(Blue, 1), (Blue, 1), (Silver, 1)]);
    assert_eq!(no_apple(&o), "藍蘋果已經用完；已使用設定的 1 顆銀蘋果");
}

#[test]
fn unlimited_keeps_every_other_check() {
    // 吃完還沒進入戰鬥又不足
    let o = play_with_fruits([ANY; 4], 9, |g| (g.ap_runs, g.after_apple) = (0, Some(S::FruitList)));
    assert_eq!(o.ate.len(), 1, "{:?}", o.logs);
    // 數量讀不出來、名稱不對、決定是暗的
    let odd: [fn(&mut Game); 3] = [
        |g| (g.ap_runs, g.needs[0]) = (0, 12),
        |g| (g.ap_runs, g.wrong_name) = (0, true),
        |g| (g.ap_runs, g.dim_ok) = (0, true),
    ];
    for setup in odd {
        let o = play_with_fruits([ANY; 4], 2, setup);
        assert!(matches!(&o.reason, StopReason::OutOfSync(_)) && o.ate.is_empty(), "{:?}", o.logs);
    }
    // 試跑不使用
    let all = RunConfig { copper_apples: ANY, blue_apples: ANY, silver_apples: ANY, gold_apples: ANY, ..cfg() };
    let o = on_both(|server| {
        play(|g| (g.ap_runs, g.low_ap) = (0, S::FruitList), RunConfig { server, dry_run: true, ..all.clone() })
    });
    assert!(matches!(o.reason, StopReason::NoApple(_)) && o.ate.is_empty());
}

#[test]
fn skips_fruits_that_ran_out() {
    let o = play_with_fruits([9; 4], 1, |g| (g.ap_runs, g.owned) = (0, [0, 0, 5, 5]));
    assert_eq!(o.ate, [(Silver, 1)], "{:?}", o.logs);
    let o = play_with_fruits([9, 9, 0, 0], 1, |g| (g.ap_runs, g.owned) = (0, [0, 0, 5, 5]));
    assert_eq!(no_apple(&o), "銅蘋果已經用完；藍蘋果已經用完");
    assert!(o.ate.is_empty());
}

#[test]
fn does_not_eat_an_unreadable_amount() {
    for n in [12, 13, 31, 11] {
        let o = play_with_fruits([99; 4], 1, |g| (g.ap_runs, g.needs[0]) = (0, n));
        assert!(matches!(&o.reason, StopReason::OutOfSync(m) if m.contains("讀不出")), "{n} {:?}", o.logs);
        assert!(o.ate.is_empty());
        assert!(taps_in(&o, S::FruitCount).iter().all(|&p| inside(p, COUNT_CANCEL)));
    }
    for n in [2, 4, 5, 6, 7, 8] {
        assert_eq!(play_with_fruits([99; 4], 1, |g| (g.ap_runs, g.needs[0]) = (0, n)).ate, [(Copper, n)]);
    }
    // 台版沒有 9 的素材
    let nine = |server| play_with_fruits_on(server, [FruitLimit::Count(99); 4], 1, |g| (g.ap_runs, g.needs[0]) = (0, 9));
    assert_eq!(nine(Server::Jp).ate, [(Copper, 9)]);
    let o = nine(Server::Tw);
    assert!(matches!(&o.reason, StopReason::OutOfSync(m) if m.contains("1–8 顆")) && o.ate.is_empty(), "{:?}", o.logs);
    assert!(taps_in(&o, S::FruitCount).iter().all(|&p| inside(p, COUNT_CANCEL)));
}

#[test]
fn does_not_eat_from_an_unexpected_dialog() {
    let odd: [fn(&mut Game); 2] = [|g| (g.ap_runs, g.wrong_name) = (0, true), |g| (g.ap_runs, g.dim_ok) = (0, true)];
    for setup in odd {
        let o = play_with_fruits([9; 4], 2, setup);
        assert!(matches!(&o.reason, StopReason::OutOfSync(_)) && o.ate.is_empty(), "{:?}", o.logs);
        assert!(taps_in(&o, S::FruitCount).is_empty());
    }
    // 取消後沒有回到清單
    let o = play_with_fruits([2, 9, 9, 9], 2, |g| (g.ap_runs, g.needs[0], g.cancel_stuck) = (0, 3, true));
    assert!(matches!(&o.reason, StopReason::OutOfSync(_)) && o.ate.is_empty(), "{:?}", o.logs);
    assert_eq!(taps_in(&o, S::FruitCount).len(), 1);
    // 不是自己打開的數量視窗
    let o = play_with_fruits([9; 4], 2, |g| g.state = S::FruitCount);
    assert!(matches!(o.reason, StopReason::Stuck(_)) && o.taps.is_empty(), "{:?}", o.logs);
    // 決定之後視窗沒有關閉
    let o = play_with_fruits([9; 4], 2, |g| (g.ap_runs, g.after_apple) = (0, Some(S::FruitCount)));
    assert!(matches!(o.reason, StopReason::OutOfSync(_)) && o.ate.len() == 1, "{:?}", o.logs);
    // 吃完馬上又不足：不會換另一種繼續吃
    let o = play_with_fruits([9; 4], 9, |g| (g.ap_runs, g.after_apple) = (0, Some(S::FruitList)));
    assert!(o.ate.len() == 1, "{:?}", o.logs);
}

#[test]
fn gold_apple_may_use_either_dialog() {
    let o = play_with_fruits([0, 0, 0, 2], 3, |g| g.gold_count = true);
    assert_eq!((o.reason, o.ate), (StopReason::RunLimit, vec![(Gold, 1), (Gold, 1)]));
    let o = play_with_fruits([0, 0, 0, 2], 3, |_| {});
    assert_eq!((o.reason, o.ate), (StopReason::RunLimit, vec![(Gold, 1), (Gold, 1)]));
}

#[test]
fn dry_run_never_eats() {
    let few = FruitLimit::Count(9);
    let o = on_both(|server| play(
        |g| (g.ap_runs, g.low_ap) = (0, S::FruitList),
        RunConfig { server, copper_apples: few, blue_apples: few, silver_apples: few, gold_apples: few, dry_run: true, ..cfg() },
    ));
    assert!(no_apple(&o).contains("試跑") && taps_in(&o, S::FruitList).is_empty() && o.drags.is_empty());
}

#[test]
fn stops_without_tapping_when_defeated() {
    let o = play(|g| g.lose = true, cfg());
    assert_eq!((o.reason.clone(), o.runs), (StopReason::Defeated, 0));
    assert!(taps_in(&o, S::Withdraw).is_empty());
}

#[test]
fn never_taps_unknown_screen_and_times_out() {
    let o = play(|g| g.state = S::Unknown, cfg());
    assert!(matches!(o.reason, StopReason::Stuck(_)));
    assert!(o.taps.is_empty());
}

#[test]
fn refuses_to_run_when_fgo_is_not_in_front() {
    let o = play(|g| g.package = "com.android.vending", cfg());
    assert!(matches!(o.reason, StopReason::WrongApp(_)));
    assert!(o.taps.is_empty());
}

#[test]
fn falls_back_to_cards_when_np_not_ready() {
    let o = play(|g| g.np_ready = false, cfg());
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
}

#[test]
fn prefers_effective_card_first() {
    let o = play(|_| {}, RunConfig { script: String::new(), ..cfg() });
    let first = taps_in(&o, S::Cards)[0];
    assert!(near(first, loc::card(0)), "克制的 Quick 應該最先出：{first:?}");
}

#[test]
fn cancel_stops_before_any_tap() {
    let game = Arc::new(Mutex::new(Game::default()));
    let clock = FakeClock::default();
    let cancel = Arc::new(AtomicBool::new(false));
    cancel.store(true, Ordering::Relaxed);
    let dev = FakeDevice { game: game.clone(), clock: clock.clone(), tpl: Arc::new(Templates::load(Server::Jp)) };
    let mut r = Runner::new(Box::new(dev), Box::new(clock), cfg(), None, cancel, Box::new(|_| {})).unwrap();
    assert_eq!(r.run().0, StopReason::Cancelled);
    assert!(game.lock().unwrap().taps.is_empty());
}

// ---- 示範與重播 ----

/// 虛擬玩家：看到指定畫面後，隔一段反應時間點下一個位置。
struct Player {
    dev: FakeDevice,
    plan: std::collections::VecDeque<(S, Point)>,
    ready_at: Duration,
    seen: S,
}

impl TouchSource for Player {
    fn poll(&mut self) -> Result<Vec<Touch>, DeviceError> {
        let now = self.dev.clock.now();
        let state = {
            let mut g = self.dev.game.lock().unwrap();
            self.dev.advance(&mut g);
            g.state
        };
        if state != self.seen {
            self.seen = state;
            self.ready_at = now + Duration::from_millis(500);
        }
        // 測試卡住時立刻失敗，不要等到錄製逾時
        assert!(now < self.ready_at + Duration::from_secs(60), "示範停在 {state:?}，剩下 {:?}", self.plan);
        let Some(&(want, p)) = self.plan.front() else { return Ok(vec![]) };
        if state != want || now < self.ready_at {
            return Ok(vec![]);
        }
        self.plan.pop_front();
        self.ready_at = now + Duration::from_millis(500);
        self.dev.tap(p.x as u32 / 2, p.y as u32 / 2)?;
        Ok(vec![Touch { at: now, held: Duration::from_millis(80), from: p, to: p }])
    }
}

/// 截圖也會花時間。
struct SlowDevice(FakeDevice);

impl Device for SlowDevice {
    fn screenshot(&mut self) -> Result<RgbImage, DeviceError> {
        let img = self.0.screenshot();
        self.0.clock.sleep(Duration::from_millis(230));
        img
    }
    fn tap(&mut self, _: u32, _: u32) -> Result<(), DeviceError> {
        panic!("錄製示範時不可以點擊遊戲")
    }
    fn swipe(&mut self, _: (u32, u32), _: (u32, u32), _: u32) -> Result<(), DeviceError> {
        panic!("錄製示範時不可以滑動遊戲")
    }
    fn foreground_package(&mut self) -> Result<Option<String>, DeviceError> {
        self.0.foreground_package()
    }
    fn check_control(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
}

/// 依序回覆固定內容，並記下收到的文字與圖片大小。
#[derive(Clone, Default)]
struct FakeAi {
    replies: Arc<Mutex<Vec<Result<String, String>>>>,
    asked: Arc<Mutex<Vec<(String, usize)>>>,
}

impl FakeAi {
    fn new(replies: &[Result<&str, &str>]) -> Self {
        let r = replies.iter().rev().map(|r| r.map(String::from).map_err(String::from)).collect();
        Self { replies: Arc::new(Mutex::new(r)), ..Default::default() }
    }
}

impl Ai for FakeAi {
    fn ask(&mut self, a: &ai::Ask) -> Result<String, String> {
        self.asked.lock().unwrap().push((a.text.into(), a.image.map_or(0, |i| i.len())));
        self.replies.lock().unwrap().pop().expect("AI 被多問了一次")
    }
}

fn demonstrate(plan: Vec<(S, Point)>, setup: impl FnOnce(&mut Game)) -> Result<record::Demo, StopReason> {
    let mut game = Game::default();
    setup(&mut game);
    let clock = FakeClock::default();
    let dev = FakeDevice {
        game: Arc::new(Mutex::new(game)),
        clock: clock.clone(),
        tpl: Arc::new(Templates::load(Server::Jp)),
    };
    let mut player = Player { dev: dev.clone(), plan: plan.into(), ready_at: Duration::from_millis(600), seen: S::Unknown };
    record(&mut SlowDevice(dev), &mut player, &clock, Server::Jp, None, &AtomicBool::new(false), &mut |e| {
        if let Event::Log(e) | Event::Warn(e) = e {
            println!("{e}");
        }
    })
}

fn full_demo() -> Vec<(S, Point)> {
    use S::*;
    let p = |x, y| Point { x, y };
    vec![
        (Menu, p(1700, QUEST_ROW.y - 60)),
        (Support, p(1200, SUPPORT_ROWS[1] + 100)),
        (Party, loc::START_QUEST),
        // 第一波：技能 a、b 對 2 號，接寶具
        (Battle, loc::servant_skill(0)),
        (Battle, loc::servant_skill(1)),
        (Target, loc::skill_target(1)),
        (Battle, loc::ATTACK),
        (Cards, loc::np(0)),
        (Cards, loc::card(2)),
        (Cards, loc::card(4)),
        // 第二波：先一張卡再放寶具
        (Battle, loc::servant_skill(5)),
        (Battle, loc::ATTACK),
        (Cards, loc::card(2)),
        (Cards, loc::np(1)),
        (Cards, loc::card(4)),
        // 第三波：只出卡
        (Battle, loc::ATTACK),
        (Cards, loc::card(4)),
        (Cards, loc::card(2)),
        (Cards, loc::card(1)),
    ]
}

fn demo_cfg(p: &Profile) -> RunConfig {
    RunConfig {
        support: SupportMode::Demo,
        script: p.script.clone(),
        color_order: p.color_order.clone(),
        ..Default::default()
    }
}

/// 助戰的從者與禮裝都要和示範相同。
fn same_support(p: Profile) -> Profile {
    Profile { same_servant: true, same_craft_essence: true, ..p }
}

#[test]
fn any_support_will_do_by_default() {
    let mut p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    assert_eq!((p.same_servant, p.same_craft_essence, p.same_party), (false, false, true));
    p.support.as_mut().unwrap().class_tab = Some((300, 250));
    // 示範的那位一直沒有出現
    let o = play_with(|g| g.support_after = 999, demo_cfg(&p), Some(p));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert_eq!((o.swipes, o.refreshes), (0, 0));
    let picked = taps_in(&o, S::Support);
    assert_eq!(picked[0], Point { x: 300, y: 250 }, "先切到示範時的職階");
    assert!((SUPPORT_ROWS[0]..SUPPORT_ROWS[1]).contains(&picked[1].y) && picked.len() == 2, "{picked:?}");
    assert!(o.logs.iter().any(|l| l.contains("列表第一位")) && !o.logs.iter().any(|l| l.contains("相同")), "{:?}", o.logs);
}

#[test]
fn learns_a_demo_and_replays_it() {
    let demo = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap();
    let p = same_support(demo.profile);
    assert_eq!(p.script, "ab24,#,fn15,#,0");
    assert_eq!(demo.warnings, Vec::<String>::new());
    assert!(p.quest.is_some() && p.support.is_some() && p.party.len() == 6);

    // 換到關卡不在畫面上、助戰要更新兩次才出現的情況
    let o = play_with(
        |g| {
            g.quest_after = 3;
            g.support_after = 2;
        },
        RunConfig { max_runs: 2, ..demo_cfg(&p) },
        Some(p),
    );
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 2), "{:?}", o.logs);
    let picked: Vec<_> = taps_in(&o, S::Support).into_iter().filter(|q| q.y > 340).collect();
    assert_eq!(picked.len(), 2);
    assert!(picked.iter().all(|q| (SUPPORT_ROWS[1]..SUPPORT_ROWS[2]).contains(&q.y)), "選錯助戰：{picked:?}");
    let skills = |i| taps_in(&o, S::Battle).into_iter().filter(|q| near(*q, loc::servant_skill(i))).count();
    assert_eq!([skills(0), skills(1), skills(5), skills(2)], [2, 2, 2, 0]);
}

#[test]
fn repeated_taps_in_a_demo_are_skipped_but_kept_in_the_outline() {
    let mut plan = full_demo();
    // 第一波：技能 a 多點兩下，動畫中就先點了一次技能 b
    plan.insert(4, (S::Battle, loc::servant_skill(0)));
    plan.insert(5, (S::Battle, loc::servant_skill(0)));
    plan.insert(6, (S::Skill, loc::servant_skill(1)));
    let demo = demonstrate(plan, |_| {}).map_err(|e| e.message()).unwrap();
    let mut p = demo.profile;
    assert_eq!(p.script, "ab24,#,fn15,#,0");
    assert_eq!(p.lesson.skipped.len(), 3);
    assert!(demo.warnings.iter().any(|w| w.contains("重複點")), "{:?}", demo.warnings);
    p.lesson.skipped.clear();
    assert_eq!(p.lesson.script().to_string(), "aaabb24,#,fn15,#,0");
}

#[test]
fn replay_stops_before_start_when_party_differs() {
    let p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    let o = play_with(|g| g.party_seed = 700, demo_cfg(&p), Some(p));
    assert_eq!(o.reason, StopReason::WrongParty(vec![0, 1, 2, 3, 4, 5]));
    assert!(taps_in(&o, S::Party).is_empty());
}

#[test]
fn replay_never_picks_another_support_or_quest() {
    let p = same_support(demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile);
    let o = play_with(|g| g.support_after = 999, demo_cfg(&p), Some(p.clone()));
    assert_eq!(o.reason, StopReason::SupportNotFound, "{:?}", o.logs);
    assert!(taps_in(&o, S::Support).iter().all(|q| q.y < 340));
    let o = play_with(|g| g.quest_after = 9999, demo_cfg(&p), Some(p));
    assert_eq!(o.reason, StopReason::QuestNotFound);
    assert!(o.taps.is_empty());
}

#[test]
fn dry_run_stops_at_party_screen() {
    let p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    let o = play_with(|_| {}, RunConfig { dry_run: true, ..demo_cfg(&p) }, Some(p));
    assert_eq!(o.reason, StopReason::DryRun);
    assert!(taps_in(&o, S::Party).is_empty());
}

/// 從 `start` 開始試跑，兩個伺服器都要完全沒有出發、沒有扣體力也沒有吃果實。
fn dry_run_from(start: S, support: SupportMode, setup: impl Fn(&mut Game)) -> Outcome {
    on_both(|server| {
        let few = FruitLimit::Count(3);
        let cfg = RunConfig {
            server,
            support,
            dry_run: true,
            skip_story: true,
            max_runs: 3,
            copper_apples: few,
            blue_apples: few,
            silver_apples: few,
            gold_apples: few,
            ..cfg()
        };
        let before = std::cell::Cell::new(0);
        let o = play(
            |g| {
                g.state = start;
                setup(g);
                before.set(g.ap_runs);
            },
            cfg,
        );
        assert!(o.ate.is_empty() && o.ap_runs == before.get(), "{start:?} {server:?}：{:?}", o.logs);
        assert!(taps_in(&o, S::Repeat).is_empty(), "{:?}", o.taps);
        assert!(!o.taps.iter().any(|t| t.0 == S::Party && near(t.1, loc::START_QUEST)), "{:?}", o.taps);
        assert!(o.reason.expected() || matches!(o.reason, StopReason::NoApple(_)), "{:?}", o.logs);
        o
    })
}

#[test]
fn dry_run_never_departs_from_any_screen() {
    use Screen as At;
    let show = |t, r| S::Show(t, r);
    for (start, want) in [
        (S::Repeat, At::Repeat),
        (S::Support, At::Support),
        (S::Battle, At::Battle),
        (S::Target, At::SelectTarget),
        (S::Status, At::ServantStatus),
        (S::Result, At::Result),
        (show(Tpl::Bond, loc::BOND), At::Bond),
        (show(Tpl::MasterExp, loc::MASTER_EXP), At::Result),
        (show(Tpl::MatRewards, loc::MAT_REWARDS), At::Drops),
        (show(Tpl::QuestReward, loc::QUEST_REWARD), At::QuestReward),
        (show(Tpl::FriendRequest, loc::FRIEND_REQUEST), At::FriendRequest),
        (show(Tpl::StorySkip, loc::STORY_SKIP), At::StorySkip),
        (show(Tpl::Retry, loc::RETRY), At::Retry),
    ] {
        // 助戰畫面之後可能直接進入戰鬥
        let o = dry_run_from(start, SupportMode::First, |g| g.came_from = S::Repeat);
        assert_eq!(o.reason, StopReason::DryRunStart(want), "{:?}", o.logs);
        assert!(o.taps.is_empty() && o.swipes == 0, "{start:?}：{:?}", o.taps);
        assert!(o.logs.last().unwrap().contains("試跑要從關卡列表開始"), "{:?}", o.logs);
    }
}

#[test]
fn dry_run_from_the_quest_list_still_reaches_the_party_screen() {
    for (start, taps) in [(S::Menu, vec![S::Menu, S::Support]), (S::Party, vec![])] {
        let o = dry_run_from(start, SupportMode::First, |_| {});
        assert_eq!(o.reason, StopReason::DryRun, "{:?}", o.logs);
        assert_eq!(o.taps.iter().map(|t| t.0).collect::<Vec<_>>(), taps);
    }
    // 體力不足
    let o = dry_run_from(S::Menu, SupportMode::First, |g| (g.ap_runs, g.low_ap) = (0, S::FruitList));
    assert!(matches!(o.reason, StopReason::NoApple(_)) && o.taps.len() == 1, "{:?}", o.logs);
    // 剛看到關卡列表，「連續出擊」視窗就跳出來
    let o = dry_run_from(S::Menu, SupportMode::First, |g| g.next = Some((Duration::from_millis(300), S::Repeat)));
    assert!(o.reason == StopReason::DryRunStart(Screen::Repeat) && o.taps.is_empty(), "{:?}", o.logs);
}

#[test]
fn demo_must_start_from_the_quest_list_and_win() {
    let err = |setup: fn(&mut Game), plan| match demonstrate(plan, setup) {
        Err(e) => e.message(),
        Ok(_) => panic!("示範應該失敗"),
    };
    assert!(err(|g| g.state = S::Battle, vec![]).contains("關卡列表"));
    assert!(err(|g| g.lose = true, full_demo()).contains("敗北"));
}

#[test]
fn typed_notes_become_rules_that_change_the_replay() {
    let mut p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    // 剛錄完沒有說明，不必確認
    assert!(p.lesson.spoken.is_empty() && !p.needs_review());

    let step = p.lesson.steps.iter().position(|s| s.text.starts_with("從者 1 技能 2")).unwrap();
    let typed = |at: f32, text: &str| Spoken { start: at, end: at, text: text.into(), edited: true };
    p.edit(Outline {
        spoken: vec![typed(0.2, "禮裝不重要"), typed(p.lesson.steps[step].at + 0.1, "剛剛那個按錯了")],
        skipped: p.lesson.skipped.clone(),
        cards: p.lesson.cards.clone(),
        same_servant: p.same_servant,
        same_craft_essence: p.same_craft_essence,
        same_party: p.same_party,
        watch: p.watch.clone(),
        confirmed: false,
    })
    .unwrap();
    let text = p.lesson.timeline();
    assert_eq!(p.lesson.spoken.len(), 2, "{text}");
    assert!(text.contains("禮裝不重要") && text.contains("從者 1 技能 2，目標 2"), "{text}");

    // 還沒確認規則就不能刷
    let o = play_with(|_| {}, demo_cfg(&p), Some(p.clone()));
    assert!(matches!(o.reason, StopReason::Config(_)) && o.taps.is_empty());

    let reply = format!(
        r#"{{"summary":"","skip_steps":[{{"step":{step},"said":1}}],"same_servant":true,"same_craft_essence":false,"same_party":true,"watch":[],"unclear":[]}}"#
    );
    let mut ai = FakeAi::new(&[Ok(&reply)]);
    let rules = p.lesson.interpret(&mut ai).unwrap();
    p.apply(&rules);
    assert_eq!(p.script, "a4,#,fn15,#,0");

    let o = play_with(|_| {}, demo_cfg(&p), Some(p));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    // 禮裝不限，所以同從者的第一列就符合
    assert!(taps_in(&o, S::Support)[0].y < SUPPORT_ROWS[1]);
    assert!(!taps_in(&o, S::Battle).iter().any(|q| near(*q, loc::servant_skill(1))));
}

fn watched(when: When) -> Profile {
    let mut p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    p.watch = vec![Watch { wave: 3, turn: 1, when, instruction: "寶具沒滿就再開一次技能".into(), said: Some(0) }];
    p
}

/// 第 1、2 波湊三張 Buster，第 3 波湊不到就三色。
fn with_combos(p: Profile) -> Profile {
    let set = |wave, combo: &str| TurnCards { wave, turn: 0, combo: Combo::try_from(combo.to_string()).unwrap(), np_servant: false };
    let mut p = p;
    p.lesson.cards = vec![set(0, "BBB"), set(1, "BBB"), set(2, "BBB>BAQ")];
    p.script = p.lesson.script().to_string();
    p
}

/// 選卡階段點到的東西：`c0`–`c4` 指令卡、`n0`–`n2` 寶具。
fn card_taps(o: &Outcome) -> Vec<String> {
    let name = |q: Point| {
        let card = (0..5).find(|&i| near(q, loc::card(i))).map(|i| format!("c{i}"));
        card.or_else(|| (0..3).find(|&i| near(q, loc::np(i))).map(|i| format!("n{i}")))
    };
    taps_in(o, S::Cards).into_iter().filter_map(name).collect()
}

#[test]
fn replay_picks_cards_for_the_combo() {
    // 手牌固定是 克制的 Quick、Arts、Buster、Arts、Buster
    let p = with_combos(demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile);
    assert_eq!(p.script, "ab24[BBB],#,fn15[BBB],#,0[BBB>BAQ]");
    let o = play_with(|_| {}, demo_cfg(&p), Some(p.clone()));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert_eq!(card_taps(&o), ["n0", "c2", "c4", "c2", "n1", "c4", "c2", "c1", "c0"]);
    let logged = |s: &str| o.logs.iter().filter(|l| l.as_str() == s).count();
    assert_eq!((logged("湊三張 Buster"), logged("湊三色")), (2, 1), "{:?}", o.logs);

    // 寶具按不動時，用剩下的卡依原本順序補
    let o = play_with(|g| g.np_ready = false, demo_cfg(&p), Some(p));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert_eq!(card_taps(&o)[..4], ["n0", "c2", "c4", "c0"]);
}

/// 三波的寶具 1、2、3 都是不同的從者，第二波起換了人。
const FACES: [([u32; 5], [u32; 3]); 3] =
    [([2, 1, 3, 1, 3], [1, 2, 3]), ([2, 1, 3, 4, 4], [1, 4, 3]), ([5, 5, 1, 4, 1], [1, 4, 5])];

fn with_np_servant(p: Profile) -> Profile {
    let mut p = with_combos(p);
    p.lesson.cards.iter_mut().for_each(|c| c.np_servant = true);
    p.script = p.lesson.script().to_string();
    p
}

#[test]
fn replay_prefers_cards_of_the_np_servant() {
    let p = with_np_servant(demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile);
    assert_eq!(p.script, "ab24[BBB][S],#,fn15[BBB][S],#,0[BBB>BAQ][S]");
    let o = play_with(|g| g.faces = FACES, demo_cfg(&p), Some(p.clone()));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    // 第三波沒有寶具，照原本的組合
    assert_eq!(card_taps(&o), ["n0", "c1", "c3", "c4", "n1", "c3", "c2", "c1", "c0"]);
    assert!(has_log(&o, "和寶具 1 同一位從者的卡：第 2、4 張") && has_log(&o, "和寶具 2 同一位從者的卡：第 4、5 張"));

    // 寶具卡上是別人：照原本的方式選卡，不停止
    let o = play_with(|g| g.faces = FACES.map(|(cards, _)| (cards, [9; 3])), demo_cfg(&p), Some(p));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert_eq!(card_taps(&o), ["n0", "c2", "c4", "c2", "n1", "c4", "c2", "c1", "c0"]);
    assert_eq!(o.logs.iter().filter(|l| l.contains("認不出和寶具")).count(), 2, "{:?}", o.logs);
}

#[test]
fn ai_change_keeps_the_np_servant_preference() {
    let p = with_np_servant(watched(When::BeforeAttack));
    let ai = FakeAi::new(&[Ok(r#"{"reason":"r","decision":"change","turn":"g6"}"#)]);
    let o = play_with_ai(|g| g.faces = FACES, demo_cfg(&p), Some(p), Some(ai.clone()));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert!(ai.asked.lock().unwrap()[0].0.contains("0[BBB>BAQ][S]"));
    assert_eq!(card_taps(&o)[6..], ["n2", "c0", "c1"]);
}

#[test]
fn ai_change_keeps_the_card_combo() {
    let play = |turn: &str| {
        let p = with_combos(watched(When::BeforeAttack));
        let reply = format!(r#"{{"reason":"r","decision":"change","turn":"{turn}"}}"#);
        let ai = FakeAi::new(&[Ok(&reply)]);
        let o = play_with_ai(|_| {}, demo_cfg(&p), Some(p), Some(ai.clone()));
        assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
        assert!(ai.asked.lock().unwrap()[0].0.contains("0[BBB>BAQ]"));
        card_taps(&o)[6..].to_vec()
    };
    assert_eq!(play("g6"), ["n2", "c2", "c4"]);
    assert_eq!(play("g6[AAA]"), ["n2", "c1", "c3"]);
}

#[test]
fn ai_adjusts_only_the_watched_turn() {
    let p = watched(When::BeforeAttack);
    let ai = FakeAi::new(&[Ok(r#"{"reason":"NP 80%","decision":"change","turn":"g6"}"#)]);
    let o = play_with_ai(|_| {}, demo_cfg(&p), Some(p), Some(ai.clone()));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert!(taps_in(&o, S::Battle).iter().any(|q| near(*q, loc::servant_skill(6))));
    assert!(taps_in(&o, S::Cards).iter().any(|q| near(*q, loc::np(2))));
    let asked = ai.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].0.contains("寶具沒滿") && asked[0].1 > 1000);
}

#[test]
fn stops_in_battle_when_ai_says_stop_or_fails() {
    let p = watched(When::BeforeSkills);
    let run = |ai| play_with_ai(|_| {}, demo_cfg(&p), Some(p.clone()), ai);
    let stop = run(Some(FakeAi::new(&[Ok(r#"{"reason":"殘血","decision":"stop","turn":""}"#)])));
    assert_eq!(stop.reason, StopReason::Watch("殘血".into()));
    let fail = run(Some(FakeAi::new(&[Err("斷線")])));
    assert_eq!(fail.reason, StopReason::Ai("斷線".into()));
    // 第三波沒有任何操作：最後一次點擊是第二波選卡
    assert!([stop, fail].iter().all(|o| o.taps.last().unwrap().0 == S::Cards));
    let missing = run(None);
    assert!(matches!(missing.reason, StopReason::Config(_)) && missing.taps.is_empty());
}

/// 等待回覆時被按下停止。
struct StoppedAi(Arc<AtomicBool>);

impl Ai for StoppedAi {
    fn ask(&mut self, _: &ai::Ask) -> Result<String, String> {
        self.0.store(true, Ordering::Relaxed);
        Err("中斷".into())
    }
}

#[test]
fn stopping_while_the_ai_thinks_is_not_an_error() {
    let p = watched(When::BeforeSkills);
    let clock = FakeClock::default();
    let game = Arc::new(Mutex::new(Game::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    let dev = FakeDevice { game, clock: clock.clone(), tpl: Arc::new(Templates::load(Server::Jp)) };
    let r = Runner::new(Box::new(dev), Box::new(clock), demo_cfg(&p), Some(p), cancel.clone(), Box::new(|_| {}));
    assert_eq!(r.unwrap().with_ai(Some(Box::new(StoppedAi(cancel)))).run().0, StopReason::Cancelled);
}

// ---- 選目標視窗與角色狀態視窗，兩個伺服器都要支援 ----

fn skill_taps(o: &Outcome, i: usize) -> usize {
    taps_in(o, S::Battle).into_iter().filter(|q| near(*q, loc::servant_skill(i))).count()
}

fn has_log(o: &Outcome, s: &str) -> bool {
    o.logs.iter().any(|l| l.contains(s))
}

fn on_portrait(o: &Outcome) -> bool {
    taps_in(o, S::Battle).iter().any(|q| (0..3).any(|i| near(*q, loc::skill_target(i))))
}

#[test]
fn unneeded_targets_are_skipped() {
    for server in SERVERS {
        // 只有 b 會出現選目標視窗；a、c 的目標是多餘的
        let o = play(|g| g.targeted = vec![1], RunConfig { script: "a3b2,#,c14,#,56".into(), server, ..cfg() });
        assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
        assert!(!on_portrait(&o) && taps_in(&o, S::Status).is_empty() && taps_in(&o, S::Skill).iter().all(|p| near(*p, loc::CLOSE_EXTRA)));
        assert_eq!(o.logs.iter().filter(|l| l.contains("略過目標")).count(), 2, "{:?}", o.logs);
        assert_eq!([0, 1, 2].map(|i| skill_taps(&o, i)), [1; 3]);
        let chosen = taps_in(&o, S::Target);
        assert!(chosen.len() == 1 && near(chosen[0], loc::skill_target(1)), "{chosen:?}");
    }
}

#[test]
fn stops_when_the_script_lacks_a_needed_target() {
    for server in SERVERS {
        let o = play(|g| g.targeted = vec![1], RunConfig { server, ..cfg() });
        assert!(matches!(&o.reason, StopReason::Config(m) if m.contains("從者 1 技能 2") && m.contains("補上目標")), "{:?}", o.logs);
        assert!(taps_in(&o, S::Target).is_empty() && !on_portrait(&o));
    }
}

#[test]
fn never_touches_a_target_dialog_it_did_not_open() {
    for server in SERVERS {
        let o = play(|g| g.state = S::Target, RunConfig { server, ..cfg() });
        assert!(matches!(&o.reason, StopReason::Stuck(m) if m.contains("選擇技能目標")), "{:?}", o.logs);
        assert!(o.taps.is_empty());
    }
}

/// 任何一次拍到戰鬥指令畫面時都可能冒出狀態視窗，包含回合開始、技能後與攻擊前。
#[test]
fn closes_the_status_window_and_carries_on() {
    for server in SERVERS {
        // 從倒數第二波開始，兩個回合都有技能
        let run = |at| {
            let cfg = RunConfig { script: "ab4,#,c5".into(), server, ..cfg() };
            play(|g| (g.state, g.wave, g.status_at) = (S::Battle, 1, at), cfg)
        };
        let normal = run(None);
        let battle = |o: &Outcome| -> Vec<Point> {
            taps_in(o, S::Battle).into_iter().filter(|p| !near(*p, loc::CLOSE_EXTRA)).collect()
        };
        let mut seen = 0;
        for at in 0.. {
            let o = run(Some(at));
            assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{at}: {:?}", o.logs);
            assert_eq!((battle(&o), taps_in(&o, S::Cards)), (battle(&normal), taps_in(&normal, S::Cards)), "{at}");
            let closed = taps_in(&o, S::Status);
            if closed.is_empty() {
                break;
            }
            assert!(closed.len() == 1 && near(closed[0], STATUS_X), "{at}: {closed:?}");
            assert!(has_log(&o, "關閉角色狀態視窗"));
            seen += 1;
        }
        // 兩個回合的開始與攻擊前，加上三個技能的施放前後
        assert_eq!(seen, 10);
    }
}

#[test]
fn stops_when_the_status_window_stays_open() {
    for server in SERVERS {
        let o = play(|g| (g.status_at, g.status_stuck) = (Some(4), true), RunConfig { server, ..cfg() });
        assert!(matches!(&o.reason, StopReason::Stuck(m) if m.contains("角色狀態視窗")), "{:?}", o.logs);
        let tried = taps_in(&o, S::Status);
        assert!(tried.len() == 3 && tried.iter().all(|p| near(*p, STATUS_X)), "{tried:?}");
    }
}

/// 依序給 `Learner` 看畫面；每一格是「這張畫面，以及看著它時的點擊」，最後補上攻擊與出卡。兩個伺服器要學到相同的腳本。
fn learned(seen: &[(S, &[Point])]) -> String {
    let [jp, tw] = SERVERS.map(|s| learned_on(s, seen));
    assert_eq!(jp, tw);
    jp
}

fn learned_on(server: Server, seen: &[(S, &[Point])]) -> String {
    let game = Arc::new(Mutex::new(Game::default()));
    let mut dev = FakeDevice { game: game.clone(), clock: FakeClock::default(), tpl: Arc::new(Templates::load(server)) };
    let mut l = learn::Learner::new(server);
    let mut before = vec![];
    let cards = [loc::card(0), loc::card(1), loc::card(2)];
    let all = [&[(S::Party, &[] as &[Point])], seen, &[(S::Battle, &[loc::ATTACK]), (S::Cards, &cards), (S::Animation, &[])]];
    for &(state, taps) in all.concat().iter() {
        game.lock().unwrap().state = state;
        let frame = vision::Frame::new(&dev.screenshot().unwrap()).unwrap();
        l.step(before, frame).map_err(|e| e.message()).unwrap();
        before = taps.iter().map(|&p| (0.0, p)).collect();
    }
    l.finish().0.script
}

#[test]
fn a_target_is_learned_only_from_the_dialog() {
    use S::*;
    let (a, b) = (loc::servant_skill(0), loc::servant_skill(1));
    let t = loc::skill_target;
    // 動畫中亂點
    assert_eq!(learned(&[(Battle, &[a]), (Skill, &[]), (Skill, &[t(2)]), (Skill, &[t(1)])]), "a");
    // 看到視窗才算，之後的亂點不改變目標
    assert_eq!(learned(&[(Battle, &[b]), (Battle, &[]), (Target, &[t(1)]), (Skill, &[t(2)])]), "b2");
    // 手快：還沒拍到視窗就點了
    assert_eq!(learned(&[(Battle, &[b, t(1)]), (Skill, &[])]), "b2");
    assert_eq!(learned(&[(Battle, &[b]), (Skill, &[t(1)]), (Skill, &[])]), "b2");
    // 未確認的點擊之後又在視窗上點了一次
    assert_eq!(learned(&[(Battle, &[b, t(0)]), (Target, &[t(2)]), (Skill, &[])]), "b3");
    // 取消選目標；視窗上其他位置的點擊不算
    assert_eq!(learned(&[(Battle, &[b]), (Target, &[loc::TARGET_CLOSE])]), "0");
    assert_eq!(learned(&[(Battle, &[b]), (Target, &[a, loc::ATTACK, loc::enemy(0)]), (Target, &[t(0)])]), "b1");
}

#[test]
fn taps_on_the_status_window_are_not_learned() {
    use S::*;
    let a = loc::servant_skill(0);
    let all = [loc::servant_skill(3), loc::enemy(1), loc::skill_target(0), loc::ATTACK];
    // 切換分頁時可能有一瞬間認不出來
    assert_eq!(learned(&[(Battle, &[a]), (Status, &all), (Unknown, &all), (Status, &[STATUS_X])]), "a");
    // 點 ✕ 之後馬上放技能
    assert_eq!(learned(&[(Battle, &[]), (Status, &[STATUS_X, a]), (Skill, &[])]), "a");
}

#[test]
fn a_messy_demo_replays_cleanly() {
    let mut plan = full_demo();
    // 技能 a 的動畫中亂點，再點開頭像看狀態；技能 b 先取消一次
    plan.splice(4..4, [
        (S::Skill, loc::CLOSE_EXTRA),
        (S::Skill, loc::skill_target(2)),
        (S::Battle, loc::skill_target(0)),
        (S::Status, loc::servant_skill(4)),
        (S::Status, STATUS_X),
        (S::Battle, loc::servant_skill(1)),
        (S::Target, loc::TARGET_CLOSE),
    ]);
    let p = demonstrate(plan, |_| {}).map_err(|e| e.message()).unwrap().profile;
    assert_eq!(p.script, "ab24,#,fn15,#,0");
    let o = play_with(|_| {}, demo_cfg(&p), Some(p));
    assert_eq!((o.reason.clone(), o.runs), (StopReason::RunLimit, 1), "{:?}", o.logs);
    assert!(!has_log(&o, "略過目標") && !has_log(&o, "角色狀態"), "{:?}", o.logs);
}
