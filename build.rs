//! Turns the phrase and word pair lists into sorted tables. The program searches them where they
//! lie in its file, so only the parts that are looked at take memory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=src/data");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-lib=cairo");
    println!("cargo:rustc-link-lib=pango-1.0");
    println!("cargo:rustc-link-lib=pangocairo-1.0");
    println!("cargo:rustc-link-lib=gobject-2.0");
    println!("cargo:rustc-link-lib=xkbcommon");
    let out = env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let read = |name: &str| fs::read_to_string(Path::new("src/data").join(name)).unwrap();
    let write = |name: &str, bytes: Vec<u8>| fs::write(out.join(name), bytes).unwrap();
    let u32s = |numbers: &[u32]| numbers.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();

    // "a bit of a|mess,problem,false": the last three or four words, then the likely next words in order
    let phrases = read("ngram_model.txt");
    let mut lines: Vec<(&str, &str)> = phrases.lines().filter_map(|line| line.trim_end().split_once('|')).filter(|line| !line.0.is_empty()).collect();
    lines.sort_by_key(|line| line.0);
    let (mut text, mut starts) = (String::new(), Vec::new());
    for (phrase, next) in &lines {
        starts.push(text.len() as u32);
        text += &format!("{phrase}|{next}\n");
    }
    write("phrases.txt", text.into_bytes());
    write("phrases.idx", u32s(&starts));

    // Every phrase votes for its next words under its last word: 3 for the first, 2 for the second, 1 for the rest.
    let mut dialogue: BTreeMap<&str, BTreeMap<&str, u16>> = BTreeMap::new();
    for (phrase, next) in &lines {
        let Some(last) = phrase.split(' ').rfind(|word| !word.is_empty()) else { continue };
        for (i, word) in next.split(',').filter(|word| !word.is_empty()).enumerate() {
            *dialogue.entry(last).or_default().entry(word).or_default() += [3, 2, 1][i.min(2)];
        }
    }

    // "word|next:p,next:p" in ten-thousandths, the most likely first
    let books_text = read("books_pairs.txt");
    let mut books: BTreeMap<&str, Vec<(&str, u16)>> = BTreeMap::new();
    for line in books_text.lines().map(str::trim_end).filter(|line| !line.starts_with('#')) {
        let Some((word, next)) = line.split_once('|').filter(|line| !line.0.is_empty()) else { continue };
        let mut items: Vec<(&str, u16)> = Vec::new();
        for (word, p) in next.split(',').filter_map(|item| item.split_once(':')).filter(|item| !item.0.is_empty()) {
            let Ok(p) = p.parse() else { continue };
            match items.iter_mut().find(|item| item.0 == word) {
                Some(item) => item.1 = p,
                None => items.push((word, p)),
            }
        }
        if !items.is_empty() {
            books.insert(word, items);
        }
    }

    let mut words: BTreeSet<&str> = dialogue.keys().chain(books.keys()).copied().collect();
    words.extend(dialogue.values().flat_map(|next| next.keys()));
    words.extend(books.values().flatten().map(|item| item.0));
    assert!(words.len() < 65536, "word numbers have 16 bits");
    let number: HashMap<&str, u16> = words.iter().enumerate().map(|(i, word)| (*word, i as u16)).collect();
    let (mut text, mut starts) = (String::new(), vec![0]);
    for word in &words {
        text += word;
        starts.push(text.len() as u32);
    }
    write("words.txt", text.into_bytes());
    write("words.idx", u32s(&starts));

    // For every word, a run of (next word, weight); those of the dialogue are sorted by word.
    let table = |name: &str, row: &dyn Fn(&str) -> Vec<(u16, u16)>| {
        let (mut entries, mut starts, mut count) = (Vec::new(), vec![0], 0);
        for word in &words {
            for (next, weight) in row(word) {
                entries.extend(next.to_le_bytes());
                entries.extend(weight.to_le_bytes());
                count += 1;
            }
            starts.push(count);
        }
        write(&format!("{name}.bin"), entries);
        write(&format!("{name}.idx"), u32s(&starts));
    };
    table("dialogue", &|word| dialogue.get(word).into_iter().flatten().map(|(next, votes)| (number[next], *votes)).collect());
    table("books", &|word| books.get(word).into_iter().flatten().map(|(next, p)| (number[next], *p)).collect());
}
