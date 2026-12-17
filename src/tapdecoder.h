#pragma once

#include <functional>
#include <string>
#include <unordered_map>
#include <vector>

// Touch-aware checking of tapped words, ported from PressPop's
// TapDecoder.kt, TouchModel.kt and TapAutocorrect.kt (Dec 2026, Wilson:
// "the best touch keyboard, at least 10 times better and more accurate").
//
// Plain C++ with no Qt, so tests/tap_accuracy_sim.cpp can measure it with
// nothing but a compiler.
//
// Before this, Space only ever saw the letters each tap snapped to: a tap
// on the very edge between G and H and a tap dead in the middle of G both
// became "g", so "tgis" and a sloppy "this" looked the same. The decoder
// keeps where every tap landed:
//
//   cost(word) = touch cost + slip cost + language cost
//
// - Touch: each tap is matched, in order, to a letter of the word, and
//   costs by how far it landed from that key's centre (a Gaussian in key
//   units). It is relative to the key the tap actually hit, so the word as
//   typed costs about 0 for touch: a centre tap is very hard to overturn,
//   an edge tap is weak evidence.
// - Slips: a missed letter, an extra tap, two swapped letters, and a
//   doubled letter typed once (or a single one twice) each have a price.
// - Language: log word frequency, plus a bonus for words the sentence
//   predicts and for the user's own words.
//
// The typed letters compete too: as themselves when they are a word, or
// as an unknown word at a fixed price, so a name or slang the keyboard
// doesn't know is left alone unless a real word fits the taps clearly
// better.
namespace tapdecoder {

struct Point {
    float x = 0, y = 0;
};

// One tap: where it landed (pixels) and the letter it typed (a-z).
struct Tap {
    float x = 0, y = 0;
    char letter = 0;
};

// Letter key centres in pixels, indexed 0..25 for a..z; `known` false for
// a letter the layout doesn't show.
struct Geometry {
    Point centre[26];
    bool known[26] = {};
    float keyWidth = 0, keyHeight = 0; // key pitch across and row pitch, px
    bool valid() const { return keyWidth > 0 && keyHeight > 0; }
};

struct Result {
    std::string word;      // best word (lowercase letters as listed), or the typed letters
    bool changed = false;  // word differs from what was typed
    float margin = 0;      // how much better than the typed letters (nats)
    float lead = 0;        // how much better than the runner-up (nats)
    int rank = 0;          // frequency rank of the best word
    bool typedIsWord = false;
    std::vector<std::string> alternatives; // best few, best first, typed included
    std::string typed;     // the letters the taps typed
};

struct Tuning {
    // Key units: 1.0 = one key pitch across / one row down. Tuned on
    // PressPop's simulated typing and re-checked in tap_accuracy_sim.
    float sigmaX = .36f, sigmaY = .29f;
    float farCost = 9.f;          // a tap nowhere near the letter (cap)
    float omitCost = 4.4f;        // a letter with no tap
    float omitDoubleCost = 1.6f;  // second of a doubled letter not typed
    float insertCost = 6.f;       // a tap with no letter
    float insertRepeatCost = 2.2f;// the same key tapped twice by mistake
    float transposeCost = 2.9f;   // two letters typed in swapped order
    float lmOffset = 60.f;
    float contextTopBonus = 2.f, contextBonus = 1.2f;
    int personalRank = 400;
    // The typed letters as an unknown word: as rare as this, plus a flat
    // price, plus a little for each letter past the third (a 3-letter
    // unknown like "wyd" is common, a 12-letter one is a typo).
    int unknownRank = 12000;
    float unknownPrice = 2.f, unknownPerLetter = 1.5f;
    // Word pairs (Dec 2026, from SafePop): P(word | the word before),
    // mixed with the frequency-rank estimate of P(word). unigramNorm is
    // the sum of 1/(rank + lmOffset) over the word list, which turns a
    // rank into a probability.
    float pairWeight = .25f, unigramNorm = 7.4f;
    // The word AFTER, when it is already typed (the whole-word fix of an
    // earlier word): how well it follows each candidate, P(next | word).
    float followWeight = .5f;
};

// What the words around this one say. Empty means no pair model.
struct PairHints {
    // P(word | the word before), 0..1, lowercase words.
    const std::unordered_map<std::string, float> *nextProb = nullptr;
    // P(the word after | candidate), 0..1, when the word after is typed;
    // followRank is that next word's frequency rank.
    std::function<float(const std::string &)> followProb;
    int followRank = 0;
};

class Decoder {
public:
    // Words in frequency order, lowercase; ranks the same length (or empty
    // for the list position). Words with anything but a-z and an
    // apostrophe can't come from taps on this layout and are skipped.
    void setWords(const std::vector<std::string> &lower, const std::vector<int> &ranks);
    bool hasWords() const { return !m_lower.empty(); }

    // personal: the user's own words, lowercase. context: words the
    // sentence predicts next -> their place in that prediction (0 = best).
    bool decode(const std::vector<Tap> &taps, const Geometry &geometry, Result &out,
                const std::vector<std::string> &personal = {},
                const std::unordered_map<std::string, int> &context = {}, int maxAlternatives = 3,
                const PairHints &pairs = {}) const;

    Tuning tuning;

private:
    std::vector<std::string> m_lower, m_letters;
    std::vector<int> m_ranks;
    std::vector<std::vector<int>> m_byLength;
    std::unordered_map<std::string, int> m_index;
};

// When Space may replace a tapped word with the decoder's pick.
struct ReplacePolicy {
    // Not a word: replace when the fix clearly beats the typed letters as
    // a new word.
    float typoMargin = 1.5f, typoLead = 0.f;
    // A real word: only when the taps were so far off that another word
    // is overwhelmingly more likely (an edge tap, never a centre tap).
    float realWordMargin = 5.f, realWordLead = 2.f;
    bool shouldReplace(const Result &r) const;
    // An EARLIER word, checked again once the word after it is typed
    // (Dec 2026, from SafePop: "I yell you" -> "I tell you"). It was
    // already left alone once without the next word; SafePop tuned these
    // on test sentences so no correct word was changed.
    float nextTypoMargin = .5f, nextRealWordMargin = 3.f, nextRealWordLead = 1.f;
    bool shouldReplaceWithNext(const Result &r) const;
};

// Learns where this user's fingers actually land on each key. Most people
// hit a little below and to one side of each key's centre, by a different
// amount on each side of the screen. Every word that ends up in the text
// tells it, for each letter, where the finger landed; the decoder then
// measures taps against the learned centres. It never changes which key a
// tap types on screen, only how much an edge tap counts at Space.
class TouchModel {
public:
    Geometry adjusted(const Geometry &geometry) const;
    // Learn from one committed word (a-z letters), one tap per letter.
    // Returns true when anything was learned.
    bool learn(const std::vector<Tap> &taps, const std::string &word, const Geometry &geometry);
    int samples() const { return int(m_gN); }
    // How far, in pixels, this user's taps land from the centres they aim
    // at, averaged over the whole keyboard; zero until there is enough
    // data to trust it. KeyboardView measures taps from where the finger
    // meant to be, so a finger that always lands a little low still types
    // the key it aimed at.
    Point lean(const Geometry &geometry) const;
    void clear();
    std::string serialize() const;
    // A damaged or old string gives an empty model.
    static TouchModel deserialize(const std::string &text);

private:
    void add(int key, float dx, float dy);
    float m_sumX[26] = {}, m_sumY[26] = {}, m_count[26] = {};
    float m_gX = 0, m_gY = 0, m_gN = 0;
};

} // namespace tapdecoder
