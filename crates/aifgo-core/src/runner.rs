//! 刷關流程。
//!
//! 安全原則：
//! - 只在認得的畫面點擊；認不出畫面就等待，逾時停止。
//! - 敗北對話框有聖晶石選項，偵測到就停止，不點擊。
//! - 體力不足時預設停止。使用者可以勾選要用的果實，各有數量上限；有任何不確定就停止。
//! - 每次出擊前檢查次數上限；前景不是 FGO 就停止。
//! - 試跑絕不出發：只有從關卡列表進來，才確定會先經過隊伍確認，其他起點都不操作。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::ai::Ai;
use crate::cards::{self, CardType};
use crate::device::{Device, DeviceError};
use crate::faces::Likeness;
use crate::geom::{Point, Region};
use crate::lesson::{advise, Advice, Watch, When};
use crate::locations as loc;
use crate::profile::{support_rows, Profile};
use crate::screens::{detect, is_screen, Screen, MIN_SCORE};
use crate::script::{Action, Script, Turn};
use crate::stage::StageTracker;
use crate::templates::{Fruit, Server, Templates, Tpl};
use crate::vision::{match_best, Frame};

const FOREGROUND_CHECK_EVERY: Duration = Duration::from_secs(5);
const MANUAL_SUPPORT_TIMEOUT: Duration = Duration::from_secs(600);
/// 同一個（非戰鬥）畫面連續處理這麼多次仍沒變化，就視為卡住。
const MAX_REPEATED_SCREEN: u32 = 25;
/// 找助戰時每次更新列表前最多捲動幾次，以及最多更新幾次。
const SUPPORT_SCROLLS: u32 = 12;
const SUPPORT_REFRESHES: u32 = 10;
const REFRESH_COOLDOWN: Duration = Duration::from_secs(11);
const QUEST_SCROLLS: u32 = 30;
const FRUIT_SCROLLS: u32 = 8;

pub trait Clock: Send {
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
}

#[derive(Clone, Copy)]
pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportMode {
    /// 選清單上的第一位。
    First,
    /// 停下來等使用者自己選。
    Manual,
    /// 依示範檔的條件選；不限從者與禮裝時選列表第一位。
    Demo,
}

/// 一種果實最多用幾顆。JSON 寫成數字或 `"unlimited"`；其他寫法是錯誤。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FruitLimit {
    Unlimited,
    /// 0 代表不使用。
    #[serde(untagged)]
    Count(u32),
}

impl Default for FruitLimit {
    fn default() -> Self {
        Self::Count(0)
    }
}

impl From<u32> for FruitLimit {
    fn from(n: u32) -> Self {
        Self::Count(n)
    }
}

impl FruitLimit {
    /// 用了 `used` 顆之後還能用幾顆；不限時為 `None`。
    fn left(self, used: u32) -> Option<u32> {
        match self {
            Self::Unlimited => None,
            Self::Count(max) => Some(max.saturating_sub(used)),
        }
    }
}

impl std::fmt::Display for FruitLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unlimited => f.write_str("不限"),
            Self::Count(max) => write!(f, "最多 {max} 顆"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    pub server: Server,
    pub max_runs: u32,
    pub script: String,
    pub color_order: String,
    pub support: SupportMode,
    pub skip_story: bool,
    /// 試跑：到隊伍確認畫面就停，不出發也不消耗體力。
    pub dry_run: bool,
    /// 體力不足時各種果實最多使用幾顆。
    pub copper_apples: FruitLimit,
    pub blue_apples: FruitLimit,
    pub silver_apples: FruitLimit,
    pub gold_apples: FruitLimit,
    pub unknown_timeout_secs: u64,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            server: Server::Jp,
            max_runs: 1,
            script: String::new(),
            color_order: "BAQ".into(),
            support: SupportMode::Manual,
            skip_story: false,
            dry_run: false,
            copper_apples: FruitLimit::default(),
            blue_apples: FruitLimit::default(),
            silver_apples: FruitLimit::default(),
            gold_apples: FruitLimit::default(),
            unknown_timeout_secs: 180,
        }
    }
}

impl RunConfig {
    fn fruit_limit(&self, f: Fruit) -> FruitLimit {
        match f {
            Fruit::Copper => self.copper_apples,
            Fruit::Blue => self.blue_apples,
            Fruit::Silver => self.silver_apples,
            Fruit::Gold => self.gold_apples,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum StopReason {
    Cancelled,
    RunLimit,
    DryRun,
    /// 試跑時停在可能直接出發，或已經出發後的畫面。
    DryRunStart(Screen),
    /// 體力不足，而且沒有勾選任何果實。
    ApEmpty,
    /// 體力不足，勾選的果實都不能用。
    NoApple(String),
    Defeated,
    InventoryFull,
    QuestClosed,
    Story,
    QuestNotFound,
    SupportNotFound,
    /// 和示範不同的位置，從 0 起算。
    WrongParty(Vec<usize>),
    /// 示範錄製失敗。
    Demo(String),
    /// AI 依注意事項決定停下。
    Watch(String),
    Ai(String),
    WrongApp(String),
    /// 太久認不出畫面，或畫面一直沒有變化。
    Stuck(String),
    /// 畫面與預期不符。
    OutOfSync(String),
    Config(String),
    Device(String),
}

impl StopReason {
    /// 正常會遇到的結束方式，不是程式或辨識出錯。
    pub fn expected(&self) -> bool {
        matches!(
            self,
            Self::Cancelled
                | Self::RunLimit
                | Self::DryRun
                | Self::DryRunStart(_)
                | Self::ApEmpty
                | Self::InventoryFull
                | Self::QuestClosed
        )
    }

    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "已手動停止".into(),
            Self::RunLimit => "已達設定的場數".into(),
            Self::DryRun => "試跑完成，停在出發前，沒有消耗體力".into(),
            Self::DryRunStart(s) => {
                let how = match s {
                    Screen::Repeat => "請先在遊戲按「關閉」（日版為「閉じる」）回到關卡列表，再按「開始」",
                    Screen::Support => "無法確定選完助戰會不會直接出發，請先在遊戲回到關卡列表，再按「開始」",
                    _ => "請先在遊戲回到關卡列表，再按「開始」",
                };
                format!("試跑要從關卡列表開始，目前在「{}」，沒有繼續操作。{how}", s.label())
            }
            Self::ApEmpty => "體力不足，已停止（沒有使用蘋果或聖晶石）".into(),
            Self::NoApple(d) => format!("體力不足，已停止：{d}"),
            Self::Defeated => "戰鬥敗北，已停止（沒有使用令咒或聖晶石）".into(),
            Self::InventoryFull => "持有數已滿，請先整理".into(),
            Self::QuestClosed => "這個關卡已無法再出擊".into(),
            Self::Story => "出現劇情，已停止。可在設定中允許跳過劇情".into(),
            Self::QuestNotFound => "關卡列表裡找不到示範的關卡，請切換到有該關卡的列表".into(),
            Self::SupportNotFound => "找不到和示範相同的助戰，已停止。不需要相同時，可在教學大綱取消勾選助戰從者或助戰禮裝".into(),
            Self::WrongParty(slots) => {
                let slots: Vec<_> = slots.iter().map(|i| (i + 1).to_string()).collect();
                format!("隊伍第 {} 位和示範時不同，請切換到示範的隊伍再開始", slots.join("、"))
            }
            Self::Demo(d) => d.clone(),
            Self::Watch(d) => format!("依注意事項停止：{d}"),
            Self::Ai(d) => format!("AI 無法確認注意事項，已停在戰鬥中：{d}"),
            Self::WrongApp(p) => format!("前景不是所選伺服器的 FGO（目前是 {p}）"),
            Self::Stuck(d) => format!("畫面卡住：{d}"),
            Self::OutOfSync(d) => format!("畫面與預期不符：{d}"),
            Self::Config(d) => format!("設定有誤：{d}"),
            Self::Device(d) => d.clone(),
        }
    }
}

impl From<DeviceError> for StopReason {
    fn from(e: DeviceError) -> Self {
        Self::Device(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub runs: u32,
    pub max_runs: u32,
    /// 從 1 起算；0 代表不在戰鬥中。
    pub wave: usize,
    pub turn: usize,
    /// 已使用的果實，例如「3 顆銅蘋果、1 顆金蘋果」；還沒使用時是空的。
    pub apples: String,
}

pub enum Event {
    Log(String),
    /// 顯示時和 `Log` 一樣，但可能是辨識或操作有問題，除錯紀錄會另外保留當下的畫面。
    Warn(String),
    Screen(Option<Screen>),
    Stats(Stats),
    Frame(Arc<RgbImage>),
}

type Res<T> = Result<T, StopReason>;

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

pub struct Runner<'a> {
    dev: Box<dyn Device + 'a>,
    clock: Box<dyn Clock + 'a>,
    on_event: Box<dyn FnMut(Event) + Send + 'a>,
    cancel: Arc<AtomicBool>,
    cfg: RunConfig,
    tpl: Templates,
    script: Script,
    colors: [CardType; 3],
    runs: u32,
    stage: StageTracker,
    profile: Option<Profile>,
    ai: Option<Box<dyn Ai + 'a>>,
    last_refresh: Option<Duration>,
    last_fg_check: Option<Duration>,
    /// 各種果實已使用的數量，順序同 [`Fruit::ALL`]。
    eaten: [u32; 4],
    /// 吃完果實後，還沒進入戰鬥。
    just_ate: bool,
    /// 這次由程式從關卡列表點了關卡，所以出發前一定會停在隊伍確認。
    from_menu: bool,
}

impl<'a> Runner<'a> {
    pub fn new(
        dev: Box<dyn Device + 'a>,
        clock: Box<dyn Clock + 'a>,
        cfg: RunConfig,
        profile: Option<Profile>,
        cancel: Arc<AtomicBool>,
        on_event: Box<dyn FnMut(Event) + Send + 'a>,
    ) -> Res<Self> {
        if cfg.max_runs == 0 {
            return Err(StopReason::Config("場數至少為 1".into()));
        }
        if let Some(p) = &profile {
            if p.server != cfg.server {
                return Err(StopReason::Config("示範是在另一個伺服器錄的".into()));
            }
        }
        if cfg.support == SupportMode::Demo && profile.as_ref().is_none_or(|p| p.support.is_none()) {
            return Err(StopReason::Config("這份設定沒有錄到助戰，請改選其他助戰方式".into()));
        }
        let tpl = Templates::load(cfg.server);
        let script = Script::parse(&cfg.script).map_err(|e| StopReason::Config(e.to_string()))?;
        let colors = cards::parse_colors(&cfg.color_order).map_err(StopReason::Config)?;
        Ok(Self {
            dev,
            clock,
            on_event,
            cancel,
            tpl,
            script,
            colors,
            cfg,
            runs: 0,
            stage: StageTracker::default(),
            profile,
            ai: None,
            last_refresh: None,
            last_fg_check: None,
            eaten: [0; 4],
            just_ate: false,
            from_menu: false,
        })
    }

    /// 示範有注意事項時必須提供。
    pub fn with_ai(mut self, ai: Option<Box<dyn Ai + 'a>>) -> Self {
        self.ai = ai;
        self
    }

    /// 執行到停止為止，回傳停止原因與完成場數。
    pub fn run(&mut self) -> (StopReason, u32) {
        let reason = match self.main_loop() {
            Err(r) => r,
            Ok(never) => match never {},
        };
        self.log(reason.message());
        let eaten = self.eaten_text();
        if !eaten.is_empty() {
            self.log(format!("共使用 {eaten}"));
        }
        (reason, self.runs)
    }

    fn main_loop(&mut self) -> Res<std::convert::Infallible> {
        if self.profile.as_ref().is_some_and(|p| p.needs_review()) {
            return Err(StopReason::Config("這份示範的說明還沒整理並確認".into()));
        }
        if self.ai.is_none() && self.profile.as_ref().is_some_and(|p| !p.watch.is_empty()) {
            return Err(StopReason::Config("這份示範有注意事項，需要先設定 AI".into()));
        }
        self.dev.check_control()?;
        let unknown_timeout = Duration::from_secs(self.cfg.unknown_timeout_secs);
        let mut last_known = self.clock.now();
        let mut shown = None;
        let mut repeated = 0;
        loop {
            self.check_foreground()?;
            let frame = self.frame()?;
            let found = detect(&frame, &self.tpl);
            let screen = found.map(|f| f.0);
            if screen != shown {
                (self.on_event)(Event::Screen(screen));
                shown = screen;
                repeated = 0;
            } else {
                repeated += 1;
            }
            if let Some(screen) = screen {
                self.check_dry_run(screen)?;
            }
            match found {
                // 確認與選目標視窗只由打開它的流程處理，這裡不按
                None | Some((Screen::Confirm | Screen::FruitCount | Screen::SelectTarget, _)) => {
                    if self.clock.now() - last_known > unknown_timeout {
                        return Err(StopReason::Stuck(format!(
                            "超過 {} 秒{}",
                            unknown_timeout.as_secs(),
                            screen.map_or("認不出畫面".into(), |s| format!("停在「{}」", s.label()))
                        )));
                    }
                }
                Some((screen, m)) => {
                    if repeated > MAX_REPEATED_SCREEN && screen != Screen::Battle {
                        return Err(StopReason::Stuck(format!("一直停在「{}」", screen.label())));
                    }
                    match self.handle(screen, m.region.center(), &frame) {
                        // 操作途中出現體力不足：放棄剩下的步驟，下一輪再依畫面統一處理
                        Err(StopReason::ApEmpty) if screen != Screen::Stamina => {}
                        done => done?,
                    }
                    last_known = self.clock.now();
                }
            }
            self.sleep(ms(500))?;
        }
    }

    /// 試跑時，只有確定不會出發的畫面才能繼續。
    fn check_dry_run(&self, screen: Screen) -> Res<()> {
        let safe = match screen {
            Screen::Menu | Screen::Party => true,
            // 這些畫面本來就不會按，由原本的流程說明原因
            Screen::Stamina | Screen::Withdraw | Screen::InventoryFull | Screen::OutOfPods => true,
            Screen::Confirm | Screen::FruitCount => true,
            // 連線重試會重送先前的操作，可能就是出發
            Screen::Support | Screen::Retry | Screen::CeDetails | Screen::ServantStatus => self.from_menu,
            _ => false,
        };
        if safe || !self.cfg.dry_run { Ok(()) } else { Err(StopReason::DryRunStart(screen)) }
    }

    fn handle(&mut self, screen: Screen, found_at: Point, frame: &Frame) -> Res<()> {
        match screen {
            Screen::Stamina => self.recover_ap()?,
            Screen::Withdraw => return Err(StopReason::Defeated),
            Screen::InventoryFull => return Err(StopReason::InventoryFull),
            Screen::OutOfPods => {
                self.finish_run();
                return Err(StopReason::QuestClosed);
            }
            Screen::Battle => {
                self.just_ate = false;
                self.play_turn(frame)?;
            }
            Screen::Menu => {
                self.before_next_run()?;
                if self.cfg.dry_run && !self.from_menu {
                    // 「連續出擊」視窗可能正要打開，關卡的位置會和它的按鈕重疊
                    self.sleep(ms(1000))?;
                    let frame = self.frame()?;
                    if !detect(&frame, &self.tpl).is_some_and(|f| f.0 == Screen::Menu) {
                        return Ok(());
                    }
                    self.open_quest(&frame)?;
                } else {
                    self.open_quest(frame)?;
                }
                self.from_menu = true;
                self.leave(Screen::Menu)?;
            }
            Screen::Repeat => {
                self.before_next_run()?;
                self.log("連續出擊");
                self.tap(frame, found_at)?;
                self.leave(Screen::Repeat)?;
            }
            Screen::Support => self.pick_support(frame)?,
            Screen::Party => {
                self.check_party(frame)?;
                if self.cfg.dry_run {
                    return Err(StopReason::DryRun);
                }
                self.log("開始關卡");
                self.tap(frame, loc::START_QUEST)?;
                self.sleep(ms(2000))?;
            }
            Screen::Retry => self.reconnect(frame, found_at)?,
            Screen::Bond | Screen::Result | Screen::QuestReward => self.tap(frame, loc::RESULT_NEXT)?,
            Screen::Drops => self.tap(frame, loc::MAT_REWARDS.center())?,
            Screen::FriendRequest => self.tap(frame, loc::FRIEND_REQUEST_REJECT)?,
            Screen::InterludeEnd => self.tap(frame, loc::INTERLUDE_CLOSE)?,
            Screen::CeDetails => self.tap(frame, loc::CE_DETAILS_CLOSE)?,
            // 主迴圈或 `frame` 已先處理
            Screen::Confirm | Screen::FruitCount | Screen::SelectTarget | Screen::ServantStatus => {}
            Screen::Bond10 | Screen::RankUp => self.tap(frame, loc::CENTER)?,
            Screen::StorySkip => {
                if !self.cfg.skip_story {
                    return Err(StopReason::Story);
                }
                self.tap(frame, loc::STORY_SKIP_TAP)?;
                self.sleep(ms(500))?;
                self.tap(frame, loc::STORY_SKIP_YES)?;
            }
        }
        Ok(())
    }

    /// 等畫面離開才會再點同一個位置，避免點到剛跳出來的體力回復清單。
    fn leave(&mut self, screen: Screen) -> Res<()> {
        self.sleep(ms(2500))?;
        self.wait_until(ms(10_000), |f, t| !is_screen(f, t, screen))?;
        Ok(())
    }

    /// 體力不足時，依序嘗試使用者允許的果實。每一步都要先認出來才點，不重試。
    fn recover_ap(&mut self) -> Res<()> {
        if Fruit::ALL.iter().all(|&f| self.cfg.fruit_limit(f) == FruitLimit::Count(0)) {
            return Err(StopReason::ApEmpty);
        }
        if self.cfg.dry_run {
            return Err(StopReason::NoApple("試跑不會使用果實".into()));
        }
        self.before_next_run()?;
        if self.just_ate {
            return Err(StopReason::NoApple("使用果實後還沒進入戰鬥，體力又不足".into()));
        }
        let mut why = vec![];
        for fruit in Fruit::ALL {
            let (name, limit) = (fruit.name(), self.cfg.fruit_limit(fruit));
            if limit == FruitLimit::Count(0) {
                continue;
            }
            let used = self.eaten[fruit as usize];
            let left = limit.left(used);
            if left == Some(0) {
                why.push(format!("已使用設定的 {used} 顆{name}"));
                continue;
            }
            match self.find_fruit(fruit)? {
                None => why.push(format!("回復清單裡找不到{name}")),
                Some((_, (_, false))) => why.push(format!("{name}已經用完")),
                Some((frame, (row, true))) => {
                    self.tap(&frame, row)?;
                    match self.eat(fruit, left)? {
                        None => return Ok(()),
                        Some((count, left)) => {
                            why.push(format!("這次需要 {count} 顆{name}，超過剩餘的上限 {left} 顆"));
                        }
                    }
                }
            }
        }
        Err(StopReason::NoApple(why.join("；")))
    }

    /// 處理點了果實之後的確認視窗。超過 `left`（`None` 是不限）時取消，並回傳需要與剩餘的數量。
    fn eat(&mut self, fruit: Fruit, left: Option<u32>) -> Res<Option<(u32, u32)>> {
        let name = fruit.name();
        let confirm = |f: &Frame, t: &Templates| {
            let asking = is_screen(f, t, Screen::Confirm) || is_screen(f, t, Screen::FruitCount);
            t.recovery.as_ref().filter(|_| asking)?.confirm(f, fruit)
        };
        let Some((frame, (count, ok))) = self.look(ms(5000), confirm)? else {
            let frame = self.frame()?;
            let r = self.tpl.recovery.as_ref();
            if !r.is_some_and(|r| r.asks_about(&frame, fruit) && r.count(&frame).is_none()) {
                return Err(StopReason::OutOfSync(format!("認不出{name}的確認視窗，沒有按下決定")));
            }
            if let Some(cancel) = r.and_then(|r| r.cancel_button(&frame)) {
                self.tap(&frame, cancel)?;
            }
            let known = self.tpl.recovery.as_ref().map_or(0, |r| r.digits().len());
            return Err(StopReason::OutOfSync(format!(
                "讀不出要使用幾顆{name}（只認得 1–{known} 顆），沒有按下決定"
            )));
        };
        if let Some(left) = left.filter(|&left| count > left) {
            let Some(cancel) = self.tpl.recovery.as_ref().and_then(|r| r.cancel_button(&frame)) else {
                return Err(StopReason::OutOfSync(format!("認不出{name}視窗的取消按鈕，沒有按下決定")));
            };
            self.tap(&frame, cancel)?;
            self.recovery_list()?;
            return Ok(Some((count, left)));
        }
        // 先計數再按，不論結果如何都不會超過上限
        let used = &mut self.eaten[fruit as usize];
        *used += count;
        let (used, limit) = (*used, self.cfg.fruit_limit(fruit));
        self.just_ate = true;
        let nth = if count == 1 { used.to_string() } else { format!("{}–{used}", used - count + 1) };
        self.log(format!("使用{name}（第 {nth} 顆，{limit}）"));
        self.emit_stats();
        self.tap(&frame, ok)?;

        let closed = |f: &Frame, t: &Templates| {
            let open = [Screen::Stamina, Screen::Confirm, Screen::FruitCount].iter().any(|&s| is_screen(f, t, s));
            (!open).then_some(())
        };
        // 隔一秒再看一次，避免把切換途中的畫面當成已經關閉
        for _ in 0..2 {
            self.sleep(ms(1000))?;
            if self.look(ms(20_000), closed)?.is_none() {
                return Err(StopReason::OutOfSync(format!("使用{name}後，回復視窗沒有關閉")));
            }
        }
        Ok(None)
    }

    /// 在回復清單中找果實，需要時先往下、再往上捲動。清單可能停在任何位置。
    fn find_fruit(&mut self, fruit: Fruit) -> Res<Option<(Frame, (Point, bool))>> {
        let see = |f: &Frame, t: &Templates| t.recovery.as_ref()?.in_list(f, fruit);
        let mut frame = self.recovery_list()?;
        if let Some(found) = see(&frame, &self.tpl) {
            return Ok(Some((frame, found)));
        }
        let (low, high) = loc::RECOVERY_SWIPE;
        for (from, to) in [(low, high), (high, low)] {
            for _ in 0..FRUIT_SCROLLS {
                self.check_cancel()?;
                self.dev.swipe(frame.to_device(from), frame.to_device(to), 900)?;
                self.sleep(ms(500))?;
                let next = self.recovery_list()?;
                if let Some(found) = see(&next, &self.tpl) {
                    return Ok(Some((next, found)));
                }
                let moved = !same_list(&frame, &next);
                frame = next;
                if !moved {
                    break;
                }
            }
        }
        Ok(None)
    }

    /// 等回復清單打開並靜止。
    fn recovery_list(&mut self) -> Res<Frame> {
        let start = self.clock.now();
        let mut last: Option<Frame> = None;
        while self.clock.now() - start <= ms(10_000) {
            let frame = self.frame()?;
            let open = is_screen(&frame, &self.tpl, Screen::Stamina) && !is_screen(&frame, &self.tpl, Screen::Confirm);
            if open && last.as_ref().is_some_and(|l| same_list(l, &frame)) {
                return Ok(frame);
            }
            last = open.then_some(frame);
            self.sleep(ms(300))?;
        }
        Err(StopReason::OutOfSync("體力回復清單沒有打開，或一直在動".into()))
    }

    fn finish_run(&mut self) {
        if self.stage.finish() {
            self.runs += 1;
            self.log(format!("完成第 {} 場", self.runs));
            self.emit_stats();
        }
    }

    fn before_next_run(&mut self) -> Res<()> {
        self.finish_run();
        if self.runs >= self.cfg.max_runs {
            return Err(StopReason::RunLimit);
        }
        Ok(())
    }

    fn pick_support(&mut self, frame: &Frame) -> Res<()> {
        self.sleep(ms(500))?;
        let timeout = match self.cfg.support {
            SupportMode::Demo => {
                self.pick_demo_support()?;
                Duration::from_secs(10)
            }
            SupportMode::First => {
                self.log("選擇第一位助戰");
                self.tap(frame, loc::SUPPORT_FIRST)?;
                Duration::from_secs(10)
            }
            SupportMode::Manual => {
                self.log("請在遊戲中選擇助戰");
                MANUAL_SUPPORT_TIMEOUT
            }
        };
        if !self.wait_until(timeout, |f, t| !is_screen(f, t, Screen::Support))? {
            return Err(StopReason::Stuck("助戰選擇畫面沒有離開".into()));
        }
        Ok(())
    }

    /// 有示範就在列表中找同一關，否則點最上方。
    fn open_quest(&mut self, frame: &Frame) -> Res<()> {
        let Some(p) = self.profile.clone().filter(|p| p.quest.is_some()) else {
            self.log("選擇最上方的關卡");
            return self.tap(frame, loc::MENU_FIRST_QUEST);
        };
        if let Some(m) = p.find_quest(frame) {
            self.log("選擇示範的關卡");
            return self.tap(frame, m.region.center());
        }
        self.log("捲動列表尋找示範的關卡");
        let (low, high) = loc::QUEST_SWIPE;
        for (from, to) in [(low, high), (high, low)] {
            for _ in 0..QUEST_SCROLLS {
                let (frame, moved) = self.scroll(from, to, loc::QUEST_LIST, Screen::Menu)?;
                if let Some(m) = p.find_quest(&frame) {
                    self.log("選擇示範的關卡");
                    return self.tap(&frame, m.region.center());
                }
                if !moved {
                    break;
                }
            }
        }
        Err(StopReason::QuestNotFound)
    }

    /// 隊伍和示範不同就停下。頭像可能還在載入，所以不符時多看幾秒。
    fn check_party(&mut self, frame: &Frame) -> Res<()> {
        let Some(p) = self.profile.clone() else { return Ok(()) };
        if p.party_mismatch(frame).is_empty() || self.wait_until(ms(3000), |f, _| p.party_mismatch(f).is_empty())? {
            return Ok(());
        }
        let wrong = p.party_mismatch(&self.require(Screen::Party)?);
        if wrong.is_empty() { Ok(()) } else { Err(StopReason::WrongParty(wrong)) }
    }

    /// 不限從者與禮裝：選示範時的職階分頁中的第一位，不捲動也不更新。
    fn pick_any_support(&mut self, class_tab: Option<(i32, i32)>) -> Res<()> {
        if let Some((x, y)) = class_tab {
            let frame = self.require(Screen::Support)?;
            self.tap(&frame, crate::geom::pt(x, y))?;
            self.sleep(ms(1200))?;
        }
        if !self.wait_until(ms(10_000), |f, t| !support_rows(f, t).is_empty())? {
            return Err(StopReason::OutOfSync("助戰列表沒有顯示任何助戰".into()));
        }
        let frame = self.require(Screen::Support)?;
        let Some(row) = support_rows(&frame, &self.tpl).into_iter().next() else {
            return Err(StopReason::OutOfSync("助戰列表沒有顯示任何助戰".into()));
        };
        self.log("選擇列表第一位助戰（不限從者與禮裝）");
        self.tap(&frame, crate::geom::pt(1200, row.region.y + 120))
    }

    fn pick_demo_support(&mut self) -> Res<()> {
        let profile = self.profile.clone().ok_or(StopReason::SupportNotFound)?;
        let class_tab = profile.support.as_ref().and_then(|p| p.class_tab);
        let found = match (profile.same_servant, profile.same_craft_essence) {
            (false, false) => return self.pick_any_support(class_tab),
            (true, true) => "找到從者與禮裝都相同的助戰",
            (true, false) => "找到從者相同的助戰",
            (false, true) => "找到禮裝相同的助戰",
        };
        self.log("尋找示範時的助戰");
        for refresh in 0..=SUPPORT_REFRESHES {
            let frame = self.require(Screen::Support)?;
            if let Some((x, y)) = class_tab {
                self.tap(&frame, crate::geom::pt(x, y))?;
                self.sleep(ms(1200))?;
            }
            let mut frame = self.require(Screen::Support)?;
            for _ in 0..SUPPORT_SCROLLS {
                if let Some(row) = profile.find_support(&frame, &self.tpl) {
                    self.log(found);
                    let p = crate::geom::pt(1200, row.region.y + 120);
                    return self.tap(&frame, p);
                }
                let (next, moved) =
                    self.scroll(loc::SUPPORT_SWIPE.0, loc::SUPPORT_SWIPE.1, loc::SUPPORT_LIST, Screen::Support)?;
                frame = next;
                if !moved {
                    break;
                }
            }
            if refresh < SUPPORT_REFRESHES {
                self.refresh_supports(refresh + 1)?;
            }
        }
        Err(StopReason::SupportNotFound)
    }

    /// 更新助戰列表。只有看到確認視窗才按「是」。
    fn refresh_supports(&mut self, count: u32) -> Res<()> {
        if let Some(t) = self.last_refresh {
            let wait = (t + REFRESH_COOLDOWN).saturating_sub(self.clock.now());
            self.sleep(wait)?;
        }
        self.log(format!("更新助戰列表（第 {count} 次）"));
        let frame = self.require(Screen::Support)?;
        self.tap(&frame, loc::SUPPORT_REFRESH)?;
        let confirm = |f: &Frame, t: &Templates| is_screen(f, t, Screen::Confirm);
        if !self.wait_until(ms(4000), confirm)? {
            return Err(StopReason::OutOfSync("更新助戰列表時沒有出現確認視窗".into()));
        }
        let frame = self.frame()?;
        if !confirm(&frame, &self.tpl) {
            return Err(StopReason::OutOfSync("更新助戰列表的確認視窗消失了".into()));
        }
        self.tap(&frame, loc::CONFIRM_YES)?;
        self.last_refresh = Some(self.clock.now());
        self.sleep(ms(1000))?;
        let listed = |f: &Frame, t: &Templates| !confirm(f, t) && !support_rows(f, t).is_empty();
        if !self.wait_until(ms(20_000), listed)? {
            return Err(StopReason::OutOfSync("助戰列表沒有載入".into()));
        }
        self.sleep(ms(500))
    }

    /// 捲動一次，回傳新畫面與內容是否有移動。
    fn scroll(&mut self, from: Point, to: Point, list: Region, screen: Screen) -> Res<(Frame, bool)> {
        let before = self.require(screen)?;
        self.dev.swipe(before.to_device(from), before.to_device(to), 900)?;
        self.sleep(ms(900))?;
        let after = self.require(screen)?;
        let same = match_best(&after.crop(list), &before.crop(list)).is_some_and(|m| m.0 > 0.985);
        Ok((after, !same))
    }

    // ---- 戰鬥 ----

    fn play_turn(&mut self, frame: &Frame) -> Res<()> {
        self.sleep(ms(500))?;
        if !self.stage.next_turn(frame, &self.tpl) {
            self.warn("讀不到波數，假設仍在同一波");
        }
        let (wave, turn) = self.stage.current().unwrap_or_default();
        self.log(format!("第 {} 波第 {} 回合", wave + 1, turn + 1));
        self.emit_stats();
        let plan = self.script.turn(wave, turn);
        let plan = self.consult(plan, wave, turn, When::BeforeSkills)?;
        for a in &plan.actions {
            self.act(a)?;
        }
        let rest = Turn { actions: vec![], ..plan };
        let rest = self.consult(rest, wave, turn, When::BeforeAttack)?;
        for a in &rest.actions {
            self.act(a)?;
        }
        self.attack(&rest)
    }

    /// 這個時間點有注意事項時，請 AI 看畫面決定要不要調整。AI 失敗就停下，不自行猜測。
    fn consult(&mut self, plan: Turn, wave: usize, turn: usize, when: When) -> Res<Turn> {
        let notes: Vec<Watch> = self
            .profile
            .iter()
            .flat_map(|p| p.watch.iter().filter(|w| w.applies(wave, turn, when)).cloned())
            .collect();
        if notes.is_empty() {
            return Ok(plan);
        }
        for w in &notes {
            self.log(format!("確認注意事項：{}", w.instruction));
        }
        self.require_battle()?;
        let shot = self.dev.screenshot()?;
        let small = image::imageops::thumbnail(&shot, 1280, 720);
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
            .encode_image(&small)
            .map_err(|e| StopReason::Ai(e.to_string()))?;
        let ai = self.ai.as_mut().ok_or_else(|| StopReason::Ai("沒有設定 AI".into()))?;
        let notes: Vec<&Watch> = notes.iter().collect();
        let reply = advise(ai.as_mut(), &jpeg, &notes, &plan, when);
        // 等待 AI 時可能按了停止
        self.check_cancel()?;
        let (advice, reason) = reply.map_err(StopReason::Ai)?;
        match advice {
            Advice::Follow => {
                self.log(format!("AI：照原定操作（{reason}）"));
                Ok(plan)
            }
            Advice::Change(mut t) => {
                if t.combo.is_empty() {
                    t.combo = plan.combo;
                }
                t.np_servant |= plan.np_servant;
                self.log(format!("AI：改為「{t}」（{reason}）"));
                Ok(t)
            }
            Advice::Stop => Err(StopReason::Watch(reason)),
        }
    }

    fn act(&mut self, a: &Action) -> Res<()> {
        let frame = self.require_battle()?;
        match *a {
            Action::Servant { skill, target } => {
                self.log(format!("從者 {} 技能 {}", skill / 3 + 1, skill % 3 + 1));
                self.tap(&frame, loc::servant_skill(skill))?;
                self.finish_skill(a, target)
            }
            Action::Master { skill, target } => {
                self.log(format!("御主技能 {}", skill + 1));
                self.open_master(&frame)?;
                self.tap(&frame, loc::master_skill(self.stage.master_x(), skill))?;
                self.finish_skill(a, target)
            }
            Action::OrderChange { front, back } => {
                self.log(format!("換人：前排 {} ↔ 後排 {}", front + 1, back + 1));
                self.open_master(&frame)?;
                self.tap(&frame, loc::master_skill(self.stage.master_x(), 2))?;
                self.confirm_skill()?;
                self.sleep(ms(500))?;
                self.tap(&frame, loc::order_member(front))?;
                self.sleep(ms(200))?;
                self.tap(&frame, loc::order_member(back + 3))?;
                self.sleep(ms(300))?;
                self.tap(&frame, loc::ORDER_CHANGE_OK)?;
                self.sleep(ms(300))?;
                self.tap(&frame, loc::CLOSE_EXTRA)?;
                self.wait_battle_back()?;
                self.sleep(ms(1500))
            }
            Action::Enemy(i) => {
                self.tap(&frame, loc::enemy(i))?;
                self.sleep(ms(500))?;
                self.tap(&frame, loc::CLOSE_EXTRA)?;
                self.sleep(ms(300))
            }
        }
    }

    fn open_master(&mut self, frame: &Frame) -> Res<()> {
        self.tap(frame, loc::master_open(self.stage.master_x()))?;
        self.sleep(ms(1500))
    }

    fn confirm_skill(&mut self) -> Res<()> {
        self.sleep(ms(400))?;
        let frame = self.frame()?;
        if frame.find(self.tpl.get(Tpl::SkillUse), loc::SKILL_USE, MIN_SCORE).is_some() {
            self.tap(&frame, loc::SKILL_OK)?;
        }
        Ok(())
    }

    fn finish_skill(&mut self, skill: &Action, target: Option<usize>) -> Res<()> {
        self.confirm_skill()?;
        let asking = |f: &Frame, t: &Templates| is_screen(f, t, Screen::SelectTarget);
        match target {
            // 認不出選目標視窗的伺服器：直接點
            Some(t) if self.tpl.dialogs.is_none() => {
                let frame = self.frame()?;
                self.sleep(ms(500))?;
                self.tap(&frame, loc::skill_target(t))?;
            }
            // 沒有視窗時，目標的位置是從者頭像，點了會打開角色狀態視窗
            Some(t) => match self.look(ms(3000), |f, tpl| asking(f, tpl).then_some(()))? {
                Some((frame, ())) => {
                    self.sleep(ms(500))?;
                    self.tap(&frame, loc::skill_target(t))?;
                    if !self.wait_until(ms(3000), |f, t| !asking(f, t))? {
                        return Err(StopReason::OutOfSync("選了技能目標，但選目標視窗沒有關閉".into()));
                    }
                }
                None => self.warn("沒有出現選目標的視窗，略過目標"),
            },
            None if self.tpl.dialogs.is_some() => {
                // 選目標視窗出現，或 Attack 因施放動畫消失。多等一下，避免視窗正在打開
                self.wait_until(ms(2000), |f, t| !is_screen(f, t, Screen::Battle))?;
                self.sleep(ms(500))?;
            }
            None => {}
        }
        let frame = self.frame()?;
        if asking(&frame, &self.tpl) {
            return Err(match target {
                None => StopReason::Config(format!(
                    "「{}」需要選目標，請在戰鬥腳本的這個技能後面補上目標（1–3）",
                    skill.label()
                )),
                Some(_) => StopReason::OutOfSync("選目標視窗還開著".into()),
            });
        }
        // 技能冷卻中會跳出說明視窗，點這裡關閉；同時可加速動畫
        self.tap(&frame, loc::CLOSE_EXTRA)?;
        self.wait_battle_back()
    }

    fn require_battle(&mut self) -> Res<Frame> {
        self.require(Screen::Battle)
    }

    fn require(&mut self, screen: Screen) -> Res<Frame> {
        let frame = self.frame()?;
        if is_screen(&frame, &self.tpl, screen) {
            Ok(frame)
        } else {
            Err(StopReason::OutOfSync(format!("預期在「{}」", screen.label())))
        }
    }

    fn wait_battle_back(&mut self) -> Res<()> {
        self.wait_until(ms(2000), |f, t| !is_screen(f, t, Screen::Battle))?;
        if self.wait_until(ms(20_000), |f, t| is_screen(f, t, Screen::Battle))? {
            self.sleep(ms(300))
        } else {
            Err(StopReason::OutOfSync("使用技能後沒有回到戰鬥指令畫面".into()))
        }
    }

    fn attack(&mut self, plan: &Turn) -> Res<()> {
        let mut left = false;
        for _ in 0..2 {
            let frame = self.require_battle()?;
            self.tap(&frame, loc::ATTACK)?;
            left = self.wait_until(ms(5000), |f, t| !is_screen(f, t, Screen::Battle))?;
            if left {
                break;
            }
        }
        if !left {
            return Err(StopReason::OutOfSync("按下 Attack 沒有反應".into()));
        }
        self.sleep(ms(1500))?;

        let mut frame = self.frame()?;
        let mut hand = cards::read_cards(&frame, &self.tpl);
        for _ in 0..5 {
            if hand.iter().filter(|c| c.kind.is_some() || c.stunned).count() == 5 {
                break;
            }
            self.sleep(ms(700))?;
            frame = self.frame()?;
            hand = cards::read_cards(&frame, &self.tpl);
        }
        let known = hand.iter().filter(|c| c.kind.is_some() || c.stunned).count();
        if known < 3 {
            return Err(StopReason::OutOfSync(format!("只認出 {known} 張指令卡")));
        }
        self.log(format!("指令卡：{}", describe(&hand)));

        let mates = match plan.nps[..] {
            [np] | [np, _] if plan.np_servant => self.np_mates(&frame, np)?,
            _ => vec![],
        };
        let (picks, set) = cards::choose_with(&hand, &self.colors, &plan.combo, plan.nps.len(), &mates);
        if !plan.combo.is_empty() && plan.nps.len() < 3 {
            self.log(match set {
                Some(s) => format!("湊{}", cards::set_name(&s)),
                None => "湊不到指定的組合，照色卡順序".into(),
            });
        }
        let (before, after) = picks.split_at(plan.cards_before_np);
        for &c in before {
            self.tap_card(&frame, loc::card(c))?;
        }
        for &n in &plan.nps {
            self.log(format!("寶具 {}", n + 1));
            self.tap_card(&frame, loc::np(n))?;
        }
        let fill = 3 - plan.cards_before_np - plan.nps.len();
        for &c in &after[..fill] {
            self.tap_card(&frame, loc::card(c))?;
        }
        if plan.nps.is_empty() {
            return Ok(());
        }
        // 寶具可能還沒集滿：若仍停在選卡畫面，用剩下的卡補足
        self.sleep(ms(1000))?;
        for &c in &after[fill..] {
            let frame = self.frame()?;
            let still = cards::read_cards(&frame, &self.tpl).iter().filter(|c| c.kind.is_some()).count();
            if still < 2 || detect(&frame, &self.tpl).is_some() {
                break;
            }
            self.warn("寶具無法使用，改用指令卡補足");
            self.tap(&frame, loc::NP_WARNING_CLOSE)?;
            self.sleep(ms(300))?;
            self.tap_card(&frame, loc::card(c))?;
            self.sleep(ms(700))?;
        }
        Ok(())
    }

    /// 和寶具 `np` 同一位從者的指令卡。對象是當下的寶具卡，因為途中可能換人。認不出來時是空的。
    fn np_mates(&mut self, frame: &Frame, np: usize) -> Res<Vec<usize>> {
        let mut seen = Likeness::read(frame, np);
        // 寶具卡會閃光，不確定時多看兩張
        for _ in 0..2 {
            if seen.mates().is_some() {
                break;
            }
            self.sleep(ms(150))?;
            let next = self.frame()?;
            seen.merge(&Likeness::read(&next, np));
        }
        let mates = seen.mates().unwrap_or_default();
        if mates.is_empty() {
            self.warn(format!("認不出和寶具 {} 同一位從者的卡，照一般方式選卡", np + 1));
        } else {
            let slots: Vec<_> = mates.iter().map(|i| (i + 1).to_string()).collect();
            self.log(format!("和寶具 {} 同一位從者的卡：第 {} 張", np + 1, slots.join("、")));
        }
        Ok(mates)
    }

    fn tap_card(&mut self, frame: &Frame, p: Point) -> Res<()> {
        self.tap(frame, p)?;
        self.sleep(ms(350))
    }

    // ---- 基礎操作 ----

    /// 取得目前畫面。角色狀態視窗會先關掉，其他流程不會看到它。
    fn frame(&mut self) -> Res<Frame> {
        for _ in 0..3 {
            let frame = self.capture()?;
            let status = self.tpl.dialogs.as_ref().and_then(|d| d.servant_status(&frame));
            let Some(close) = status else { return Ok(frame) };
            self.check_dry_run(Screen::ServantStatus)?;
            self.warn("關閉角色狀態視窗");
            self.tap(&frame, close.region.center())?;
            self.sleep(ms(800))?;
        }
        let frame = self.capture()?;
        if is_screen(&frame, &self.tpl, Screen::ServantStatus) {
            return Err(StopReason::Stuck("角色狀態視窗關不掉".into()));
        }
        Ok(frame)
    }

    fn capture(&mut self) -> Res<Frame> {
        self.check_cancel()?;
        let shot = self.dev.screenshot()?;
        let frame = Frame::new(&shot)?;
        (self.on_event)(Event::Frame(Arc::new(shot)));
        Ok(frame)
    }

    /// 只看不操作，直到找到目標；回傳找到時的畫面。逾時為 `None`。
    fn look<T>(&mut self, timeout: Duration, find: impl Fn(&Frame, &Templates) -> Option<T>) -> Res<Option<(Frame, T)>> {
        let start = self.clock.now();
        loop {
            let frame = self.frame()?;
            if let Some(found) = find(&frame, &self.tpl) {
                return Ok(Some((frame, found)));
            }
            if self.clock.now() - start > timeout {
                return Ok(None);
            }
            self.sleep(ms(200))?;
        }
    }

    /// 輪詢直到條件成立，斷線則重試。敗北時停止；體力不足時回傳 `ApEmpty`，由主迴圈接手。
    fn wait_until(&mut self, timeout: Duration, ok: impl Fn(&Frame, &Templates) -> bool) -> Res<bool> {
        let start = self.clock.now();
        loop {
            let frame = self.frame()?;
            for (s, r) in [(Screen::Stamina, StopReason::ApEmpty), (Screen::Withdraw, StopReason::Defeated)] {
                if is_screen(&frame, &self.tpl, s) {
                    return Err(r);
                }
            }
            if let Some(m) = frame.find(self.tpl.get(Tpl::Retry), loc::RETRY, MIN_SCORE) {
                self.reconnect(&frame, m.region.center())?;
                if self.clock.now() - start > timeout {
                    return Ok(false);
                }
                continue;
            }
            if ok(&frame, &self.tpl) {
                return Ok(true);
            }
            if self.clock.now() - start > timeout {
                return Ok(false);
            }
            self.sleep(ms(200))?;
        }
    }

    fn reconnect(&mut self, frame: &Frame, at: Point) -> Res<()> {
        self.check_dry_run(Screen::Retry)?;
        self.warn("連線中斷，重試");
        self.tap(frame, at)?;
        self.sleep(ms(2000))
    }

    fn check_foreground(&mut self) -> Res<()> {
        let now = self.clock.now();
        if self.last_fg_check.is_some_and(|t| now - t < FOREGROUND_CHECK_EVERY) {
            return Ok(());
        }
        let pkg = self.dev.foreground_package()?;
        self.last_fg_check = Some(now);
        match pkg {
            Some(p) if self.cfg.server.packages().contains(&p.as_str()) => Ok(()),
            p => Err(StopReason::WrongApp(p.unwrap_or_else(|| "未知".into()))),
        }
    }

    fn tap(&mut self, frame: &Frame, p: Point) -> Res<()> {
        self.check_cancel()?;
        let (x, y) = frame.to_device(p);
        self.dev.tap(x, y)?;
        Ok(())
    }

    fn check_cancel(&self) -> Res<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(StopReason::Cancelled)
        } else {
            Ok(())
        }
    }

    /// 可中斷的等待。
    fn sleep(&self, d: Duration) -> Res<()> {
        let end = self.clock.now() + d;
        loop {
            self.check_cancel()?;
            let left = end.saturating_sub(self.clock.now());
            if left.is_zero() {
                return Ok(());
            }
            self.clock.sleep(left.min(ms(100)));
        }
    }

    fn log(&mut self, msg: impl Into<String>) {
        (self.on_event)(Event::Log(msg.into()));
    }

    fn warn(&mut self, msg: impl Into<String>) {
        (self.on_event)(Event::Warn(msg.into()));
    }

    fn eaten_text(&self) -> String {
        let used = Fruit::ALL.iter().zip(self.eaten).filter(|u| u.1 > 0);
        used.map(|(f, n)| format!("{n} 顆{}", f.name())).collect::<Vec<_>>().join("、")
    }

    fn emit_stats(&mut self) {
        let (wave, turn) = self.stage.current().map_or((0, 0), |(w, t)| (w + 1, t + 1));
        let apples = self.eaten_text();
        (self.on_event)(Event::Stats(Stats { runs: self.runs, max_runs: self.cfg.max_runs, wave, turn, apples }));
    }
}

/// 回復清單沒有移動。
fn same_list(a: &Frame, b: &Frame) -> bool {
    match_best(&a.crop(loc::RECOVERY_NAMES), &b.crop(loc::RECOVERY_NAMES)).is_some_and(|m| m.0 > 0.985)
}

fn describe(hand: &[cards::Card]) -> String {
    hand.iter()
        .map(|c| {
            let k = match c.kind {
                Some(CardType::Buster) => "B",
                Some(CardType::Arts) => "A",
                Some(CardType::Quick) => "Q",
                None if c.stunned => "暈",
                None => "?",
            };
            let a = match c.affinity {
                cards::Affinity::Weak => "↑",
                cards::Affinity::Normal => "",
                cards::Affinity::Resist => "↓",
            };
            format!("{k}{a}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_word_is_unlimited() {
        let read = |json: &str| serde_json::from_str::<RunConfig>(json);
        let cfg = read(r#"{"copper_apples":"unlimited","blue_apples":0,"gold_apples":7}"#).unwrap();
        // 沒寫的是不使用
        let want = [FruitLimit::Unlimited, FruitLimit::Count(0), FruitLimit::Count(0), FruitLimit::Count(7)];
        assert_eq!(Fruit::ALL.map(|f| cfg.fruit_limit(f)), want);
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(text.contains(r#""copper_apples":"unlimited","blue_apples":0"#), "{text}");
        assert_eq!(Fruit::ALL.map(|f| read(&text).unwrap().fruit_limit(f)), want);
        for bad in ["null", "true", "-1", "1.5", "\"\"", "\"3\"", "\"Unlimited\"", "\"count\"", "[]", "{}", "{\"count\":3}"] {
            assert!(read(&format!(r#"{{"copper_apples":{bad}}}"#)).is_err(), "{bad}");
        }
    }

    #[test]
    fn unlimited_never_runs_out() {
        assert_eq!([0, 99, 100, 5000].map(|used| FruitLimit::Unlimited.left(used)), [None; 4]);
        assert_eq!([0, 98, 99, 100].map(|used| FruitLimit::Count(99).left(used)), [99, 1, 0, 0].map(Some));
        assert_eq!(FruitLimit::default().left(0), Some(0));
    }
}
