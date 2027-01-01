//! AiFGO 共用核心：裝置控制、畫面辨識、戰鬥腳本與刷關流程。
//!
//! 座標一律使用 2560x1440 的「腳本座標」，樣板圖以 1280x720 為基準。

pub mod adb;
pub mod ai;
pub mod cards;
pub mod device;
pub mod faces;
pub mod geom;
pub mod journal;
pub mod learn;
pub mod lesson;
pub mod locations;
pub mod profile;
pub mod record;
pub mod runner;
pub mod screens;
pub mod script;
pub mod stage;
pub mod templates;
pub mod vision;

pub use device::{Device, DeviceError, Touch, TouchSource};
pub use ai::Ai;
pub use journal::Journal;
pub use lesson::{Lesson, Rules};
pub use profile::Profile;
pub use runner::{Clock, Event, FruitLimit, RunConfig, Runner, StopReason, SupportMode, SystemClock};
pub use screens::Screen;
pub use templates::Server;
