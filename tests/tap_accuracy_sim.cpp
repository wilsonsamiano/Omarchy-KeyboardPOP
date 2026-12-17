// Tap-typing accuracy benchmark for KeyboardPOP (Dec 2026).
//
// Plain C++ with no Qt, so it builds with nothing but a compiler:
//   g++ -O2 -std=c++17 -Isrc tests/tap_accuracy_sim.cpp src/tapdecoder.cpp src/pairmodel.cpp -o /tmp/tapsim
//   /tmp/tapsim src/data
//   SENTENCES=overheard.txt /tmp/tapsim src/data   (word pairs and the
//   earlier-word fix, typed in real sentences; see sentenceRun)
//
// There is no recorded tap data yet, so this simulates a finger on the
// docked keyboard as KeyboardView lays it out on a Surface Go 2 (1280x853
// logical px: keys 960 px wide, 200 px tall, so letter keys are about
// 89 x 35 px, wide and short):
// - every tap aims at its key's centre with Gaussian scatter in
//   millimetres (a finger's scatter doesn't care how wide the key is) and
//   lands a little low, the way fingers do;
// - now and then a letter is skipped, an extra neighbouring key is hit,
//   or two letters come out swapped;
// - words are drawn by how often they're used.
//
// "Word accuracy" is how often the word in the text after Space is the
// word meant. Old: each tap types the key it lands on, then Space applies
// Dictionary::confidentCorrection (ported below as it is in
// dictionary.cpp, minus brand names). New: the same letters on screen,
// then the tap decoder (and the learned touch model) decides at Space.
#include "pairmodel.h"
#include "tapdecoder.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <fstream>
#include <map>
#include <optional>
#include <random>
#include <set>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

using namespace tapdecoder;

namespace {

// ---- The keyboard, laid out as KeyboardView::layoutKeys does -------------

struct Rect {
    double x, y, w, h;
    double right() const { return x + w; }
    double bottom() const { return y + h; }
};
struct Placed {
    std::string label; // a letter, or a name for other keys
    Rect rect;
};

constexpr double Gap = 6, Tolerance = 26;

std::vector<Placed> layout(double width, double height) {
    using Row = std::vector<std::pair<std::string, double>>;
    auto letters = [](const std::string &s) {
        Row row;
        for (char c : s)
            row.push_back({std::string(1, c), 1});
        return row;
    };
    Row control;
    for (const char *k : {"esc", "tab", "ctrl", "alt", "super", "left", "up", "down", "right"})
        control.push_back({k, 1});
    Row third{{"shift", 1.5}};
    for (auto &k : letters("zxcvbnm"))
        third.push_back(k);
    third.push_back({"delete", 1.5});
    const std::vector<Row> rows{control, letters("qwertyuiop"), letters("asdfghjkl"), third,
                                {{"123", 1.3}, {",", 1}, {"emoji", .9}, {"space", 4}, {".", 1}, {"enter", 1.3}}};
    std::vector<Placed> keys;
    const double w = std::min(width, 960.0), offset = (width - w) / 2, h = height;
    constexpr double ControlRowShare = .72;
    const double rowHeight = (h - Gap * (rows.size() + 1)) / (rows.size() - 1 + ControlRowShare);
    double top = Gap;
    for (size_t r = 0; r < rows.size(); ++r) {
        const double thisHeight = r == 0 ? rowHeight * ControlRowShare : rowHeight;
        double total = 0;
        for (auto &k : rows[r])
            total += k.second;
        const bool inset = r == 2;
        const double rowWidth = (w - Gap * 2) * (inset ? .9 : 1);
        double left = offset + Gap + (inset ? (w - rowWidth) / 2 - Gap : 0);
        for (auto &k : rows[r]) {
            const double kw = rowWidth * k.second / total - Gap;
            keys.push_back({k.first, {left, top, kw, thisHeight}});
            left += kw + Gap;
        }
        top += thisHeight + Gap;
    }
    return keys;
}

int keyAt(const std::vector<Placed> &keys, double x, double y) {
    int best = -1;
    double bestDistance = 1e18;
    for (size_t i = 0; i < keys.size(); ++i) {
        const Rect &r = keys[i].rect;
        const double dx = x < r.x ? r.x - x : x > r.right() ? x - r.right() : 0;
        const double dy = y < r.y ? r.y - y : y > r.bottom() ? y - r.bottom() : 0;
        const double d = std::hypot(dx, dy);
        if (d < bestDistance) {
            bestDistance = d;
            best = int(i);
        }
    }
    return bestDistance <= Tolerance ? best : -1;
}

Geometry geometryOf(const std::vector<Placed> &keys) {
    Geometry g;
    for (const Placed &k : keys)
        if (k.label.size() == 1 && k.label[0] >= 'a' && k.label[0] <= 'z') {
            const int i = k.label[0] - 'a';
            g.centre[i] = {float(k.rect.x + k.rect.w / 2), float(k.rect.y + k.rect.h / 2)};
            g.known[i] = true;
        }
    g.keyWidth = g.centre['w' - 'a'].x - g.centre['q' - 'a'].x;
    g.keyHeight = g.centre['a' - 'a'].y - g.centre['q' - 'a'].y;
    return g;
}

// ---- The old Space fix, as in dictionary.cpp ------------------------------

struct OldDictionary {
    std::vector<std::string> pool;
    std::unordered_set<std::string> wordSet;

    static bool keyPos(char c, float &x, float &y) {
        static const char *rows[] = {"qwertyuiop", "asdfghjkl", "zxcvbnm"};
        static const float offsets[] = {0.f, .25f, .75f};
        for (int r = 0; r < 3; ++r)
            if (const char *hit = std::strchr(rows[r], c); hit && c) {
                x = float(hit - rows[r]) + offsets[r];
                y = float(r);
                return true;
            }
        return false;
    }
    static float substitutionCost(char a, char b) {
        if (a == b)
            return 0.f;
        float ax, ay, bx, by;
        if (!keyPos(a, ax, ay) || !keyPos(b, bx, by))
            return 1.f;
        const float dx = ax - bx, dy = ay - by;
        return dx * dx + dy * dy <= 2.f ? .6f : 1.f;
    }
    static float weightedDistance(const std::string &a, const std::string &b, float limit, float doubled) {
        const int n = int(a.size()), m = int(b.size());
        std::vector<float> prev2(m + 1), prev(m + 1), cur(m + 1);
        for (int j = 0; j <= m; ++j)
            prev[j] = float(j);
        float previousMin = 0.f;
        for (int i = 1; i <= n; ++i) {
            cur[0] = float(i);
            float rowMin = cur[0];
            for (int j = 1; j <= m; ++j) {
                const float extra = i > 1 && a[i - 1] == a[i - 2] ? doubled : 1.f;
                const float missing = j > 1 && b[j - 1] == b[j - 2] ? doubled : 1.f;
                float v = std::min({prev[j] + extra, cur[j - 1] + missing,
                                    prev[j - 1] + substitutionCost(a[i - 1], b[j - 1])});
                if (i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1])
                    v = std::min(v, prev2[j - 2] + .6f);
                cur[j] = v;
                rowMin = std::min(rowMin, v);
            }
            if (rowMin > limit && previousMin > limit)
                return 1e30f;
            previousMin = rowMin;
            std::swap(prev2, prev);
            std::swap(prev, cur);
        }
        return prev[m];
    }
    bool isWord(const std::string &w) const { return wordSet.count(w) > 0; }

    bool looksLikeInflection(const std::string &w, const std::string &fix) const {
        static const std::vector<std::string> endings{"ing", "ed", "d", "es", "s", "er", "ers", "y", "ly", "ies", "ied"};
        static const std::set<std::string> verbEndings{"ing", "ed", "er", "ers"};
        for (const std::string &e : endings) {
            if (int(w.size()) - int(e.size()) < 3 || w.compare(w.size() - e.size(), e.size(), e) != 0)
                continue;
            const std::string stem = w.substr(0, w.size() - e.size());
            const bool known = isWord(stem) || (verbEndings.count(e) && isWord(stem + 'e'))
                               || ((e == "ies" || e == "ied") && isWord(stem + 'y'));
            if (!known)
                continue;
            const std::string stemStart = stem.substr(0, stem.size() - 1);
            const bool sameForm = fix.rfind(stemStart, 0) == 0 && fix.size() >= e.size()
                                  && fix.compare(fix.size() - e.size(), e.size(), e) == 0;
            if (!sameForm)
                return true;
        }
        return false;
    }

    std::string confidentCorrection(const std::string &w) const {
        static const std::unordered_set<std::string> never{
            "wifi", "irl", "thx", "vlog", "pwned", "lol", "lmao", "omg", "btw", "idk", "tbh", "imo", "imho", "fyi",
            "asap", "brb", "ttyl", "lmk", "nvm", "ikr", "smh", "rn", "tmrw", "tmr", "bday", "convo", "hmm", "hmmm",
            "woah", "whoa", "async", "npm", "plz", "pls", "gonna", "wanna", "gotta", "kinda", "sorta", "dunno",
            "lemme", "gimme", "yall", "ya", "yep", "nope", "nah", "yay", "ugh", "uhh", "haha", "hahaha", "lolol",
            "xd", "jk", "np", "ty", "tysm", "ok", "okk", "kk", "wyd", "hbu", "wbu", "bff", "tmi", "ily", "ngl",
            "istg", "ofc", "obv", "afaik", "fwiw"};
        if (never.count(w) || w.size() < 3 || isWord(w))
            return {};
        const float limit = w.size() <= 4 ? 1.2f : 2.f;
        const int maxGap = int(limit);
        const float rankScale = std::log(1.f + float(wordSet.size()));
        std::string best;
        float bestScore = 1e30f, runnerUp = 1e30f, bestDistance = 0;
        int bestRank = 0, runnerUpRank = 1 << 30;
        for (size_t i = 0; i < pool.size(); ++i) {
            const std::string &c = pool[i];
            if (std::abs(int(c.size()) - int(w.size())) > maxGap)
                continue;
            const float d = weightedDistance(w, c, limit, .4f);
            if (d > limit)
                continue;
            const float score = d + .5f * std::log(1.f + float(i)) / rankScale;
            if (score < bestScore) {
                runnerUp = bestScore;
                runnerUpRank = best.empty() ? 1 << 30 : bestRank;
                bestScore = score;
                bestDistance = d;
                best = c;
                bestRank = int(i);
            } else if (score < runnerUp) {
                runnerUp = score;
                runnerUpRank = int(i);
            }
        }
        if (best.empty() || looksLikeInflection(w, best) || bestRank > 6000 || bestDistance > 1.2f)
            return {};
        const float margin = runnerUp - bestScore;
        const bool rivalIsRare = (long long)runnerUpRank > 8LL * bestRank + 5000;
        if (margin < .2f && !(rivalIsRare && margin >= .1f))
            return {};
        return best;
    }
};

// ---- Simulated typing ------------------------------------------------------

constexpr double PxPerMm = 5.7; // Surface Go 2 at 150%: 144 logical px per inch

struct Typist {
    const char *name;
    double sigmaMm, biasXmm, biasYmm, slip;
};

struct Sim {
    std::vector<Placed> keys;
    Geometry geometry;
    OldDictionary old;
    Decoder decoder;
    ReplacePolicy policy;
    std::vector<std::string> testPool;
    std::vector<double> cumulative;

    std::string draw(std::mt19937 &rnd) const {
        std::uniform_real_distribution<double> u(0, cumulative.back());
        return testPool[size_t(std::lower_bound(cumulative.begin(), cumulative.end(), u(rnd)) - cumulative.begin())];
    }

    // Points aimed at the word's letters, with motor slips applied.
    std::vector<std::pair<double, double>> aim(const std::string &word, const Typist &ty, std::mt19937 &rnd) const {
        std::uniform_real_distribution<double> u(0, 1);
        std::normal_distribution<double> n(0, 1);
        std::string out;
        for (size_t i = 0; i < word.size(); ++i) {
            const double r = u(rnd);
            if (r < ty.slip)
                continue; // skipped
            if (r < 2 * ty.slip) {
                // An extra neighbouring key, then the letter.
                const Point p = geometry.centre[word[i] - 'a'];
                std::vector<char> near;
                for (int k = 0; k < 26; ++k)
                    if (k != word[i] - 'a'
                        && std::hypot((geometry.centre[k].x - p.x) / geometry.keyWidth,
                                      (geometry.centre[k].y - p.y) / geometry.keyHeight) <= 1.2)
                        near.push_back(char('a' + k));
                out += near[size_t(rnd() % near.size())];
                out += word[i];
                continue;
            }
            if (r < 3 * ty.slip && i + 1 < word.size()) {
                out += word[i + 1];
                out += word[i];
                ++i;
                continue;
            }
            out += word[i];
        }
        if (out.empty())
            out = word.substr(0, 1);
        std::vector<std::pair<double, double>> points;
        for (char c : out) {
            const Point p = geometry.centre[c - 'a'];
            points.push_back({p.x + (ty.biasXmm + n(rnd) * ty.sigmaMm) * PxPerMm,
                              p.y + (ty.biasYmm + n(rnd) * ty.sigmaMm) * PxPerMm});
        }
        return points;
    }

    // What the taps type on screen; false when a tap hit no letter (Space,
    // Shift, a comma...), which breaks the word for both pipelines.
    bool typeTaps(const std::vector<std::pair<double, double>> &points, std::vector<Tap> &taps,
                  Point lean = {}) const {
        taps.clear();
        bool ok = true;
        for (auto &p : points) {
            const int k = keyAt(keys, p.first - lean.x, p.second - lean.y);
            if (k < 0 || keys[size_t(k)].label.size() != 1 || keys[size_t(k)].label[0] < 'a'
                || keys[size_t(k)].label[0] > 'z') {
                ok = false;
                continue;
            }
            taps.push_back({float(p.first), float(p.second), keys[size_t(k)].label[0]});
        }
        return ok;
    }

    static std::string literal(const std::vector<Tap> &taps) {
        std::string s;
        for (const Tap &t : taps)
            s += t.letter;
        return s;
    }

    std::string oldPipeline(const std::vector<Tap> &taps) const {
        const std::string typed = literal(taps);
        if (old.isWord(typed))
            return typed;
        const std::string fix = old.confidentCorrection(typed);
        return fix.empty() ? typed : fix;
    }

    std::string newPipeline(const std::vector<Tap> &taps, TouchModel *model) const {
        const std::string typed = literal(taps);
        Result r;
        const Geometry g = model ? model->adjusted(geometry) : geometry;
        std::string out = typed;
        if (decoder.decode(taps, g, r) && policy.shouldReplace(r) && !old.looksLikeInflection(typed, r.word))
            out = r.word;
        if (model)
            model->learn(taps, out, geometry);
        return out;
    }

    struct Score {
        double pct = 0, falseFix = 0, broken = 0;
        std::vector<std::string> errors;
    };

    template <class F> Score run(const Typist &ty, int n, unsigned seed, F pipeline,
                                 const TouchModel *leanFrom = nullptr) const {
        std::mt19937 rnd(seed), words(seed * 7919u + 1);
        int ok = 0, clean = 0, falseFix = 0, broken = 0;
        Score s;
        std::vector<Tap> taps;
        for (int i = 0; i < n; ++i) {
            const std::string w = draw(words);
            const auto points = aim(w, ty, rnd);
            if (!typeTaps(points, taps, leanFrom ? leanFrom->lean(geometry) : Point{})) {
                ++broken;
                continue;
            }
            const std::string typed = literal(taps), got = pipeline(taps);
            if (got == w)
                ++ok;
            else if (s.errors.size() < 14)
                s.errors.push_back(typed + "->" + got + "(" + w + ")");
            if (typed == w) {
                ++clean;
                if (got != w)
                    ++falseFix;
            }
        }
        s.pct = 100.0 * ok / n;
        s.falseFix = clean ? 100.0 * falseFix / clean : 0;
        s.broken = 100.0 * broken / n;
        return s;
    }
};

std::vector<std::string> readLines(const std::string &path) {
    std::vector<std::string> lines;
    std::ifstream in(path);
    for (std::string line; std::getline(in, line);) {
        while (!line.empty() && (line.back() == '\r' || line.back() == ' '))
            line.pop_back();
        if (!line.empty())
            lines.push_back(line);
    }
    return lines;
}

std::string lower(std::string s) {
    for (char &c : s)
        if (c >= 'A' && c <= 'Z')
            c = char(c - 'A' + 'a');
    return s;
}

// The rank-casing keys from tables.json ("sgt", "ssg"...): glide ranks
// keep their tail rank, as in Dictionary::rebuildIndex.
std::set<std::string> rankCasingKeys(const std::string &path) {
    std::ifstream in(path);
    const std::string text((std::istreambuf_iterator<char>(in)), {});
    std::set<std::string> keys;
    const size_t start = text.find("\"rankCasing\"");
    if (start == std::string::npos)
        return keys;
    const size_t open = text.find('{', start), close = text.find('}', open);
    for (size_t p = open; p < close;) {
        const size_t a = text.find('"', p);
        if (a == std::string::npos || a > close)
            break;
        const size_t b = text.find('"', a + 1);
        keys.insert(text.substr(a + 1, b - a - 1));
        const size_t c = text.find('"', b + 1), d = text.find('"', c + 1);
        p = d + 1;
    }
    return keys;
}


// ---- Sentences: word pairs and the earlier-word fix (Dec 2026) ----------
//
// SafePop measured these on the second half of NLTK's webtext
// "overheard.txt" (everyday overheard speech, held out: the pair tables
// were never built from it). Each sentence is typed word by word as
// above; Space decides each word as the keyboard does:
//   plain : the tap decoder alone (as on the accuracy branch)
//   pairs : + P(word | the word before) from the pair model
//   fix   : + the earlier word checked again once the next is typed
struct SentenceScore {
    int words = 0, right = 0, clean = 0, falseFix = 0, fixed = 0, broke = 0;
};

std::vector<std::vector<std::string>> sentencesFrom(const std::string &path) {
    std::vector<std::vector<std::string>> out;
    const auto lines = readLines(path);
    for (size_t i = lines.size() / 2; i < lines.size(); ++i) { // held-out half
        std::string line = lines[i];
        const size_t colon = line.find(": ");
        if (colon != std::string::npos && colon < 40)
            line = line.substr(colon + 2);
        std::vector<std::string> words;
        std::string cur;
        for (char c : line + " ") {
            if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '\'')
                cur += char(c >= 'A' && c <= 'Z' ? c - 'A' + 'a' : c);
            else if (!cur.empty()) {
                words.push_back(cur);
                cur.clear();
            }
        }
        if (words.size() >= 2)
            out.push_back(words);
    }
    return out;
}

void sentenceRun(const Sim &sim, const pairmodel::PairModel &pairs, const Typist &ty,
                 const std::vector<std::vector<std::string>> &sentences) {
    SentenceScore plain, withPairs, withFix;
    std::unordered_map<std::string, int> rankOf;
    for (size_t i = 0; i < sim.old.pool.size(); ++i)
        rankOf.emplace(sim.old.pool[i], int(i));
    const std::unordered_map<std::string, int> noContext;
    std::mt19937 rnd(21);
    std::vector<Tap> taps;
    for (const auto &sentence : sentences) {
        // The text so far for each pipeline, and the last word kept as
        // tapped (for the fix).
        std::vector<std::string> outPairs, outFix;
        struct Kept {
            std::vector<Tap> taps;
            size_t at;
        };
        std::optional<Kept> kept;
        for (size_t i = 0; i < sentence.size(); ++i) {
            const std::string &w = sentence[i];
            const bool plainWord = std::all_of(w.begin(), w.end(), [](char c) { return c >= 'a' && c <= 'z'; });
            if (!plainWord || !sim.typeTaps(sim.aim(w, ty, rnd), taps)) {
                // Not typed by taps here (an apostrophe, or a stray tap on
                // a non-letter key): it goes in as meant, and breaks the fix.
                outPairs.push_back(w);
                outFix.push_back(w);
                kept.reset();
                continue;
            }
            const std::string typed = Sim::literal(taps);
            auto decide = [&](const pairmodel::Probs *next) {
                Result r;
                PairHints hints;
                hints.nextProb = next;
                if (sim.decoder.decode(taps, sim.geometry, r, {}, noContext, 3, hints) && sim.policy.shouldReplace(r)
                    && !sim.old.looksLikeInflection(typed, r.word))
                    return r.word;
                return typed;
            };
            const std::string a = decide(nullptr);
            const pairmodel::Probs next = i > 0 ? pairs.nextProb(outPairs.back()) : pairmodel::Probs();
            const std::string b = decide(&next);
            const pairmodel::Probs nextFix = i > 0 ? pairs.nextProb(outFix.back()) : pairmodel::Probs();
            const std::string c = decide(&nextFix);
            for (auto [score, got] : {std::pair{&plain, a}, {&withPairs, b}}) {
                ++score->words;
                score->right += got == w;
                if (typed == w) {
                    ++score->clean;
                    score->falseFix += got != w;
                }
            }
            outPairs.push_back(b);
            outFix.push_back(c);
            // The earlier word, checked again now that this one is known.
            if (kept && c == typed && sim.old.isWord(c)) {
                const size_t at = kept->at;
                const std::string before = outFix[at];
                const pairmodel::Probs prevProb = at > 0 ? pairs.nextProb(outFix[at - 1]) : pairmodel::Probs();
                PairHints hints;
                hints.nextProb = &prevProb;
                const auto rank = rankOf.find(c);
                hints.followRank = rank == rankOf.end() ? 20000 : rank->second;
                hints.followProb = [&](const std::string &cand) { return pairs.pairProb(cand, c); };
                Result r;
                if (sim.decoder.decode(kept->taps, sim.geometry, r, {}, noContext, 3, hints)
                    && sim.policy.shouldReplaceWithNext(r) && r.word != before
                    && !sim.old.looksLikeInflection(before, r.word)) {
                    outFix[at] = r.word;
                    if (r.word == sentence[at])
                        ++withFix.fixed;
                    else if (before == sentence[at]) {
                        ++withFix.broke;
                        if (std::getenv("SHOW_BROKEN"))
                            std::printf("  broke: %s %s -> %s %s\n", before.c_str(), c.c_str(), r.word.c_str(),
                                        c.c_str());
                    }
                }
            }
            kept.reset();
            if (c == typed)
                kept = Kept{taps, outFix.size() - 1};
        }
        for (size_t i = 0; i < sentence.size(); ++i) {
            const std::string &w = sentence[i];
            if (!std::all_of(w.begin(), w.end(), [](char ch) { return ch >= 'a' && ch <= 'z'; }))
                continue;
            ++withFix.words;
            withFix.right += outFix[i] == w;
        }
    }
    auto pct = [](int a, int b) { return b ? 100.0 * a / b : 0.0; };
    std::printf("%-6s sentence words right: plain %.2f%% | + word pairs %.2f%% | + earlier-word fix %.2f%% "
                "(%d fixed, %d broken); clean words changed: plain %.2f%%, pairs %.2f%%\n",
                ty.name, pct(plain.right, plain.words), pct(withPairs.right, withPairs.words),
                pct(withFix.right, withFix.words), withFix.fixed, withFix.broke, pct(plain.falseFix, plain.clean),
                pct(withPairs.falseFix, withPairs.clean));
}

} // namespace

int main(int argc, char **argv) {
    const std::string data = argc > 1 ? argv[1] : "src/data";
    Sim sim;
    sim.keys = layout(1280, 200);
    sim.geometry = geometryOf(sim.keys);

    // The pool as Dictionary::rebuildIndex builds it (without brand names).
    std::vector<int> ranks;
    std::unordered_set<std::string> seen;
    for (const std::string &line : readLines(data + "/words_en.txt")) {
        const std::string w = lower(line);
        sim.old.wordSet.insert(w);
        if (seen.insert(w).second)
            sim.old.pool.push_back(w);
    }
    const auto rankKeys = rankCasingKeys(data + "/tables.json");
    int handAddedFrom = -1;
    for (size_t i = 0; i < sim.old.pool.size(); ++i) {
        int r = int(i);
        if (handAddedFrom < 0 && i > 0 && sim.old.pool[i] == "android" && sim.old.pool[i - 1] == "amaze")
            handAddedFrom = int(i);
        if (handAddedFrom >= 0 && !rankKeys.count(sim.old.pool[i]))
            r = std::min(r, 1500);
        ranks.push_back(r);
    }
    sim.decoder.setWords(sim.old.pool, ranks);
    if (argc > 3) {
        sim.decoder.tuning.sigmaX = std::stof(argv[2]);
        sim.decoder.tuning.sigmaY = std::stof(argv[3]);
    }

    for (size_t i = 0; i < std::min<size_t>(10000, sim.old.pool.size()); ++i) {
        const std::string &w = sim.old.pool[i];
        if (w.size() >= 2 && std::all_of(w.begin(), w.end(), [](char c) { return c >= 'a' && c <= 'z'; })) {
            sim.testPool.push_back(w);
            sim.cumulative.push_back((sim.cumulative.empty() ? 0 : sim.cumulative.back()) + 1.0 / (i + 25));
        }
    }

    std::printf("keys %.0f x %.0f px pitch (letter key %.0f x %.0f px)\n", sim.geometry.keyWidth,
                sim.geometry.keyHeight, sim.keys[10].rect.w, sim.keys[10].rect.h);
    const Typist typists[] = {{"neat", 1.4, .2, .8, .008}, {"normal", 2.0, .3, 1.2, .012}, {"sloppy", 2.8, .4, 1.6, .02}};
    if (const char *path = std::getenv("SENTENCES")) {
        pairmodel::PairModel pairs;
        for (const std::string &line : readLines(data + "/ngram_model.txt"))
            pairs.addNgramLine(line);
        pairs.finishNgrams();
        if (!std::getenv("NO_BOOKS"))
            for (const std::string &line : readLines(data + "/books_pairs.txt"))
                pairs.addBooksLine(line);
        if (const char *m = std::getenv("NEXT_MARGIN"))
            sim.policy.nextRealWordMargin = std::stof(m);
        if (const char *m = std::getenv("NEXT_LEAD"))
            sim.policy.nextRealWordLead = std::stof(m);
        auto sentences = sentencesFrom(path);
        if (const char *max = std::getenv("MAX_SENTENCES"))
            if (sentences.size() > size_t(std::atoi(max)))
                sentences.resize(size_t(std::atoi(max)));
        std::printf("%zu held-out sentences\n", sentences.size());
        for (const Typist &ty : typists)
            sentenceRun(sim, pairs, ty, sentences);
        return 0;
    }
    const int n = argc > 4 ? std::stoi(argv[4]) : 3000;
    for (const Typist &ty : typists) {
        const auto oldScore = sim.run(ty, n, 21, [&](const std::vector<Tap> &t) { return sim.oldPipeline(t); });
        const auto fresh = sim.run(ty, n, 21, [&](const std::vector<Tap> &t) { return sim.newPipeline(t, nullptr); });
        TouchModel model;
        sim.run(ty, 400, 99, [&](const std::vector<Tap> &t) { return sim.newPipeline(t, &model); });
        const TouchModel warm = model;
        const auto learned = sim.run(ty, n, 21, [&](const std::vector<Tap> &t) { return sim.newPipeline(t, &model); });
        TouchModel leanModel = warm;
        const auto leaned = sim.run(ty, n, 21, [&](const std::vector<Tap> &t) { return sim.newPipeline(t, &leanModel); },
                                    &leanModel);
        std::printf("%-6s words right: old %.1f%% | new %.1f%% | + learned lean at Space %.1f%% | + lean in hits %.1f%%\n"
                    "       clean words wrongly changed: old %.2f%%, new %.2f%%, lean %.2f%%; words broken by a tap on a non-letter key: old %.1f%%, lean %.1f%%\n",
                    ty.name, oldScore.pct, fresh.pct, learned.pct, leaned.pct, oldScore.falseFix, learned.falseFix,
                    leaned.falseFix, oldScore.broken, leaned.broken);
        if (std::string(ty.name) == "normal") {
            std::printf("  old misses:");
            for (auto &e : oldScore.errors)
                std::printf(" %s", e.c_str());
            std::printf("\n  new misses:");
            for (auto &e : leaned.errors)
                std::printf(" %s", e.c_str());
            std::printf("\n");
        }
    }

    // Names, slang and tech words the dictionary lacks, typed cleanly:
    // they must be left alone.
    const char *oov[] = {"samiano", "guinard", "eala", "bodhi", "kaylee", "jaxon", "brayden", "nguyen", "colvin",
                         "angelica", "wyd", "lol", "bff", "tmi", "ngl", "istg", "vibes", "texting", "googled",
                         "emailing", "zoomed", "rizz", "yeet", "sus", "bruh", "fr", "omarchy", "cachyos", "umbrel",
                         "optiplex", "safepop", "courtcut", "grok", "valenzuela", "boracay", "ncoic", "damo", "aft",
                         "pcs", "tdy", "nco", "sgm", "jbsa", "lumpia", "adobo", "pancit", "kuya", "lola", "lolo",
                         "tito", "tita", "salamat", "opo", "hehe", "tiktok", "insta", "airpods", "chromebook",
                         "kotlin", "github", "gradle", "webview", "subreddit", "doordash", "venmo", "zelle",
                         "cashapp", "costco", "starlink", "lhasa", "apso", "kaiden", "nevaeh", "jaylen", "deshawn",
                         "tyrese", "marisol", "yesenia", "hyprland", "waybar"};
    std::mt19937 rnd(11);
    int clean = 0, oldBroke = 0, newBroke = 0;
    const Typist steady{"steady", 2.0, .3, 1.2, 0};
    std::vector<Tap> taps;
    for (int round = 0; round < 4; ++round)
        for (const char *w : oov) {
            if (sim.old.isWord(w))
                continue;
            if (!sim.typeTaps(sim.aim(w, steady, rnd), taps) || Sim::literal(taps) != w)
                continue;
            ++clean;
            if (!sim.old.confidentCorrection(w).empty())
                ++oldBroke;
            if (sim.newPipeline(taps, nullptr) != w)
                ++newBroke;
        }
    std::printf("unknown words typed cleanly and changed anyway: old %d / %d, new %d / %d\n", oldBroke, clean,
                newBroke, clean);
    if (std::getenv("BREAKDOWN")) {
        std::map<std::string, int> hits;
        std::mt19937 r2(5), w2(6);
        int total = 0;
        for (int i = 0; i < 20000; ++i) {
            const std::string w = sim.draw(w2);
            for (auto &p : sim.aim(w, typists[1], r2)) {
                ++total;
                const int k = keyAt(sim.keys, p.first, p.second);
                const std::string label = k < 0 ? "none" : sim.keys[size_t(k)].label;
                if (label.size() != 1 || label[0] < 'a' || label[0] > 'z')
                    ++hits[label];
            }
        }
        for (auto &h : hits)
            std::printf("  %s %.2f%% of taps\n", h.first.c_str(), 100.0 * h.second / total);
    }
    return 0;
}
