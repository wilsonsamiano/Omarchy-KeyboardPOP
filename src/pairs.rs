//! Word pairs: how likely each word is right after another, ported from SafePop's NgramModel.kt.
//!
//! Two sources, mixed:
//! - Dialogue pairs, from ngram_model.txt: every line votes for its next words under its last word
//!   (the first next word 3 votes, the second 2, the rest 1).
//! - Book pairs, from books_pairs.txt: for each dictionary word, the words that most often follow it
//!   in English books published since 1980, from the Google Books Ngram Viewer English 2-grams,
//!   version 3 (2020), licensed CC BY 3.0 (credit in the README).
//!
//! The user's own pairs can be blended in on top: with n pairs seen after a word, their share is
//! n / (n + PERSONAL_K). `build.rs` makes the tables, which are searched where they are in the program.

use std::borrow::Cow;
use std::collections::HashMap;

/// How likely each word is, 0 to 1
pub type Probs = HashMap<Cow<'static, str>, f32>;

/// How much the book pairs count against the dialogue pairs
const BOOKS_WEIGHT: f32 = 0.3;
/// How fast the user's own pairs take over
const PERSONAL_K: f32 = 4.0;

/// Numbers of four bytes, one after the other
#[derive(Clone, Copy)]
struct Numbers(&'static [u8]);

impl Numbers {
    fn len(self) -> usize {
        self.0.len() / 4
    }

    fn at(self, i: usize) -> usize {
        let bytes: [u8; 4] = self.0[i * 4..i * 4 + 4].try_into().unwrap_or_default();
        u32::from_le_bytes(bytes) as usize
    }
}

/// For each word, a run of next words with their weights
struct Table {
    starts: Numbers,
    entries: &'static [u8],
}

impl Table {
    fn row(&self, word: usize) -> impl ExactSizeIterator<Item = (usize, u16)> + use<> {
        let bytes = &self.entries[self.starts.at(word) * 4..self.starts.at(word + 1) * 4];
        bytes.chunks_exact(4).map(|e| (usize::from(u16::from_le_bytes([e[0], e[1]])), u16::from_le_bytes([e[2], e[3]])))
    }
}

macro_rules! table {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name))
    };
}

static DIALOGUE: Table = Table { starts: Numbers(table!("dialogue.idx")), entries: table!("dialogue.bin") };
static BOOKS: Table = Table { starts: Numbers(table!("books.idx")), entries: table!("books.bin") };
static WORDS: &str = include_str!(concat!(env!("OUT_DIR"), "/words.txt"));
static WORD_STARTS: Numbers = Numbers(table!("words.idx"));
static PHRASES: &str = include_str!(concat!(env!("OUT_DIR"), "/phrases.txt"));
static PHRASE_STARTS: Numbers = Numbers(table!("phrases.idx"));

fn word_at(i: usize) -> &'static str {
    &WORDS[WORD_STARTS.at(i)..WORD_STARTS.at(i + 1)]
}

fn search(count: usize, wanted: &str, at: impl Fn(usize) -> &'static str) -> Option<usize> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        match at(middle).cmp(wanted) {
            std::cmp::Ordering::Equal => return Some(middle),
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
        }
    }
    None
}

fn find(word: &str) -> Option<usize> {
    search(WORD_STARTS.len() - 1, word, word_at)
}

/// The likely words after a phrase of three or four words, the best first
pub fn phrase_next(phrase: &str) -> Vec<&'static str> {
    let line = |i| {
        let rest = &PHRASES[PHRASE_STARTS.at(i)..];
        &rest[..rest.find('\n').unwrap_or(rest.len())]
    };
    let key = |i| line(i).split_once('|').map_or("", |line: (&'static str, &'static str)| line.0);
    let Some(i) = search(PHRASE_STARTS.len(), phrase, key) else { return Vec::new() };
    line(i).split_once('|').map_or(Vec::new(), |line| line.1.split(',').filter(|word| !word.is_empty()).collect())
}

fn dialogue_total(word: usize) -> f32 {
    DIALOGUE.row(word).map(|(_, votes)| u32::from(votes)).sum::<u32>() as f32
}

/// How likely each word is after this one, by its number, dialogue and books mixed
fn after(previous: &str) -> Vec<(usize, f32)> {
    let Some(id) = find(previous) else { return Vec::new() };
    let (dialogue, books) = (DIALOGUE.row(id), BOOKS.row(id));
    // What only one of the two knows counts fully when the other doesn't know the word before.
    let dialogue_share = if books.len() == 0 { 1.0 } else { 1.0 - BOOKS_WEIGHT };
    let books_share = if dialogue.len() == 0 { 1.0 } else { BOOKS_WEIGHT };
    let total = dialogue_total(id);
    let mut out: Vec<(usize, f32)> = dialogue.map(|(word, votes)| (word, f32::from(votes) / total * dialogue_share)).collect();
    let known = out.len();
    for (word, p) in books {
        let p = books_share * (f32::from(p) / 10000.0);
        match out[..known].binary_search_by_key(&word, |item| item.0) {
            Ok(at) => out[at].1 += p,
            Err(_) => out.push((word, p)),
        }
    }
    out
}

/// P(next | previous) for every known next word; empty when the word is unknown
pub fn next_prob(previous: &str) -> Probs {
    after(previous).into_iter().map(|(word, p)| (Cow::Borrowed(word_at(word)), p)).collect()
}

/// P(next | word) for every word that `next` can follow. A next word that the books don't list
/// keeps its dialogue probability as it is.
pub fn before_prob(next: &str) -> Probs {
    let Some(id) = find(next) else { return Probs::new() };
    let mut out = Probs::new();
    for word in 0..WORD_STARTS.len() - 1 {
        let votes = DIALOGUE.row(word).find(|entry| entry.0 >= id).filter(|entry| entry.0 == id).map(|entry| entry.1);
        let dialogue = votes.map_or(0.0, |votes| f32::from(votes) / dialogue_total(word));
        let p = match BOOKS.row(word).find(|entry| entry.0 == id) {
            None => dialogue,
            Some((_, p)) if DIALOGUE.row(word).len() == 0 => f32::from(p) / 10000.0,
            Some((_, p)) => (1.0 - BOOKS_WEIGHT) * dialogue + BOOKS_WEIGHT * (f32::from(p) / 10000.0),
        };
        if p > 0.0 {
            out.insert(Cow::Borrowed(word_at(word)), p);
        }
    }
    out
}

/// General pair probabilities mixed with the user's own counts after the same word
pub fn blend(generic: Probs, personal: &HashMap<String, i32>) -> Probs {
    let total: i32 = personal.values().sum();
    if total <= 0 {
        return generic;
    }
    let total = total as f32;
    let own = total / (total + PERSONAL_K);
    let mut out = generic;
    out.values_mut().for_each(|p| *p *= 1.0 - own);
    for (word, count) in personal {
        *out.entry(Cow::Owned(word.clone())).or_default() += own * *count as f32 / total;
    }
    out
}

/// One pair's mixed probability: the general one with the user's own count of that pair out of all after that word
pub fn blend_one(generic: f32, count: i32, total: i32) -> f32 {
    if total <= 0 {
        return generic;
    }
    let own = total as f32 / (total as f32 + PERSONAL_K);
    (1.0 - own) * generic + own * count as f32 / total as f32
}

/// The likeliest next words, dialogue and books mixed
pub fn next_words_mixed(previous: &str, keep: usize) -> Vec<&'static str> {
    let mut items = after(previous);
    // Words are numbered in the order of the alphabet.
    let order = |a: &(usize, f32), b: &(usize, f32)| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0));
    if items.len() > keep {
        items.select_nth_unstable_by(keep, order);
        items.truncate(keep);
    }
    items.sort_by(order);
    items.into_iter().map(|item| word_at(item.0)).collect()
}

/// The words that most often follow this one in books
pub fn next_words_from_books(previous: &str, keep: usize) -> Vec<&'static str> {
    find(previous).map_or(Vec::new(), |id| BOOKS.row(id).take(keep).map(|entry| word_at(entry.0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_line_of_the_phrase_model() {
        let mut lines = 0;
        for (phrase, next) in include_str!("data/ngram_model.txt").lines().filter_map(|line| line.trim_end().split_once('|')) {
            assert_eq!(phrase_next(phrase), next.split(',').filter(|word| !word.is_empty()).collect::<Vec<_>>(), "{phrase}");
            lines += 1;
        }
        assert!(lines > 100_000);
        assert!(phrase_next("zq zq zq zq").is_empty() && phrase_next("").is_empty());
    }

    #[test]
    fn mixes_dialogue_and_books() {
        let want = next_prob("want");
        assert!(want["to"] > want["it"]);
        assert!(!want.contains_key("zebra"));
        assert!(next_prob("no such word").is_empty());
        assert_eq!(next_words_from_books("united", 8)[0], "states");
        // Pairs the user typed count more the more often they come up.
        assert!(blend_one(want["it"], 8, 10) > want["it"]);
        assert_eq!(blend_one(want["it"], 0, 0), want["it"]);
        let own = HashMap::from([("zebra".to_string(), 4)]);
        let blended = blend(want.clone(), &own);
        assert!((blended["zebra"] - 0.5).abs() < 1e-6 && blended["to"] < want["to"]);
    }

    #[test]
    fn looks_both_ways_alike() {
        for next in ["you", "states", "the", "it"] {
            let before = before_prob(next);
            assert!(!before.is_empty());
            for (word, p) in &before {
                // next_prob lowers a dialogue pair that the books don't list; before_prob does not.
                let ahead = next_prob(word)[next];
                assert!((ahead - p).abs() < 1e-6 || (ahead / p - 0.7).abs() < 1e-4, "{word} {next} {ahead} {p}");
            }
        }
    }
}
