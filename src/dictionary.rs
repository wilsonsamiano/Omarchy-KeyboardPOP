//! The word knowledge behind suggestions, autocorrect, and swipe typing, ported from PressPop
//! Keyboard's Dictionary.kt and NgramModel.kt (MIT, Wilson Samiano). The algorithms and their
//! thresholds are kept as they are on Android, so both keyboards suggest and correct alike.
//! Everything is on this device: the word lists are part of the program.

use crate::json::Json;
use crate::pairs;
use std::collections::{HashMap, HashSet};

pub const LANGUAGES: [&str; 3] = ["en", "tl", "es"];

const TABLES: &str = include_str!("data/tables.json");
const SKIP_NAMES: &str = include_str!("data/export_skip_names.txt");

/// Measured on the typo list in the tests, shared with PressPop's Dictionary.kt: a missed doubled
/// letter at 0.4 took it from 89% to 95%.
const DOUBLED_LETTER_COST: f32 = 0.4;
const FREQUENCY_WEIGHT: f32 = 0.5;
/// 1.2: two neighbouring-key slips in a short word ("tgjs" for "this", tapped on the Surface)
/// still count as one clear fix.
const CONFIDENT_MAX_DISTANCE: f32 = 1.2;
const CONFIDENT_MAX_RANK: usize = 6000;
const CONFIDENT_MARGIN: f32 = 0.2;
const CONFIDENT_RARE_MARGIN: f32 = 0.1;

/// Everyday words the list lacks: suggested a fix at most, never replaced
const NEVER_AUTOCORRECT: [&str; 73] = [
    "wifi", "irl", "thx", "vlog", "pwned", "lol", "lmao", "omg", "btw", "idk", "tbh", "imo", "imho", "fyi", "asap", "brb", "ttyl",
    "lmk", "nvm", "ikr", "smh", "rn", "tmrw", "tmr", "bday", "convo", "hmm", "hmmm", "woah", "whoa", "async", "npm", "plz", "pls",
    "gonna", "wanna", "gotta", "kinda", "sorta", "dunno", "lemme", "gimme", "yall", "ya", "yep", "nope", "nah", "yay", "ugh",
    "uhh", "haha", "hahaha", "lolol", "xd", "jk", "np", "ty", "tysm", "ok", "okk", "kk", "wyd", "hbu", "wbu", "bff", "tmi", "ily",
    "ngl", "istg", "ofc", "obv", "afaik", "fwiw",
];

fn length(word: &str) -> usize {
    if word.is_ascii() { word.len() } else { word.chars().count() }
}

/// Where a letter is on a QWERTY layout, with the rows offset like on the real keyboard
fn key_position(c: u32) -> Option<(f32, f32)> {
    let c = u8::try_from(c).ok()?;
    for (row, (letters, offset)) in [(b"qwertyuiop".as_slice(), 0.0), (b"asdfghjkl", 0.25), (b"zxcvbnm", 0.75)].iter().enumerate() {
        if let Some(column) = letters.iter().position(|letter| *letter == c) {
            return Some((column as f32 + offset, row as f32));
        }
    }
    None
}

/// 0 for the same key, 0.6 for physically adjacent keys, 1 otherwise
fn substitution_cost(a: u32, b: u32) -> f32 {
    if a == b {
        return 0.0;
    }
    match (key_position(a), key_position(b)) {
        (Some(a), Some(b)) if (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) <= 2.0 => 0.6,
        _ => 1.0,
    }
}

/// Edits between two words. An adjacent transposition is one edit, so "teh" is one edit from "the".
pub fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut dp = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in dp.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        dp[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            dp[i][j] = (dp[i - 1][j] + 1).min(dp[i][j - 1] + 1).min(dp[i - 1][j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                dp[i][j] = dp[i][j].min(dp[i - 2][j - 2] + 1);
            }
        }
    }
    dp[a.len()][b.len()]
}

/// Keyboard-aware distance with three rolling rows and an early exit once two consecutive rows are
/// past the limit (a transposition reads two rows back). A missed or extra doubled letter ("realy",
/// "untill") costs `doubled` instead of a whole edit.
fn weighted_distance<T: Copy + Into<u32>>(a: &[T], b: &[T], limit: f32, doubled: f32, rows: &mut [Vec<f32>; 3]) -> f32 {
    let (n, m) = (a.len(), b.len());
    let (a, b) = (|i: usize| a[i].into(), |i: usize| b[i].into());
    rows.iter_mut().for_each(|row| row.resize(row.len().max(m + 1), 0.0));
    let [before, previous, current] = rows;
    for (j, cost) in previous.iter_mut().enumerate() {
        *cost = j as f32;
    }
    let mut previous_min = 0.0;
    for i in 1..=n {
        current[0] = i as f32;
        let mut row_min = current[0];
        let extra = if i > 1 && a(i - 1) == a(i - 2) { doubled } else { 1.0 };
        for j in 1..=m {
            let missing = if j > 1 && b(j - 1) == b(j - 2) { doubled } else { 1.0 };
            let mut v = (previous[j] + extra).min(current[j - 1] + missing).min(previous[j - 1] + substitution_cost(a(i - 1), b(j - 1)));
            if i > 1 && j > 1 && a(i - 1) == b(j - 2) && a(i - 2) == b(j - 1) {
                v = v.min(before[j - 2] + 0.6);
            }
            current[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > limit && previous_min > limit {
            return f32::MAX;
        }
        previous_min = row_min;
        std::mem::swap(before, previous);
        std::mem::swap(previous, current);
    }
    previous[m]
}

fn word_distance(a: &str, b: &str, limit: f32, doubled: f32, rows: &mut [Vec<f32>; 3]) -> f32 {
    if a.is_ascii() && b.is_ascii() {
        return weighted_distance(a.as_bytes(), b.as_bytes(), limit, doubled, rows);
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    weighted_distance(&a, &b, limit, doubled, rows)
}

/// The best word for a typo, and how far behind the next best is
struct Ranked {
    word: String,
    score: f32,
    distance: f32,
    rank: usize,
    second_score: f32,
    second_rank: usize,
}

type WordMap = HashMap<String, String>;
type ListMap = HashMap<String, Vec<String>>;

pub struct Dictionary {
    language: &'static str,
    contractions: WordMap,
    rank_casing: WordMap,
    brand_casing: WordMap,
    bigrams: ListMap,
    trigrams: ListMap,
    confusables: ListMap,
    /// The words of this language by frequency, then brand names, all lowercase
    words: Vec<&'static str>,
    /// How many of them are not brand names
    common: usize,
    /// The place of every word in the list; brand names that are in it twice are counted here.
    ranks: Vec<u32>,
    /// Rank for swipe scoring: the place in the list, but hand-added everyday words count as ordinary.
    swipe_ranks: Vec<u32>,
    /// Places in `words`, sorted by word
    sorted: Vec<u32>,
}

impl Dictionary {
    pub fn new() -> Self {
        let tables = Json::parse(TABLES).unwrap_or(Json::Null);
        let entries = |name: &str| match tables.get(name) {
            Some(Json::Object(entries)) => entries.clone(),
            _ => Vec::new(),
        };
        let text = |value: &Json| if let Json::Text(text) = value { text.clone() } else { String::new() };
        let texts = |value: &Json| value.list().iter().map(text).collect::<Vec<_>>();
        let words = |name| entries(name).iter().map(|(key, value)| (key.clone(), text(value))).collect();
        let lists = |name| entries(name).iter().map(|(key, value)| (key.clone(), texts(value))).collect();
        let mut confusables = ListMap::new();
        for group in tables.get("confusables").map_or(&[][..], Json::list) {
            let group = texts(group);
            for word in &group {
                confusables.insert(word.clone(), group.iter().filter(|other| *other != word).cloned().collect());
            }
        }
        let mut dictionary = Self {
            language: "en",
            contractions: words("contractions"),
            rank_casing: words("rankCasing"),
            brand_casing: words("brandCasing"),
            bigrams: lists("bigrams"),
            trigrams: lists("trigrams"),
            confusables,
            words: Vec::new(),
            common: 0,
            ranks: Vec::new(),
            swipe_ranks: Vec::new(),
            sorted: Vec::new(),
        };
        dictionary.rebuild_index();
        dictionary
    }

    pub fn language(&self) -> &'static str {
        self.language
    }

    pub fn set_language(&mut self, code: &str) {
        let language = LANGUAGES.into_iter().find(|language| *language == code).unwrap_or("en");
        if language != self.language {
            self.language = language;
            self.rebuild_index();
        }
    }

    fn rebuild_index(&mut self) {
        let list = match self.language {
            "tl" => include_str!("data/words_tl.txt"),
            "es" => include_str!("data/words_es.txt"),
            _ => include_str!("data/words_en.txt"),
        };
        let list = || list.lines().map(str::trim).filter(|word| !word.is_empty());
        // Brand names join the pool so they can be swiped and completed.
        let mut brands: Vec<&'static str> = self.brand_casing.keys().filter_map(|key| in_tables(key)).collect();
        brands.sort_unstable();
        let mut seen = HashSet::new();
        self.common = list().count();
        self.words = Vec::with_capacity(self.common + brands.len());
        self.ranks = Vec::with_capacity(self.common + brands.len());
        for (rank, word) in list().chain(brands).enumerate() {
            if seen.insert(word) {
                self.words.push(word);
                self.ranks.push(rank as u32);
            }
        }
        self.sorted = (0..self.words.len() as u32).collect();
        self.sorted.sort_unstable_by_key(|i| self.words[*i as usize]);

        // Wilson glided "swipe" and got "store": the English list is the web frequency list followed
        // by hand-added everyday words (android, can't, don't, i'm, swipe, they're...) and military
        // ranks. The hand-added words sit at 17,000+ only because they were appended, so glide
        // scoring treated "swipe" and "don't" as rarer than almost anything. For glides they count as
        // mid-frequency words; rank abbreviations keep their place, so "ssg" never steals a glide.
        const HAND_ADDED_RANK: u32 = 1500;
        let hand_added = self.words.windows(2).position(|pair| pair == ["amaze", "android"]).map_or(usize::MAX, |i| i + 1);
        let everyday = |word: &str| !self.rank_casing.contains_key(word) && !self.brand_casing.contains_key(word);
        let rank = |(i, word): (usize, &&'static str)| if i >= hand_added && everyday(word) { (i as u32).min(HAND_ADDED_RANK) } else { i as u32 };
        self.swipe_ranks = self.words.iter().enumerate().map(rank).collect();
    }

    /// Where a lowercase word is in `words`
    fn place(&self, lower: &str) -> Option<usize> {
        let at = self.sorted.binary_search_by(|i| self.words[*i as usize].cmp(lower)).ok()?;
        Some(self.sorted[at] as usize)
    }

    fn knows(&self, lower: &str) -> bool {
        self.place(lower).is_some()
    }

    pub fn is_word(&self, word: &str) -> bool {
        self.knows(&word.to_lowercase())
    }

    pub fn rank_of(&self, lower: &str) -> Option<usize> {
        self.place(lower).map(|i| self.ranks[i] as usize)
    }

    /// Mostly names of people and places, kept out of the swipe-data export
    pub fn export_skip_names() -> HashSet<String> {
        SKIP_NAMES.lines().map(|line| line.trim().to_lowercase()).filter(|name| !name.is_empty() && !name.starts_with('#')).collect()
    }

    /// Swipe candidates by frequency, with their ranks for scoring
    pub fn swipe_words(&self) -> impl Iterator<Item = (&'static str, usize)> {
        self.words.iter().copied().zip(self.swipe_ranks.iter().map(|rank| *rank as usize))
    }

    pub fn swipe_rank_of(&self, lower: &str) -> Option<usize> {
        self.place(lower).map(|i| self.swipe_ranks[i] as usize)
    }

    /// Rank abbreviations and brand names, or None
    pub fn special_casing(&self, word: &str) -> Option<&str> {
        let lower = word.to_lowercase();
        if let Some(cased) = self.rank_casing.get(&lower) {
            return Some(cased);
        }
        // A brand that is also an ordinary word ("apple") is never forced; only a tap on its
        // suggestion picks the company.
        let ordinary = self.rank_of(&lower).is_some_and(|rank| rank < self.common);
        self.brand_casing.get(&lower).filter(|_| !ordinary).map(String::as_str)
    }

    pub fn contraction(&self, lower: &str) -> Option<&str> {
        self.contractions.get(lower).map(String::as_str)
    }

    pub fn is_contraction_form(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        self.contractions.values().any(|form| form.to_lowercase() == lower)
    }

    /// "well" -> "we'll": a swipe cannot see the apostrophe.
    pub fn apostrophe_twin(&self, word: &str) -> Option<&'static str> {
        let lower = word.to_lowercase();
        if lower.contains('\'') {
            return None;
        }
        self.words.iter().copied().find(|word| word.contains('\'') && word.replace('\'', "") == lower)
    }

    /// Up to five words starting with the prefix: personal first, then the context's predictions,
    /// then apostrophe forms, then by frequency
    pub fn completions(&self, prefix: &str, personal: &[String], boost: &[String]) -> Vec<String> {
        if length(prefix) < 2 {
            return Vec::new();
        }
        let prefix = prefix.to_lowercase();
        // Personal words keep their own casing ("Angel").
        let personal_lower: HashSet<String> = personal.iter().map(|word| word.to_lowercase()).collect();
        let personal_hits = personal.iter().filter(|word| word.to_lowercase().starts_with(&prefix));
        let mut boosted: Vec<String> = Vec::new();
        for word in boost {
            let lower = word.to_lowercase();
            if lower.starts_with(&prefix) && !personal_lower.contains(&lower) && self.knows(&lower) && !boosted.contains(&lower) {
                boosted.push(lower);
            }
        }
        let from = self.sorted.partition_point(|i| self.words[*i as usize] < prefix.as_str());
        let mut hits: Vec<u32> = self.sorted[from..].iter().copied().take_while(|i| self.words[*i as usize].starts_with(&prefix)).collect();
        hits.sort_unstable();
        let hits: Vec<&str> = hits.into_iter().map(|i| self.words[i as usize]).collect();
        let hits = hits.iter().copied().filter(|word| !personal_lower.contains(*word) && !boosted.iter().any(|b| b == word));
        let (apostrophe, common): (Vec<&str>, Vec<&str>) = hits.partition(|word| word.contains('\''));

        let mut result: Vec<String> = Vec::new();
        for word in personal_hits.map(String::as_str).chain(boosted.iter().map(String::as_str)).chain(apostrophe).chain(common) {
            let lower = word.to_lowercase();
            let cased = self.rank_casing.get(&lower).or_else(|| self.brand_casing.get(&lower)).map_or(word, String::as_str);
            if !result.iter().any(|known| known == cased) {
                result.push(cased.to_string());
            }
            if result.len() == 5 {
                break;
            }
        }
        result
    }

    fn rank_correction(&self, word: &str, personal: &[String], boost: &[String]) -> Option<Ranked> {
        let word = word.to_lowercase();
        if word.len() < 3 || !word.is_ascii() || self.knows(&word) || personal.iter().any(|p| p.to_lowercase() == word) {
            return None;
        }
        // Frequency only breaks ties inside one edit-cost step: a two-edit word never beats a one-edit
        // word. 1.2: two neighbouring-key slips ("tgjs").
        let limit: f32 = if word.len() <= 4 { 1.2 } else { 2.0 };
        let max_length_gap = limit as usize;
        let rank_scale = (1.0 + self.words.len() as f32).ln();
        let boost: HashSet<String> = boost.iter().map(|word| word.to_lowercase()).collect();
        let mut rows = [Vec::new(), Vec::new(), Vec::new()];
        let mut best: Option<Ranked> = None;
        let mut consider = |candidate: &str, lower: &str, rank: Option<usize>| {
            if length(lower).abs_diff(word.len()) > max_length_gap {
                return;
            }
            let distance = word_distance(&word, lower, limit, DOUBLED_LETTER_COST, &mut rows);
            if distance > limit {
                return;
            }
            let frequency = rank.map_or(FREQUENCY_WEIGHT, |rank| FREQUENCY_WEIGHT * (1.0 + rank as f32).ln() / rank_scale);
            let mut score = distance + frequency - if rank.is_none() { 0.2 } else { 0.0 };
            if boost.contains(lower) {
                score -= 0.35;
            }
            let rank = rank.unwrap_or(0);
            let Some(best) = &mut best else {
                let word = candidate.to_string();
                best = Some(Ranked { word, score, distance, rank, second_score: f32::MAX, second_rank: usize::MAX });
                return;
            };
            if best.word.to_lowercase() == lower {
                // The same word twice (personal and dictionary) is no rival.
                if score < best.score {
                    (best.score, best.distance, best.word, best.rank) = (score, distance, candidate.to_string(), rank);
                }
            } else if score < best.score {
                (best.second_score, best.second_rank) = (best.score, best.rank);
                (best.score, best.distance, best.word, best.rank) = (score, distance, candidate.to_string(), rank);
            } else if score < best.second_score {
                (best.second_score, best.second_rank) = (score, rank);
            }
        };
        for word in personal {
            consider(word, &word.to_lowercase(), None);
        }
        for (i, word) in self.words.iter().enumerate() {
            consider(word, word, Some(i));
        }
        best
    }

    /// The closest word for a typo, or None when it is a word or nothing is close
    pub fn best_correction(&self, word: &str, personal: &[String], boost: &[String]) -> Option<String> {
        self.rank_correction(word, personal, boost).map(|ranked| ranked.word)
    }

    /// The fix Space may apply by itself: at most one slip away, a common word, and clearly better
    /// than the next candidate. None when the keyboard should only suggest (Wilson: "only confident
    /// fixes, one-tap undo").
    pub fn confident_correction(&self, word: &str, personal: &[String], boost: &[String]) -> Option<String> {
        let lower = word.to_lowercase();
        if NEVER_AUTOCORRECT.contains(&lower.as_str()) {
            return None;
        }
        let ranked = self.rank_correction(word, personal, boost)?;
        if self.looks_like_inflection(&lower, &ranked.word.to_lowercase())
            || ranked.rank > CONFIDENT_MAX_RANK
            || ranked.distance > CONFIDENT_MAX_DISTANCE
        {
            return None;
        }
        let margin = ranked.second_score - ranked.score;
        let rival_is_rare = ranked.second_rank > 8 * ranked.rank + 5000;
        (margin >= CONFIDENT_MARGIN || (rival_is_rare && margin >= CONFIDENT_RARE_MARGIN)).then_some(ranked.word)
    }

    /// Whether Space may swap `word` for `fix` by itself: never for the words people type on purpose
    /// (ok, lol...) or for a plural, past tense or other ending of the fix
    pub fn may_auto_replace(&self, word: &str, fix: &str) -> bool {
        let word = word.to_lowercase();
        !NEVER_AUTOCORRECT.contains(&word.as_str()) && !self.looks_like_inflection(&word, &fix.to_lowercase())
    }

    /// A word the list lacks but that is a known word plus an ending ("texting", "googled", "apps")
    /// is probably real, not a typo. A fix that keeps the same stem and ending is still a spelling fix
    /// of that form ("occured").
    fn looks_like_inflection(&self, word: &str, fix: &str) -> bool {
        ["ing", "ed", "d", "es", "s", "er", "ers", "y", "ly", "ies", "ied"].into_iter().any(|ending| {
            let Some(stem) = word.strip_suffix(ending).filter(|stem| length(stem) >= 3) else { return false };
            let known = self.knows(stem)
                || (["ing", "ed", "er", "ers"].contains(&ending) && self.knows(&format!("{stem}e")))
                || (["ies", "ied"].contains(&ending) && self.knows(&format!("{stem}y")));
            let shorter = &stem[..stem.char_indices().next_back().map_or(0, |last| last.0)];
            known && !(fix.starts_with(shorter) && fix.ends_with(ending))
        })
    }

    /// A valid word that the context says is probably another (form/from, their/there)
    pub fn contextual_alternative(&self, word: &str, predicted: &[String]) -> Option<String> {
        let word = word.to_lowercase();
        let rank = self.rank_of(&word).filter(|_| length(&word) >= 2)?;
        let mut top: Vec<String> = Vec::new();
        for candidate in predicted {
            let lower = candidate.to_lowercase();
            if !top.contains(&lower) {
                top.push(lower);
            }
            if top.len() >= 8 {
                break;
            }
        }
        if top.contains(&word) {
            return None;
        }
        let confusables = self.confusables.get(&word);
        let mut rows = [Vec::new(), Vec::new(), Vec::new()];
        top.into_iter().find(|candidate| {
            // Known mix-ups (their/there) are the point, even for common words.
            if confusables.is_some_and(|others| others.contains(candidate)) {
                return true;
            }
            let Some(candidate_rank) = self.rank_of(candidate) else { return false };
            rank >= 150
                && length(&word) >= 3
                && length(candidate) >= 3
                && length(candidate).abs_diff(length(&word)) <= 1
                && candidate_rank < rank
                && word_distance(&word, candidate, 0.6, 1.0, &mut rows) <= 0.6
        })
    }

    /// The word that a traced letter sequence most likely spells, by letters only
    pub fn best_swipe_match(&self, traced: &str, personal: &[String]) -> Option<String> {
        let traced = traced.to_lowercase();
        let letters: Vec<char> = traced.chars().collect();
        if letters.len() < 3 {
            return None;
        }
        if self.knows(&traced) {
            return Some(traced);
        }
        if let Some(word) = personal.iter().find(|word| word.to_lowercase() == traced) {
            return Some(word.clone());
        }
        let candidates = || personal.iter().map(|word| (word.as_str(), word.to_lowercase())).chain(self.words.iter().map(|word| (*word, word.to_string())));
        let mut best: Option<(usize, &str)> = None;
        for (word, lower) in candidates() {
            if lower.chars().next() == letters.first().copied() && lower.chars().next_back() == letters.last().copied() {
                let distance = levenshtein(&traced, &lower);
                if best.is_none_or(|best| distance < best.0) {
                    best = Some((distance, word));
                }
            }
        }
        if let Some((0..=2, word)) = best {
            return Some(word.to_string());
        }
        // A trace crosses extra keys on the way, so look for a word that appears in order inside it,
        // starting on the first traced letter; the most compact span wins, then the longest word.
        let mut best: Option<(usize, String)> = None;
        for (_, lower) in candidates() {
            if length(&lower) < 3 || lower.chars().next() != letters.first().copied() {
                continue;
            }
            let (mut next, mut last) = (0, 0);
            let matched = lower.chars().all(|c| {
                let found = letters[next..].iter().position(|letter| *letter == c);
                if let Some(skip) = found {
                    last = next + skip;
                    next = last + 1;
                }
                found.is_some()
            });
            // It starts on the first letter, so the span is where it ends.
            if matched && best.as_ref().is_none_or(|(span, word)| last < *span || (last == *span && length(&lower) > length(word))) {
                best = Some((last, lower));
            }
        }
        best.map(|best| best.1)
    }

    /// Next words for the words before the cursor, from the last three or four of them
    pub fn ngram_next(words: &[String]) -> Vec<&'static str> {
        for count in [4, 3] {
            if let Some(from) = words.len().checked_sub(count) {
                let next = pairs::phrase_next(&words[from..].join(" "));
                if !next.is_empty() {
                    return next;
                }
            }
        }
        Vec::new()
    }

    pub fn trigram_next(&self, before: &str, previous: &str) -> &[String] {
        if before.is_empty() {
            return &[];
        }
        self.trigrams.get(&format!("{before} {previous}")).map_or(&[], Vec::as_slice)
    }

    pub fn bigram_next(&self, previous: &str) -> &[String] {
        self.bigrams.get(previous).map_or(&[], Vec::as_slice)
    }
}

/// The same text, as it stands in the program's own copy of the tables
fn in_tables(key: &str) -> Option<&'static str> {
    TABLES.find(&format!("\"{key}\"")).map(|at| &TABLES[at + 1..at + 1 + key.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn knows_words() {
        let dictionary = Dictionary::new();
        assert!(dictionary.is_word("Hello") && !dictionary.is_word("helllo"));
        assert_eq!(dictionary.rank_of("the"), Some(0));
        for list in [include_str!("data/words_en.txt"), include_str!("data/words_tl.txt"), include_str!("data/words_es.txt")] {
            assert!(list.lines().all(|word| word.to_lowercase() == word), "the lists must be lowercase");
        }
    }

    #[test]
    fn corrects_typos_by_keyboard_distance() {
        let dictionary = Dictionary::new();
        let best = |word| dictionary.best_correction(word, &[], &[]);
        for (typo, want) in
            [("teh", "the"), ("keybaord", "keyboard"), ("helo", "hello"), ("realy", "really"), ("sory", "sorry"), ("finaly", "finally")]
        {
            assert_eq!(best(typo).as_deref(), Some(want));
        }
        assert_eq!(best("the"), None);
        assert_eq!(best("café"), None); // accented words are left alone
        assert_eq!(levenshtein("teh", "the"), 1);
    }

    #[test]
    fn only_clear_fixes_are_confident() {
        let dictionary = Dictionary::new();
        let fix = |word| dictionary.confident_correction(word, &[], &[]);
        for (typo, want) in [
            ("teh", "the"),
            ("adn", "and"),
            ("jsut", "just"),
            ("realy", "really"),
            ("occured", "occurred"),
            ("becuase", "because"),
            ("recieve", "receive"),
            ("tgis", "this"),
            ("tgjs", "this"), // Wilson's taps on the Surface
        ] {
            assert_eq!(fix(typo).as_deref(), Some(want));
        }
        // what or want, who or how
        for word in ["waht", "hwo", "the", "texting", "googled", "emailing", "zoomed", "lol", "wifi", "whoa", "thx", "wyd", "bff"] {
            assert_eq!(fix(word), None, "{word}");
        }
        assert_eq!(dictionary.confident_correction("guinard", &texts(&["Guinard"]), &[]), None);
    }

    #[test]
    fn completes_by_frequency_and_context() {
        let dictionary = Dictionary::new();
        // Apostrophe forms come before plain words, as on Android, unless context says otherwise.
        assert_eq!(dictionary.completions("th", &[], &[])[0], "that's");
        assert_eq!(dictionary.completions("th", &[], &texts(&["the"]))[0], "the");
        assert_eq!(dictionary.completions("th", &texts(&["Thalia"]), &[])[0], "Thalia");
        assert!(dictionary.completions("t", &[], &[]).is_empty());
        assert_eq!(dictionary.completions("sg", &[], &[])[0], "SGT");
    }

    #[test]
    fn predicts_and_knows_mix_ups() {
        let dictionary = Dictionary::new();
        assert!(dictionary.bigram_next("thank").contains(&"you".to_string()));
        assert!(!Dictionary::ngram_next(&texts(&["a", "bit", "of", "a"])).is_empty());
        assert!(Dictionary::ngram_next(&[]).is_empty());
        assert_eq!(dictionary.contextual_alternative("there", &texts(&["their", "own"])).as_deref(), Some("their"));
        assert_eq!(dictionary.contextual_alternative("their", &texts(&["their", "own"])), None);
    }

    #[test]
    fn matches_traced_letters() {
        let dictionary = Dictionary::new();
        assert_eq!(dictionary.best_swipe_match("hello", &[]).as_deref(), Some("hello"));
        assert_eq!(dictionary.best_swipe_match("hrello", &[]).as_deref(), Some("hello"));
        assert_eq!(dictionary.apostrophe_twin("well"), Some("we'll"));
    }

    #[test]
    fn switches_language() {
        let mut dictionary = Dictionary::new();
        dictionary.set_language("tl");
        assert!(dictionary.is_word("ako") && !dictionary.is_word("the"));
        dictionary.set_language("en");
        assert!(dictionary.is_word("the"));
    }
}
