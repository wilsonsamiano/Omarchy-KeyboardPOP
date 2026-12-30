//! Glide (swipe) typing: the same decoder as PressPop Keyboard's SwipeDecoder.kt (MIT, Wilson
//! Samiano), where it is benchmarked.
//!
//! The standard probabilistic approach (SHARK2-style), in key units so it works on any screen:
//!   cost = letter alignment (each letter, in order, against the closest point of the glide)
//!        + coverage (every part of the glide near the word's key path)
//!        + point-by-point shape + path length + precise first/last letters
//!        + log word frequency - sentence context bonus.
//! Lowest cost wins; the next ones are offered in the strip.

use crate::dictionary::Dictionary;
use crate::geometry::{Point, point};
use crate::pairs::Probs;
use std::collections::{HashMap, HashSet};

const SAMPLES: usize = 48;
/// Letter-to-glide distance
const SIGMA_ALIGN: f64 = 0.6;
/// Glide-to-word-path distance
const SIGMA_COVER: f64 = 0.42;
/// Effective points for coverage
const COVER_WEIGHT: f64 = 10.0;
/// Point-by-point shape
const SHAPE_WEIGHT: f64 = 2.0;
const SIGMA_SHAPE: f64 = 0.6;
/// First and last letter against touch-down and lift
const SIGMA_END: f64 = 0.4;
/// Log ratio of path lengths
const SIGMA_LENGTH: f64 = 0.15;
/// How far from the landing key a word may start
const END_RADIUS: f64 = 1.25;
const PERSONAL_RANK: f64 = 150.0;
const MAX_LETTER_ERROR: f64 = 1.6;
/// Word pairs, as in SafePop's SwipeDecoder
const PAIR_WEIGHT: f64 = 0.25;
/// Sum of 1/(rank + 30) over the word list
const UNIGRAM_NORM: f64 = 8.1;

/// One glide across the letters, in the coordinates of the keys
#[derive(Clone, Default)]
pub struct Trace {
    pub points: Vec<Point>,
    /// Milliseconds, one per point
    pub times: Vec<i64>,
    /// Lowercase letters and the centers of their keys
    pub centers: Vec<(char, Point)>,
    pub key_width: f64,
    pub previous_word: String,
    /// Predicted next words, the best first
    pub context_words: Vec<String>,
    pub personal_words: Vec<String>,
    /// P(word | the word before): pairs from dialogue, books and this user's own typing
    pub next_prob: Probs,
}

fn path_length(points: &[Point]) -> f64 {
    points.windows(2).map(|pair| pair[0].to(pair[1])).sum()
}

/// The path with this many points, all equally far apart
pub fn resample(points: &[Point], n: usize) -> Vec<Point> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return Vec::new() };
    let total = path_length(points);
    if points.len() == 1 || total == 0.0 {
        return vec![*first; n];
    }
    let step = total / (n - 1) as f64;
    let mut out = Vec::with_capacity(n);
    out.push(*first);
    let (mut walked, mut index) = (0.0, 1);
    while out.len() < n - 1 && index < points.len() {
        let (from, to) = (points[index - 1], points[index]);
        let segment = to.to(from);
        let wanted = step * out.len() as f64;
        if walked + segment >= wanted {
            let ratio = if segment == 0.0 { 0.0 } else { (wanted - walked) / segment };
            out.push(from + (to - from) * ratio);
        } else {
            walked += segment;
            index += 1;
        }
    }
    out.resize(n, *last);
    out
}

fn smooth(points: &[Point]) -> Vec<Point> {
    let mut out = points.to_vec();
    for (i, three) in points.windows(3).enumerate() {
        out[i + 1] = (three[0] + three[1] * 2.0 + three[2]) * 0.25;
    }
    out
}

/// How far a point is from a line between two others, squared
fn to_segment(p: Point, a: Point, b: Point) -> f64 {
    let d = b - a;
    let length = d.x * d.x + d.y * d.y;
    let t = if length == 0.0 { 0.0 } else { (((p.x - a.x) * d.x + (p.y - a.y) * d.y) / length).clamp(0.0, 1.0) };
    p.squared_to(a + d * t)
}

/// Letters matched in order to the glide; the first pinned to the touch-down point and the last to
/// the lift. Sum of squared distances.
fn align_cost(word: &[Point], glide: &[Point; SAMPLES]) -> f64 {
    let mut costs = [f64::MAX; SAMPLES];
    costs[0] = word[0].squared_to(glide[0]);
    for letter in &word[1..] {
        let mut least = f64::MAX;
        for (cost, at) in costs.iter_mut().zip(glide) {
            least = least.min(*cost);
            *cost = if least == f64::MAX { f64::MAX } else { least + letter.squared_to(*at) };
        }
    }
    costs[SAMPLES - 1]
}

fn cover_cost(glide: &[Point; SAMPLES], word: &[Point]) -> f64 {
    let nearest = |p: &Point| word.windows(2).map(|line| to_segment(*p, line[0], line[1])).fold(4.0, f64::min);
    glide.iter().map(nearest).sum::<f64>() / SAMPLES as f64
}

/// Key pitch across and down, from the letter centers themselves
fn key_pitch(centers: &[(char, Point)], otherwise: f64) -> (f64, f64) {
    let mut rows: Vec<(i64, Vec<f64>)> = Vec::new();
    for (_, at) in centers {
        let y = at.y.round() as i64;
        match rows.iter_mut().find(|row| row.0 == y) {
            Some(row) => row.1.push(at.x),
            None => rows.push((y, vec![at.x])),
        }
    }
    let ends = |numbers: &[f64]| (numbers.iter().copied().fold(f64::MAX, f64::min), numbers.iter().copied().fold(f64::MIN, f64::max));
    let mut across: Vec<f64> = rows
        .iter()
        .filter(|row| row.1.len() >= 2)
        .map(|row| {
            // The usual step, as a split keyboard has one large gap
            let mut row = row.1.clone();
            row.sort_by(f64::total_cmp);
            let mut steps: Vec<f64> = row.windows(2).map(|pair| pair[1] - pair[0]).collect();
            steps.sort_by(f64::total_cmp);
            steps[steps.len() / 2]
        })
        .collect();
    across.sort_by(f64::total_cmp);
    let width = across.get(across.len() / 2).copied().unwrap_or(otherwise);
    let (top, bottom) = ends(&rows.iter().map(|row| row.0 as f64).collect::<Vec<_>>());
    let height = if rows.len() >= 2 { (bottom - top) / (rows.len() - 1) as f64 } else { otherwise };
    (width, height)
}

/// The words a glide most likely spells, the best first; empty when nothing is close
pub fn match_shapes(trace: &Trace, dictionary: &Dictionary, max_results: usize) -> Vec<String> {
    if trace.points.len() < 2 || trace.centers.len() < 2 {
        return Vec::new();
    }
    let (width, height) = key_pitch(&trace.centers, trace.key_width);
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let to_keys = |p: Point| point(p.x / width, p.y / height);
    let keys: Vec<(char, Point)> = trace.centers.iter().map(|(letter, at)| (*letter, to_keys(*at))).collect();
    let mut ascii = [None; 128];
    for (letter, at) in &keys {
        if letter.is_ascii() {
            ascii[*letter as usize] = Some(*at);
        }
    }
    let key = |letter: char| if letter.is_ascii() { ascii[letter as usize] } else { keys.iter().find(|key| key.0 == letter).map(|key| key.1) };
    let path: Vec<Point> = trace.points.iter().map(|p| to_keys(*p)).collect();
    let Ok(glide) = <[Point; SAMPLES]>::try_from(smooth(&resample(&path, SAMPLES))) else { return Vec::new() };
    let glide_length = path_length(&path);
    let (start, end) = (glide[0], glide[SAMPLES - 1]);

    let near = |p: Point| -> Vec<char> {
        let mut out: Vec<char> = keys.iter().filter(|key| key.1.to(p) <= END_RADIUS).map(|key| key.0).collect();
        if out.is_empty() {
            out.extend(keys.iter().min_by(|a, b| a.1.to(p).total_cmp(&b.1.to(p))).map(|key| key.0));
        }
        out
    };
    let (starts, ends) = (near(start), near(end));

    // Sentence context: the predictions in order, then the pairs that always go together
    let mut context: HashMap<String, usize> = HashMap::new();
    for (i, word) in trace.context_words.iter().enumerate() {
        context.entry(word.to_lowercase()).or_insert(i);
    }
    for word in dictionary.bigram_next(&trace.previous_word.to_lowercase()) {
        context.entry(word.to_lowercase()).or_insert(5);
    }

    let mut best: Vec<(f64, &str)> = Vec::new();
    let mut word_path: Vec<Point> = Vec::new();
    let square = |sigma: f64| 2.0 * sigma * sigma;
    let mut consider = |display, lower: &str, rank: f64| {
        let mut letters = lower.chars().filter(|c| c.is_alphabetic());
        let (Some(first), Some(last)) = (letters.next(), letters.next_back()) else { return };
        if !starts.contains(&first) || !ends.contains(&last) {
            return;
        }
        // The path over the centers of the keys; doubled letters count once.
        word_path.clear();
        let mut before = '\0';
        for letter in lower.chars().filter(|c| c.is_alphabetic()) {
            if letter != before {
                let Some(at) = key(letter) else { return };
                word_path.push(at);
                before = letter;
            }
        }
        if word_path.len() < 2 {
            return;
        }
        let length = path_length(&word_path);
        if length > glide_length * 2.2 + 1.5 || length < glide_length * 0.35 - 1.5 {
            return;
        }
        let align = align_cost(&word_path, &glide);
        if (align / word_path.len() as f64).sqrt() > MAX_LETTER_ERROR {
            return;
        }
        let ends = word_path[0].squared_to(start) + word_path[word_path.len() - 1].squared_to(end);
        let mut cost = align / square(SIGMA_ALIGN) + COVER_WEIGHT * cover_cost(&glide, &word_path) / square(SIGMA_COVER) + ends / square(SIGMA_END);
        let along = resample(&word_path, SAMPLES);
        let shape: f64 = along.iter().zip(&glide).map(|(a, b)| a.squared_to(*b).min(4.0)).sum();
        cost += SHAPE_WEIGHT * (shape / SAMPLES as f64) / square(SIGMA_SHAPE);
        cost += ((length + 0.5) / (glide_length + 0.5)).ln().powi(2) / square(SIGMA_LENGTH);
        cost += (rank + 30.0).ln();
        // Word pairs, as in the tap check: a bonus on the rank cost, so a word that the pair model has
        // never seen keeps exactly its old cost.
        if let Some(p) = trace.next_prob.get(lower).filter(|p| **p > 0.0) {
            cost -= (1.0 + PAIR_WEIGHT * f64::from(*p) * (rank + 30.0) * UNIGRAM_NORM).ln();
        }
        if let Some(place) = context.get(lower) {
            cost -= if *place < 3 { 2.2 } else { 1.4 };
        }
        let at = best.partition_point(|other| other.0 <= cost);
        if at < max_results {
            best.insert(at, (cost, display));
            best.truncate(max_results);
        }
    };

    // Personal words first so their stored casing wins; a learned word that is also a common
    // dictionary word keeps its rank.
    let mut seen: HashSet<String> = HashSet::new();
    for word in &trace.personal_words {
        let lower = word.to_lowercase();
        let rank = dictionary.swipe_rank_of(&lower).map_or(PERSONAL_RANK, |rank| PERSONAL_RANK.min(rank as f64));
        if !seen.contains(&lower) {
            consider(word.as_str(), &lower, rank);
            seen.insert(lower);
        }
    }
    for (word, rank) in dictionary.swipe_words() {
        if word.len() >= 2 && word.chars().next().is_some_and(|c| starts.contains(&c)) && !seen.contains(word) {
            consider(word, word, rank as f64);
        }
    }
    best.into_iter().map(|(_, word)| word.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_evenly() {
        let points = resample(&[point(0.0, 0.0), point(100.0, 0.0)], 5);
        assert_eq!((points.len(), points[2]), (5, point(50.0, 0.0)));
    }
}
