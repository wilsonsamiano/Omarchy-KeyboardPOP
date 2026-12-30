use super::*;
use crate::swipe::resample;
use crate::typing::tests::Keyboard;
use crate::typinglog::Random;

/// A view of this size, with what it types into
struct Hands {
    view: View,
    kb: Keyboard,
    now: i64,
}

impl Hands {
    fn new(width: f64, height: f64) -> Self {
        let (mut view, mut kb) = (View::new(), Keyboard::new());
        view.set_size(width, height, 0.0, &mut kb.typing);
        Self { view, kb, now: 100_000 }
    }

    fn at(&self, label: &str) -> Point {
        let key = self.view.keys.iter().find(|key| key.label.to_lowercase() == label || key.action == Action::Control(match label { "←" => "Left", "↑" => "Up", "↓" => "Down", _ => "" }));
        key.unwrap_or_else(|| panic!("no key {label}")).area.center()
    }

    fn later(&mut self, milliseconds: i64) {
        for _ in 0..milliseconds {
            self.now += 1;
            self.kb.time.set(self.now);
            self.view.tick(self.now, &mut self.kb.typing);
        }
        self.view.follow_shift(&mut self.kb.typing);
    }

    fn down(&mut self, finger: i32, at: Point) {
        self.view.down(finger, at, self.now, &mut self.kb.typing);
    }

    fn moved(&mut self, from: Point, to: Point, steps: i32) {
        for step in 1..=steps {
            self.later(4);
            self.view.moved(0, from + (to - from) * (f64::from(step) / f64::from(steps)), self.now, &mut self.kb.typing);
        }
    }

    fn up(&mut self, finger: i32, at: Point) {
        self.view.up(finger, at, self.now, &mut self.kb.typing);
        self.view.follow_shift(&mut self.kb.typing);
    }

    fn tap(&mut self, label: &str) {
        let at = self.at(label);
        self.down(0, at);
        self.later(50);
        self.up(0, at);
        self.later(100);
    }

    fn glide(&mut self, word: &str) {
        let points: Vec<Point> = word.chars().map(|letter| self.at(letter.encode_utf8(&mut [0; 4]))).collect();
        self.down(0, points[0]);
        for pair in points.windows(2) {
            self.moved(pair[0], pair[1], 8);
        }
        self.up(0, points[points.len() - 1]);
        self.later(100);
    }

    fn text(&self) -> &str {
        &self.kb.typing.sink.text
    }
}

#[test]
fn every_page_has_the_control_keys() {
    let mut hands = Hands::new(1200.0, 300.0);
    for page in [Page::Letters, Page::Numbers, Page::Symbols, Page::Emoji, Page::Numpad] {
        hands.view.set_page(page, &mut hands.kb.typing);
        let keys = &hands.view.keys;
        let mut names: Vec<_> = keys.iter().filter_map(|key| if let Action::Control(name) = key.action { Some(name) } else { None }).collect();
        names.sort();
        assert_eq!(names, ["Down", "Escape", "Left", "Right", "Tab", "Up"]);
        assert_eq!(keys[0].action, Action::Control("Escape"));
        assert!(keys.iter().all(|key| key.area.x >= 120.0 && key.area.right() <= 1080.0 && key.area.bottom() <= 300.0), "in the middle");
        assert!(keys.windows(2).all(|pair| !pair[0].area.overlaps(pair[1].area)));
    }
}

#[test]
fn the_number_pad_has_square_keys_in_the_middle() {
    for (width, height) in [(1200.0, 300.0), (853.0, 300.0), (420.0, 216.0), (420.0, 239.0), (420.0, 260.0)] {
        let mut hands = Hands::new(width, height);
        hands.view.set_page(Page::Numpad, &mut hands.kb.typing);
        assert_eq!(hands.view.keys.len(), 28);
        for key in &hands.view.keys {
            assert!(key.area.height > 40.0, "large enough to hit without looking");
            assert!((key.area.width - key.area.height).abs() < 0.01, "{} on {width}: {:?}", key.label, key.area);
        }
        assert!((hands.at("5").x - width / 2.0).abs() < GAP && hands.at("0").x == hands.at("5").x);
        // As on the lock screen: 1 at the top left, 0 below 8
        assert!(hands.at("1").y < hands.at("4").y && hands.at("4").y < hands.at("7").y && hands.at("7").y < hands.at("0").y);
        for digit in ["2", "5", "8", "0"] {
            hands.tap(digit);
        }
        assert_eq!(hands.text(), "2580");
    }
}

#[test]
fn a_held_arrow_repeats() {
    let mut hands = Hands::new(1200.0, 300.0);
    hands.tap("←");
    assert_eq!(hands.kb.typing.sink.combos, ["0+Left"], "a tap is one press");
    let at = hands.at("←");
    hands.down(0, at);
    hands.later(700);
    hands.up(0, at);
    assert_eq!(hands.kb.typing.sink.combos.len(), 1 + 5);
}

#[test]
fn glides_type_words_and_are_logged() {
    let state = std::env::temp_dir().join(format!("keyboardpop-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    // SAFETY: no other test reads or changes this variable.
    unsafe { std::env::set_var("XDG_STATE_HOME", &state) };
    let mut hands = Hands::new(1200.0, 300.0);
    hands.glide("swipe");
    assert!(!state.exists(), "no log file yet: nothing is written");
    std::fs::create_dir_all(state.join("keyboardpop")).unwrap();
    let log = state.join("keyboardpop/swipes.jsonl");
    std::fs::write(&log, "").unwrap();
    hands.glide("works");
    assert_eq!(hands.text().to_lowercase(), "swipe works ");
    let text = std::fs::read_to_string(&log).unwrap();
    let line = Json::parse(text.trim_end()).unwrap();
    assert_eq!(line.get("picked").unwrap().list()[0], Json::from("works"));
    assert!(line.get("points").unwrap().list().len() > 10);
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn a_glide_that_starts_downward_is_not_a_flick() {
    let mut hands = Hands::new(1200.0, 300.0);
    let (t, h, i, s) = (hands.at("t"), hands.at("h"), hands.at("i"), hands.at("s"));
    let below = point(t.x, h.y);
    hands.down(0, t);
    for (from, to, steps) in [(t, below, 4), (below, h, 4), (h, i, 8), (i, s, 8)] {
        hands.moved(from, to, steps);
    }
    hands.up(0, s);
    assert_eq!(hands.text().to_lowercase(), "this ");
    // A short quick pull is still the symbol in the corner.
    hands.kb.typing.sink.text.clear();
    hands.down(0, t);
    hands.moved(t, t + point(0.0, 36.0), 3);
    hands.up(0, t + point(0.0, 36.0));
    assert_eq!(hands.text(), "5");
}

#[test]
fn a_second_finger_taps_while_delete_repeats() {
    let mut hands = Hands::new(1200.0, 300.0);
    hands.kb.typing.sink.text = "hello world, this is long".into();
    let (delete, enter) = (hands.at("⌫"), hands.at("⏎"));
    hands.down(0, delete);
    hands.later(700);
    assert!(hands.text().len() < 25);
    hands.down(1, enter);
    hands.up(1, enter);
    assert_eq!(hands.kb.typing.sink.returns, 1);
    // Another page takes the held key away; the finger that is still down does nothing any more.
    let page = hands.at("123");
    hands.down(1, page);
    hands.up(1, page);
    assert_eq!(hands.view.page, Page::Numbers);
    let before = hands.text().to_string();
    hands.later(200);
    hands.up(0, delete);
    assert_eq!(hands.text(), before);
}

#[test]
fn fast_thumbs_lose_no_letter() {
    let mut hands = Hands::new(1200.0, 300.0);
    let (a, l) = (hands.at("a"), hands.at("l"));
    hands.down(0, a);
    hands.later(30);
    hands.down(1, l);
    hands.up(0, a);
    hands.later(30);
    hands.up(1, l);
    assert_eq!(hands.text(), "Al");
}

#[test]
fn taps_type_where_the_finger_lands() {
    let mut hands = Hands::new(1200.0, 300.0);
    let (g, h) = (hands.at("g"), hands.at("h"));
    // Rolls onto the next key as it lifts.
    let (start, end) = (g + point(40.0, 0.0), h - point(40.0, 0.0));
    hands.down(0, start);
    hands.moved(start, end, 2);
    hands.up(0, end);
    assert_eq!(hands.text(), "G");
    assert_eq!(hands.at("g"), g, "the letters are small again, in the same places");
    assert!(hands.view.keys.iter().any(|key| key.label == "g"));
}

#[test]
fn held_letters_offer_accents() {
    let mut hands = Hands::new(1200.0, 300.0);
    hands.tap("a");
    let (e, width) = (hands.at("e"), hands.view.keys.iter().find(|key| key.label == "e").unwrap().area.width);
    hands.down(0, e);
    hands.later(600);
    // Four accents above the key; the second is just left of the middle.
    hands.moved(e, e - point(width * 0.5, 0.0), 4);
    hands.up(0, e - point(width * 0.5, 0.0));
    assert_eq!(hands.text(), "Aé");
}

#[test]
fn held_space_moves_the_cursor() {
    let mut hands = Hands::new(1200.0, 300.0);
    let space = hands.at("space");
    hands.down(0, space);
    hands.later(450);
    hands.moved(space, space - point(25.0, 0.0), 5);
    hands.up(0, space - point(25.0, 0.0));
    assert_eq!((hands.kb.typing.sink.combos.join(" "), hands.text()), ("Left Left Left".into(), ""));
}

#[test]
fn a_swipe_left_off_delete_takes_a_word() {
    let mut hands = Hands::new(1200.0, 300.0);
    hands.kb.typing.sink.text = "hello world".into();
    let delete = hands.at("⌫");
    hands.down(0, delete);
    hands.moved(delete, delete - point(120.0, 0.0), 6);
    hands.up(0, delete - point(120.0, 0.0));
    assert_eq!(hands.text(), "hello ");
}

#[test]
fn tells_the_typing_part_where_the_letters_are() {
    let mut hands = Hands::new(960.0, 200.0);
    let nudge = hands.view.keys.iter().find(|key| key.label == "W").unwrap().area.width * 0.45;
    for (letter, nudge) in [("t", 0.0), ("h", 0.0), ("w", nudge)] {
        let at = hands.at(letter) + point(nudge, 0.0);
        hands.down(0, at);
        hands.later(50);
        hands.up(0, at);
        hands.later(100);
    }
    hands.tap("space");
    assert_eq!(hands.text(), "The ");
}

#[test]
fn draws_no_key_twice() {
    let mut hands = Hands::new(1200.0, 300.0);
    let palette = crate::theme::Theme::new(vec!["/nowhere".into()], "classic").palette;
    let before = hands.view.parts(&palette, 0.0, &hands.kb.typing);
    assert_eq!(before.len(), hands.view.keys.len());
    let at = hands.at("e");
    hands.down(0, at);
    let pressed = hands.view.parts(&palette, 0.0, &hands.kb.typing);
    // The key itself, and the bubble above it
    assert_eq!(crate::draw::changes(&before, &pressed).len(), 3);
    hands.later(600);
    let accents = hands.view.parts(&palette, 0.0, &hands.kb.typing);
    assert_eq!(accents.last().unwrap().shapes.iter().filter(|shape| matches!(shape, Shape::Text(_))).count(), 4);
}

// ---- How often sloppy glides land on their word

fn normal(random: &mut Random) -> f64 {
    let mut number = || (random.next() >> 11) as f64 / (1_u64 << 53) as f64;
    (-2.0 * (1.0 - number()).ln()).sqrt() * (std::f64::consts::TAU * number()).cos()
}

/// Percent of `count` glides that give their word, on a view of this size: of the most common words, or of `only`.
fn glide_accuracy(layout: Layout, width: f64, height: f64, count: usize, only: Option<&str>) -> f64 {
    const SIGMA: f64 = 0.3;
    let mut hands = Hands::new(width, height);
    hands.view.set_layout(layout, &mut hands.kb.typing);
    let mut trace = Trace { centers: hands.view.letters().map(|(letter, area)| (letter, area.center())).collect(), ..Trace::default() };
    trace.key_width = hands.view.letters().map(|(_, area)| area.width.min(area.height)).fold(0.0, |_, size| size);
    let center = |letter: char| trace.centers.iter().find(|key| key.0 == letter).unwrap().1;
    let (w, h) = (center('w').x - center('q').x, center('a').y - center('q').y);
    let mut random = Random(42);
    let dictionary = &hands.kb.typing.dictionary;
    let words: Vec<&str> = only.map_or_else(|| dictionary.swipe_words().map(|word| word.0).collect(), |word| vec![word; count]);
    let (mut right, mut tested) = (0, 0);
    for word in words {
        let mut letters: Vec<char> = word.chars().collect();
        letters.dedup();
        if letters.len() < 2 || !letters.iter().all(char::is_ascii_lowercase) {
            continue;
        }
        if tested == count {
            break;
        }
        tested += 1;
        let (bias_x, bias_y) = (normal(&mut random) * 0.08 * w, (0.10 + normal(&mut random) * 0.08) * h);
        let mut aim: Vec<Point> = Vec::new();
        for (i, letter) in letters.iter().enumerate() {
            let care = if i == 0 || i == letters.len() - 1 { 0.75 } else { 1.0 };
            let off = point(bias_x + normal(&mut random) * SIGMA * care * w, bias_y + normal(&mut random) * SIGMA * care * h * 0.8);
            aim.push(center(*letter) + off);
        }
        // A smooth curve through these points, then corners are cut.
        let mut dense = Vec::new();
        for i in 0..aim.len() - 1 {
            let (p0, p1, p2, p3) = (aim[i.saturating_sub(1)], aim[i], aim[i + 1], aim[(i + 2).min(aim.len() - 1)]);
            for step in 0..20 {
                let t = f64::from(step) / 20.0;
                let (b, c) = (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3, p1 * 3.0 - p0 - p2 * 3.0 + p3);
                dense.push((p1 * 2.0 + (p2 - p0) * t + b * (t * t) + c * (t * t * t)) * 0.5);
            }
        }
        dense.push(aim[aim.len() - 1]);
        let length: f64 = dense.windows(2).map(|pair| pair[0].to(pair[1])).sum();
        let even = resample(&dense, ((length / (w / 20.0)) as usize).max(10));
        let mut uniform = || (random.next() >> 11) as f64 / (1_u64 << 53) as f64;
        let window = (((uniform() * 0.5 + 0.2) * 10.0) as usize).max(1);
        (trace.points, trace.times) = (Vec::new(), Vec::new());
        let (mut walked, mut next) = (0.0, (0.2 + uniform() * 0.6) * w);
        for i in 0..even.len() {
            let ends = i == 0 || i == even.len() - 1;
            let near = &even[i.saturating_sub(window)..(i + window + 1).min(even.len())];
            let sum = near.iter().fold(Point::default(), |sum, at| sum + *at);
            walked += if i > 0 { even[i - 1].to(even[i]) } else { 0.0 };
            if ends || walked >= next {
                trace.points.push(if ends { even[i] } else { sum * (1.0 / near.len() as f64) });
                trace.times.push(trace.times.len() as i64 * 8 + 8);
                (walked, next) = (0.0, (0.2 + uniform() * 0.6) * w);
            }
        }
        right += usize::from(match_shapes(&trace, dictionary, 1).first().is_some_and(|found| found == word));
    }
    100.0 * right as f64 / tested as f64
}

#[test]
fn glides_land_on_every_size() {
    for (what, layout, width, height, only, least) in [
        ("phone", Layout::Phone, 400.0, 220.0, None, 88.0),
        ("tablet", Layout::Phone, 1200.0, 300.0, None, 88.0),
        ("micro", Layout::Phone, 420.0, 130.0, None, 85.0),
        ("wide", Layout::Wide, 1280.0, 235.0, None, 88.0),
        ("split", Layout::Split, 1280.0, 235.0, None, 85.0),
        ("swipe", Layout::Phone, 1200.0, 300.0, Some("swipe"), 80.0),
        ("works", Layout::Phone, 1200.0, 300.0, Some("works"), 80.0),
    ] {
        let found = glide_accuracy(layout, width, height, if only.is_some() { 50 } else { 300 }, only);
        eprintln!("glide accuracy: {what} {found:.1} %");
        assert!(found >= least, "{what}: {found}");
    }
}

#[test]
fn the_wide_layouts_reach_from_edge_to_edge() {
    for layout in [Layout::Wide, Layout::Split] {
        let mut hands = Hands::new(1280.0, 235.0);
        hands.view.set_layout(layout, &mut hands.kb.typing);
        for page in [Page::Letters, Page::Numbers, Page::Symbols, Page::Emoji] {
            hands.view.set_page(page, &mut hands.kb.typing);
            let keys = &hands.view.keys;
            let edges = keys.iter().fold((9999.0_f64, 0.0_f64), |edges, key| (edges.0.min(key.area.x), edges.1.max(key.area.right())));
            assert!((edges.0 - GAP).abs() < 0.01 && (edges.1 - 1280.0 + GAP).abs() < 0.01, "{layout:?} {page:?}: {edges:?}");
            assert!(keys.windows(2).all(|pair| !pair[0].area.overlaps(pair[1].area)));
            for name in ["Escape", "Tab", "Left", "Right", "Up", "Down"] {
                assert!(keys.iter().any(|key| key.action == Action::Control(name)), "{name} on {page:?}");
            }
        }
        hands.view.set_page(Page::Letters, &mut hands.kb.typing);
        assert!(hands.view.letters().count() == 26 && hands.view.letters().all(|(_, area)| area.height > 50.0 && area.width > 60.0));
        let (up, down) = (hands.at("↑"), hands.at("↓"));
        assert!((up.x - down.x).abs() < 1.0 && up.y < down.y, "arrows as on a real keyboard");
        for word in ["hello", "world", "keyboard", "people"] {
            hands.glide(word);
        }
        assert_eq!(hands.text().to_lowercase(), "hello world keyboard people ");
    }
}

#[test]
fn a_split_keyboard_is_in_reach_of_both_thumbs() {
    let mut hands = Hands::new(1280.0, 235.0);
    hands.view.set_layout(Layout::Split, &mut hands.kb.typing);
    for (letter, area) in hands.view.letters() {
        let left = "qwertasdfgzxcvb".contains(letter);
        assert!(if left { area.right() < 430.0 } else { area.x > 850.0 }, "{letter}: {area:?}");
    }
    hands.view.set_page(Page::Numbers, &mut hands.kb.typing);
    assert!(hands.at("5").x < 430.0 && hands.at("6").x > 850.0);
}

#[test]
fn the_language_is_among_the_numbers() {
    let mut hands = Hands::new(420.0, 162.0);
    hands.view.set_page(Page::Numbers, &mut hands.kb.typing);
    hands.tap("en");
    assert_eq!(hands.kb.typing.dictionary.language(), "tl");
    hands.at("tl");
}
