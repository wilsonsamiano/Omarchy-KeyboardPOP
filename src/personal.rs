//! The personal keyboard, ported from PressPop's PersonalDictionary.kt: words added by hand are active
//! at once, and an unknown word typed often enough (77 times, or sooner when a suggested correction is
//! turned down) is learned, so it stops being corrected away. Word pairs the user types feed next-word
//! prediction.
//!
//! Stored only on this machine, as the same JSON the Android app exports ("safepop-backup"), so a
//! phone's words can be imported as they are.

use crate::dictionary::Dictionary;
use crate::json::{Json, quoted};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, io};

pub const LEARN_AT: i32 = 77;
pub const KEPT_WEIGHT: i32 = 10;
/// Learning happens on every Space, so writes are batched a few seconds.
const SAVE_DELAY: Duration = Duration::from_secs(3);

fn all_letters(word: &str) -> bool {
    !word.is_empty() && word.chars().all(char::is_alphabetic)
}

#[derive(Default)]
pub struct Personal {
    path: PathBuf,
    manual: Vec<String>,
    counts: HashMap<String, i32>,
    /// How often a word was typed with a capital in the middle of a sentence
    caps: HashMap<String, i32>,
    pairs: HashMap<String, HashMap<String, i32>>,
    learned: HashSet<String>,
    /// When the changes are to be written
    save_at: Option<Instant>,
}

impl Personal {
    pub fn open(path: PathBuf) -> Self {
        let mut personal = Self::default();
        personal.path = path;
        if let Ok(text) = fs::read_to_string(&personal.path) {
            personal.import(&text);
        }
        personal.save_at = None;
        personal
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn is_manual(&self, lower: &str) -> bool {
        self.manual.iter().any(|word| word.to_lowercase() == lower)
    }

    /// A learned word typed capitalized mid-sentence most of the time is a name, so it is offered capitalized.
    fn display_case(&self, lower: &str) -> String {
        let count = |counts: &HashMap<String, i32>| counts.get(lower).copied().unwrap_or(0);
        let capitalized = count(&self.caps);
        if capitalized >= 3 && capitalized * 2 >= count(&self.counts) {
            return crate::typing::capitalize_first(lower);
        }
        lower.to_string()
    }

    /// Manual words in their own casing, then learned words
    pub fn all_words(&self) -> Vec<String> {
        let mut learned: Vec<&String> = self.learned.iter().filter(|word| !self.is_manual(word)).collect();
        learned.sort_unstable();
        self.manual.iter().cloned().chain(learned.into_iter().map(|word| self.display_case(word))).collect()
    }

    pub fn is_personal(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        self.learned.contains(&lower) || self.is_manual(&lower)
    }

    pub fn add_manual(&mut self, word: &str) {
        let word = word.trim();
        if !word.is_empty() && !self.is_manual(&word.to_lowercase()) {
            self.manual.push(word.to_string());
            self.save_at = Some(Instant::now());
            self.flush();
        }
    }

    /// True when this use just taught the keyboard the word
    pub fn note(&mut self, dictionary: &Dictionary, word: &str, weight: i32, capitalized_mid_sentence: bool) -> bool {
        let word = word.to_lowercase();
        if word.chars().count() < 3 || !all_letters(&word) || dictionary.is_word(&word) || self.is_manual(&word) {
            return false;
        }
        if capitalized_mid_sentence {
            *self.caps.entry(word.clone()).or_default() += weight;
        }
        let count = self.counts.entry(word.clone()).or_default();
        let before = *count;
        *count += weight;
        let learned = *count >= LEARN_AT;
        if learned {
            self.learned.insert(word);
        }
        self.save_soon();
        learned && before < LEARN_AT
    }

    pub fn note_pair(&mut self, previous: &str, next: &str) {
        let (previous, next) = (previous.to_lowercase(), next.to_lowercase());
        if all_letters(&previous) && all_letters(&next) {
            *self.pairs.entry(previous).or_default().entry(next).or_default() += 1;
            self.save_soon();
        }
    }

    /// Takes one pair back, when a word it was counted for turned out to be a typo or a fix that was undone.
    pub fn forget_pair(&mut self, previous: &str, next: &str) {
        let (previous, next) = (previous.to_lowercase(), next.to_lowercase());
        let Some(pairs) = self.pairs.get_mut(&previous) else { return };
        let Some(count) = pairs.get_mut(&next) else { return };
        *count -= 1;
        if *count <= 0 {
            pairs.remove(&next);
        }
        if pairs.is_empty() {
            self.pairs.remove(&previous);
        }
        self.save_soon();
    }

    /// Every next word counted after this one
    pub fn pair_counts(&self, previous: &str) -> Option<&HashMap<String, i32>> {
        self.pairs.get(&previous.to_lowercase())
    }

    pub fn learned_next_words(&self, previous: &str) -> Vec<String> {
        let mut words: Vec<(&String, &i32)> = self.pair_counts(previous).into_iter().flatten().collect();
        words.sort_unstable_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        words.into_iter().map(|(word, _)| word.clone()).collect()
    }

    /// One pair's count and the total after `previous`
    pub fn pair_stats(&self, previous: &str, next: &str) -> (i32, i32) {
        let Some(pairs) = self.pair_counts(previous) else { return (0, 0) };
        (pairs.get(&next.to_lowercase()).copied().unwrap_or(0), pairs.values().sum())
    }

    /// The same for every word that has pairs
    pub fn all_pair_stats(&self, next: &str) -> impl Iterator<Item = (&String, i32, i32)> {
        self.pairs.iter().map(move |(word, pairs)| (word, pairs.get(next).copied().unwrap_or(0), pairs.values().sum()))
    }

    pub fn export(&self) -> String {
        let list = |mut words: Vec<String>| {
            words.sort_unstable();
            let lines: Vec<String> = words.iter().map(|word| format!("\n        {}", quoted(word))).collect();
            format!("[{}\n    ]", lines.join(","))
        };
        let counts = |counts: &HashMap<String, i32>| list(counts.iter().map(|(word, count)| format!("{word}:{count}")).collect());
        let pairs = self.pairs.iter().flat_map(|(word, pairs)| pairs.iter().map(move |(next, count)| format!("{word}:{next}:{count}")));
        format!(
            "{{\n    \"bigrams\": {},\n    \"caps\": {},\n    \"counts\": {},\n    \"format\": \"safepop-backup\",\n    \"manual\": {},\n    \"version\": 1\n}}\n",
            list(pairs.collect()),
            counts(&self.caps),
            counts(&self.counts),
            list(self.manual.clone()),
        )
    }

    /// Merges a backup in, keeping the larger count; returns how many words were added.
    pub fn import(&mut self, text: &str) -> usize {
        let json = Json::parse(text).unwrap_or(Json::Null);
        let texts = |key: &str| -> Vec<String> {
            let list = json.get(key).map_or(&[][..], Json::list);
            list.iter().filter_map(|item| if let Json::Text(text) = item { Some(text.clone()) } else { None }).collect()
        };
        let before = self.manual.len() + self.learned.len();
        for word in texts("manual") {
            let word = word.trim();
            if !word.is_empty() && !self.is_manual(&word.to_lowercase()) {
                self.manual.push(word.to_string());
            }
        }
        let merge = |into: &mut HashMap<String, i32>, entries: Vec<String>| {
            for entry in entries {
                if let Some((word, count)) = entry.split_once(':')
                    && let Ok(count) = count.parse()
                    && all_letters(word)
                    && count > into.get(word).copied().unwrap_or(0)
                {
                    into.insert(word.to_string(), count);
                }
            }
        };
        merge(&mut self.counts, texts("counts"));
        merge(&mut self.caps, texts("caps"));
        self.learned.extend(self.counts.iter().filter(|(_, count)| **count >= LEARN_AT).map(|(word, _)| word.clone()));
        for entry in texts("bigrams") {
            if let [word, next, count] = entry.split(':').collect::<Vec<_>>()[..]
                && let Ok(count) = count.parse::<i32>()
            {
                let known = self.pairs.entry(word.to_string()).or_default().entry(next.to_string()).or_default();
                *known = count.max(*known);
            }
        }
        self.save_soon();
        self.manual.len() + self.learned.len() - before
    }

    fn save_soon(&mut self) {
        self.save_at = Some(Instant::now() + SAVE_DELAY);
    }

    /// When flush() should be called
    pub fn save_at(&self) -> Option<Instant> {
        self.save_at
    }

    /// Writes now instead of after the usual short delay.
    pub fn flush(&mut self) {
        if self.save_at.take().is_some() && !self.path.as_os_str().is_empty() {
            let _ = replace_file(&self.path, &self.export());
        }
    }
}

impl Drop for Personal {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Writes beside the file and renames over it, so a crash in the middle never leaves half a file.
pub fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut new = path.as_os_str().to_os_string();
    new.push(format!(".{}", std::process::id()));
    fs::write(&new, text)?;
    fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_words_typed_often() {
        let dictionary = Dictionary::new();
        let mut personal = Personal::default();
        for _ in 0..LEARN_AT - 1 {
            assert!(!personal.note(&dictionary, "omarchy", 1, false));
        }
        assert!(!personal.is_personal("omarchy"));
        assert!(personal.note(&dictionary, "omarchy", 1, false));
        assert!(personal.is_personal("Omarchy"));
        assert!(!personal.note(&dictionary, "the", 100, false)); // dictionary words aren't counted
        // Kept corrections count more.
        for _ in 0..7 {
            personal.note(&dictionary, "hyprland", KEPT_WEIGHT, true);
        }
        assert!(!personal.is_personal("hyprland"));
        personal.note(&dictionary, "hyprland", KEPT_WEIGHT, true);
        assert_eq!(personal.all_words(), ["Hyprland", "omarchy"]);
    }

    #[test]
    fn saves_and_imports_android_backups() {
        let path = std::env::temp_dir().join(format!("keyboardpop-personal-{}/a/personal.json", std::process::id()));
        let mut personal = Personal::open(path.clone());
        personal.add_manual("Samiano");
        personal.note_pair("good", "morning");
        drop(personal);
        let mut personal = Personal::open(path.clone());
        assert!(personal.is_personal("samiano"));
        assert_eq!(personal.learned_next_words("Good"), ["morning"]);
        let backup = r#"{"format":"safepop-backup","version":1,"manual":["Eala"],"counts":["lumpia:80","typo:2"],"caps":[],"bigrams":["see:you:3"]}"#;
        assert_eq!(personal.import(backup), 2);
        assert!(personal.is_personal("lumpia") && !personal.is_personal("typo"));
        assert_eq!(personal.learned_next_words("see"), ["you"]);
        drop(personal);
        let _ = fs::remove_dir_all(path.parent().and_then(Path::parent).unwrap());
    }

    #[test]
    fn counts_and_forgets_pairs() {
        let mut personal = Personal::default();
        for next in ["you", "you", "me"] {
            personal.note_pair("tell", next);
        }
        assert_eq!(personal.pair_stats("tell", "you"), (2, 3));
        personal.forget_pair("tell", "you");
        personal.forget_pair("tell", "me");
        assert_eq!(personal.pair_stats("tell", "you"), (1, 1));
        assert_eq!(personal.pair_stats("tell", "me").0, 0);
    }
}
