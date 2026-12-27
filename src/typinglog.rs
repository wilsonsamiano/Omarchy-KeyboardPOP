//! The private typing log and "export my swipe data", ported from SafePop.
//!
//! The log is off until the user turns it on (`keyboardpop typing-log on`). When on, each word typed in
//! an ordinary text field adds one line to a file in ~/.local/state/keyboardpop on this computer:
//!
//!   t <tab> word <tab> x,y x,y ...                    (a tapped word)
//!   s <tab> word <tab> size <tab> lang <tab> x,y ...  (a glided word)
//!
//! Points are in key units (one key across, one row down) from the top-left letter key, so the log
//! doesn't depend on the screen. No times, no app or field names. Password, PIN, e-mail, web address,
//! phone, number, name, date and terminal fields are never logged. Nothing here uses the network: the
//! only way anything leaves is the export, which the user saves to a file, looks over and shares
//! themselves.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;
use std::{fs, hash};

const MAX_LINES: usize = 20_000;
const MAX_PATH_POINTS: usize = 48;

/// Where the top-left letter key is, and how big a key is
#[derive(Clone, Copy)]
pub struct Keys {
    pub origin: (f32, f32),
    pub width: f32,
    pub height: f32,
}

/// Letters and apostrophes only, 1 to 40 of them
fn is_plain_word(word: &str) -> bool {
    (1..=40).contains(&word.len()) && word.bytes().all(|c| c.is_ascii_alphabetic() || c == b'\'')
}

/// Two decimals at most
fn short(number: f32) -> String {
    let rounded = (number * 100.0).round() / 100.0;
    if rounded == 0.0 { "0".into() } else { format!("{rounded:.2}").trim_end_matches('0').trim_end_matches('.').to_string() }
}

/// Pixels to "x,y x,y" in key units, thinned evenly to at most `most` points (first and last kept)
fn normalize(points: &[(f32, f32)], keys: Keys, most: usize) -> Option<String> {
    if keys.width <= 0.0 || keys.height <= 0.0 || points.is_empty() {
        return None;
    }
    let step = if points.len() <= most { 1.0 } else { (points.len() - 1) as f32 / (most - 1) as f32 };
    let kept = (0..points.len().min(most)).map(|i| points[((i as f32 * step).round() as usize).min(points.len() - 1)]);
    let texts = kept.map(|(x, y)| format!("{},{}", short((x - keys.origin.0) / keys.width), short((y - keys.origin.1) / keys.height)));
    Some(texts.collect::<Vec<_>>().join(" "))
}

/// One log line, or None when the word or points don't qualify
pub fn tap_line(word: &str, taps: &[(f32, f32)], keys: Keys) -> Option<String> {
    if !is_plain_word(word) || taps.len() != word.len() {
        return None;
    }
    Some(format!("t\t{}\t{}", word.to_lowercase(), normalize(taps, keys, usize::MAX)?))
}

pub fn swipe_line(word: &str, path: &[(f32, f32)], keys: Keys, size: &str, language: &str) -> Option<String> {
    if !is_plain_word(word) || path.len() < 2 {
        return None;
    }
    Some(format!("s\t{}\t{size}\t{language}\t{}", word.to_lowercase(), normalize(path, keys, MAX_PATH_POINTS)?))
}

/// Adds a line, keeping the newest ones.
pub fn append(path: &Path, line: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = fs::OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    // About 60 bytes a line: trim once the file is well past the cap.
    if file.metadata()?.len() > MAX_LINES as u64 * 90 {
        let all = lines(path);
        if all.len() > MAX_LINES {
            fs::write(path, all[all.len() - MAX_LINES..].join("\n") + "\n")?;
        }
    }
    Ok(())
}

pub fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).unwrap_or_default().lines().filter(|line| !line.is_empty()).map(str::to_string).collect()
}

/// Tapped and glided words in the log
pub fn counts(lines: &[String]) -> (usize, usize) {
    let count = |kind: &str| lines.iter().filter(|line| line.starts_with(kind)).count();
    (count("t\t"), count("s\t"))
}

fn is_path(text: &str) -> bool {
    let number = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit() || c == b'.')
    };
    text.split(' ').all(|at| at.split_once(',').is_some_and(|(x, y)| number(x) && number(y)))
}

/// The swipe-data export: glided words only, only dictionary words of two letters or more that are not
/// on the names list, each exact line once, in shuffled order (so no sentences or word order survive)
pub fn swipe_export(lines: &[String], is_word: impl Fn(&str) -> bool, skip: &HashSet<String>, seed: u64) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut rows: Vec<String> = Vec::new();
    for line in lines {
        let ["s", word, size, language, path] = line.split('\t').collect::<Vec<_>>()[..] else { continue };
        if is_plain_word(word) && word.len() >= 2 && !skip.contains(word) && is_word(word) && is_path(path) {
            let row = format!("{word}\t{size}\t{language}\t{path}");
            if seen.insert(row.clone()) {
                rows.push(row);
            }
        }
    }
    let mut random = Random(seed);
    for i in (1..rows.len()).rev() {
        rows.swap(i, random.next() as usize % (i + 1));
    }
    rows
}

/// The whole export file: a plain header, then one glide a line
pub fn export_text(rows: &[String]) -> String {
    let head = "# KeyboardPOP swipe data export\n\
                # Each line: word, keyboard size, language, then the swipe path.\n\
                # Path points are in key units from the top-left letter key\n\
                # (1.0 = one key across or one row down).\n\
                # Only dictionary words. No names, numbers, passwords, sentences,\n\
                # word order, times, app names or device IDs.\n";
    rows.iter().fold(head.to_string(), |text, row| text + row + "\n")
}

/// Numbers in no order that anybody can guess from the outside (SplitMix64)
pub struct Random(pub u64);

impl Random {
    /// One that starts anywhere
    pub fn new() -> Self {
        use hash::{BuildHasher, Hasher};
        Self(hash::RandomState::new().build_hasher().finish())
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::Dictionary;

    #[test]
    fn writes_lines() {
        let keys = Keys { origin: (20.0, 20.0), width: 40.0, height: 40.0 };
        assert_eq!(tap_line("Hi", &[(220.0, 60.0), (300.5, 20.0)], keys).as_deref(), Some("t\thi\t5,1 7.01,0"));
        assert_eq!(tap_line("hi", &[(0.0, 0.0)], keys), None);
        let path: Vec<(f32, f32)> = (0..200).map(|i| (20.0 + i as f32, 20.0)).collect();
        let line = swipe_line("hello", &path, keys, "micro", "en").unwrap();
        assert!(line.starts_with("s\thello\tmicro\ten\t0,0 ") && line.ends_with(" 4.98,0"));
        assert_eq!(line.split(' ').count(), MAX_PATH_POINTS);
    }

    #[test]
    fn exports_only_dictionary_glides() {
        let lines = [
            "t\thello\t0,0 1,0", // tapped: never exported
            "s\tswipe\tdocked\ten\t0,0 1,1 2,0",
            "s\tswipe\tdocked\ten\t0,0 1,1 2,0", // the same line once
            "s\tqwzx\tdocked\ten\t0,0 1,1",      // not a word
            "s\taaron\tdocked\ten\t0,0 1,1",     // a name
            "s\ta\tdocked\ten\t0,0 1,1",         // too short
            "s\tworks\tmicro\ten\t0,0 oops",     // a broken path
            "s\tgreat\tmicro\ten\t0.5,-0.25 3,1",
        ]
        .map(str::to_string);
        let dictionary = Dictionary::new();
        let names = Dictionary::export_skip_names();
        assert!(names.contains("aaron"));
        let mut rows = swipe_export(&lines, |word| dictionary.is_word(word), &names, 7);
        rows.sort();
        assert_eq!(rows, ["great\tmicro\ten\t0.5,-0.25 3,1", "swipe\tdocked\ten\t0,0 1,1 2,0"]);
        let text = export_text(&rows);
        assert!(text.starts_with("# KeyboardPOP swipe data export"));
        assert_eq!(text.lines().count(), 6 + 2);
        assert_eq!(counts(&lines), (1, 7));
    }
}
