//! 以日版實機截圖（只保留辨識區域）驗證樣板。

use aifgo_core::cards::{read_cards, Affinity, CardType::*};
use aifgo_core::faces::Likeness;
use aifgo_core::geom::{pt, rg, Region};
use aifgo_core::screens::{detect, is_screen};
use aifgo_core::learn::Learner;
use aifgo_core::profile::{SupportPick, Thumb};
use aifgo_core::templates::{Fruit, GoldApple, Templates, Tpl};
use aifgo_core::vision::Frame;
use aifgo_core::{locations as loc, Profile, Screen, Server, StopReason};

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
    let mut pick = l.finish().0;
    (pick.same_servant, pick.same_craft_essence) = (true, true);
    assert!(pick.support.is_some(), "應該記住助戰");
    let row = |f: &str| pick.find_support(&frame(f), &t).map(|m| m.region.y);
    assert!((800..860).contains(&row("jp_support_list.jpg").unwrap()));
    assert!((370..420).contains(&row("jp_support_scrolled.jpg").unwrap()));
}

fn thumb(name: &str) -> Thumb {
    let path = format!("{}/tests/fixtures/{name}.png", env!("CARGO_MANIFEST_DIR"));
    Thumb(image::open(&path).expect(&path).to_luma8())
}

/// 實機示範的隊伍：第 5 位是助戰，第 6 位是空格。
fn real_party() -> Profile {
    let mut p = Learner::new(Server::Jp).finish().0;
    p.party = (0..6).map(|i| thumb(&format!("jp_party_slot_{i}"))).collect();
    p.support = Some(SupportPick { servant: thumb("jp_support_servant"), ce: thumb("jp_support_servant"), class_tab: None });
    p
}

/// 依序放上六格頭像的隊伍畫面。
fn party_frame(slots: [&Thumb; 6]) -> Frame {
    let mut img = image::RgbImage::from_pixel(1280, 720, image::Rgb([40; 3]));
    for (i, t) in slots.into_iter().enumerate() {
        let r = loc::party_member(i);
        let rgb = image::DynamicImage::from(t.0.clone()).to_rgb8();
        image::imageops::replace(&mut img, &rgb, (r.x / 2) as i64, (r.y / 2) as i64);
    }
    Frame::new(&img).unwrap()
}

#[test]
fn finds_the_support_slot_in_the_party() {
    let p = real_party();
    let scores = p.support_slot_scores();
    println!("{scores:?}");
    assert_eq!(p.support_slots(), [4]);
    assert!(scores[4] > 0.95 && [0, 1, 2, 3, 5].iter().all(|&i| scores[i] < 0.6), "{scores:?}");

    // 隊伍裡沒有示範的助戰
    let mut unknown = p.clone();
    unknown.party[4] = p.party[1].clone();
    assert_eq!(unknown.support_slots(), [0, 1, 2, 3, 4, 5]);
    // 自己也帶了同一位
    let mut twins = p.clone();
    twins.party[1] = p.party[4].clone();
    assert_eq!(twins.support_slots(), [1, 4]);
    // 沒有錄到助戰
    assert_eq!(Profile { support: None, ..p }.support_slots(), [0, 1, 2, 3, 4, 5]);
}

#[test]
fn party_check_ignores_only_the_support() {
    let p = real_party();
    let t = &p.party;
    let shown = |change: &[(usize, usize)]| {
        let mut slots = [&t[0], &t[1], &t[2], &t[3], &t[4], &t[5]];
        for &(at, who) in change {
            slots[at] = &t[who];
        }
        party_frame(slots)
    };
    const NONE: [usize; 0] = [];
    let wrong = |change: &[(usize, usize)]| p.party_mismatch(&shown(change));
    assert_eq!(wrong(&[]), NONE);
    assert_eq!(wrong(&[(4, 2)]), NONE, "助戰不同沒關係");
    for own in [0, 1, 2, 3] {
        assert_eq!(wrong(&[(own, 4)]), [own], "助戰相同，自己的第 {own} 格不同");
        assert_eq!(wrong(&[(own, 5)]), [own], "少了一位");
    }
    assert_eq!(wrong(&[(5, 0)]), [5], "空格變成有人");
    assert_eq!(wrong(&[(0, 1), (3, 2), (4, 2)]), [0, 3]);
    assert_eq!(StopReason::WrongParty(vec![0, 3]).message().find("第 1、4 位"), Some("隊伍".len()));

    // 自己的第 2 位和助戰是同一位：兩格之中容許一格不符，其他格照樣要相符
    let mut twins = p.clone();
    twins.party[1] = t[4].clone();
    let twins_wrong = |change: &[(usize, usize)]| twins.party_mismatch(&shown(&[&[(1, 4)], change].concat()));
    assert_eq!(twins_wrong(&[]), NONE);
    assert_eq!(twins_wrong(&[(4, 2)]), NONE);
    assert_eq!(twins_wrong(&[(0, 2)]), [0]);
    assert_eq!(twins_wrong(&[(4, 2), (0, 2)]), [0]);
    assert_eq!(twins_wrong(&[(5, 0)]), [5]);
    assert_eq!(twins_wrong(&[(1, 0), (4, 2)]), [1, 4]);
    assert_eq!(twins_wrong(&[(1, 0), (3, 0), (4, 2)]), [1, 3, 4]);

    // 認不出助戰格時，容許一格不符
    let mut old = p.clone();
    old.support = None;
    assert_eq!(old.party_mismatch(&shown(&[(0, 1)])), NONE);
    assert_eq!(old.party_mismatch(&shown(&[(0, 1), (3, 2)])), [0, 3]);
    // 不檢查隊伍
    old.same_party = false;
    assert_eq!(old.party_mismatch(&shown(&[(0, 1), (3, 2)])), NONE);
}

/// 只保留辨識區塊的 AP 回復清單與金蘋果確認視窗，先改動再判讀。
fn recovery(name: &str, edit: impl FnOnce(&mut image::RgbImage)) -> Frame {
    let mut img = image::open(format!("{}/tests/fixtures/{name}.png", env!("CARGO_MANIFEST_DIR"))).unwrap().to_rgb8();
    edit(&mut img);
    Frame::new(&img).unwrap()
}

/// 改動腳本座標範圍內的像素。
fn change(img: &mut image::RgbImage, r: Region, f: impl Fn(u8) -> u8) {
    for y in r.y / 2..(r.y + r.h) / 2 {
        for x in r.x / 2..(r.x + r.w) / 2 {
            img.get_pixel_mut(x as u32, y as u32).0.iter_mut().for_each(|v| *v = f(*v));
        }
    }
}

/// 只留下人物的選卡畫面：檔名、可用的寶具、各張指令卡是幾號從者。w2 起 1 號換了人，w3 的 2、3 號都是金髮。
const FACES: [(&str, usize, [usize; 5]); 5] = [
    ("jp_faces_w1.jpg", 0, [2, 1, 3, 1, 1]),
    ("jp_faces_w2_1.jpg", 0, [1, 3, 2, 2, 2]),
    ("jp_faces_w2_5.jpg", 0, [1, 3, 2, 2, 2]),
    ("jp_faces_w3_1.jpg", 2, [2, 3, 3, 1, 1]),
    ("jp_faces_w3_4.jpg", 2, [2, 3, 3, 1, 1]),
];

#[test]
fn matches_cards_to_the_np_servant() {
    let (mut same, mut other) = (1f32, 0f32);
    for (file, np, who) in FACES {
        let l = Likeness::read(&frame(file), np);
        for i in 0..5 {
            let pairs = (0..i).map(|j| (who[i] == who[j], l.cards[i][j]));
            for (is_same, s) in pairs.chain([(who[i] == np + 1, l.np[i])]) {
                if is_same { same = same.min(s) } else { other = other.max(s) }
            }
        }
        let want: Vec<_> = (0..5).filter(|&i| who[i] == np + 1).collect();
        assert_eq!(l.mates(), Some(want), "{file}: {l:?}");
    }
    println!("同一位最低 {same:.2}，不同位最高 {other:.2}");
    assert!(same > 0.6 && other < 0.2, "{same} {other}");
}

#[test]
fn does_not_guess_without_a_readable_np_card() {
    for (file, np, _) in FACES {
        // 其他位置沒有寶具卡
        for k in (0..3).filter(|&k| k != np) {
            assert_eq!(Likeness::read(&frame(file), k).mates(), None, "{file} {k}");
        }
        let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
        let mut img = image::open(path).unwrap().to_rgb8();
        change(&mut img, loc::np_face(np).pad(20), |_| 0);
        assert_eq!(Likeness::read(&Frame::new(&img).unwrap(), np).mates(), None, "{file}");
    }
    for k in 0..3 {
        assert_eq!(Likeness::read(&frame("jp_cards.jpg"), k).mates(), None, "jp_cards {k}");
    }
}

const GOLD_ROW: Region = rg(880, 530, 400, 250);

#[test]
fn finds_only_the_gold_apple_row() {
    let apple = GoldApple::load(Server::Jp).unwrap();
    assert!(GoldApple::load(Server::Tw).is_none());
    let list = recovery("jp_recovery_list", |_| {});
    let (p, lit) = apple.in_list(&list).unwrap();
    assert!(GOLD_ROW.contains(p) && lit, "{p:?}");

    let score = |y| list.best(apple.images()[0], rg(880, y, 400, 110)).unwrap().score;
    let (quartz, gold, silver) = (score(240), score(530), score(825));
    println!("聖晶石 {quartz:.3}、金 {gold:.3}、銀 {silver:.3}");
    assert!(gold > 0.95 && silver < 0.75 && quartz < 0.5);

    // 用完時變暗：認得出來，但不能用
    let dark = recovery("jp_recovery_list", |i| change(i, GOLD_ROW, |v| (v as f32 * 0.45) as u8));
    assert!(!apple.in_list(&dark).unwrap().1);
    // 沒有金蘋果那一列時，不可改選銀蘋果或聖晶石
    assert_eq!(apple.in_list(&recovery("jp_recovery_list", |i| change(i, GOLD_ROW, |_| 0))), None);
}

#[test]
fn confirms_only_one_gold_apple() {
    let apple = GoldApple::load(Server::Jp).unwrap();
    let t = Templates::load(Server::Jp);
    let list = recovery("jp_recovery_list", |_| {});
    let confirm = recovery("jp_recovery_confirm", |_| {});
    let ok = apple.ok_button(&confirm).unwrap();
    assert!((1600..1760).contains(&ok.x) && (1090..1160).contains(&ok.y), "{ok:?}");

    // 兩個畫面不可混淆。確認視窗背後露出關卡列表的 MENU，也不可當成關卡列表
    assert_eq!(detect(&list, &t).unwrap().0, Screen::Stamina);
    assert_eq!(detect(&confirm, &t).unwrap().0, Screen::Confirm);
    assert!(is_screen(&confirm, &t, Screen::Menu));
    assert_eq!((apple.ok_button(&list), apple.in_list(&confirm)), (None, None));

    // 每個條件缺一不可：黄金、數量、決定
    let line = rg(780, 370, 720, 106);
    let hidden = |r| apple.ok_button(&recovery("jp_recovery_confirm", |i| change(i, r, |_| 60)));
    assert_eq!(hidden(line), None);
    assert_eq!(hidden(rg(836, 370, 150, 106)), None, "看不到「黄金」");
    assert_eq!(hidden(rg(1290, 370, 60, 106)), None, "看不到「1」");
    assert_eq!(hidden(loc::RECOVERY_OK), None);
    // 把「黄金」換成清單中「白銀」的字樣
    let silver = recovery("jp_recovery_confirm", |i| {
        let src = image::open(format!("{}/tests/fixtures/jp_recovery_list.png", env!("CARGO_MANIFEST_DIR"))).unwrap().to_rgb8();
        let word = image::imageops::crop_imm(&src, 456, 423, 58, 34).to_image();
        let word = image::imageops::resize(&word, 75, 44, image::imageops::FilterType::Triangle);
        image::imageops::replace(i, &word, 420, 196);
    });
    println!("換成白銀 {:.3}", silver.best(apple.images()[1], loc::RECOVERY_CONFIRM).unwrap().score);
    assert_eq!(apple.ok_button(&silver), None);
    // 合成圖：數量改成 5。整行仍有 0.92，要靠逐字比對擋下
    let five = recovery("jp_recovery_confirm", |i| {
        let line = image::open(format!("{}/tests/fixtures/jp_recovery_five.png", env!("CARGO_MANIFEST_DIR"))).unwrap().to_rgb8();
        image::imageops::replace(i, &line, 390, 185);
    });
    assert!(five.best(apple.images()[1], loc::RECOVERY_CONFIRM).unwrap().score > 0.9);
    assert_eq!(apple.ok_button(&five), None);
    // 按鈕變暗
    let dim = |v| (v as f32 * 0.45) as u8;
    assert_eq!(apple.ok_button(&recovery("jp_recovery_confirm", |i| change(i, loc::RECOVERY_OK, dim))), None);
}

#[test]
fn other_screens_are_not_apple_dialogs() {
    let apple = GoldApple::load(Server::Jp).unwrap();
    for file in ["jp_menu.png", "jp_support.jpg", "jp_party.jpg", "jp_battle.jpg", "jp_cards.jpg", "jp_result.jpg",
        "jp_drops.jpg", "jp_confirm.jpg", "jp_quests_a.jpg", "jp_quests_b.jpg", "jp_quests_c.jpg",
        "jp_support_list.jpg", "jp_support_scrolled.jpg", "jp_fruit_copper.png"]
    {
        let f = frame(file);
        assert_eq!((apple.in_list(&f), apple.ok_button(&f)), (None, None), "{file}");
    }
}

const LISTS: [&str; 2] = ["jp_recovery_scrolled", "jp_recovery_scrolled_menu"];
const COUNTS: [(&str, Fruit, u32); 3] =
    [("jp_fruit_copper", Fruit::Copper, 3), ("jp_fruit_blue", Fruit::Blue, 1), ("jp_fruit_silver", Fruit::Silver, 1)];

#[test]
fn tells_fruits_apart() {
    let t = Templates::load(Server::Jp);
    let r = t.recovery.as_ref().unwrap();
    assert!(Templates::load(Server::Tw).recovery.is_none());
    // 每一列的名稱：正確的分數與最接近的錯誤分數
    let check = |what: &str, f: &Frame, area: Region, want: Fruit| {
        let score = |k: Fruit| f.best(r.name(k), area).unwrap().score;
        let wrong = Fruit::ALL.into_iter().filter(|&k| k != want).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap();
        println!("{what} {}：{:.3}，最接近的錯誤是{} {:.3}", want.name(), score(want), wrong.name(), score(wrong));
        assert!(score(want) > 0.95 && score(wrong) < 0.9);
        for k in Fruit::ALL {
            assert_eq!(f.find_text(r.name(k), area, 0.9).is_some(), k == want, "{what} {k:?}");
        }
    };
    let row = |y| rg(880, y, 400, 120);
    for file in LISTS {
        let f = frame(&format!("{file}.png"));
        for (y, k) in [(280, Fruit::Silver), (575, Fruit::Blue), (870, Fruit::Copper)] {
            check(file, &f, row(y), k);
            let (p, lit) = r.in_list(&f, k).unwrap();
            assert!(row(y).contains(p) && lit);
        }
        assert_eq!(r.in_list(&f, Fruit::Gold), None);
        let dark = recovery(file, |i| change(i, row(870), |v| (v as f32 * 0.45) as u8));
        assert!(!r.in_list(&dark, Fruit::Copper).unwrap().1);
    }
    let top = frame("jp_recovery_list.png");
    check("jp_recovery_list", &top, row(530), Fruit::Gold);
    check("jp_recovery_list", &top, row(825), Fruit::Silver);
    for (file, k, _) in COUNTS {
        check(file, &frame(&format!("{file}.png")), loc::FRUIT_NAME, k);
    }
}

#[test]
fn a_cut_off_row_is_not_used() {
    let t = Templates::load(Server::Jp);
    let r = t.recovery.as_ref().unwrap();
    // 整個清單往下移，赤銅的名稱還在，但下半列已經看不到
    let moved = recovery("jp_recovery_scrolled", |i| {
        let rows = image::imageops::crop_imm(i, 440, 104, 200, 400).to_image();
        change(i, rg(880, 208, 400, 900), |_| 0);
        image::imageops::replace(i, &rows, 440, 124);
    });
    assert_eq!(r.in_list(&moved, Fruit::Copper), None);
    assert!(r.in_list(&moved, Fruit::Blue).is_some());
}

#[test]
fn reads_only_known_amounts() {
    let t = Templates::load(Server::Jp);
    let r = t.recovery.as_ref().unwrap();
    for (file, k, n) in COUNTS {
        let f = frame(&format!("{file}.png"));
        for other in Fruit::ALL {
            assert_eq!(r.confirm(&f, other).map(|c| c.0), (other == k).then_some(n), "{file} {other:?}");
        }
        let (_, ok) = r.confirm(&f, k).unwrap();
        assert!((1600..1760).contains(&ok.x) && (1130..1200).contains(&ok.y), "{ok:?}");
        let cancel = r.cancel_button(&f).unwrap();
        assert!((800..960).contains(&cancel.x) && (1130..1200).contains(&cancel.y), "{cancel:?}");
    }
    let digits = r.digits();
    for (n, img) in digits {
        for (m, tpl) in digits.iter().filter(|d| d.0 != *n) {
            let s = aifgo_core::vision::match_best(img, tpl).unwrap().0;
            assert!(s < 0.75, "{n} 像 {m}：{s}");
        }
    }

    // 把數字換掉
    let put = |cells: &[&image::GrayImage]| {
        recovery("jp_fruit_copper", |i| {
            // 每多一位數，兩邊各移半個字
            let wide = 10 * (cells.len() as i64 - 1);
            let left = image::imageops::crop_imm(i, 470, 346, 284, 44).to_image();
            let right = image::imageops::crop_imm(i, 774, 346, 36, 44).to_image();
            image::imageops::replace(i, &left, 470 - wide, 346);
            image::imageops::replace(i, &right, 774 + wide, 346);
            for (k, c) in cells.iter().enumerate() {
                let c = image::DynamicImage::from((*c).clone()).to_rgb8();
                image::imageops::replace(i, &c, 754 - wide + 20 * k as i64, 355);
            }
        })
    };
    let digit = |n: u32| &digits.iter().find(|d| d.0 == n).unwrap().1;
    let count = |cells: &[&image::GrayImage]| r.confirm(&put(cells), Fruit::Copper).map(|c| c.0);
    for (n, img) in digits {
        assert_eq!(count(&[img]), Some(*n));
    }
    // 兩位數
    assert_eq!(count(&[digit(1), digit(3)]), None);
    assert_eq!(count(&[digit(3), digit(1)]), None);
    assert_eq!(count(&[digit(1), digit(1)]), None);
    assert_eq!(count(&[digit(1), digit(2)]), None);

    // 每個條件缺一不可：標題、名稱、數量、決定
    for area in [loc::FRUIT_TITLE, loc::FRUIT_NAME, loc::FRUIT_COUNT, loc::FRUIT_OK] {
        assert_eq!(r.confirm(&recovery("jp_fruit_copper", |i| change(i, area, |_| 60)), Fruit::Copper), None);
    }
    let dim = recovery("jp_fruit_copper", |i| change(i, loc::FRUIT_OK, |v| (v as f32 * 0.45) as u8));
    assert_eq!(r.confirm(&dim, Fruit::Copper), None);
}

/// 實機「消費数：N個」那一行，由上到下是這些數量。1 和 3 在 [`COUNTS`] 的畫面裡。
const DIGIT_ROWS: [u32; 8] = [2, 4, 5, 6, 7, 8, 9, 10];

#[test]
fn reads_every_real_amount() {
    let t = Templates::load(Server::Jp);
    let r = t.recovery.as_ref().unwrap();
    let path = format!("{}/tests/fixtures/jp_count_digit_rows.png", env!("CARGO_MANIFEST_DIR"));
    let rows = image::open(path).unwrap().to_rgb8();
    let shots = DIGIT_ROWS.iter().enumerate().map(|(i, &n)| {
        let row = image::imageops::crop_imm(&rows, 0, 44 * i as u32, 360, 44).to_image();
        (n, Fruit::Copper, "jp_fruit_copper", Some(row))
    });
    let shots = shots.chain(COUNTS.map(|(file, k, n)| (n, k, file, None)));
    let mut seen = vec![];
    println!("數量：正確的分數、最像的其他數字");
    for (n, fruit, file, row) in shots {
        let base = |i: &mut image::RgbImage| {
            if let Some(row) = &row {
                image::imageops::replace(i, row, 460, 346);
            }
        };
        let want = (n < 10).then_some(n);
        let f = recovery(file, base);
        assert_eq!(r.confirm(&f, fruit).map(|c| c.0), want, "{file} {n}");
        let label = f.best(r.images()[2], loc::FRUIT_COUNT).unwrap().region;
        let mut scores: Vec<_> =
            r.digits().iter().map(|(d, t)| (f.best(t, loc::fruit_digit(label)).unwrap().score, *d)).collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        if want.is_some() {
            assert!(scores[0].1 == n && scores[0].0 > 0.95 && scores[1].0 < 0.75, "{n}: {scores:?}");
            println!("{n}：{:.3}、{} 的 {:.3}", scores[0].0, scores[1].1, scores[1].0);
            seen.push(n);
        }

        // 平移整行，或只平移數字；含半個像素。只能讀對或讀不出
        let (line, digit) = ((460u32, 346u32, 360u32, 44u32), (label.x as u32 / 2 + 219, 353, 24, 32));
        let mut read = 0;
        for (at, (x, y, w, h)) in [("整行", line), ("數字", digit)] {
            for (dx, dy) in (-4i32..=4).flat_map(|x| (-4i32..=4).map(move |y| (x, y))) {
                let moved = recovery(file, |i| {
                    base(i);
                    let old = i.clone();
                    let px = |x: i32, y: i32| old.get_pixel(x as u32, y as u32).0[0] as u32;
                    for (x, y) in (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))) {
                        // 以半個像素為單位往回取樣
                        let (sx, sy) = (2 * x as i32 - dx, 2 * y as i32 - dy);
                        let (x0, y0, x1, y1) = (sx >> 1, sy >> 1, (sx + 1) >> 1, (sy + 1) >> 1);
                        let v = (px(x0, y0) + px(x1, y0) + px(x0, y1) + px(x1, y1) + 2) / 4;
                        i.put_pixel(x, y, image::Rgb([v as u8; 3]));
                    }
                });
                let got = r.confirm(&moved, fruit).map(|c| c.0);
                assert!(got.is_none() || got == want, "{file} {n} {at}平移 {dx},{dy}（半像素）讀成 {got:?}");
                // 整行移動整數像素時一定要讀得出來
                if at == "整行" && dx % 2 == 0 && dy % 2 == 0 {
                    assert_eq!(got, want, "{file} {n} {dx},{dy}");
                }
                read += got.is_some() as u32;
            }
        }
        println!("    平移 162 種，讀對 {read} 種");
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn recovery_windows_are_not_mixed_up() {
    let t = Templates::load(Server::Jp);
    let r = t.recovery.as_ref().unwrap();
    for file in LISTS {
        assert_eq!(detect(&frame(&format!("{file}.png")), &t).unwrap().0, Screen::Stamina, "{file}");
    }
    for (file, ..) in COUNTS {
        let f = frame(&format!("{file}.png"));
        assert_eq!(detect(&f, &t).unwrap().0, Screen::FruitCount, "{file}");
        // 底部文字和一般確認視窗相同，但不可當成一般確認視窗
        assert!(f.best(t.get(Tpl::Confirm), loc::CONFIRM).unwrap().score > 0.8);
        assert!(!is_screen(&f, &t, Screen::Confirm) && !is_screen(&f, &t, Screen::Stamina));
    }
    println!("分數：清單標題、數量視窗標題");
    let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    for e in std::fs::read_dir(dir).unwrap() {
        let file = e.unwrap().file_name().into_string().unwrap();
        // 頭像與文字片段不是整張畫面
        if ["slot", "servant.png", "digit", "five"].iter().any(|s| file.contains(s)) {
            continue;
        }
        let f = frame(&file);
        let s = [f.best(r.images()[0], loc::RECOVERY_TITLE), f.best(r.images()[1], loc::FRUIT_TITLE)].map(|m| m.unwrap().score);
        println!("{file:32} {s:.2?}");
        let (list, count) = (file.contains("scrolled") && file.contains("recovery"), file.contains("fruit"));
        assert!((s[0] > 0.9) == list && (s[1] > 0.9) == count, "{file}: {s:?}");
        assert!((list || s[0] < 0.6) && (count || s[1] < 0.6), "{file}: {s:?}");
        assert_eq!(is_screen(&f, &t, Screen::FruitCount), count, "{file}");
        if !count {
            assert!([Fruit::Copper, Fruit::Blue, Fruit::Silver].iter().all(|&k| r.confirm(&f, k).is_none()), "{file}");
        }
    }
}

#[test]
fn recognizes_battle_dialogs() {
    let t = Templates::load(Server::Jp);
    let d = t.dialogs.as_ref().unwrap();
    let (target, status) = (frame("jp_select_target.png"), frame("jp_servant_status.png"));
    assert_eq!(detect(&target, &t).unwrap().0, Screen::SelectTarget);
    assert!(target.best(t.get(Tpl::Battle), loc::BATTLE).unwrap().score > 0.8, "背後的 Attack 仍看得到");
    assert!(is_screen(&target, &t, Screen::SelectTarget) && !is_screen(&target, &t, Screen::Battle));
    let (screen, close) = detect(&status, &t).unwrap();
    let p = close.region.center();
    assert_eq!(screen, Screen::ServantStatus);
    assert!((p.x - 2174).abs() < 10 && (p.y - 124).abs() < 10, "{p:?}");
    assert!(d.select_target(&status).is_none() && d.servant_status(&target).is_none());

    // 狀態視窗的三個條件缺一不可
    let [title, tab, effects, x] = d.images();
    let areas = [(title, loc::TARGET_TITLE), (tab, loc::STATUS_TAB), (effects, loc::EFFECTS_TAB), (x, loc::STATUS_CLOSE)];
    for (_, area) in &areas[1..] {
        assert_eq!(detect(&recovery("jp_servant_status", |i| change(i, *area, |_| 60)), &t), None);
    }
    // 標題不同的選擇視窗不算
    let other = recovery("jp_select_target", |i| change(i, rg(966, 330, 116, 110), |_| 20));
    assert!(d.select_target(&other).is_none());

    println!("分數：標題、ステータス、状態変化、✕");
    for file in ["jp_select_target.png", "jp_servant_status.png", "jp_menu.png", "jp_support.jpg", "jp_party.jpg",
        "jp_battle.jpg", "jp_cards.jpg", "jp_result.jpg", "jp_drops.jpg", "jp_confirm.jpg", "jp_quests_a.jpg",
        "jp_quests_b.jpg", "jp_quests_c.jpg", "jp_support_list.jpg", "jp_support_scrolled.jpg",
        "jp_recovery_list.png", "jp_recovery_confirm.png"]
    {
        let f = frame(file);
        let s = areas.map(|(i, r)| f.best(i, r).unwrap().score);
        println!("{file:26} {s:.2?}");
        if !file.contains("select_target") && !file.contains("servant_status") {
            assert!(s.iter().all(|&v| v < 0.65), "{file}: {s:?}");
            assert!(d.select_target(&f).is_none() && d.servant_status(&f).is_none(), "{file}");
        }
    }
    // 台版沒有素材，照舊
    assert!(Templates::load(Server::Tw).dialogs.is_none());
}

#[test]
fn recognizes_confirm_dialog() {
    let t = Templates::load(Server::Jp);
    let found = |f: &str| frame(f).best(t.get(Tpl::Confirm), loc::CONFIRM).unwrap().score;
    assert!(found("jp_confirm.jpg") > 0.9);
    assert!(found("jp_support_list.jpg") < 0.5);
}
