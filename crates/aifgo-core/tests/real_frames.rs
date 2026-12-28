//! 以日版實機截圖（只保留辨識區域）驗證樣板。

use aifgo_core::cards::{read_cards, Affinity, CardType::*};
use aifgo_core::screens::detect;
use aifgo_core::geom::pt;
use aifgo_core::learn::Learner;
use aifgo_core::templates::{Templates, Tpl};
use aifgo_core::vision::Frame;
use aifgo_core::{locations as loc, Profile, Screen, Server};

fn frame(name: &str) -> Frame {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    Frame::new(&image::open(&path).expect(&path).to_rgb8()).unwrap()
}

#[test]
fn recognizes_jp_screens() {
    let t = Templates::load(Server::Jp);
    for (file, want) in [
        ("jp_menu.png", Screen::Menu),
        ("jp_support.jpg", Screen::Support),
        ("jp_party.jpg", Screen::Party),
        ("jp_battle.jpg", Screen::Battle),
        ("jp_result.jpg", Screen::Result),
        ("jp_drops.jpg", Screen::Drops),
    ] {
        let (got, m) = detect(&frame(file), &t).unwrap_or_else(|| panic!("{file} 認不出來"));
        assert_eq!(got, want, "{file}");
        assert!(m.score > 0.85, "{file}: {}", m.score);
    }
}

#[test]
fn reads_jp_command_cards() {
    let hand = read_cards(&frame("jp_cards.jpg"), &Templates::load(Server::Jp));
    let kinds: Vec<_> = hand.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [Arts, Buster, Buster, Buster, Arts].map(Some));
    assert!(hand.iter().all(|c| c.affinity == Affinity::Weak && !c.stunned));
}

/// 在列表中點 `y`（腳本座標）的那一關，應該能在其他捲動位置找回同一關，且不會認成別關。
#[test]
fn finds_the_demonstrated_quest_after_scrolling() {
    let learn = |file: &str, y: i32| {
        let mut l = Learner::new(Server::Jp);
        l.step(vec![], with_menu(file)).unwrap();
        l.step(vec![(0.0, pt(1850, y))], with_menu(file)).unwrap();
        l.finish().0
    };
    // a: 高難度(y370) Lv20(y745)；b: Lv20(y390) Lv40(y765)；c: 另外三關
    let lv20 = learn("jp_quests_a.jpg", 745);
    let hard = learn("jp_quests_a.jpg", 370);
    let lv40 = learn("jp_quests_b.jpg", 765);
    let at = |p: &Profile, f: &str| p.find_quest(&frame(f)).map(|m| m.region.y);
    assert!((250..350).contains(&at(&lv20, "jp_quests_b.jpg").unwrap()));
    assert_eq!(at(&hard, "jp_quests_b.jpg"), None);
    for p in [&lv20, &hard, &lv40] {
        assert_eq!(at(p, "jp_quests_c.jpg"), None);
    }
    // 存檔再讀回來仍然相同
    let json = serde_json::to_string(&lv20).unwrap();
    assert_eq!(serde_json::from_str::<Profile>(&json).unwrap(), lv20);
}

fn with_menu(file: &str) -> Frame {
    let open = |n: &str| image::open(format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap().to_rgb8();
    let mut img = open(file);
    let menu = image::imageops::crop_imm(&open("jp_menu.png"), 1640, 920, 280, 160).to_image();
    image::imageops::replace(&mut img, &menu, 1640, 920);
    Frame::new(&img).unwrap()
}

#[test]
fn finds_the_demonstrated_support_after_scrolling() {
    let t = Templates::load(Server::Jp);
    let mut l = Learner::new(Server::Jp);
    l.step(vec![], frame("jp_support_list.jpg")).unwrap();
    // 第二列
    l.step(vec![(0.0, pt(1200, 950))], frame("jp_support_list.jpg")).unwrap();
    let pick = l.finish().0;
    assert!(pick.support.is_some(), "應該記住助戰");
    let row = |f: &str| pick.find_support(&frame(f), &t).map(|m| m.region.y);
    assert!((800..860).contains(&row("jp_support_list.jpg").unwrap()));
    assert!((370..420).contains(&row("jp_support_scrolled.jpg").unwrap()));
}

#[test]
fn recognizes_confirm_dialog() {
    let t = Templates::load(Server::Jp);
    let found = |f: &str| frame(f).best(t.get(Tpl::Confirm), loc::CONFIRM).unwrap().score;
    assert!(found("jp_confirm.jpg") > 0.9);
    assert!(found("jp_support_list.jpg") < 0.5);
}
