// Ported from PressPop Keyboard's TapDecoder.kt, TouchModel.kt and
// TapAutocorrect.kt (MIT, Wilson Samiano); the tuning is kept the same.
#include "tapdecoder.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <sstream>

namespace tapdecoder {

namespace {

constexpr float Infinity = std::numeric_limits<float>::max();

std::string lettersOf(const std::string &word) {
    std::string letters;
    for (char c : word)
        if (c >= 'a' && c <= 'z')
            letters += c;
    return letters;
}

bool typeable(const std::string &word, const std::string &letters) {
    // Only a-z and an apostrophe can come from taps on this layout.
    if (letters.empty())
        return false;
    for (char c : word)
        if (!((c >= 'a' && c <= 'z') || c == '\''))
            return false;
    return true;
}

// Cheapest alignment of a word's letters to the taps (whose typed letters
// are `typed`): match, missed letter, extra tap, swapped pair. Infinity
// once every cell of two consecutive rows is past `limit`.
float align(const std::string &letters, const std::string &typed, const std::vector<float> &touch,
            const Tuning &t, float limit, std::vector<float> &s0, std::vector<float> &s1,
            std::vector<float> &s2) {
    const int n = int(letters.size()), m = int(typed.size());
    float *prev2 = s0.data(), *prev = s1.data(), *cur = s2.data();
    auto cost = [&](int tap, int key) { return touch[size_t(tap) * 26 + size_t(key)]; };
    prev[0] = 0;
    for (int j = 1; j <= m; ++j) {
        const bool repeat = j > 1 && typed[j - 1] == typed[j - 2];
        prev[j] = prev[j - 1] + (repeat ? t.insertRepeatCost : t.insertCost);
    }
    float prevMin = 0;
    for (int i = 1; i <= n; ++i) {
        const int li = letters[i - 1] - 'a';
        const bool doubled = i > 1 && letters[i - 1] == letters[i - 2];
        const float omit = doubled ? t.omitDoubleCost : t.omitCost;
        cur[0] = prev[0] + omit;
        float rowMin = cur[0];
        for (int j = 1; j <= m; ++j) {
            float v = prev[j - 1] + cost(j - 1, li);
            v = std::min(v, prev[j] + omit);
            const bool repeat = j > 1 && typed[j - 1] == typed[j - 2];
            v = std::min(v, cur[j - 1] + (repeat ? t.insertRepeatCost : t.insertCost));
            if (i > 1 && j > 1) {
                const int lp = letters[i - 2] - 'a';
                v = std::min(v, prev2[j - 2] + cost(j - 2, li) + cost(j - 1, lp) + t.transposeCost);
            }
            cur[j] = v;
            rowMin = std::min(rowMin, v);
        }
        if (rowMin > limit && prevMin > limit)
            return Infinity;
        prevMin = rowMin;
        float *tmp = prev2;
        prev2 = prev;
        prev = cur;
        cur = tmp;
    }
    return prev[m];
}

} // namespace

void Decoder::setWords(const std::vector<std::string> &lower, const std::vector<int> &ranks) {
    m_lower = lower;
    m_ranks = ranks;
    if (m_ranks.size() != m_lower.size()) {
        m_ranks.resize(m_lower.size());
        for (size_t i = 0; i < m_ranks.size(); ++i)
            m_ranks[i] = int(i);
    }
    m_letters.assign(m_lower.size(), {});
    m_byLength.clear();
    m_index.clear();
    for (size_t i = 0; i < m_lower.size(); ++i) {
        const std::string letters = lettersOf(m_lower[i]);
        m_index.emplace(m_lower[i], int(i));
        if (!typeable(m_lower[i], letters))
            continue;
        m_letters[i] = letters;
        if (m_byLength.size() <= letters.size())
            m_byLength.resize(letters.size() + 1);
        m_byLength[letters.size()].push_back(int(i));
    }
}

bool Decoder::decode(const std::vector<Tap> &taps, const Geometry &geometry, Result &out,
                     const std::vector<std::string> &personal,
                     const std::unordered_map<std::string, int> &context, int maxAlternatives,
                     const PairHints &pairs) const {
    const int m = int(taps.size());
    if (m == 0 || !geometry.valid() || m_lower.empty())
        return false;
    std::string typed;
    for (const Tap &tap : taps) {
        if (tap.letter < 'a' || tap.letter > 'z' || !geometry.known[tap.letter - 'a'])
            return false;
        typed += tap.letter;
    }
    const Tuning &t = tuning;

    // touch[tap * 26 + key]: the cost of this tap meaning that key,
    // relative to the key it actually typed.
    std::vector<float> touch(size_t(m) * 26);
    for (int i = 0; i < m; ++i) {
        const float tx = taps[i].x / geometry.keyWidth, ty = taps[i].y / geometry.keyHeight;
        float *row = &touch[size_t(i) * 26];
        for (int k = 0; k < 26; ++k) {
            if (!geometry.known[k]) {
                row[k] = t.farCost;
                continue;
            }
            const float dx = tx - geometry.centre[k].x / geometry.keyWidth;
            const float dy = ty - geometry.centre[k].y / geometry.keyHeight;
            row[k] = std::min(t.farCost, dx * dx / (2 * t.sigmaX * t.sigmaX) + dy * dy / (2 * t.sigmaY * t.sigmaY));
        }
        const float base = row[typed[i] - 'a'];
        for (int k = 0; k < 26; ++k)
            row[k] -= base;
    }

    auto lm = [&](int rank, const std::string &low, bool isPersonal) {
        if (isPersonal)
            rank = std::min(rank, t.personalRank);
        float c = std::log(float(rank) + t.lmOffset);
        // Word pairs, written as a bonus on the rank cost so a word the
        // pair model has never seen keeps exactly its old cost.
        if (pairs.nextProb) {
            const auto pb = pairs.nextProb->find(low);
            if (pb != pairs.nextProb->end() && pb->second > 0)
                c -= std::log(1 + t.pairWeight * pb->second * (float(rank) + t.lmOffset) * t.unigramNorm);
        }
        if (pairs.followProb) {
            const float pf = pairs.followProb(low);
            if (pf > 0)
                c -= std::log(1 + t.followWeight * pf * (float(pairs.followRank) + t.lmOffset) * t.unigramNorm);
        }
        const auto it = context.find(low);
        if (it != context.end())
            c -= it->second < 3 ? t.contextTopBonus : t.contextBonus;
        return c;
    };

    struct Candidate {
        std::string low;
        float cost;
        int rank;
    };
    std::vector<Candidate> top;
    const size_t keep = size_t(std::max(1, maxAlternatives) + 2);
    auto offer = [&](Candidate c) {
        for (size_t i = 0; i < top.size(); ++i)
            if (top[i].low == c.low) {
                if (top[i].cost <= c.cost)
                    return;
                top.erase(top.begin() + long(i));
                break;
            }
        size_t at = top.size();
        while (at > 0 && top[at - 1].cost > c.cost)
            --at;
        if (at >= keep)
            return;
        top.insert(top.begin() + long(at), std::move(c));
        if (top.size() > keep)
            top.pop_back();
    };

    const float unknownCost = std::log(float(t.unknownRank) + t.lmOffset) + t.unknownPrice
                              + t.unknownPerLetter * float(std::max(0, m - 3));
    float typedCost = unknownCost;
    bool typedIsWord = false;
    std::vector<float> s0(size_t(m) + 4), s1(size_t(m) + 4), s2(size_t(m) + 4);

    auto consider = [&](const std::string &low, const std::string &letters, int rank, bool isPersonal) {
        const float lmCost = lm(rank, low, isPersonal);
        const float worst = top.size() < keep ? Infinity : top.back().cost;
        const float limit = std::min(worst, typedCost + 8.f) - lmCost;
        if (limit <= 0 && letters != typed)
            return;
        const float geo = align(letters, typed, touch, t, std::max(limit, .5f), s0, s1, s2);
        if (geo == Infinity)
            return;
        const float cost = geo + lmCost;
        if (letters == typed) {
            if (!typedIsWord || cost < typedCost)
                typedCost = cost;
            typedIsWord = true;
        }
        offer({low, cost, rank});
    };

    // Personal words first.
    std::vector<std::string> personalSeen;
    for (const std::string &p : personal) {
        const std::string letters = lettersOf(p);
        if (!typeable(p, letters) || std::abs(int(letters.size()) - m) > 2)
            continue;
        if (std::find(personalSeen.begin(), personalSeen.end(), p) != personalSeen.end())
            continue;
        personalSeen.push_back(p);
        const auto it = m_index.find(p);
        consider(p, letters, it != m_index.end() ? m_ranks[size_t(it->second)] : t.personalRank, true);
    }
    // Lengths nearest the typed length first, so the bound tightens early.
    for (int dl : {0, -1, 1, -2, 2}) {
        const int n = m + dl;
        if (n < 1 || n >= int(m_byLength.size()))
            continue;
        for (int i : m_byLength[size_t(n)]) {
            const std::string &low = m_lower[size_t(i)];
            if (!personalSeen.empty()
                && std::find(personalSeen.begin(), personalSeen.end(), low) != personalSeen.end())
                continue;
            consider(low, m_letters[size_t(i)], m_ranks[size_t(i)], false);
        }
    }

    out = Result{};
    out.typed = typed;
    out.typedIsWord = typedIsWord;
    const bool unknownCompetes = !typedIsWord;
    if (top.empty() || (unknownCompetes && top.front().cost >= typedCost)) {
        out.word = typed;
        out.rank = t.unknownRank;
        out.alternatives.push_back(typed);
        for (const Candidate &c : top)
            if (c.low != typed && lettersOf(c.low) != typed && int(out.alternatives.size()) < maxAlternatives)
                out.alternatives.push_back(c.low);
        return true;
    }
    const Candidate &best = top.front();
    out.word = best.low;
    out.changed = best.low != typed;
    out.margin = typedCost - best.cost;
    const float second = top.size() > 1 ? top[1].cost : Infinity;
    const float rival = unknownCompetes ? std::min(second, typedCost) : second;
    out.lead = rival == Infinity ? 99.f : rival - best.cost;
    out.rank = best.rank;
    for (const Candidate &c : top)
        out.alternatives.push_back(c.low);
    if (unknownCompetes && std::find(out.alternatives.begin(), out.alternatives.end(), typed) == out.alternatives.end()) {
        size_t at = 0;
        while (at < top.size() && top[at].cost <= typedCost)
            ++at;
        out.alternatives.insert(out.alternatives.begin() + long(at), typed);
    }
    if (int(out.alternatives.size()) > maxAlternatives)
        out.alternatives.resize(size_t(maxAlternatives));
    return true;
}

bool ReplacePolicy::shouldReplace(const Result &r) const {
    if (!r.changed)
        return false;
    // "don't" for "dont" is the contraction table's job, not a fix.
    if (lettersOf(r.word) == r.typed)
        return false;
    return r.typedIsWord ? r.margin >= realWordMargin && r.lead >= realWordLead
                         : r.margin >= typoMargin && r.lead >= typoLead;
}

bool ReplacePolicy::shouldReplaceWithNext(const Result &r) const {
    if (!r.changed || lettersOf(r.word) == r.typed)
        return false;
    return r.typedIsWord ? r.margin >= nextRealWordMargin && r.lead >= nextRealWordLead
                         : r.margin >= nextTypoMargin;
}

// ---- TouchModel -------------------------------------------------------------

namespace {
constexpr float KeyPrior = 12;     // samples before a key trusts its own average
constexpr float GlobalTrust = 30;  // samples before the keyboard-wide offset counts fully
constexpr float MaxShift = .45f;   // never move a centre more than this (key units)
constexpr float MaxSample = .75f;  // a tap farther than this from its letter is a slip
constexpr float MaxCount = 250;
constexpr float GlobalMax = 1500;
constexpr float LeanTrust = 60;    // taps learned before hits are measured from the lean
constexpr float MaxLean = .3f;     // the most a hit is moved, in key units
} // namespace

Geometry TouchModel::adjusted(const Geometry &geometry) const {
    Geometry out = geometry;
    const float gx = m_gN > 0 ? m_gX / m_gN : 0, gy = m_gN > 0 ? m_gY / m_gN : 0;
    const float gw = std::min(1.f, m_gN / GlobalTrust);
    for (int i = 0; i < 26; ++i) {
        if (!geometry.known[i])
            continue;
        const float ox = (m_sumX[i] + KeyPrior * gx * gw) / (m_count[i] + KeyPrior);
        const float oy = (m_sumY[i] + KeyPrior * gy * gw) / (m_count[i] + KeyPrior);
        out.centre[i].x += std::clamp(ox, -MaxShift, MaxShift) * geometry.keyWidth;
        out.centre[i].y += std::clamp(oy, -MaxShift, MaxShift) * geometry.keyHeight;
    }
    return out;
}

Point TouchModel::lean(const Geometry &geometry) const {
    if (m_gN < LeanTrust || !geometry.valid())
        return {};
    const float gx = std::clamp(m_gX / m_gN, -MaxLean, MaxLean), gy = std::clamp(m_gY / m_gN, -MaxLean, MaxLean);
    return {gx * geometry.keyWidth, gy * geometry.keyHeight};
}

bool TouchModel::learn(const std::vector<Tap> &taps, const std::string &word, const Geometry &geometry) {
    const std::string letters = lettersOf(word);
    if (letters.size() != taps.size() || letters.size() < 2 || !geometry.valid())
        return false;
    std::vector<float> dxs(letters.size()), dys(letters.size());
    int wild = 0;
    for (size_t i = 0; i < letters.size(); ++i) {
        const int k = letters[i] - 'a';
        if (!geometry.known[k])
            return false;
        dxs[i] = (taps[i].x - geometry.centre[k].x) / geometry.keyWidth;
        dys[i] = (taps[i].y - geometry.centre[k].y) / geometry.keyHeight;
        if (std::abs(dxs[i]) > MaxSample || std::abs(dys[i]) > MaxSample)
            ++wild;
    }
    // More than one wild tap: the taps don't line up with the word (it
    // was edited, or fixed from slips). Learn nothing.
    if (wild > 1)
        return false;
    bool learned = false;
    for (size_t i = 0; i < letters.size(); ++i) {
        if (std::abs(dxs[i]) > MaxSample || std::abs(dys[i]) > MaxSample)
            continue;
        add(letters[i] - 'a', dxs[i], dys[i]);
        learned = true;
    }
    return learned;
}

void TouchModel::add(int i, float dx, float dy) {
    // Running averages that keep adapting: past MaxCount samples older
    // evidence fades, so a new grip or a new screen is picked up.
    if (m_count[i] >= MaxCount) {
        const float k = (MaxCount - 1) / MaxCount;
        m_sumX[i] *= k;
        m_sumY[i] *= k;
        m_count[i] *= k;
    }
    m_sumX[i] += dx;
    m_sumY[i] += dy;
    m_count[i] += 1;
    if (m_gN >= GlobalMax) {
        const float k = (GlobalMax - 1) / GlobalMax;
        m_gX *= k;
        m_gY *= k;
        m_gN *= k;
    }
    m_gX += dx;
    m_gY += dy;
    m_gN += 1;
}

void TouchModel::clear() {
    *this = TouchModel();
}

std::string TouchModel::serialize() const {
    // The same text PressPop saves, so the two can be compared.
    char buffer[96];
    std::string out = "v1;";
    std::snprintf(buffer, sizeof buffer, "%.3f,%.3f,%.3f", m_gX, m_gY, m_gN);
    out += buffer;
    for (int i = 0; i < 26; ++i) {
        if (m_count[i] <= 0)
            continue;
        std::snprintf(buffer, sizeof buffer, ";%c:%.3f,%.3f,%.3f", char('a' + i), m_sumX[i], m_sumY[i], m_count[i]);
        out += buffer;
    }
    return out;
}

TouchModel TouchModel::deserialize(const std::string &text) {
    TouchModel model;
    if (text.rfind("v1;", 0) != 0)
        return model;
    std::vector<std::string> parts;
    std::stringstream stream(text);
    for (std::string part; std::getline(stream, part, ';');)
        parts.push_back(part);
    auto three = [](const std::string &s, float &a, float &b, float &c) {
        char *end = nullptr;
        const char *p = s.c_str();
        a = std::strtof(p, &end);
        if (end == p || *end != ',')
            return false;
        p = end + 1;
        b = std::strtof(p, &end);
        if (end == p || *end != ',')
            return false;
        p = end + 1;
        c = std::strtof(p, &end);
        return end != p && *end == '\0' && std::isfinite(a) && std::isfinite(b) && std::isfinite(c) && c >= 0;
    };
    if (parts.size() < 2 || !three(parts[1], model.m_gX, model.m_gY, model.m_gN))
        return TouchModel();
    for (size_t i = 2; i < parts.size(); ++i) {
        const std::string &p = parts[i];
        if (p.size() < 3 || p[0] < 'a' || p[0] > 'z' || p[1] != ':')
            return TouchModel();
        const int k = p[0] - 'a';
        if (!three(p.substr(2), model.m_sumX[k], model.m_sumY[k], model.m_count[k]))
            return TouchModel();
    }
    return model;
}

} // namespace tapdecoder
