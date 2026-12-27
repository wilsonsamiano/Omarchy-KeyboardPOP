//! Touch-aware checking of tapped words, ported from PressPop Keyboard's TapDecoder.kt,
//! TouchModel.kt and TapAutocorrect.kt (MIT, Wilson Samiano); the tuning is kept the same.
//!
//! Before this, Space only ever saw the letters each tap snapped to: a tap on the very edge between G
//! and H and a tap dead in the middle of G both became "g", so "tgis" and a sloppy "this" looked the
//! same. The decoder keeps where every tap landed:
//!
//!   cost(word) = touch cost + slip cost + language cost
//!
//! - Touch: each tap is matched, in order, to a letter of the word, and costs by how far it landed
//!   from that key's centre (a Gaussian in key units). It is relative to the key the tap actually hit,
//!   so the word as typed costs about 0 for touch: a centre tap is very hard to overturn, an edge tap
//!   is weak evidence.
//! - Slips: a missed letter, an extra tap, two swapped letters, and a doubled letter typed once (or a
//!   single one twice) each have a price.
//! - Language: log word frequency, plus a bonus for words the sentence predicts and for the user's own
//!   words.
//!
//! The typed letters compete too: as themselves when they are a word, or as an unknown word at a fixed
//! price, so a name or slang the keyboard doesn't know is left alone unless a real word fits the taps
//! clearly better.

use crate::dictionary::Dictionary;
use crate::pairs::Probs;
use std::borrow::Cow;
use std::collections::HashMap;

/// One tap: where it landed (pixels) and the letter it typed (a-z)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tap {
    pub x: f32,
    pub y: f32,
    pub letter: u8,
}

/// Letter key centres in pixels for a to z; None for a letter the layout doesn't show
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub centre: [Option<(f32, f32)>; 26],
    /// Key pitch across and row pitch, in pixels
    pub key_width: f32,
    pub key_height: f32,
}

impl Geometry {
    pub fn valid(&self) -> bool {
        self.key_width > 0.0 && self.key_height > 0.0
    }
}

fn key_of(letter: u8) -> usize {
    usize::from(letter - b'a')
}

#[derive(Clone, Debug, Default)]
pub struct Decoded {
    /// The best word (lowercase, as listed), or the typed letters
    pub word: String,
    /// The word differs from what was typed.
    pub changed: bool,
    /// How much better than the typed letters (nats)
    pub margin: f32,
    /// How much better than the runner-up (nats)
    pub lead: f32,
    pub typed_is_word: bool,
    /// The letters the taps typed
    pub typed: String,
}

// Key units: 1.0 = one key pitch across / one row down. Tuned on PressPop's simulated typing.
const SIGMA_X: f32 = 0.36;
const SIGMA_Y: f32 = 0.29;
/// A tap nowhere near the letter
const FAR_COST: f32 = 9.0;
/// A letter with no tap
const OMIT_COST: f32 = 4.4;
/// The second of a doubled letter not typed
const OMIT_DOUBLE_COST: f32 = 1.6;
/// A tap with no letter
const INSERT_COST: f32 = 6.0;
/// The same key tapped twice by mistake
const INSERT_REPEAT_COST: f32 = 2.2;
/// Two letters typed in swapped order
const TRANSPOSE_COST: f32 = 2.9;
const RANK_OFFSET: f32 = 60.0;
const CONTEXT_TOP_BONUS: f32 = 2.0;
const CONTEXT_BONUS: f32 = 1.2;
const PERSONAL_RANK: usize = 400;
// The typed letters as an unknown word: as rare as this, plus a flat price, plus a little for each
// letter past the third (a 3-letter unknown like "wyd" is common, a 12-letter one is a typo).
const UNKNOWN_RANK: f32 = 12000.0;
const UNKNOWN_PRICE: f32 = 2.0;
const UNKNOWN_PER_LETTER: f32 = 1.5;
/// Word pairs: P(word | the word before), mixed with the estimate of P(word) from its rank
const PAIR_WEIGHT: f32 = 0.25;
/// The sum of 1/(rank + RANK_OFFSET) over the word list, which turns a rank into a probability
const UNIGRAM_NORM: f32 = 7.4;
/// The word after, when it is already typed: how well it follows each candidate
const FOLLOW_WEIGHT: f32 = 0.5;

/// What the words around this one say
#[derive(Default)]
pub struct Hints {
    /// P(word | the word before)
    pub next: Probs,
    /// P(the word after | word), when the word after is typed, and its frequency rank
    pub follow: Option<(Probs, usize)>,
    /// Words the sentence predicts next, and their place in that prediction (0 = best)
    pub context: HashMap<String, usize>,
}

/// The letters a-z of a word
fn letters_of(word: &str) -> Cow<'_, str> {
    if word.bytes().all(|c| c.is_ascii_lowercase()) {
        return Cow::Borrowed(word);
    }
    Cow::Owned(word.chars().filter(char::is_ascii_lowercase).collect())
}

/// Only a-z and an apostrophe can come from taps on this layout.
fn typeable(word: &str) -> bool {
    word.bytes().all(|c| c.is_ascii_lowercase() || c == b'\'') && word.bytes().any(|c| c != b'\'')
}

/// What each tap costs as each key, relative to the key that it typed
type Touch = Vec<[f32; 26]>;

/// Cheapest alignment of a word's letters to the taps: match, missed letter, extra tap, swapped pair.
/// None once every cell of two consecutive rows is past `limit`.
fn align(letters: &[u8], typed: &[u8], touch: &Touch, limit: f32, rows: &mut [Vec<f32>; 3]) -> Option<f32> {
    let m = typed.len();
    let insert = |j: usize| if j > 1 && typed[j - 1] == typed[j - 2] { INSERT_REPEAT_COST } else { INSERT_COST };
    let [before, previous, current] = rows;
    previous[0] = 0.0;
    for j in 1..=m {
        previous[j] = previous[j - 1] + insert(j);
    }
    let mut previous_min = 0.0;
    for (i, letter) in letters.iter().enumerate() {
        let key = key_of(*letter);
        let last = i.checked_sub(1).map(|last| letters[last]);
        let omit = if last == Some(*letter) { OMIT_DOUBLE_COST } else { OMIT_COST };
        current[0] = previous[0] + omit;
        let mut row_min = current[0];
        for j in 1..=m {
            let mut v = (previous[j - 1] + touch[j - 1][key]).min(previous[j] + omit).min(current[j - 1] + insert(j));
            if let Some(last) = last.filter(|_| j > 1) {
                v = v.min(before[j - 2] + touch[j - 2][key] + touch[j - 1][key_of(last)] + TRANSPOSE_COST);
            }
            current[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > limit && previous_min > limit {
            return None;
        }
        previous_min = row_min;
        std::mem::swap(before, previous);
        std::mem::swap(previous, current);
    }
    Some(previous[m])
}

/// The words by how many letters they have
#[derive(Default)]
pub struct Decoder {
    language: &'static str,
    by_length: Vec<Vec<(&'static str, u32)>>,
}

impl Decoder {
    /// Takes the words of the dictionary when it has other ones now.
    pub fn follow(&mut self, dictionary: &Dictionary) {
        if self.language == dictionary.language() {
            return;
        }
        self.language = dictionary.language();
        self.by_length.clear();
        for (word, rank) in dictionary.swipe_words().filter(|(word, _)| typeable(word)) {
            let count = letters_of(word).len();
            if self.by_length.len() <= count {
                self.by_length.resize(count + 1, Vec::new());
            }
            self.by_length[count].push((word, rank as u32));
        }
    }

    /// `personal`: the user's own words, lowercase
    pub fn decode(&self, taps: &[Tap], geometry: &Geometry, dictionary: &Dictionary, personal: &[String], hints: &Hints) -> Option<Decoded> {
        const KEEP: usize = 5;
        if taps.is_empty() || !geometry.valid() {
            return None;
        }
        let typed: Vec<u8> = taps.iter().map(|tap| tap.letter).collect();
        if !typed.iter().all(|letter| letter.is_ascii_lowercase() && geometry.centre[key_of(*letter)].is_some()) {
            return None;
        }
        let typed_text = String::from_utf8(typed.clone()).ok()?;
        let touch: Touch = taps
            .iter()
            .map(|tap| {
                let (x, y) = (tap.x / geometry.key_width, tap.y / geometry.key_height);
                let mut row = geometry.centre.map(|centre| {
                    centre.map_or(FAR_COST, |centre| {
                        let (dx, dy) = (x - centre.0 / geometry.key_width, y - centre.1 / geometry.key_height);
                        FAR_COST.min(dx * dx / (2.0 * SIGMA_X * SIGMA_X) + dy * dy / (2.0 * SIGMA_Y * SIGMA_Y))
                    })
                });
                let base = row[key_of(tap.letter)];
                row.iter_mut().for_each(|cost| *cost -= base);
                row
            })
            .collect();

        let language_cost = |rank: usize, word: &str| {
            let rank = rank as f32 + RANK_OFFSET;
            let mut cost = rank.ln();
            // Word pairs, written as a bonus on the rank cost, so a word the pair model has never seen
            // keeps exactly its old cost.
            if let Some(p) = hints.next.get(word).filter(|p| **p > 0.0) {
                cost -= (1.0 + PAIR_WEIGHT * p * rank * UNIGRAM_NORM).ln();
            }
            if let Some((follow, next_rank)) = &hints.follow
                && let Some(p) = follow.get(word).filter(|p| **p > 0.0)
            {
                cost -= (1.0 + FOLLOW_WEIGHT * p * (*next_rank as f32 + RANK_OFFSET) * UNIGRAM_NORM).ln();
            }
            if let Some(place) = hints.context.get(word) {
                cost -= if *place < 3 { CONTEXT_TOP_BONUS } else { CONTEXT_BONUS };
            }
            cost
        };

        let extra_letters = typed.len().saturating_sub(3) as f32;
        let mut typed_cost = (UNKNOWN_RANK + RANK_OFFSET).ln() + UNKNOWN_PRICE + UNKNOWN_PER_LETTER * extra_letters;
        let mut typed_is_word = false;
        let mut rows = [(); 3].map(|()| vec![0.0; typed.len() + 1]);
        let mut top: Vec<(f32, &str)> = Vec::new();
        let mut consider = |word, rank: usize| {
            let letters = letters_of(word);
            let language = language_cost(rank, word);
            let worst = if top.len() < KEEP { f32::MAX } else { top[KEEP - 1].0 };
            let limit = worst.min(typed_cost + 8.0) - language;
            let as_typed = letters.as_bytes() == typed;
            if limit <= 0.0 && !as_typed {
                return;
            }
            let Some(touch) = align(letters.as_bytes(), &typed, &touch, limit.max(0.5), &mut rows) else { return };
            let cost = touch + language;
            if as_typed {
                if !typed_is_word || cost < typed_cost {
                    typed_cost = cost;
                }
                typed_is_word = true;
            }
            let at = top.partition_point(|other| other.0 <= cost);
            if at < KEEP {
                top.insert(at, (cost, word));
                top.truncate(KEEP);
            }
        };

        // Personal words first
        let mut seen: Vec<&str> = Vec::new();
        for word in personal {
            if typeable(word) && letters_of(word).len().abs_diff(typed.len()) <= 2 && !seen.contains(&word.as_str()) {
                seen.push(word);
                consider(word.as_str(), dictionary.swipe_rank_of(word).unwrap_or(PERSONAL_RANK).min(PERSONAL_RANK));
            }
        }
        // Lengths nearest the typed length first, so the bound tightens early
        for difference in [0, -1, 1, -2, 2] {
            let Some(count) = typed.len().checked_add_signed(difference).filter(|count| *count > 0) else { continue };
            for (word, rank) in self.by_length.get(count).into_iter().flatten() {
                if !seen.contains(word) {
                    consider(word, *rank as usize);
                }
            }
        }

        let best = top.first().filter(|best| typed_is_word || best.0 < typed_cost);
        let Some((cost, word)) = best else {
            return Some(Decoded { word: typed_text.clone(), typed_is_word, typed: typed_text, ..Default::default() });
        };
        let second = top.get(1).map_or(f32::MAX, |second| second.0);
        let rival = if typed_is_word { second } else { second.min(typed_cost) };
        Some(Decoded {
            word: word.to_string(),
            changed: *word != typed_text,
            margin: typed_cost - cost,
            lead: if rival == f32::MAX { 99.0 } else { rival - cost },
            typed_is_word,
            typed: typed_text,
        })
    }
}

impl Decoded {
    /// "don't" for "dont" is the contraction table's job, not a fix.
    fn is_fix(&self) -> bool {
        self.changed && letters_of(&self.word) != self.typed
    }

    /// When Space may replace a tapped word with this one. What is not a word goes when the fix clearly
    /// beats the typed letters as a new word. A real word goes only when the taps were so far off that
    /// another word is overwhelmingly more likely (an edge tap, never a centre tap).
    pub fn should_replace(&self) -> bool {
        self.is_fix() && if self.typed_is_word { self.margin >= 5.0 && self.lead >= 2.0 } else { self.margin >= 1.5 && self.lead >= 0.0 }
    }

    /// The same for an earlier word, checked again once the word after it is typed ("I yell you" -> "I
    /// tell you"). It was already left alone once without the next word; SafePop tuned these on test
    /// sentences so no correct word was changed.
    pub fn should_replace_with_next(&self) -> bool {
        self.is_fix() && if self.typed_is_word { self.margin >= 3.0 && self.lead >= 1.0 } else { self.margin >= 0.5 }
    }
}

/// Samples before a key trusts its own average
const KEY_PRIOR: f32 = 12.0;
/// Samples before the keyboard-wide offset counts fully
const GLOBAL_TRUST: f32 = 30.0;
/// Never move a centre more than this (key units)
const MAX_SHIFT: f32 = 0.45;
/// A tap farther than this from its letter is a slip.
const MAX_SAMPLE: f32 = 0.75;
const MAX_COUNT: f32 = 250.0;
const GLOBAL_MAX: f32 = 1500.0;
/// Taps learned before hits are measured from the lean
const LEAN_TRUST: f32 = 60.0;
/// The most a hit is moved, in key units
const MAX_LEAN: f32 = 0.3;

/// Sums of how far taps landed from the centre, and how many there were
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Offset {
    x: f32,
    y: f32,
    count: f32,
}

impl Offset {
    /// Running averages that keep adapting: past `most` samples older evidence fades, so a new grip or a
    /// new screen is picked up.
    fn add(&mut self, (x, y): (f32, f32), most: f32) {
        if self.count >= most {
            let keep = (most - 1.0) / most;
            *self = Self { x: self.x * keep, y: self.y * keep, count: self.count * keep };
        }
        *self = Self { x: self.x + x, y: self.y + y, count: self.count + 1.0 };
    }

    fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.split(',').map(|number| number.parse::<f32>().ok().filter(|n| n.is_finite()));
        let offset = Self { x: numbers.next()??, y: numbers.next()??, count: numbers.next()?? };
        (numbers.next().is_none() && offset.count >= 0.0).then_some(offset)
    }
}

impl std::fmt::Display for Offset {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:.3},{:.3},{:.3}", self.x, self.y, self.count)
    }
}

/// Learns where this user's fingers actually land on each key. Most people hit a little below and to
/// one side of each key's centre, by a different amount on each side of the screen. Every word that
/// ends up in the text tells it, for each letter, where the finger landed; the decoder then measures
/// taps against the learned centres. It never changes which key a tap types on screen, only how much an
/// edge tap counts at Space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TouchModel {
    keys: [Offset; 26],
    all: Offset,
}

impl TouchModel {
    pub fn adjusted(&self, geometry: &Geometry) -> Geometry {
        let mut out = *geometry;
        let share = if self.all.count > 0.0 { (self.all.count / GLOBAL_TRUST).min(1.0) / self.all.count } else { 0.0 };
        for (centre, key) in out.centre.iter_mut().zip(&self.keys) {
            if let Some((x, y)) = centre {
                let shift = |own: f32, all: f32| ((own + KEY_PRIOR * all * share) / (key.count + KEY_PRIOR)).clamp(-MAX_SHIFT, MAX_SHIFT);
                *x += shift(key.x, self.all.x) * geometry.key_width;
                *y += shift(key.y, self.all.y) * geometry.key_height;
            }
        }
        out
    }

    /// How far, in pixels, this user's taps land from the centres they aim at, averaged over the whole
    /// keyboard; zero until there is enough data to trust it. The keys are looked up from where the
    /// finger meant to be, so a finger that always lands a little low still types the key it aimed at.
    pub fn lean(&self, geometry: &Geometry) -> (f32, f32) {
        if self.all.count < LEAN_TRUST || !geometry.valid() {
            return (0.0, 0.0);
        }
        let average = |sum: f32| (sum / self.all.count).clamp(-MAX_LEAN, MAX_LEAN);
        (average(self.all.x) * geometry.key_width, average(self.all.y) * geometry.key_height)
    }

    /// Learns from one committed word, one tap per letter. True when anything was learned.
    pub fn learn(&mut self, taps: &[Tap], word: &str, geometry: &Geometry) -> bool {
        let letters = letters_of(word);
        if letters.len() != taps.len() || letters.len() < 2 || !geometry.valid() {
            return false;
        }
        let mut offsets = Vec::new();
        for (tap, letter) in taps.iter().zip(letters.bytes()) {
            let Some((x, y)) = geometry.centre[key_of(letter)] else { return false };
            offsets.push((key_of(letter), ((tap.x - x) / geometry.key_width, (tap.y - y) / geometry.key_height)));
        }
        let all = offsets.len();
        offsets.retain(|(_, offset)| offset.0.abs() <= MAX_SAMPLE && offset.1.abs() <= MAX_SAMPLE);
        // More than one wild tap: the taps don't line up with the word (it was edited, or fixed from
        // slips). Learn nothing.
        if all - offsets.len() > 1 {
            return false;
        }
        for (key, offset) in &offsets {
            self.keys[*key].add(*offset, MAX_COUNT);
            self.all.add(*offset, GLOBAL_MAX);
        }
        !offsets.is_empty()
    }

    /// The same text as PressPop saves, so the two can be compared
    pub fn serialize(&self) -> String {
        let mut out = format!("v1;{}", self.all);
        for (letter, key) in (b'a'..).zip(&self.keys).filter(|(_, key)| key.count > 0.0) {
            out += &format!(";{}:{key}", char::from(letter));
        }
        out
    }

    /// None for a damaged or old text
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix("v1;")?.split(';');
        let mut model = Self { all: Offset::parse(parts.next()?)?, ..Default::default() };
        for part in parts.filter(|part| !part.is_empty()) {
            let (letter, offset) = part.split_once(':')?;
            let [letter @ b'a'..=b'z'] = letter.as_bytes() else { return None };
            model.keys[key_of(*letter)] = Offset::parse(offset)?;
        }
        Some(model)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A plain QWERTY grid, keys 40 pixels apart, so tests can tap a key's centre or its edge
    pub fn grid() -> Geometry {
        let mut grid = Geometry { key_width: 40.0, key_height: 40.0, ..Default::default() };
        for (row, (letters, left)) in [("qwertyuiop", 20.0), ("asdfghjkl", 40.0), ("zxcvbnm", 80.0)].iter().enumerate() {
            for (i, letter) in letters.bytes().enumerate() {
                grid.centre[key_of(letter)] = Some((left + 40.0 * i as f32, 20.0 + 40.0 * row as f32));
            }
        }
        grid
    }

    #[test]
    fn learns_and_survives_a_save() {
        let grid = grid();
        let mut model = TouchModel::default();
        assert_eq!(model.lean(&grid), (0.0, 0.0));
        for _ in 0..40 {
            // Every tap a little low and to the right, as most people's are
            let taps = "and".bytes().map(|letter| {
                let (x, y) = grid.centre[key_of(letter)].unwrap();
                Tap { x: x + 6.0, y: y + 8.0, letter }
            });
            assert!(model.learn(&taps.collect::<Vec<_>>(), "and", &grid));
        }
        let (x, y) = model.lean(&grid);
        assert!((x - 6.0).abs() < 0.01 && (y - 8.0).abs() < 0.01);
        let text = model.serialize();
        assert_eq!(TouchModel::parse(&text).unwrap().serialize(), text);
        for bad in ["", "v1;garbage", "v1;1,2", "v1;1,2,-3", "v1;1,2,3;ab:1,2,3", "v1;1,2,3;a:nan,2,3"] {
            assert_eq!(TouchModel::parse(bad), None, "{bad}");
        }
    }
}
