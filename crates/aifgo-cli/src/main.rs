use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use aifgo_ai::{AiConfig, Provider};
use aifgo_core::adb::{find_adb, list_devices, AdbDevice, AdbTouches};
use aifgo_core::templates::Templates;
use aifgo_core::vision::Frame;
use aifgo_core::*;
use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "aifgo", about = "AiFGO 命令列工具")]
struct Cli {
    /// adb 裝置序號
    #[arg(short, long, default_value = "127.0.0.1:5555", global = true)]
    serial: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 列出已連線的裝置
    Devices,
    /// 檢查連線、點擊權限、前景 App 與目前畫面（不會點擊）
    Check,
    /// 儲存一張截圖
    Shot { path: PathBuf },
    /// 列出每個畫面樣板的分數（不會點擊）
    Detect {
        /// 改為分析圖檔
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long, default_value = "jp", value_parser = parse_server)]
        server: Server,
    },
    /// 錄製你的示範：從關卡列表開始自己打一場，程式只看不點
    Learn {
        /// 學到的內容存到這個檔案
        out: PathBuf,
        /// 把示範的畫面與點擊存到這個資料夾，供檢查
        #[arg(long)]
        keep: Option<PathBuf>,
    },
    /// 請 AI 把示範的說明整理成規則
    Interpret {
        profile: PathBuf,
        /// 直接套用並存檔；不加則只顯示
        #[arg(long)]
        apply: bool,
        /// 不使用說明，完全照操作重播
        #[arg(long, conflicts_with = "apply")]
        discard: bool,
        #[command(flatten)]
        ai: AiArgs,
    },
    /// 列出 AI 可用的模型
    Models {
        #[command(flatten)]
        ai: AiArgs,
    },
    /// 開始刷關（會實際操作遊戲並消耗體力）
    Run {
        #[arg(short = 'n', long, default_value_t = 1)]
        runs: u32,
        /// 戰鬥腳本，例如 "ab2,#,c4,#,56"
        #[arg(long, default_value = "")]
        script: String,
        #[arg(long, default_value = "BAQ")]
        colors: String,
        /// 照著示範刷（由 learn 產生的檔案），會取代腳本、色卡與助戰設定
        #[arg(long, conflicts_with_all = ["script", "colors", "first_support"])]
        profile: Option<PathBuf>,
        /// 停在隊伍確認畫面，不出發也不消耗體力。要從關卡列表開始
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        apples: AppleArgs,
        #[command(flatten)]
        ai: AiArgs,
        /// 自動選第一位助戰；不加則由你手動選
        #[arg(long)]
        first_support: bool,
        #[arg(long)]
        skip_story: bool,
        /// 停止時把最後畫面存到這個路徑
        #[arg(long)]
        save_last: Option<PathBuf>,
        /// 每秒最多存一張畫面到這個資料夾，供校正辨識
        #[arg(long)]
        record: Option<PathBuf>,
    },
}

// 用一般註解，否則 clap 會拿它蓋掉 run 的說明
#[derive(clap::Args)]
struct AppleArgs {
    /// 體力不足時最多使用幾顆銅蘋果（赤銅，+10）：0–99，或 unlimited（不限）。回復量少的先用；預設都不使用
    #[arg(long, default_value = "0", value_parser = parse_limit)]
    copper_apples: FruitLimit,
    /// 最多使用幾顆藍蘋果（青銅，+40），或 unlimited
    #[arg(long, default_value = "0", value_parser = parse_limit)]
    blue_apples: FruitLimit,
    /// 最多使用幾顆銀蘋果（白銀，50%），或 unlimited
    #[arg(long, default_value = "0", value_parser = parse_limit)]
    silver_apples: FruitLimit,
    /// 最多使用幾顆金蘋果（黃金，全滿），或 unlimited
    #[arg(long, default_value = "0", value_parser = parse_limit)]
    gold_apples: FruitLimit,
}

#[derive(clap::Args)]
struct AiArgs {
    /// claude、gemini 或 local（OpenAI 相容端點）。API key 由環境變數 AIFGO_AI_KEY 或桌面 App 存的 key 提供
    #[arg(long, value_parser = parse_provider)]
    ai: Option<Provider>,
    #[arg(long, default_value = "")]
    model: String,
    #[arg(long, default_value = "http://127.0.0.1:1234/v1")]
    base_url: String,
}

impl AiArgs {
    fn config(self) -> Result<Option<AiConfig>> {
        let Some(provider) = self.ai else { return Ok(None) };
        let key = match std::env::var("AIFGO_AI_KEY") {
            Ok(k) => k,
            Err(_) if provider == Provider::Local => String::new(),
            Err(_) => aifgo_ai::load_key(provider).map_err(anyhow::Error::msg)?,
        };
        Ok(Some(AiConfig { provider, model: self.model, base_url: self.base_url, key }))
    }

    fn required(self) -> Result<AiConfig> {
        self.config()?.context("請用 --ai 指定 claude、gemini 或 local")
    }
}

fn parse_provider(s: &str) -> Result<Provider, String> {
    match s {
        "claude" => Ok(Provider::Claude),
        "gemini" => Ok(Provider::Gemini),
        "local" => Ok(Provider::Local),
        _ => Err("請使用 claude、gemini 或 local".into()),
    }
}

fn print_rules(r: &Rules, lesson: &Lesson, script: &str) {
    println!("AI 的理解：{}", r.summary);
    for k in &r.skip_steps {
        println!("  略過：{}（你寫的：「{}」）", lesson.steps[k.step].text, lesson.spoken[k.said].text);
    }
    let same = |b| if b { "要相同" } else { "不限" };
    println!("  助戰從者{}、助戰禮裝{}、隊伍（不含助戰）{}", same(r.same_servant), same(r.same_craft_essence), same(r.same_party));
    let n = |v: usize, unit: &str| if v == 0 { format!("每{unit}") } else { format!("第 {v} {unit}") };
    for c in &r.cards {
        println!("  指令卡（{}{}）：湊 {}（你寫的：「{}」）", n(c.wave, "波"), n(c.turn, "回合"), c.combo, lesson.spoken[c.said].text);
    }
    for w in &r.watch {
        println!("  注意（{}{}，{:?}）：{}（你寫的：「{}」）", n(w.wave, "波"), n(w.turn, "回合"), w.when, w.instruction, w.said.map_or("", |s| &lesson.spoken[s].text));
    }
    for u in &r.unclear {
        println!("  無法處理：{u}");
    }
    println!("  腳本：{script}");
}

fn parse_limit(s: &str) -> Result<FruitLimit, String> {
    if s == "unlimited" {
        return Ok(FruitLimit::Unlimited);
    }
    let n = s.parse().ok().filter(|n| *n <= 99);
    n.map(FruitLimit::Count).ok_or_else(|| "請輸入 0–99，或 unlimited（不限）".into())
}

fn parse_server(s: &str) -> Result<Server, String> {
    match s {
        "jp" => Ok(Server::Jp),
        "tw" => Ok(Server::Tw),
        _ => Err("請使用 jp 或 tw".into()),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let connect = || -> Result<AdbDevice> { Ok(AdbDevice::connect(find_adb()?, &cli.serial)?) };
    match cli.cmd {
        Cmd::Devices => {
            for d in list_devices(&find_adb()?)? {
                println!("{d}");
            }
        }
        Cmd::Check => {
            let mut d = connect()?;
            println!("連線：正常（{}）", cli.serial);
            let pkg = d.foreground_package()?;
            println!("前景 App：{}", pkg.as_deref().unwrap_or("未知"));
            let t = Instant::now();
            let shot = d.screenshot()?;
            println!("截圖：{}x{}，{} ms", shot.width(), shot.height(), t.elapsed().as_millis());
            let server = pkg.as_deref().and_then(Server::from_package).unwrap_or(Server::Jp);
            let tpl = Templates::load(server);
            let t = Instant::now();
            let found = screens::detect(&Frame::new(&shot)?, &tpl);
            let took = t.elapsed().as_millis();
            match found {
                Some((s, m)) => println!("畫面：{}（{:.3}，{took} ms）", s.label(), m.score),
                None => println!("畫面：認不出來（{took} ms）"),
            }
            match d.check_control() {
                Ok(()) => println!("點擊權限：正常"),
                Err(e) => bail!("點擊權限：{e}"),
            }
        }
        Cmd::Shot { path } => {
            connect()?.screenshot()?.save(&path).with_context(|| path.display().to_string())?;
            println!("已儲存 {}", path.display());
        }
        Cmd::Detect { file, server } => {
            let img = match file {
                Some(p) => image::open(&p).with_context(|| p.display().to_string())?.to_rgb8(),
                None => connect()?.screenshot()?,
            };
            let frame = Frame::new(&img)?;
            let mut v = screens::scores(&frame, &Templates::load(server));
            v.sort_by(|a, b| b.2.total_cmp(&a.2));
            for (s, t, score) in v {
                let mark = if score >= screens::MIN_SCORE { "✓" } else { " " };
                println!("{mark} {score:.3}  {}（{t:?}）", s.label());
            }
        }
        Cmd::Learn { out, keep } => {
            let mut dev = connect()?;
            let pkg = dev.foreground_package()?.unwrap_or_default();
            let Some(server) = Server::from_package(&pkg) else { bail!("前景不是日版或台版 FGO（目前是 {pkg}）") };
            let clock = SystemClock::default();
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            ctrlc::set_handler(move || c.store(true, Ordering::Relaxed))?;
            let mut touches = AdbTouches::start(&dev, clock)?;
            println!("開始錄製，請從關卡列表自己打一場（Ctrl+C 取消）");
            let demo = record::record(
                &mut dev,
                &mut touches,
                &clock,
                server,
                keep,
                &cancel,
                &mut |e| match e {
                    Event::Log(m) | Event::Warn(m) => println!("{m}"),
                    Event::Screen(s) => println!("畫面：{}", s.map_or("（未知）", |s| s.label())),
                    _ => {}
                },
            )
            .map_err(|e| anyhow::anyhow!(e.message()))?;
            demo.profile.save(&out).map_err(anyhow::Error::msg)?;
            println!("腳本：{}\n色卡順序：{}", demo.profile.script, demo.profile.color_order);
            for w in demo.warnings {
                println!("注意：{w}");
            }
            println!("已儲存 {}", out.display());
        }
        Cmd::Interpret { profile: path, apply, discard, ai } => {
            let mut p = Profile::load(&path).map_err(anyhow::Error::msg)?;
            if discard {
                p.apply(&Rules::default());
                p.script = p.lesson.script().to_string();
                p.save(&path).map_err(anyhow::Error::msg)?;
                println!("已改為照操作重播，不使用說明");
                return Ok(());
            }
            println!("{}\n", p.lesson.timeline());
            let mut ai = aifgo_ai::connect(ai.required()?).map_err(anyhow::Error::msg)?;
            let rules = p.lesson.interpret(ai.as_mut()).map_err(anyhow::Error::msg)?;
            p.apply(&rules);
            print_rules(&rules, &p.lesson, &p.script);
            if apply {
                p.save(&path).map_err(anyhow::Error::msg)?;
                println!("已套用並存檔");
            }
        }
        Cmd::Models { ai } => {
            for m in aifgo_ai::list_models(&ai.required()?).map_err(anyhow::Error::msg)? {
                let vision = match m.vision {
                    Some(true) => "可以看圖",
                    Some(false) => "不能看圖",
                    None => "不確定能不能看圖",
                };
                println!("{}（{vision}）", m.id);
            }
        }
        Cmd::Run { runs, script, colors, profile, dry_run, apples, ai, first_support, skip_story, save_last, record } => {
            let profile = profile.map(|p| Profile::load(&p)).transpose().map_err(anyhow::Error::msg)?;
            let mut dev = connect()?;
            let pkg = dev.foreground_package()?.unwrap_or_default();
            let Some(server) = Server::from_package(&pkg) else { bail!("前景不是日版或台版 FGO（目前是 {pkg}）") };
            let cfg = RunConfig {
                server,
                max_runs: runs,
                script: profile.as_ref().map_or(script, |p| p.script.clone()),
                color_order: profile.as_ref().map_or(colors, |p| p.color_order.clone()),
                support: match &profile {
                    Some(p) if p.support.is_some() => SupportMode::Demo,
                    _ if first_support => SupportMode::First,
                    _ => SupportMode::Manual,
                },
                skip_story,
                dry_run,
                copper_apples: apples.copper_apples,
                blue_apples: apples.blue_apples,
                silver_apples: apples.silver_apples,
                gold_apples: apples.gold_apples,
                ..Default::default()
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            ctrlc::set_handler(move || c.store(true, Ordering::Relaxed))?;
            let ai = aifgo_ai::ready(profile.as_ref(), || ai.config().map_err(|e| e.to_string()), &cancel, |m| println!("{m}"))
                .map_err(|e| anyhow::Error::msg(e.message))?;
            if let Some(d) = &record {
                std::fs::create_dir_all(d).with_context(|| d.display().to_string())?;
            }
            let mut last = None;
            let mut recorded_at = None;
            let start = Instant::now();
            let result = {
                let last = &mut last;
                let mut r = Runner::new(
                    Box::new(dev),
                    Box::new(SystemClock::default()),
                    cfg,
                    profile,
                    cancel,
                    Box::new(move |e| match e {
                        Event::Log(m) | Event::Warn(m) => println!("[{:>5.1}s] {m}", start.elapsed().as_secs_f32()),
                        Event::Screen(s) => {
                            println!("[{:>5.1}s] 畫面：{}", start.elapsed().as_secs_f32(), s.map_or("（未知）", |s| s.label()))
                        }
                        Event::Frame(f) => {
                            let now = start.elapsed();
                            if let Some(d) = &record {
                                if recorded_at.is_none_or(|t| now - t >= std::time::Duration::from_secs(1)) {
                                    recorded_at = Some(now);
                                    let path = d.join(format!("{:07.1}.jpg", now.as_secs_f32()));
                                    if let Err(e) = f.save(&path) {
                                        eprintln!("無法儲存 {}：{e}", path.display());
                                    }
                                }
                            }
                            *last = Some(f);
                        }
                        Event::Stats(_) => {}
                    }),
                )
                .map_err(|e| anyhow::anyhow!(e.message()))?
                .with_ai(ai);
                r.run()
            };
            if let (Some(p), Some(f)) = (save_last, last) {
                f.save(&p)?;
            }
            println!("完成 {} 場", result.1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_word_means_unlimited() {
        let limits = |args: &[&str]| {
            let cli = Cli::try_parse_from(["aifgo", "run"].iter().chain(args)).ok()?;
            let Cmd::Run { apples: a, .. } = cli.cmd else { unreachable!() };
            Some([a.copper_apples, a.blue_apples, a.silver_apples, a.gold_apples])
        };
        let none = FruitLimit::Count(0);
        assert_eq!(limits(&[]), Some([none; 4]));
        assert_eq!(
            limits(&["--copper-apples", "unlimited", "--gold-apples", "99"]),
            Some([FruitLimit::Unlimited, none, none, FruitLimit::Count(99)])
        );
        for bad in ["100", "-1", "", "all", "Unlimited", "1.5"] {
            assert_eq!(limits(&[&format!("--blue-apples={bad}")]), None, "{bad}");
        }
    }
}
