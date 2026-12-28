//! 錄製使用者示範。只截圖與讀取觸控，不會點擊遊戲。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::device::{Device, TouchSource};
use crate::learn::Learner;
use crate::lesson::Spoken;
use crate::profile::Profile;
use crate::runner::{Clock, Event, StopReason};
use crate::speech::Narration;
use crate::templates::Server;
use crate::vision::Frame;

const TIMEOUT: Duration = Duration::from_secs(40 * 60);
/// 戰鬥結束後讓使用者補充說明的時間。
const REMARKS: Duration = Duration::from_secs(20);
const KEEP_EVERY: Duration = Duration::from_millis(500);

pub struct Demo {
    pub profile: Profile,
    pub warnings: Vec<String>,
}

fn hear(new: Vec<Spoken>, all: &mut Vec<Spoken>, on_event: &mut dyn FnMut(Event)) {
    for s in new {
        on_event(Event::Log(format!("你說：{}", s.text)));
        all.push(s);
    }
}

fn listen(
    voice: &mut Option<&mut dyn Narration>,
    all: &mut Vec<Spoken>,
    on_event: &mut dyn FnMut(Event),
) -> Result<(), StopReason> {
    if let Some(v) = voice {
        hear(v.poll().map_err(StopReason::Demo)?, all, on_event);
    }
    Ok(())
}

/// 錄到戰鬥結算為止。`keep` 指定時會把畫面與點擊存到該資料夾，供檢查判讀結果。
pub fn record(
    dev: &mut dyn Device,
    touches: &mut dyn TouchSource,
    clock: &dyn Clock,
    server: Server,
    mut voice: Option<&mut dyn Narration>,
    keep: Option<PathBuf>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(Event),
) -> Result<Demo, StopReason> {
    let io = |e: std::io::Error| StopReason::Device(format!("無法儲存示範錄影：{e}"));
    if let Some(d) = &keep {
        std::fs::create_dir_all(d).map_err(io)?;
    }
    let mut touch_log = String::new();
    let mut learner = Learner::new(server);
    let start = clock.now();
    let (mut kept_at, mut checked_at) = (None, None);
    let mut shown = None;
    let mut waiting = vec![];
    let mut seen_touch = false;
    let mut spoken = vec![];
    // 開始前殘留的觸控不算
    touches.poll()?;
    while !learner.done() {
        if cancel.load(Ordering::Relaxed) {
            return Err(StopReason::Cancelled);
        }
        let now = clock.now();
        if now - start > TIMEOUT {
            return Err(StopReason::Stuck("示範超過 40 分鐘還沒結束".into()));
        }
        if checked_at.is_none_or(|t| now - t > Duration::from_secs(5)) {
            checked_at = Some(now);
            let pkg = dev.foreground_package()?;
            if !pkg.as_deref().is_some_and(|p| server.packages().contains(&p)) {
                return Err(StopReason::WrongApp(pkg.unwrap_or_else(|| "未知".into())));
            }
        }
        let shot_at = clock.now();
        let shot = dev.screenshot()?;
        waiting.extend(touches.poll()?);
        // 截圖開始後的點擊，要用這張畫面來判讀
        let (before, after): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|t| t.at <= shot_at);
        waiting = after;
        if keep.is_some() {
            for t in &before {
                touch_log += &format!("{:.3} {:?} {:?} {}ms\n", (t.at.saturating_sub(start)).as_secs_f32(), t.from, t.to, t.held.as_millis());
            }
        }
        seen_touch |= !before.is_empty();
        let taps: Vec<_> = before
            .iter()
            .filter_map(|t| Some((t.at.saturating_sub(start).as_secs_f32(), t.as_tap()?)))
            .collect();
        listen(&mut voice, &mut spoken, on_event)?;
        let had_taps = !taps.is_empty();
        let step = learner.step(taps, Frame::new(&shot)?);
        for n in learner.take_notes() {
            on_event(Event::Log(n));
        }
        if let Some(d) = &keep {
            if had_taps || kept_at.is_none_or(|t| shot_at - t >= KEEP_EVERY) {
                kept_at = Some(shot_at);
                let name = format!("{:08.2}.jpg", (shot_at - start).as_secs_f32());
                image::imageops::thumbnail(&shot, 1280, 720)
                    .save(d.join(name))
                    .map_err(|e| StopReason::Device(format!("無法儲存示範錄影：{e}")))?;
                std::fs::write(d.join("touches.txt"), &touch_log).map_err(io)?;
            }
        }
        on_event(Event::Frame(Arc::new(shot)));
        step.map_err(|e| StopReason::Demo(e.message().into()))?;
        if learner.screen() != shown {
            shown = learner.screen();
            on_event(Event::Screen(shown));
        }
        clock.sleep(Duration::from_millis(20));
    }
    if !seen_touch {
        return Err(StopReason::Demo("整場都沒有讀到點擊，這台裝置可能不支援錄製示範".into()));
    }
    if let Some(v) = voice {
        on_event(Event::Log(format!("示範完成，還可以補充說明（{} 秒）", REMARKS.as_secs())));
        let until = clock.now() + REMARKS;
        while clock.now() < until && !cancel.load(Ordering::Relaxed) {
            listen(&mut Some(&mut *v), &mut spoken, on_event)?;
            clock.sleep(Duration::from_millis(200));
        }
        let rest = v.finish().map_err(StopReason::Demo)?;
        hear(rest, &mut spoken, on_event);
    }
    let (mut profile, warnings) = learner.finish();
    let t0 = start.as_secs_f32();
    profile.lesson.spoken =
        spoken.into_iter().map(|s| Spoken { start: s.start - t0, end: s.end - t0, ..s }).collect();
    Ok(Demo { profile, warnings })
}
