use super::*;
use crate::taps::tests::grid;
use std::cell::Cell;
use std::rc::Rc;

/// A text field that is only a string
#[derive(Default)]
pub struct Field {
    pub text: String,
    pub secret: bool,
    pub no_autocorrect: bool,
    /// A terminal: `Some(true)` with a chat in it
    pub chat: Option<bool>,
    /// What the app says that is in the field, when it is late
    pub stale: Option<String>,
    pub combos: Vec<String>,
    pub returns: usize,
}

impl TextSink for Field {
    fn commit_text(&mut self, text: &str) {
        self.text.push_str(text);
    }
    fn delete_before(&mut self, characters: usize) {
        self.text.truncate(without_last(&self.text, characters).len());
    }
    fn send_key(&mut self, key: Key, _: bool) {
        match key {
            Key::Return => {
                self.text.push('\n');
                self.returns += 1;
            }
            Key::BackSpace => drop(self.text.pop()),
            key => self.combos.push(format!("{key:?}")),
        }
    }
    fn send_combo(&mut self, key: &str, modifiers: u32) {
        self.combos.push(format!("{modifiers}+{key}"));
    }
    fn text_before_cursor(&self) -> Option<String> {
        Some(self.stale.clone().unwrap_or_else(|| self.text.clone()))
    }
    fn is_password(&self) -> bool {
        self.secret
    }
    fn wants_numbers(&self) -> bool {
        self.secret
    }
    fn wants_auto_capitalization(&self) -> bool {
        true
    }
    fn wants_autocorrection(&self) -> bool {
        !self.secret && !self.no_autocorrect
    }
    fn is_code(&self, before: &str) -> bool {
        self.chat.is_some_and(|chat| !chat || crate::terminal::is_code(before))
    }
    fn wants_learning(&self) -> bool {
        self.wants_autocorrection()
    }
}

pub struct Keyboard {
    pub typing: Typing<Field>,
    pub time: Rc<Cell<i64>>,
}

impl std::ops::Deref for Keyboard {
    type Target = Typing<Field>;
    fn deref(&self) -> &Self::Target {
        &self.typing
    }
}

impl std::ops::DerefMut for Keyboard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.typing
    }
}

impl Keyboard {
    pub fn new() -> Self {
        let time = Rc::new(Cell::new(100_000));
        let clock = time.clone();
        let mut typing = Typing::new(Field::default(), Dictionary::new(), Personal::default(), Box::new(move || clock.get()));
        typing.set_letter_geometry(grid());
        typing.reset();
        Self { typing, time }
    }

    /// One where Shift is off, to type lowercase on purpose
    fn lowercase() -> Self {
        let mut keyboard = Self::new();
        keyboard.toggle_shift();
        keyboard
    }

    fn later(&self, milliseconds: i64) {
        self.time.set(self.time.get() + milliseconds);
    }

    fn write(&mut self, text: &str) {
        for c in text.chars() {
            if c == ' ' { self.space() } else { self.type_character(&c.to_string()) }
        }
    }

    /// Taps each letter at its centre plus `nudge` pixels across for the letter at `nudged`.
    fn tap(&mut self, word: &str, nudged: usize, nudge: f32) {
        for (i, letter) in word.bytes().enumerate() {
            let (x, y) = grid().centre[usize::from(letter - b'a')].unwrap();
            self.note_tap(f64::from(x + if i == nudged { nudge } else { 0.0 }), f64::from(y));
            self.type_character(&char::from(letter).to_string());
        }
    }

    fn text(&self) -> &str {
        &self.sink.text
    }

    fn suggestion(&self, i: usize) -> &str {
        &self.suggestions()[i]
    }
}

#[test]
fn latched_modifiers_send_shortcuts() {
    let mut kb = Keyboard::new();
    kb.write("hi");
    kb.toggle_modifier(CONTROL);
    assert_eq!(kb.modifiers(), CONTROL);
    kb.type_character("C"); // Shift doesn't come along
    assert_eq!((kb.sink.combos.clone(), kb.text(), kb.modifiers()), (vec!["4+c".into()], "hi", 0));
    kb.type_character("x"); // plain typing again
    assert_eq!(kb.text(), "hix");
    kb.toggle_modifier(SUPER);
    kb.space();
    kb.toggle_modifier(SUPER);
    kb.toggle_modifier(SUPER); // the key by itself
    assert_eq!((kb.sink.combos.pop().as_deref(), kb.modifiers()), (Some("0+Super_L"), 0));
    kb.toggle_modifier(ALT);
    kb.toggle_modifier(ALT); // tapped twice: off
    kb.enter();
    assert_eq!(kb.sink.combos, ["4+c", "64+space"]);
    assert!(kb.text().ends_with('\n'));
}

#[test]
fn control_keys_send_non_text_keys() {
    let mut kb = Keyboard::new();
    kb.control_key("Escape");
    kb.toggle_modifier(CONTROL);
    kb.control_key("Left");
    assert_eq!((kb.sink.combos.clone(), kb.modifiers()), (vec!["0+Escape".into(), "4+Left".into()], 0));
}

#[test]
fn capitalizes_sentence_starts() {
    let mut kb = Keyboard::new();
    assert!(kb.shift_on());
    kb.write("H");
    assert!(!kb.shift_on());
    kb.write("i. ");
    assert!(kb.shift_on());
}

#[test]
fn late_field_text_keeps_second_letter_lowercase() {
    let mut kb = Keyboard::new();
    kb.write("H");
    // The app reports the field as it was before "H" landed.
    kb.sink.stale = Some(String::new());
    kb.context_changed();
    assert!(!kb.shift_on());
    kb.sink.stale = None;
    kb.write("ello. ");
    assert_eq!(kb.text(), "Hello. ");
    assert!(kb.shift_on());
}

#[test]
fn fixes_pronoun_and_contractions() {
    let mut kb = Keyboard::lowercase();
    kb.write("i think im sure ");
    assert_eq!(kb.text(), "I think I'm sure ");
    kb.sink.text.clear();
    kb.write("dont ");
    assert_eq!(kb.text(), "don't ");
}

#[test]
fn delete_undoes_a_contraction() {
    let mut kb = Keyboard::lowercase();
    kb.write("cant ");
    assert_eq!((kb.text(), kb.suggestion(0)), ("can't ", "cant"));
    kb.backspace();
    assert_eq!(kb.text(), "cant ");
    assert!(kb.personal.is_personal("cant"));
}

#[test]
fn double_space_ends_the_sentence() {
    let mut kb = Keyboard::lowercase();
    kb.write("hi ");
    kb.later(200);
    kb.space();
    assert_eq!(kb.text(), "hi. ");
    assert!(kb.shift_on());
    // Only after a word
    for (typed, want) in [("hi,", "hi,  "), ("", "  ")] {
        let mut kb = Keyboard::lowercase();
        kb.write(typed);
        kb.space();
        kb.later(200);
        kb.space();
        assert_eq!(kb.text(), want);
    }
}

#[test]
fn fixes_clear_typos_on_space() {
    let mut kb = Keyboard::lowercase();
    kb.write("see teh ");
    assert_eq!((kb.text(), kb.suggestion(0)), ("see the ", "teh")); // one tap puts it back
    kb.backspace();
    assert_eq!(kb.text(), "see teh ");
    assert!(kb.personal.is_personal("teh"));
    kb.sink.text.clear();
    kb.reset();
    kb.write("teh ");
    assert_eq!(kb.text(), "teh "); // learned: left alone now
    let mut fresh = Keyboard::new();
    fresh.write("Teh ");
    assert_eq!(fresh.text(), "The "); // a sentence start keeps its capital
}

#[test]
fn suggests_unsure_fixes_without_replacing() {
    let mut kb = Keyboard::lowercase();
    kb.write("see waht ");
    assert_eq!((kb.text(), kb.suggestion(1)), ("see waht ", "what")); // what or want?
    kb.pick_suggestion(1);
    assert_eq!(kb.text(), "see what ");
}

#[test]
fn never_fixes_in_passwords_or_names() {
    let mut kb = Keyboard::new();
    kb.sink.secret = true;
    kb.reset();
    kb.write("teh ");
    assert_eq!(kb.text(), "teh ");
    assert_eq!(kb.suggestions(), &["", "", ""]);
    let mut kb = Keyboard::lowercase();
    kb.write("ask Teh ");
    assert_eq!(kb.text(), "ask Teh "); // a capital mid-sentence is a name
}

#[test]
fn closing_marks_drop_the_space_before() {
    let mut kb = Keyboard::lowercase();
    kb.write("well ,");
    assert_eq!(kb.text(), "well,");
    kb.write(" ok .");
    assert_eq!(kb.text(), "well, ok.");
}

#[test]
fn late_field_text_keeps_the_word_going() {
    let mut kb = Keyboard::lowercase();
    kb.write("see Hel");
    // The app reports the field before the last two letters landed.
    kb.sink.stale = Some("see H".into());
    kb.context_changed();
    kb.sink.stale = None;
    assert_eq!(kb.suggestion(0), "Hel"); // still the same word
    assert!(!kb.shift_on());
    kb.write("lo ");
    assert_eq!(kb.text(), "see Hello ");
}

#[test]
fn late_field_text_after_a_word_keeps_shift_off() {
    for late in ["", "Testing"] {
        let mut kb = Keyboard::new();
        kb.write("Testing ");
        // The app reports the field from before "Testing " landed.
        kb.sink.stale = Some(late.into());
        kb.context_changed();
        assert!(!kb.shift_on(), "{late}");
        kb.swipe_word("this", &[]);
        kb.sink.stale = None;
        assert_eq!(kb.text(), "Testing this ");
    }
}

#[test]
fn late_field_text_expires_after_a_moment() {
    let mut kb = Keyboard::new();
    kb.write("Testing ");
    kb.later(2000);
    // Long after, a shorter field is the user's doing: believe it.
    kb.sink.text.clear();
    kb.context_changed();
    assert!(kb.shift_on());
}

#[test]
fn moving_the_cursor_ends_the_word() {
    let mut kb = Keyboard::lowercase();
    kb.write("hello wor");
    assert_eq!(kb.suggestion(0), "wor");
    kb.later(2000);
    kb.sink.text = "hello ".into(); // the cursor went somewhere else
    kb.context_changed();
    assert_eq!(kb.suggestion(0), "");
    kb.write("i ");
    assert_eq!(kb.text(), "hello I ");
}

#[test]
fn completes_and_predicts() {
    let mut kb = Keyboard::lowercase();
    kb.write("my keyb");
    assert_eq!((kb.suggestion(0), kb.suggestion(1)), ("keyb", "keyboard"));
    kb.pick_suggestion(1);
    assert_eq!(kb.text(), "my keyboard ");

    let mut kb = Keyboard::new();
    kb.write("Thank ");
    let you = kb.suggestions().iter().position(|word| word == "you").unwrap();
    kb.pick_suggestion(you);
    assert_eq!(kb.text(), "Thank you ");

    let mut kb = Keyboard::lowercase();
    kb.write("the united ");
    assert!(kb.suggestions().contains(&"states".to_string()));
}

#[test]
fn glided_words_get_spaces_and_capitals() {
    let mut kb = Keyboard::new();
    kb.swipe_word("hello", &[]);
    assert_eq!(kb.text(), "Hello ");
    kb.write(",");
    assert_eq!(kb.text(), "Hello, ");
    kb.swipe_word("well", &[]);
    assert_eq!((kb.text(), kb.suggestion(0)), ("Hello, well ", "we'll"));
    kb.pick_suggestion(0);
    assert_eq!(kb.text(), "Hello, we'll ");
}

#[test]
fn ranks_keep_their_casing() {
    let mut kb = Keyboard::lowercase();
    kb.write("ask sgt smith");
    kb.enter();
    assert_eq!(kb.text(), "ask SGT smith\n");
}

#[test]
fn double_shift_locks_caps() {
    let mut kb = Keyboard::lowercase();
    kb.later(1000);
    kb.toggle_shift();
    kb.later(100);
    kb.toggle_shift();
    assert!(kb.shift_lock());
    kb.swipe_word("ok", &[]);
    assert_eq!(kb.text(), "OK ");
}

#[test]
fn deletes_whole_words() {
    let mut kb = Keyboard::new();
    kb.sink.text = "one two  ".into();
    kb.delete_word();
    assert_eq!(kb.text(), "one ");
}

#[test]
fn taps_on_real_words_stay() {
    let mut kb = Keyboard::new();
    for word in ["form", "the", "were"] {
        kb.tap(word, 9, 0.0);
        kb.space();
    }
    assert_eq!(kb.text(), "form the were ");
}

#[test]
fn edge_taps_follow_the_word() {
    let mut kb = Keyboard::new();
    // The last tap landed on W's right edge, next to E.
    kb.tap("thw", 2, 17.0);
    kb.space();
    assert_eq!(kb.text(), "the ");
    // Delete puts the letters back, as for any automatic fix.
    kb.backspace();
    assert_eq!(kb.text(), "thw ");

    // W's right edge again: "hwllo" is two slips from anything for the letters-only check, one edge tap
    // from "hello" for the taps.
    let mut kb = Keyboard::new();
    kb.tap("hwllo", 1, 17.0);
    kb.space();
    assert_eq!(kb.text(), "hello ");
}

#[test]
fn unknown_words_tapped_cleanly_stay() {
    let mut kb = Keyboard::new();
    for word in ["hyprland", "waybar"] {
        kb.tap(word, 9, 0.0);
        kb.space();
    }
    assert_eq!(kb.text(), "hyprland waybar ");
    let mut kb = Keyboard::new();
    kb.sink.secret = true;
    kb.tap("thw", 2, 17.0);
    kb.space();
    assert_eq!(kb.text(), "thw ");
    let mut kb = Keyboard::new();
    kb.write("hyprland "); // no positions: the old letters-only check
    assert_eq!(kb.text(), "hyprland ");
}

#[test]
fn backspace_keeps_taps_in_step() {
    let mut kb = Keyboard::new();
    kb.tap("thx", 9, 0.0);
    kb.backspace();
    kb.tap("w", 0, 17.0);
    kb.space();
    assert_eq!(kb.text(), "the ");
}

#[test]
fn next_word_fixes_the_word_before() {
    let mut kb = Keyboard::lowercase();
    kb.write("i ");
    // The first tap of "yell" landed on Y's left edge, next to T: a real word, so Space leaves it; "you"
    // after it shows "tell" was meant.
    kb.tap("yell", 0, -17.0);
    kb.space();
    assert_eq!(kb.text(), "I yell ");
    kb.tap("you", 9, 0.0);
    kb.space();
    assert_eq!(kb.text(), "I tell you ");
    // Delete puts both words back, and keeps "yell" from now on.
    kb.backspace();
    assert_eq!(kb.text(), "I yell you ");
    assert!(kb.personal.is_personal("yell"));
}

#[test]
fn earlier_word_fix_is_careful() {
    let write = |kb: &mut Keyboard| {
        kb.write("i ");
        kb.tap("yell", 0, -17.0);
        kb.space();
        kb.tap("you", 9, 0.0);
        kb.space();
    };
    // Only offered where autocorrect is off
    let mut kb = Keyboard::new();
    kb.sink.no_autocorrect = true;
    write(&mut kb);
    assert_eq!(kb.text(), "I yell you ");
    assert!(kb.suggestions().contains(&"tell you".to_string()));
    // Never on personal words or in passwords
    let mut kb = Keyboard::new();
    kb.personal.add_manual("yell");
    write(&mut kb);
    assert_eq!(kb.text(), "I yell you ");
    let mut kb = Keyboard::new();
    kb.sink.secret = true;
    write(&mut kb);
    assert_eq!(kb.text(), "i yell you ");
}

#[test]
fn typing_log_keeps_kept_words_only() {
    let folder = std::env::temp_dir().join(format!("keyboardpop-log-{}", std::process::id()));
    let log = folder.join("typing_log.txt");
    let mut kb = Keyboard::new();
    kb.set_typing_log(Some(log.clone()));
    let write = |kb: &mut Keyboard, word: &str| {
        kb.tap(word, 99, 0.0);
        kb.space();
    };
    write(&mut kb, "hello");
    write(&mut kb, "thx"); // deleted right away: never logged
    for _ in 0..4 {
        kb.backspace();
    }
    write(&mut kb, "world");
    kb.tap("again", 99, 0.0);
    kb.enter();
    let lines = typinglog::lines(&log);
    assert_eq!(lines.len(), 2); // "again" went with Enter and is not logged
    assert!(lines[0].starts_with("t\thello\t") && lines[1].starts_with("t\tworld\t"));
    // A glide is logged with the size of the keyboard, unless it was taken back.
    kb.keyboard_size = "micro";
    for word in ["swipe", "works", "great"] {
        kb.note_swipe_path((0..100).map(|i| (i as f32, 20.0)));
        kb.swipe_word(word, &[]);
        if word == "works" {
            kb.delete_word();
        }
    }
    kb.enter();
    let lines = typinglog::lines(&log);
    assert_eq!(lines.len(), 4);
    assert!(lines[2].starts_with("s\tswipe\tmicro\ten\t") && lines[3].starts_with("s\tgreat\tmicro\ten\t"));
    // A secret field logs nothing, nor does an e-mail, URL, number or terminal field.
    for secret in [true, false] {
        kb.sink.secret = secret;
        kb.sink.no_autocorrect = true;
        for _ in 0..3 {
            write(&mut kb, "hello");
        }
    }
    assert_eq!(typinglog::lines(&log).len(), 4);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn touch_model_learns() {
    let mut kb = Keyboard::new();
    let mut saves = 0;
    for _ in 0..40 {
        for word in ["the", "and"] {
            for letter in word.bytes() {
                let (x, y) = grid().centre[usize::from(letter - b'a')].unwrap();
                kb.note_tap(f64::from(x + 6.0), f64::from(y + 8.0));
                kb.type_character(&char::from(letter).to_string());
            }
            kb.space();
            saves += usize::from(std::mem::take(&mut kb.touches_learned));
        }
    }
    assert!(saves >= 3);
    assert_ne!(*kb.touch_model(), TouchModel::default());
}

#[test]
fn a_chat_in_a_terminal_is_corrected_and_commands_are_not() {
    let mut kb = Keyboard::lowercase();
    kb.sink.chat = Some(true);
    kb.write("i like teh sizes tbh ");
    assert_eq!(kb.sink.text, "I like the sizes tbh ");
    kb.sink.text.clear();
    kb.write("/teh teh ");
    assert_eq!(kb.sink.text.to_lowercase(), "/teh teh ");
    kb.sink.chat = Some(false);
    kb.sink.text.clear();
    kb.write("grep i teh .  ");
    assert_eq!(kb.sink.text.to_lowercase(), "grep i teh .  ");
}
