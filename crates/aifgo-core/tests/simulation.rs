//! 用假的遊戲畫面跑完整流程。畫面由內建樣板貼在雜訊背景上組成。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aifgo_core::geom::{Point, Region};
use aifgo_core::templates::{Templates, Tpl};
use aifgo_core::lesson::{Spoken, Watch, When};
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum S {
    Menu,
    Support,
    Confirm,
    Party,
    Battle,
    Skill,
    Cards,
    Animation,
    Result,
    Repeat,
    Stamina,
    Withdraw,
    Unknown,
}

struct Game {
    state: S,
    /// 時間到後自動切換到的畫面。
    next: Option<(Duration, S)>,
    wave: usize,
    picked: usize,
    np_ready: bool,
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
}

impl Default for Game {
    fn default() -> Self {
        Self {
            state: S::Menu,
            next: None,
            wave: 0,
            picked: 0,
            np_ready: true,
            ap_runs: 99,
            lose: false,
            package: Server::Jp.packages()[0],
            taps: vec![],
            swipes: 0,
            refreshes: 0,
            quest_after: 0,
            support_after: 0,
            party_seed: 900,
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

fn near(p: Point, q: Point) -> bool {
    (p.x - q.x).abs() <= 4 && (p.y - q.y).abs() <= 4
}

fn inside(p: Point, r: Region) -> bool {
    p.x >= r.x && p.x < r.x + r.w && p.y >= r.y && p.y < r.y + r.h
}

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
        let mut seed = 7u32;
        let mut img = RgbImage::from_fn(1280, 720, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            Rgb([60 + (seed >> 26) as u8; 3])
        });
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
            S::Battle => {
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
            }
            S::Cards => {
                for (i, t) in [Tpl::Quick, Tpl::Arts, Tpl::Buster, Tpl::Arts, Tpl::Buster].into_iter().enumerate() {
                    self.paste(&mut img, t, loc::card_type(i));
                }
                self.paste(&mut img, Tpl::Weak, loc::card_affinity(0));
            }
            S::Result => self.paste(&mut img, Tpl::Result, loc::RESULT),
            S::Repeat => self.paste(&mut img, Tpl::Repeat, loc::REPEAT),
            S::Stamina => self.paste(&mut img, Tpl::Stamina, loc::STAMINA),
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
                g.state = if g.ap_runs == 0 { S::Stamina } else { S::Support };
            }
            S::Repeat if inside(p, loc::REPEAT) => {
                g.state = if g.ap_runs == 0 { S::Stamina } else { S::Support };
            }
            S::Support if near(p, loc::SUPPORT_REFRESH) => g.state = S::Confirm,
            S::Confirm if near(p, loc::CONFIRM_YES) => {
                g.refreshes += 1;
                g.state = S::Support;
            }
            S::Support => {
                g.wave = 0;
                g.ap_runs -= 1;
                // 只有從關卡列表進來才會經過隊伍確認
                if !g.taps.iter().any(|t| t.0 == S::Repeat) {
                    g.state = S::Party;
                } else {
                    g.state = S::Animation;
                    g.next = Some((after(6000), S::Battle));
                }
            }
            S::Party if near(p, loc::START_QUEST) => {
                g.state = S::Animation;
                g.next = Some((after(8000), S::Battle));
            }
            S::Battle if near(p, loc::ATTACK) => {
                g.state = S::Cards;
                g.picked = 0;
            }
            S::Battle if (0..9).any(|i| near(p, loc::servant_skill(i))) => {
                g.state = S::Skill;
                g.next = Some((after(2500), S::Battle));
            }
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

    fn swipe(&mut self, _: (u32, u32), _: (u32, u32), _: u32) -> Result<(), DeviceError> {
        self.game.lock().unwrap().swipes += 1;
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
    let mut game = Game { package: cfg.server.packages()[0], ..Default::default() };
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
            if let Event::Log(m) = e {
                sink.lock().unwrap().push(m);
            }
        }),
    )
    .unwrap()
    .with_ai(ai.map(|a| Box::new(a) as Box<dyn Ai>));
    let (reason, runs) = r.run();
    drop(r);
    let taps = game.lock().unwrap().taps.clone();
    let logs = logs.lock().unwrap().clone();
    Outcome { reason, runs, taps, logs }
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

/// 在指定時間說完一句話。
struct Voice(Vec<Spoken>, FakeClock);

impl speech::Narration for Voice {
    fn poll(&mut self) -> Result<Vec<Spoken>, String> {
        let now = self.1.now().as_secs_f32();
        let (done, later) = self.0.drain(..).partition(|s| s.end <= now);
        self.0 = later;
        Ok(done)
    }
    fn finish(&mut self) -> Result<Vec<Spoken>, String> {
        Ok(std::mem::take(&mut self.0))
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
    demonstrate_aloud(plan, vec![], setup)
}

fn demonstrate_aloud(
    plan: Vec<(S, Point)>,
    said: Vec<Spoken>,
    setup: impl FnOnce(&mut Game),
) -> Result<record::Demo, StopReason> {
    let aloud = !said.is_empty();
    let mut game = Game::default();
    setup(&mut game);
    let clock = FakeClock::default();
    let dev = FakeDevice {
        game: Arc::new(Mutex::new(game)),
        clock: clock.clone(),
        tpl: Arc::new(Templates::load(Server::Jp)),
    };
    let mut player = Player { dev: dev.clone(), plan: plan.into(), ready_at: Duration::from_millis(600), seen: S::Unknown };
    let mut voice = Voice(said, clock.clone());
    let voice = aloud.then_some(&mut voice as &mut dyn speech::Narration);
    record(&mut SlowDevice(dev), &mut player, &clock, Server::Jp, voice, None, &AtomicBool::new(false), &mut |e| {
        if let Event::Log(e) = e {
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
        (Skill, loc::skill_target(1)),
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

#[test]
fn learns_a_demo_and_replays_it() {
    let demo = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap();
    let p = demo.profile;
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
fn replay_stops_before_start_when_party_differs() {
    let p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
    let o = play_with(|g| g.party_seed = 700, demo_cfg(&p), Some(p));
    assert_eq!(o.reason, StopReason::WrongParty);
    assert!(taps_in(&o, S::Party).is_empty());
}

#[test]
fn replay_never_picks_another_support_or_quest() {
    let p = demonstrate(full_demo(), |_| {}).map_err(|e| e.message()).unwrap().profile;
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
fn narration_becomes_rules_that_change_the_replay() {
    let say = |start: f32, text: &str| Spoken { start, end: start + 1.0, text: text.into() };
    let demo = demonstrate_aloud(full_demo(), vec![say(0.2, "禮裝不重要"), say(3.0, "剛剛那個按錯了")], |_| {})
        .map_err(|e| e.message())
        .unwrap();
    let mut p = demo.profile;
    let text = p.lesson.timeline();
    assert_eq!(p.lesson.spoken.len(), 2, "{text}");
    assert!(text.contains("禮裝不重要") && text.contains("從者 1 技能 2，目標 2"), "{text}");

    // 還沒確認規則就不能刷
    let o = play_with(|_| {}, demo_cfg(&p), Some(p.clone()));
    assert!(matches!(o.reason, StopReason::Config(_)) && o.taps.is_empty());

    let step = p.lesson.steps.iter().position(|s| s.text.starts_with("從者 1 技能 2")).unwrap();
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
    p.watch = vec![Watch { wave: 3, turn: 1, when, instruction: "寶具沒滿就再開一次技能".into(), said: 0 }];
    p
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
