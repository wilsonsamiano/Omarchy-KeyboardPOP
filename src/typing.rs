//! What happens when a key is pressed, ported from PressPop Keyboard's PressPopIME.kt (MIT, Wilson
//! Samiano): the word being typed, auto-capitalization, Space-time fixes (I, contractions, rank and
//! brand casing), suggested corrections, next-word prediction, and learning. The text itself goes to a
//! `TextSink`.

use crate::dictionary::{Dictionary, LANGUAGES};
use crate::pairs::{self, Probs};
use crate::personal::{KEPT_WEIGHT, Personal};
use crate::taps::{Decoded, Decoder, Geometry, Hints, Tap, TouchModel};
use crate::typinglog::{self, Keys};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Return,
    BackSpace,
    Left,
    Right,
    Up,
    Down,
}

/// Modifiers for `send_combo`, with the bits that X11 and XKB use
pub const CONTROL: u32 = 4;
pub const ALT: u32 = 8;
pub const SUPER: u32 = 64;

/// Where typed text goes: on the desktop that is Wayland, in tests it is a string.
pub trait TextSink {
    fn commit_text(&mut self, text: &str);
    /// Deletes this many characters before the cursor.
    fn delete_before(&mut self, characters: usize);
    fn send_key(&mut self, key: Key, control: bool);
    /// Presses a key with modifiers held, for shortcuts and for keys that aren't text (Escape, the
    /// arrows). `key` is one character or an XKB keysym name ("Escape", "space", "Return", ...).
    fn send_combo(&mut self, key: &str, modifiers: u32);
    /// The text before the cursor, or None when it isn't known (the cursor moved somewhere that this
    /// keyboard can't see)
    fn text_before_cursor(&self) -> Option<String>;
    fn is_password(&self) -> bool;
    /// Passwords, PINs, and number fields: the keyboard opens on its number pad for these.
    fn wants_numbers(&self) -> bool;
    /// False in e-mail, URL, and number fields
    fn wants_auto_capitalization(&self) -> bool;
    /// False in password, e-mail, URL, number, and terminal fields: Space never replaces a word there.
    fn wants_autocorrection(&self) -> bool;
    /// At a prompt for commands, and in commands and file names within a chat: every letter stays as typed. `before` is
    /// what comes before the word.
    fn is_code(&self, before: &str) -> bool;
    /// True only in ordinary text fields, where the private typing log may keep what was typed: never in
    /// password, PIN, e-mail, web address, phone, number, name, date or terminal fields, or when the kind
    /// of field isn't known
    fn wants_learning(&self) -> bool;
}

const PUNCTUATION: &str = ".,!?;:";
/// Marks that close what comes before them: never a space in front
const CLOSING_MARKS: &str = ".,!?;:)]}";
/// Long ago, for times of things that have not happened yet
const NEVER: i64 = -100_000;
/// Milliseconds in which an app may still tell about the field as it was before
const LATE: i64 = 500;

fn count(text: &str) -> usize {
    text.chars().count()
}

/// The text without its last characters
fn without_last(text: &str, characters: usize) -> &str {
    text.char_indices().rev().take(characters).last().map_or(text, |(at, _)| &text[..at])
}

/// Shift turns on after ". ", "? ", "! " and at the start of a field.
fn is_capitalize_start(text: &str) -> bool {
    let text = text.trim_end_matches([' ', '\t', '\n', '\r']);
    text.is_empty() || text.ends_with(['.', '?', '!'])
}

fn ends_sentence(text: &str) -> bool {
    let text = text.trim_end_matches([' ', '\t']);
    text.is_empty() || text.ends_with(['\n', '.', '?', '!'])
}

/// The last four words, lowercase
fn last_words(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphabetic() && c != '\'').filter(|word| !word.is_empty()).collect();
    words[words.len().saturating_sub(4)..].iter().map(|word| word.to_lowercase()).collect()
}

pub fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().collect::<String>() + chars.as_str())
}

/// "I" is always a capital in English.
fn pronoun(word: &str) -> Option<&'static str> {
    if word == "i" {
        return Some("I");
    }
    ["I'm", "I've", "I'll", "I'd"].into_iter().find(|form| form.to_lowercase() == word.to_lowercase())
}

fn is_word_character(c: char) -> bool {
    c.is_alphabetic() || c == '\''
}

/// The word that the text ends with, and what is before it
fn split_last_word(text: &str) -> (&str, &str) {
    text.split_at(text.trim_end_matches(is_word_character).len())
}

fn has_inner_capital(word: &str) -> bool {
    word.chars().skip(1).any(char::is_uppercase)
}

/// Double-tap Space ends a sentence only right after a word or a number: after "hi, " it would give
/// "hi,. ", and in an empty field a lone ". ".
fn ends_with_word_then_spaces(text: Option<&str>) -> bool {
    let Some(text) = text else { return true };
    let word = text.trim_end_matches(' ');
    word.len() < text.len() && word.ends_with(|c: char| c.is_alphanumeric() || "'\")".contains(c))
}

#[derive(Clone, Debug, PartialEq)]
struct Correction {
    original: String,
    replacement: String,
}

impl Correction {
    fn new(original: impl Into<String>, replacement: impl Into<String>) -> Self {
        Self { original: original.into(), replacement: replacement.into() }
    }
}

/// The last word that Space left exactly as tapped, with where each letter landed, kept until the next
/// Space so it can be checked again once the word after it is known ("I yell you" -> "I tell you")
struct SpaceWord {
    typed: String,
    taps: Vec<Tap>,
    geometry: Geometry,
    before: Vec<String>,
}

/// The last word for the typing log, held until the next word shows it was kept: a word deleted right
/// away is never logged, and a word swapped (the glide's runner-up, the earlier-word fix) is logged as
/// the word that stayed.
struct HeldLog {
    swiped: bool,
    word: String,
    points: Vec<(f32, f32)>,
}

pub struct Typing<S> {
    pub sink: S,
    pub dictionary: Dictionary,
    pub personal: Personal,
    /// Milliseconds; tests drive the time by hand.
    clock: Box<dyn Fn() -> i64>,
    /// The touch model learned another 20 words: a good time to save it.
    pub touches_learned: bool,
    /// "docked", "floating" or "micro", written with each glide in the log
    pub keyboard_size: &'static str,

    modifiers: u32,
    typed: String,
    /// One tap per letter of `typed`, while every letter came from a tap
    taps: Vec<Tap>,
    taps_broken: bool,
    next_tap: Option<(f32, f32)>,
    letters: Geometry,
    decoder: Decoder,
    touch_model: TouchModel,
    learns_since_save: u32,
    typed_had_upper: bool,
    /// The last space was added by the keyboard, after a word
    auto_spaced: bool,
    shift_on: bool,
    shift_lock: bool,
    last_space: i64,
    last_shift: i64,
    last_letter: i64,
    /// Text sent in the last half second, for late field reports
    sent: String,
    last_send: i64,

    /// Suggested, not applied
    pending: Option<Correction>,
    /// Applied; Delete undoes it.
    last_corrected: Option<Correction>,
    swipe_alternative: Option<Correction>,
    space_word: Option<SpaceWord>,

    typing_log: Option<PathBuf>,
    held_log: Option<HeldLog>,
    swipe_path: Vec<(f32, f32)>,

    last_committed: String,
    history: Vec<String>,
    previous_word: String,
    context_words: Vec<String>,
    suggestions: [String; 3],
}

impl<S: TextSink> Typing<S> {
    pub fn new(sink: S, dictionary: Dictionary, personal: Personal, clock: Box<dyn Fn() -> i64>) -> Self {
        Self {
            sink,
            dictionary,
            personal,
            clock,
            touches_learned: false,
            keyboard_size: "docked",
            modifiers: 0,
            typed: String::new(),
            taps: Vec::new(),
            taps_broken: false,
            next_tap: None,
            letters: Geometry::default(),
            decoder: Decoder::default(),
            touch_model: TouchModel::default(),
            learns_since_save: 0,
            typed_had_upper: false,
            auto_spaced: false,
            shift_on: false,
            shift_lock: false,
            last_space: NEVER,
            last_shift: NEVER,
            last_letter: NEVER,
            sent: String::new(),
            last_send: NEVER,
            pending: None,
            last_corrected: None,
            swipe_alternative: None,
            space_word: None,
            typing_log: None,
            held_log: None,
            swipe_path: Vec::new(),
            last_committed: String::new(),
            history: Vec::new(),
            previous_word: String::new(),
            context_words: Vec::new(),
            suggestions: Default::default(),
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn suggestions(&self) -> &[String; 3] {
        &self.suggestions
    }

    pub fn shift_on(&self) -> bool {
        self.shift_on
    }

    pub fn shift_lock(&self) -> bool {
        self.shift_lock
    }

    /// Ctrl, Alt, and Super latched from the control row: the next key goes out with them held, then they
    /// let go.
    pub fn modifiers(&self) -> u32 {
        self.modifiers
    }

    pub fn set_language(&mut self, code: &str) {
        if code != self.dictionary.language() {
            self.dictionary.set_language(code);
            self.refresh();
        }
    }

    pub fn cycle_language(&mut self) {
        let at = LANGUAGES.iter().position(|code| *code == self.dictionary.language()).unwrap_or(0);
        self.set_language(LANGUAGES[(at + 1) % LANGUAGES.len()]);
    }

    pub fn password(&self) -> bool {
        self.sink.is_password()
    }

    // What the swipe decoder needs to know about the context
    pub fn previous_word(&self) -> &str {
        &self.previous_word
    }

    pub fn context_words(&self) -> &[String] {
        &self.context_words
    }

    /// Where the finger landed for the letter about to be typed; the next `type_character` takes it.
    /// Space uses the taps to tell which word was meant.
    pub fn note_tap(&mut self, x: f64, y: f64) {
        self.next_tap = Some((x as f32, y as f32));
    }

    /// Letter key centres and sizes, in the same coordinates as the taps
    pub fn set_letter_geometry(&mut self, letters: Geometry) {
        self.letters = letters;
    }

    pub fn touch_model(&self) -> &TouchModel {
        &self.touch_model
    }

    pub fn set_touch_model(&mut self, model: TouchModel) {
        self.touch_model = model;
    }

    /// The field as it most likely is now. Apps can report it a beat late, before the keyboard's last
    /// text landed ("Testing " sent, "" or "Testing" reported). For half a second after sending, a report
    /// that ends partway through what was just sent is completed with the rest of it, so auto-shift and
    /// sentence-start capitals read the field as it really is. After that the field is believed again.
    fn before(&self) -> Option<String> {
        let mut text = self.sink.text_before_cursor()?;
        if !self.sent.is_empty() && self.now() - self.last_send < LATE {
            // Down to nothing of it having landed
            let landed = |keep: &usize| self.sent.is_char_boundary(*keep) && text.ends_with(&self.sent[..*keep]);
            let keep = (0..=self.sent.len()).rev().find(landed).unwrap_or(0);
            text.push_str(&self.sent[keep..]);
        }
        Some(text)
    }

    fn note_sent(&mut self, text: &str) {
        let now = self.now();
        if now - self.last_send >= LATE {
            self.sent.clear();
        }
        self.sent.push_str(text);
        self.last_send = now;
    }

    fn commit(&mut self, text: &str) {
        self.sink.commit_text(text);
        self.note_sent(text);
    }

    fn erase(&mut self, characters: usize) {
        self.sink.delete_before(characters);
        // What was sent is no longer a simple tail of the field.
        self.sent.clear();
        self.last_send = self.now();
    }

    fn replace_before(&mut self, characters: usize, text: &str) {
        self.erase(characters);
        self.commit(text);
    }

    fn forget_offers(&mut self) {
        self.pending = None;
        self.last_corrected = None;
        self.swipe_alternative = None;
    }

    /// A new field or a freshly shown keyboard: forgets the word in progress.
    pub fn reset(&mut self) {
        self.flush_held_log();
        self.modifiers = 0;
        self.typed.clear();
        self.typed_had_upper = false;
        self.auto_spaced = false;
        self.forget_offers();
        self.space_word = None;
        self.last_committed.clear();
        self.history.clear();
        if !self.shift_lock {
            self.shift_on = false;
        }
        self.update_auto_shift();
        self.refresh();
    }

    /// The text around the cursor changed outside the keyboard. A word in progress that is no longer
    /// right before the cursor is over, so its suggestions and Space fixes can't land somewhere else.
    pub fn context_changed(&mut self) {
        if !self.typed.is_empty()
            && let Some(text) = self.before()
        {
            let (word, shown) = (self.typed.to_lowercase(), text.to_lowercase());
            // Apps can report the field a beat late, before the last letters landed ("H" typed, ""
            // reported). That is not a cursor move: within half a second of a letter, a report that ends
            // with the start of the word in progress is ignored, or the word would end and the next letter
            // would be capitalized again ("HEllo").
            let late = self.now() - self.last_letter < LATE
                && (!shown.ends_with(is_word_character) || word.char_indices().skip(1).any(|(keep, _)| shown.ends_with(&word[..keep])));
            if !late && !shown.ends_with(&word) {
                self.typed.clear();
                self.forget_offers();
                self.auto_spaced = false;
            }
        }
        self.update_auto_shift();
        self.refresh();
    }

    pub fn toggle_shift(&mut self) {
        // Double-tap is caps lock; a tap while locked turns it all off.
        let now = self.now();
        (self.shift_on, self.shift_lock) = if self.shift_lock {
            (false, false)
        } else if now - self.last_shift < 350 {
            (true, true)
        } else {
            (!self.shift_on, false)
        };
        self.last_shift = now;
    }

    fn update_auto_shift(&mut self) {
        // A word in progress is never a sentence start, whatever a late report says.
        if !self.shift_lock
            && self.typed.is_empty()
            && !self.password()
            && self.sink.wants_auto_capitalization()
            && self.before().is_some_and(|text| is_capitalize_start(&text))
        {
            self.shift_on = true;
        }
    }

    /// The word in progress, or the next one, is part of a command.
    fn in_code(&self) -> bool {
        let before = self.before().unwrap_or_default();
        self.sink.is_code(without_last(&before, count(&self.typed)))
    }

    fn field_word_before_cursor(&self) -> Option<String> {
        let text = self.before()?;
        Some(split_last_word(&text).1.to_string()).filter(|word| !word.is_empty())
    }

    /// The words of this sentence before the cursor, without the one in progress if `current` is false
    fn words_before(&self, current: bool) -> Vec<String> {
        if self.password() {
            return Vec::new();
        }
        if let Some(text) = self.before() {
            let text = if current { &text } else { split_last_word(&text).0 };
            if ends_sentence(text) {
                return Vec::new();
            }
            let words = last_words(text);
            if !words.is_empty() {
                return words;
            }
        }
        self.history.clone()
    }

    fn predicted_next(&self, context: &[String]) -> Vec<String> {
        let Some((previous, earlier)) = context.split_last() else { return Vec::new() };
        // The user's own sentences first, then the language model, then the tables
        let mut all = self.personal.learned_next_words(previous);
        all.extend(Dictionary::ngram_next(context).into_iter().map(str::to_string));
        all.extend(self.dictionary.trigram_next(earlier.last().map_or("", String::as_str), previous).iter().cloned());
        all.extend(self.dictionary.bigram_next(previous).iter().cloned());
        // Then the word pairs: dialogue and books mixed, then the books alone. They can carry a fragment or
        // a name, so only real dictionary words are offered.
        if self.dictionary.language() == "en" {
            let previous = previous.to_lowercase();
            let pairs = pairs::next_words_mixed(&previous, 8).into_iter().chain(pairs::next_words_from_books(&previous, 8));
            let real = |word: &&str| (word.len() > 1 || ["a", "i"].contains(word)) && self.dictionary.is_word(word);
            all.extend(pairs.filter(real).map(str::to_string));
        }
        let mut next: Vec<String> = Vec::new();
        for word in all {
            if next.len() < 12 && !next.contains(&word) {
                next.push(word);
            }
        }
        next
    }

    /// With a capital when a word of which this many characters are in the field starts a sentence
    fn capitalize_for_sentence_start(&self, word: &str, characters: usize) -> String {
        if word.is_empty() || self.dictionary.is_contraction_form(word) || !self.sink.wants_auto_capitalization() {
            return word.to_string();
        }
        let start = self.before().map_or(self.typed_had_upper, |text| is_capitalize_start(without_last(&text, characters)));
        if start { capitalize_first(word) } else { word.to_string() }
    }

    /// A swiped or picked word follows Shift like typed letters do.
    fn apply_shift(&mut self, word: String) -> String {
        if self.shift_lock {
            return word.to_uppercase();
        }
        if std::mem::take(&mut self.shift_on) { capitalize_first(&word) } else { word }
    }

    fn trailing_spaces(&self) -> usize {
        self.before().map_or(0, |text| text.len() - text.trim_end_matches(' ').len())
    }

    fn learn_word(&mut self, word: &str, weight: i32) {
        let capital = word.starts_with(char::is_uppercase)
            && !self.words_before(false).is_empty()
            && self.dictionary.special_casing(&word.to_lowercase()) != Some(word);
        self.personal.note(&self.dictionary, word, weight, capital);
    }

    fn record_committed_word(&mut self, word: &str) {
        let word = word.trim().to_lowercase();
        if self.password() || word.is_empty() {
            return;
        }
        if !self.last_committed.is_empty() {
            self.personal.note_pair(&self.last_committed, &word);
        }
        self.last_committed.clone_from(&word);
        self.history.push(word);
        if self.history.len() > 4 {
            self.history.remove(0);
        }
    }

    /// A correction as it is offered in the strip, cased for where it lands
    fn offer(&self, word: &str, fix: &str) -> Correction {
        let special = self.dictionary.special_casing(fix).map(str::to_string);
        Correction::new(word, special.unwrap_or_else(|| self.capitalize_for_sentence_start(fix, count(word))))
    }

    fn offer_real_word_fix(&mut self, word: &str) {
        if count(word) < 2
            || self.password()
            || !word.is_ascii()
            || has_inner_capital(word)
            || !self.dictionary.is_word(word)
            || self.personal.is_personal(word)
        {
            return;
        }
        let predicted = self.predicted_next(&self.words_before(false));
        if let Some(fix) = self.dictionary.contextual_alternative(word, &predicted) {
            self.pending = Some(self.offer(word, &fix));
        }
    }

    /// `fix` cased for where it lands, or None when Space mustn't swap `word` for it by itself. Never in
    /// password, e-mail, URL, or terminal fields, and never for a capitalized word mid-sentence, which is
    /// most likely a name.
    fn cased_auto_fix(&self, word: &str, fix: &str) -> Option<String> {
        if word.is_empty() || fix.is_empty() || self.password() || !self.sink.wants_autocorrection() || !self.dictionary.may_auto_replace(word, fix) {
            return None;
        }
        let capital = word.starts_with(char::is_uppercase);
        if capital && !is_capitalize_start(without_last(&self.before()?, count(word))) {
            return None;
        }
        let cased = match self.dictionary.special_casing(&fix.to_lowercase()) {
            Some(special) => special.to_string(),
            None if capital => capitalize_first(fix),
            None => fix.to_string(),
        };
        (cased != word).then_some(cased)
    }

    /// Which word the taps behind `word` most likely meant: where each finger landed, slips, word
    /// frequency, the sentence so far and the user's own words. None when the word didn't come from taps
    /// alone (a swipe, a pasted letter, an accent), in other languages, and in password fields.
    fn tap_decode(&mut self, word: &str) -> Option<Decoded> {
        let same = |(tap, letter): (&Tap, char)| letter.to_ascii_lowercase() == char::from(tap.letter);
        if self.taps_broken
            || self.password()
            || self.taps.len() != count(word)
            || !self.letters.valid()
            || self.dictionary.language() != "en"
            || !self.taps.iter().zip(word.chars()).all(same)
        {
            return None;
        }
        self.decoder.follow(&self.dictionary);
        let before = self.words_before(false);
        let next = before.last().map_or(Probs::new(), |previous| self.pair_prob_for(previous));
        let hints = Hints { next, follow: None, context: self.tap_context(&before) };
        self.decoder.decode(&self.taps, &self.touch_model.adjusted(&self.letters), &self.dictionary, &self.personal_lower(), &hints)
    }

    fn personal_lower(&self) -> Vec<String> {
        self.personal.all_words().iter().map(|word| word.to_lowercase()).collect()
    }

    /// The words the sentence predicts next, the best first, as the decoder wants them
    fn tap_context(&self, before: &[String]) -> std::collections::HashMap<String, usize> {
        let mut context = std::collections::HashMap::new();
        for word in self.predicted_next(before) {
            let place = context.len();
            context.entry(word.to_lowercase()).or_insert(place);
            if context.len() >= 8 {
                break;
            }
        }
        context
    }

    /// How likely each word is right after `previous`: the general pairs mixed with the user's own, so the
    /// word this user usually sends after the word before it wins close calls. English only, like the rest
    /// of the pair model
    pub fn pair_prob_for(&self, previous: &str) -> Probs {
        if self.dictionary.language() != "en" || previous.is_empty() {
            return Probs::new();
        }
        let previous = previous.to_lowercase();
        let generic = pairs::next_prob(&previous);
        match self.personal.pair_counts(&previous) {
            Some(own) => pairs::blend(generic, own),
            None => generic,
        }
    }

    /// The private typing log, off unless there is a path
    pub fn set_typing_log(&mut self, path: Option<PathBuf>) {
        if path != self.typing_log {
            self.held_log = None;
        }
        self.typing_log = path;
    }

    /// The glide's touch points, just before `swipe_word`; logged with the word that is kept
    pub fn note_swipe_path(&mut self, points: impl Iterator<Item = (f32, f32)>) {
        self.swipe_path.clear();
        if self.typing_log.is_some() {
            self.swipe_path.extend(points);
        }
    }

    fn typing_log_on(&self) -> bool {
        self.typing_log.is_some() && !self.password() && self.sink.wants_learning() && self.letters.valid()
    }

    fn flush_held_log(&mut self) {
        let (Some(held), Some(path)) = (self.held_log.take(), &self.typing_log) else { return };
        if !self.letters.valid() {
            return;
        }
        // Measured from the top-left letter key, in keys
        let first = |least: (f32, f32), at: &(f32, f32)| (least.0.min(at.0), least.1.min(at.1));
        let origin = self.letters.centre.iter().flatten().fold((f32::MAX, f32::MAX), first);
        let keys = Keys { origin, width: self.letters.key_width, height: self.letters.key_height };
        let line = if held.swiped {
            typinglog::swipe_line(&held.word, &held.points, keys, self.keyboard_size, self.dictionary.language())
        } else {
            typinglog::tap_line(&held.word, &held.points, keys)
        };
        if let Some(line) = line {
            let _ = typinglog::append(path, &line);
        }
    }

    /// Whole-word fix from context. `earlier` is the word before `next`, left as tapped at its own Space.
    /// Once `next` is typed it can make a slip clear: "I yell you" -> "I tell you", "teh dog" -> "the
    /// dog". The earlier word's taps are scored again, now also by how well `next` follows each candidate.
    /// Where the field allows autocorrection both words are swapped at once and Delete or the left slot
    /// undoes it, as for any fix; otherwise the fix is only offered in the strip. Never on a personal word
    /// or in a password field, and only while the text before the cursor is still exactly the two words.
    fn fix_earlier_word(&mut self, earlier: &SpaceWord, next: &str) -> Option<()> {
        let typed = &earlier.typed;
        if self.password() || self.dictionary.language() != "en" || !self.dictionary.is_word(next) || self.personal.is_personal(typed) {
            return None;
        }
        if self.field_word_before_cursor().is_some_and(|field| field != next) {
            return None;
        }
        let pair = format!("{typed} {next}");
        let text = self.before()?;
        let head = text.strip_suffix(&pair)?;
        let capital = typed.starts_with(char::is_uppercase);
        if head.ends_with(|c: char| c.is_alphanumeric() || c == '\'') || (capital && !is_capitalize_start(head)) {
            return None;
        }
        self.decoder.follow(&self.dictionary);

        // The pairs this word just made were learned as it went in, before anyone could tell it was a typo;
        // counted here, they would vote for the typo itself. Left out of this one check, then put back.
        let (typed_lower, next_lower) = (typed.to_lowercase(), next.to_lowercase());
        let previous = earlier.before.last().map(|word| word.to_lowercase());
        let mut own: Vec<(&str, &str)> = previous.iter().map(|previous| (previous.as_str(), typed_lower.as_str())).collect();
        own.push((&typed_lower, &next_lower));
        own.retain(|(a, b)| self.personal.pair_stats(a, b).0 > 0);
        for (a, b) in &own {
            self.personal.forget_pair(a, b);
        }
        let mut follow = pairs::before_prob(&next_lower);
        for (word, count, total) in self.personal.all_pair_stats(&next_lower) {
            let generic = follow.get(word.as_str()).copied().unwrap_or(0.0);
            follow.insert(word.clone().into(), pairs::blend_one(generic, count, total));
        }
        let hints = Hints {
            next: previous.as_deref().map_or(Probs::new(), |previous| self.pair_prob_for(previous)),
            follow: Some((follow, self.dictionary.rank_of(&next_lower).unwrap_or(20_000))),
            context: self.tap_context(&earlier.before),
        };
        let geometry = self.touch_model.adjusted(&earlier.geometry);
        let decoded = self.decoder.decode(&earlier.taps, &geometry, &self.dictionary, &self.personal_lower(), &hints);
        for (a, b) in &own {
            self.personal.note_pair(a, b);
        }

        let decoded = decoded.filter(Decoded::should_replace_with_next)?;
        let pick = &decoded.word;
        if *pick == typed_lower || !self.dictionary.may_auto_replace(typed, pick) {
            return None;
        }
        let special = self.dictionary.special_casing(pick).map(str::to_string);
        let fix = special.unwrap_or_else(|| if capital { capitalize_first(pick) } else { pick.clone() });
        let correction = Correction::new(pair, format!("{fix} {next}"));
        if self.sink.wants_autocorrection() {
            self.replace_before(count(&correction.original), &correction.replacement);
            self.last_corrected = Some(correction);
            self.swap_committed_word(typed, &fix);
        } else {
            self.pending = Some(correction);
        }
        Some(())
    }

    /// An earlier word was swapped (an undo, or a whole-word fix): puts the new word in its place in the
    /// recent words and moves the word pairs it was part of, so a typo that was fixed, or a fix that was
    /// undone, is not learned as a pair.
    fn swap_committed_word(&mut self, old: &str, new: &str) {
        let (old, new) = (old.trim().to_lowercase(), new.trim().to_lowercase());
        if old.is_empty() || new.is_empty() || old == new || self.password() {
            return;
        }
        let from = self.history.len().saturating_sub(3);
        let Some(at) = self.history[from..].iter().rposition(|word| *word == old).map(|at| from + at) else { return };
        if at > 0 {
            self.personal.forget_pair(&self.history[at - 1], &old);
            self.personal.note_pair(&self.history[at - 1], &new);
        }
        if let Some(next) = self.history.get(at + 1) {
            self.personal.forget_pair(&old, next);
            self.personal.note_pair(&new, next);
        } else {
            self.last_committed.clone_from(&new);
        }
        self.history[at] = new;
    }

    /// The word that ended up in the text tells the touch model where this user's fingers land on each of
    /// its letters.
    fn learn_touches(&mut self, word: &str) {
        if self.touch_model.learn(&self.taps, &word.to_lowercase(), &self.letters) {
            self.learns_since_save += 1;
            if self.learns_since_save >= 20 {
                self.learns_since_save = 0;
                self.touches_learned = true;
            }
        }
    }

    /// Puts a fix in the place of a word; Delete undoes it.
    fn correct(&mut self, word: &str, fix: String) -> String {
        self.replace_before(count(word), &fix);
        self.last_corrected = Some(Correction::new(word, fix.clone()));
        fix
    }

    /// The word just typed is complete (Space, Enter, punctuation): fixes what is always fixed, and
    /// suggests what might be a typo. Returns the word as it now stands in the field.
    fn finish_word(&mut self) -> String {
        let word = self.typed.clone();
        if self.in_code() {
            return word;
        }
        let lower = word.to_lowercase();
        let field_word = self.field_word_before_cursor();
        let whole_word = field_word.as_ref().is_none_or(|field| field.to_lowercase() == lower);
        let check = field_word.unwrap_or_else(|| word.clone());
        let personal = self.personal.all_words();

        if whole_word {
            let cased = pronoun(&word).filter(|pronoun| word != *pronoun).or_else(|| self.dictionary.special_casing(&lower).filter(|special| word != *special));
            let cased = cased.or_else(|| personal.iter().find(|own| own.to_lowercase() == lower && **own != word).map(String::as_str));
            if let Some(cased) = cased.map(str::to_string) {
                self.replace_before(count(&word), &cased);
                return cased;
            }
            if let Some(contraction) = self.dictionary.contraction(&lower).map(str::to_string) {
                return self.correct(&word, contraction);
            }
        }
        let inner_capital = has_inner_capital(&check);
        let unknown = !self.dictionary.is_word(&check) && !self.personal.is_personal(&check);
        // Where the fingers landed, when every letter came from a tap
        let decoded = if whole_word && !inner_capital { self.tap_decode(&check) } else { None };
        if let Some(decoded) = decoded {
            // A typo: the taps decide. Space fixes it when the word they point to clearly beats the letters
            // as typed; otherwise the best guess waits in the strip and the letters stay. A real word goes
            // only when the taps landed so far from its keys that another word is overwhelmingly more
            // likely; a tap near a key's centre never gets here. Delete puts it back.
            if (unknown || !self.personal.is_personal(&check))
                && decoded.should_replace()
                && let Some(fix) = self.cased_auto_fix(&check, &decoded.word)
            {
                self.learn_touches(&fix);
                return self.correct(&check, fix);
            }
            self.learn_touches(&check);
            if unknown {
                let fix = if decoded.changed { Some(decoded.word) } else { self.dictionary.best_correction(&check, &personal, &[]) };
                if let Some(fix) = fix {
                    self.pending = Some(self.offer(&check, &fix));
                }
                self.learn_word(&check, 1);
                return check;
            }
        }
        if unknown && check.is_ascii() && !inner_capital {
            // A clear typo is fixed right away (Wilson: "only confident fixes, one-tap undo"); the typed word
            // stays in the left slot, and Delete or a tap on it puts it back and learns it.
            let fix = self.dictionary.confident_correction(&check, &personal, &[]);
            if let Some(fix) = fix.and_then(|fix| self.cased_auto_fix(&check, &fix)) {
                return self.correct(&check, fix);
            }
            // Anything less sure is suggested in the strip, never replaced: a tap applies it, and turning it
            // down counts towards learning it.
            if let Some(fix) = self.dictionary.best_correction(&check, &personal, &[]) {
                self.pending = Some(self.offer(&check, &fix));
            }
            self.learn_word(&check, 1);
        } else {
            self.learn_word(&check, 1);
            self.offer_real_word_fix(&check);
        }
        check
    }

    pub fn type_character(&mut self, text: &str) {
        let Some(first) = text.chars().next() else { return };
        let single = count(text) == 1;
        let tap = self.next_tap.take();
        // Shortcuts use the plain key. Shift stays out of them: it is often on by itself at the start of a
        // field, which would turn Ctrl+C into Ctrl+Shift+C.
        if self.send_latched(&text.to_lowercase()) {
            return;
        }
        self.last_corrected = None;
        self.swipe_alternative = None;

        if first.is_alphabetic() || (!self.typed.is_empty() && (first == '\'' || first.is_numeric())) {
            if self.typed.is_empty() {
                self.typed_had_upper = false;
                self.taps.clear();
                self.taps_broken = false;
            }
            match tap {
                Some((x, y)) if single && first.is_ascii_alphabetic() => self.taps.push(Tap { x, y, letter: first.to_ascii_lowercase() as u8 }),
                _ => self.taps_broken = true,
            }
            self.pending = None;
            self.typed.push_str(text);
            self.last_letter = self.now();
            self.typed_had_upper |= first.is_uppercase();
            self.commit(text);
            self.auto_spaced = false;
            self.shift_on = self.shift_lock;
        } else {
            self.space_word = None;
            self.pending = None;
            // `cd ..` keeps its space.
            let code = self.in_code();
            if !self.typed.is_empty() && !self.password() && PUNCTUATION.contains(first) {
                let committed = self.finish_word();
                self.record_committed_word(&committed);
            }
            self.typed.clear();
            if self.auto_spaced && single && !code && PUNCTUATION.contains(first) {
                // "word " + "." reads "word. ": the space that a swipe or a pick added moves after the mark.
                self.replace_before(1, &format!("{text} "));
            } else {
                // A Space typed by hand before a closing mark goes too, as on PressPop: "word ," reads "word,".
                let spaces = self.trailing_spaces();
                if single && !code && CLOSING_MARKS.contains(first) && !self.password() && spaces > 0 {
                    self.erase(spaces);
                }
                self.commit(text);
                self.auto_spaced = false;
            }
        }
        self.update_auto_shift();
        self.refresh();
    }

    pub fn space(&mut self) {
        if self.send_latched("space") {
            return;
        }
        let now = self.now();
        self.pending = None;
        // Double-tap Space ends the sentence.
        if self.typed.is_empty() && now - self.last_space < 400 && !self.password() && !self.in_code() && ends_with_word_then_spaces(self.before().as_deref()) {
            self.replace_before(self.trailing_spaces().max(1), ". ");
            self.last_space = NEVER;
            self.auto_spaced = true;
            self.update_auto_shift();
            self.refresh();
            return;
        }
        self.last_space = now;
        if self.password() {
            self.commit(" ");
            self.typed.clear();
            self.refresh();
            return;
        }
        if !self.typed.is_empty() {
            self.space_after_word();
        }
        self.commit(" ");
        self.typed.clear();
        self.auto_spaced = false;
        self.update_auto_shift();
        self.refresh();
    }

    fn space_after_word(&mut self) {
        // The word before this one, if Space left it as tapped: checked again below, now that this word is
        // known.
        let earlier = self.space_word.take();
        let typed = self.typed.clone();
        let mut before = self.words_before(false);
        let taps = self.taps.clone();
        let taps_whole = !self.taps_broken && taps.len() == count(&typed) && self.letters.valid();
        let committed = self.finish_word();
        self.record_committed_word(&committed);
        let left_as_typed = committed == typed && self.last_corrected.is_none();
        if let Some(earlier) = earlier.filter(|_| left_as_typed && self.pending.is_none()) {
            self.fix_earlier_word(&earlier, &committed);
            let fix = self.last_corrected.as_ref().and_then(|fix| fix.replacement.split(' ').next());
            if let (Some(fix), Some(last)) = (fix, before.last_mut()) {
                *last = fix.to_lowercase();
                if let Some(held) = self.held_log.as_mut().filter(|held| !held.swiped) {
                    held.word = fix.to_string();
                }
            }
        }
        // The word before is kept now; this one waits for the next.
        self.flush_held_log();
        if taps_whole && self.typing_log_on() {
            self.held_log = Some(HeldLog { swiped: false, word: committed, points: taps.iter().map(|tap| (tap.x, tap.y)).collect() });
        }
        // Keeps this word for the same check at the next Space, if it went in exactly as tapped.
        if left_as_typed
            && taps_whole
            && self.dictionary.language() == "en"
            && self.field_word_before_cursor().is_none_or(|field| field == typed)
            && typed.bytes().all(|c| c.is_ascii_alphabetic())
            && !has_inner_capital(&typed)
            && !self.personal.is_personal(&typed)
        {
            self.space_word = Some(SpaceWord { typed, taps, geometry: self.letters, before });
        }
    }

    fn try_undo_last_correction(&mut self) -> bool {
        if self.password() || !self.typed.is_empty() {
            return false;
        }
        let (Some(corrected), Some(text)) = (self.last_corrected.clone(), self.before()) else { return false };
        let Some(end) = [" ", "\n"].into_iter().find(|end| text.ends_with(&format!("{}{end}", corrected.replacement))) else { return false };
        self.replace_before(count(&corrected.replacement) + 1, &format!("{}{end}", corrected.original));
        // A whole-word fix holds two words ("yell you" -> "tell you"); only the first was changed, so only
        // it is learned.
        let first = |text: &str| text.split(' ').next().unwrap_or_default().to_string();
        self.personal.add_manual(&first(&corrected.original));
        // The recent words and pairs go back to what was typed.
        let two = |text: &str| text.contains(' ');
        if two(&corrected.replacement) == two(&corrected.original) {
            self.swap_committed_word(&first(&corrected.replacement), &first(&corrected.original));
        }
        self.last_corrected = None;
        self.space_word = None;
        self.refresh();
        true
    }

    pub fn backspace(&mut self) {
        // Deleting straight after a word: it wasn't kept, so it isn't logged.
        if self.typed.is_empty() {
            self.held_log = None;
        }
        if self.send_latched("BackSpace") || self.try_undo_last_correction() {
            return;
        }
        self.sink.send_key(Key::BackSpace, false);
        self.space_word = None;
        self.sent.clear();
        self.typed.pop();
        self.taps.truncate(count(&self.typed));
        self.auto_spaced = false;
        self.swipe_alternative = None;
        self.update_auto_shift();
        self.refresh();
    }

    pub fn delete_word(&mut self) {
        if self.typed.is_empty() {
            self.held_log = None;
        }
        self.space_word = None;
        if let Some(text) = self.before().filter(|text| !text.is_empty()) {
            // The spaces before the cursor, then the word before them
            let rest = text.trim_end().trim_end_matches(|c: char| c.is_alphanumeric() || c == '\'');
            self.erase(count(&text[rest.len()..]).max(1));
        } else {
            self.sink.send_key(Key::BackSpace, true);
            self.sent.clear();
        }
        self.typed.clear();
        self.forget_offers();
        self.auto_spaced = false;
        self.update_auto_shift();
        self.refresh();
    }

    pub fn enter(&mut self) {
        if self.send_latched("Return") {
            return;
        }
        self.flush_held_log();
        self.space_word = None;
        self.pending = None;
        if !self.typed.is_empty() && !self.password() {
            let committed = self.finish_word();
            self.record_committed_word(&committed);
        }
        self.sink.send_key(Key::Return, false);
        self.note_sent("\n");
        self.typed.clear();
        self.auto_spaced = false;
        self.update_auto_shift();
        self.refresh();
    }

    pub fn move_cursor(&mut self, columns: i32, lines: i32) {
        self.flush_held_log();
        self.space_word = None;
        self.sent.clear();
        for (steps, back, forward) in [(columns, Key::Left, Key::Right), (lines, Key::Up, Key::Down)] {
            for _ in 0..steps.abs() {
                self.sink.send_key(if steps < 0 { back } else { forward }, false);
            }
        }
        self.typed.clear();
        self.forget_offers();
        self.auto_spaced = false;
        self.refresh();
    }

    /// A glided word as it is written: with its apostrophe and its own capitals
    fn cased_swipe(&self, word: &str) -> String {
        let base = self.dictionary.contraction(&word.to_lowercase()).unwrap_or(word);
        pronoun(base).or_else(|| self.dictionary.special_casing(base)).unwrap_or(base).to_string()
    }

    /// `alternatives`: the glide's runner-up words, the best first, for the strip
    pub fn swipe_word(&mut self, word: &str, alternatives: &[String]) {
        if word.is_empty() {
            return;
        }
        if !self.typed.is_empty() {
            self.space();
        }
        self.flush_held_log();
        self.space_word = None;
        self.forget_offers();
        let swiped = self.cased_swipe(word);
        let committed = self.capitalize_for_sentence_start(&swiped, 0);
        let committed = self.apply_shift(committed);
        let password = self.password();

        // A glide straight after a mark ("Hi," + glide) still gets its space.
        if !password && self.before().is_some_and(|text| text.ends_with(|c| PUNCTUATION.contains(c))) {
            self.commit(" ");
        }
        self.commit(&if password { committed.clone() } else { format!("{committed} ") });
        self.auto_spaced = !password;
        let points = std::mem::take(&mut self.swipe_path);
        if self.typing_log_on() && points.len() >= 2 {
            self.held_log = Some(HeldLog { swiped: true, word: swiped, points });
        }

        // "well" and "we'll" glide the same; offer the other in the strip. Otherwise offer the glide's
        // runner-up word, as Gboard does: one tap swaps it in.
        let runner_up = || alternatives.iter().find(|other| other.to_lowercase() != word.to_lowercase()).map(|other| self.cased_swipe(other));
        let other = self.dictionary.apostrophe_twin(word).map(str::to_string).or_else(runner_up);
        if let Some(other) = other.filter(|_| !password) {
            let other = self.capitalize_for_sentence_start(&other, count(&committed) + 1);
            self.swipe_alternative = Some(Correction::new(committed.clone(), other));
        }
        self.record_committed_word(&committed);
        self.typed.clear();
        self.update_auto_shift();
        self.refresh();
    }

    pub fn pick_suggestion(&mut self, index: usize) {
        let picked = self.suggestions.get(index).cloned().unwrap_or_default();
        if self.password() {
            return;
        }
        self.space_word = None;
        if picked.is_empty() {
            return;
        }
        let text = self.before();
        let ends_with = |end: &str| text.as_ref().is_some_and(|text| text.ends_with(end));

        if self.typed.is_empty() {
            // The third slot next to a suggested fix is a predicted next word, picked as usual below.
            if let Some(pending) = self.pending.take() {
                if index == 0 {
                    // Keeping the word as typed teaches it faster.
                    self.personal.note(&self.dictionary, &pending.original, KEPT_WEIGHT, false);
                    return self.refresh();
                }
                if index == 1 {
                    if let Some(end) = [" ", "\n"].into_iter().find(|end| ends_with(&format!("{}{end}", pending.original))) {
                        self.replace_before(count(&pending.original) + 1, &format!("{}{end}", pending.replacement));
                        self.last_corrected = Some(pending);
                    }
                    return self.refresh();
                }
            }
            if index == 0 && self.last_corrected.as_ref().is_some_and(|corrected| corrected.original == picked) {
                self.try_undo_last_correction();
                return;
            }
            if index == 0
                && let Some(alternative) = self.swipe_alternative.take_if(|alternative| alternative.replacement == picked)
            {
                if ends_with(&format!("{} ", alternative.original)) {
                    self.replace_before(count(&alternative.original) + 1, &format!("{} ", alternative.replacement));
                    let lower = alternative.replacement.to_lowercase();
                    if let Some(held) = self.held_log.as_mut().filter(|held| held.swiped) {
                        held.word = alternative.replacement;
                    }
                    if let Some(last) = self.history.last_mut() {
                        last.clone_from(&lower);
                    }
                    self.last_committed = lower;
                }
                return self.refresh();
            }
            // A predicted next word
            if text.as_ref().is_some_and(|text| text.ends_with(|c: char| !c.is_whitespace())) {
                self.commit(" ");
            }
            let word = self.capitalize_for_sentence_start(&picked, 0);
            let word = self.apply_shift(word);
            self.commit(&format!("{word} "));
            self.auto_spaced = true;
            self.record_committed_word(&word);
        } else if index == 0 && picked == self.typed {
            self.personal.note(&self.dictionary, &picked, KEPT_WEIGHT, false);
            self.commit(" ");
            self.record_committed_word(&picked);
        } else {
            let characters = count(&self.field_word_before_cursor().unwrap_or_else(|| self.typed.clone()));
            let base = self.dictionary.contraction(&picked.to_lowercase()).unwrap_or(&picked);
            let mut word = self.capitalize_for_sentence_start(pronoun(base).unwrap_or(base), characters);
            if self.typed_had_upper {
                word = capitalize_first(&word);
            }
            self.replace_before(characters, &format!("{word} "));
            self.auto_spaced = true;
            self.record_committed_word(&word);
        }
        self.typed.clear();
        self.update_auto_shift();
        self.refresh();
    }

    fn refresh(&mut self) {
        if self.password() {
            self.suggestions = Default::default();
            return;
        }
        // Offers about the last word stay only while the cursor is still right after it.
        let text = self.before();
        let typing = !self.typed.is_empty();
        let still_after = |word: &str| text.as_ref().is_none_or(|text| [" ", "\n"].iter().any(|end| text.ends_with(&format!("{word}{end}"))));
        self.swipe_alternative.take_if(|alternative| typing || !still_after(&alternative.original));
        self.pending.take_if(|pending| typing || !still_after(&pending.original));
        self.last_corrected.take_if(|corrected| !still_after(&corrected.replacement));

        if !typing {
            let last = self.words_before(true);
            let predicted = self.predicted_next(&last);
            let next = |i: usize| predicted.get(i).cloned().unwrap_or_default();
            self.suggestions = if let Some(pending) = &self.pending {
                [pending.original.clone(), pending.replacement.clone(), next(0)]
            } else {
                let left = self.last_corrected.as_ref().map(|corrected| &corrected.original);
                let left = left.or(self.swipe_alternative.as_ref().map(|alternative| &alternative.replacement));
                [left.cloned().unwrap_or_default(), next(0), next(1)]
            };
            self.previous_word = last.last().cloned().unwrap_or_default();
            self.context_words = predicted;
            return;
        }
        let word = self.typed.clone();
        let mut completions = Vec::new();
        if count(&word) >= 2 {
            let personal = self.personal.all_words();
            let predicted = self.predicted_next(&self.words_before(false));
            completions = self.dictionary.completions(&word, &personal, &predicted);
            if count(&word) >= 3 && completions.len() < 2 {
                completions.extend(self.dictionary.best_correction(&word, &personal, &predicted).filter(|fix| !completions.contains(fix)));
            }
        }
        let mut completions = completions.into_iter();
        self.suggestions = [word, completions.next().unwrap_or_default(), completions.next().unwrap_or_default()];
    }

    /// Sends `key` as a shortcut when a modifier is latched, then lets the modifiers go. False when
    /// nothing is latched
    fn send_latched(&mut self, key: &str) -> bool {
        if self.modifiers == 0 {
            return false;
        }
        self.control_key(key);
        true
    }

    pub fn toggle_modifier(&mut self, modifier: u32) {
        // Twice is the key by itself, which opens the menu of the desktop.
        if modifier == SUPER && self.modifiers == SUPER {
            self.modifiers = 0;
            return self.control_key("Super_L");
        }
        self.modifiers ^= modifier;
    }

    /// A key from the control row: an XKB keysym name like "Escape" or "Left"
    pub fn control_key(&mut self, key: &str) {
        self.sink.send_combo(key, std::mem::take(&mut self.modifiers));
        self.sent.clear();
        // Whatever it did, the word in progress is over.
        self.typed.clear();
        self.pending = None;
        self.auto_spaced = false;
        self.refresh();
    }
}

#[cfg(test)]
#[path = "typing_tests.rs"]
pub mod tests;
