#include "pairmodel.h"

#include <algorithm>
#include <cstdlib>
#include <functional>

namespace pairmodel {

namespace {

std::vector<std::string> split(const std::string &text, char by) {
    std::vector<std::string> out;
    size_t start = 0;
    while (start <= text.size()) {
        const size_t end = text.find(by, start);
        const std::string part = text.substr(start, end == std::string::npos ? std::string::npos : end - start);
        if (!part.empty())
            out.push_back(part);
        if (end == std::string::npos)
            break;
        start = end + 1;
    }
    return out;
}

std::string trimmed(std::string s) {
    while (!s.empty() && (s.back() == '\r' || s.back() == '\n' || s.back() == ' '))
        s.pop_back();
    return s;
}

std::vector<std::string> topOf(const Probs &probs, size_t keep) {
    std::vector<std::pair<std::string, float>> items(probs.begin(), probs.end());
    std::sort(items.begin(), items.end(), [](const auto &a, const auto &b) {
        return a.second != b.second ? a.second > b.second : a.first < b.first;
    });
    std::vector<std::string> out;
    for (size_t i = 0; i < items.size() && i < keep; ++i)
        out.push_back(items[i].first);
    return out;
}

} // namespace

// The slot that holds the word, or the empty one where it belongs.
size_t PairModel::Words::slotOf(std::string_view word) const {
    const size_t mask = m_slots.size() - 1;
    size_t slot = std::hash<std::string_view>{}(word) & mask;
    while (m_slots[slot] != None && at(m_slots[slot]) != word)
        slot = (slot + 1) & mask;
    return slot;
}

uint32_t PairModel::Words::add(std::string_view word) {
    const uint32_t count = uint32_t(m_starts.size() - 1);
    if (size_t(count + 1) * 2 > m_slots.size()) {
        m_slots.assign(std::max<size_t>(1024, m_slots.size() * 2), None);
        for (uint32_t id = 0; id < count; ++id)
            m_slots[slotOf(at(id))] = id;
    }
    const size_t slot = slotOf(word);
    if (m_slots[slot] == None) {
        m_text += word;
        m_starts.push_back(uint32_t(m_text.size()));
        m_slots[slot] = count;
    }
    return m_slots[slot];
}

uint32_t PairModel::Words::find(std::string_view word) const {
    return m_slots.empty() ? None : m_slots[slotOf(word)];
}

void PairModel::Table::set(uint32_t prev, const std::vector<Next> &items) {
    if (prev >= rows.size())
        rows.resize(prev + 1);
    rows[prev] = {uint32_t(next.size()), uint32_t(items.size())};
    next.insert(next.end(), items.begin(), items.end());
}

const PairModel::Next *PairModel::Table::find(uint32_t prev, uint32_t word) const {
    const Next *last = end(prev);
    const Next *it = std::find_if(begin(prev), last, [word](const Next &n) { return n.word == word; });
    return it == last ? nullptr : it;
}

Probs PairModel::probsOf(const Table &table, uint32_t prev) const {
    Probs out;
    for (const Next *n = table.begin(prev); n != table.end(prev); ++n)
        out.emplace(m_words.at(n->word), n->p);
    return out;
}

void PairModel::addNgramLine(const std::string &raw) {
    const std::string line = trimmed(raw);
    const size_t bar = line.find('|');
    if (bar == std::string::npos || bar == 0)
        return;
    const std::vector<std::string> key = split(line.substr(0, bar), ' ');
    const std::vector<std::string> next = split(line.substr(bar + 1), ',');
    if (key.empty() || next.empty())
        return;
    auto &votes = m_votes[key.back()];
    for (size_t i = 0; i < next.size(); ++i)
        votes[next[i]] += i == 0 ? 3 : i == 1 ? 2 : 1;
}

void PairModel::finishNgrams() {
    m_dialogue = {};
    std::vector<Next> items;
    for (const auto &[prev, votes] : m_votes) {
        float total = 0;
        for (const auto &v : votes)
            total += float(v.second);
        if (total <= 0)
            continue;
        items.clear();
        for (const auto &[word, v] : votes)
            items.push_back({m_words.add(word), float(v) / total});
        m_dialogue.set(m_words.add(prev), items);
    }
    m_votes = {};
}

void PairModel::addBooksLine(const std::string &raw) {
    const std::string line = trimmed(raw);
    const size_t bar = line.find('|');
    if (line.empty() || line[0] == '#' || bar == std::string::npos || bar == 0)
        return;
    std::vector<Next> items; // already most likely first
    for (const std::string &item : split(line.substr(bar + 1), ',')) {
        const size_t colon = item.find(':');
        if (colon == std::string::npos || colon == 0)
            continue;
        char *end = nullptr;
        const long p = std::strtol(item.c_str() + colon + 1, &end, 10);
        if (end == item.c_str() + colon + 1 || *end)
            continue;
        const uint32_t word = m_words.add(std::string_view(item).substr(0, colon));
        const float value = float(p) / 10000.f;
        const auto seen = std::find_if(items.begin(), items.end(), [word](const Next &n) { return n.word == word; });
        if (seen == items.end())
            items.push_back({word, value});
        else
            seen->p = value;
    }
    if (!items.empty())
        m_books.set(m_words.add(std::string_view(line).substr(0, bar)), items);
}

void PairModel::clear() {
    m_votes = {};
    m_words = {};
    m_dialogue = {};
    m_books = {};
}

Probs PairModel::nextProb(const std::string &prev) const {
    const uint32_t id = m_words.find(prev);
    if (id == Words::None)
        return {};
    if (!m_books.has(id) || booksWeight <= 0)
        return probsOf(m_dialogue, id);
    if (!m_dialogue.has(id))
        return probsOf(m_books, id);
    Probs mixed = probsOf(m_dialogue, id);
    for (auto &item : mixed)
        item.second *= 1 - booksWeight;
    for (const auto &[w, p] : probsOf(m_books, id))
        mixed[w] += booksWeight * p;
    return mixed;
}

float PairModel::pairProb(const std::string &prev, const std::string &next) const {
    const uint32_t id = m_words.find(prev), word = m_words.find(next);
    if (id == Words::None || word == Words::None)
        return 0;
    const Next *d = m_dialogue.find(id, word);
    const float dp = d ? d->p : 0;
    if (booksWeight <= 0)
        return dp;
    // As SafePop does: a next word the books don't list keeps its
    // dialogue probability as it is.
    const Next *b = m_books.find(id, word);
    if (!b)
        return dp;
    return m_dialogue.has(id) ? (1 - booksWeight) * dp + booksWeight * b->p : b->p;
}

Probs PairModel::blendPairs(const Probs &generic, const std::unordered_map<std::string, int> &personal) const {
    float n = 0;
    for (const auto &c : personal)
        n += float(c.second);
    if (n <= 0)
        return generic;
    const float wP = n / (n + personalK), wG = 1 - wP;
    Probs out;
    out.reserve(generic.size() + personal.size());
    for (const auto &[w, p] : generic)
        out[w] = wG * p;
    for (const auto &[w, c] : personal)
        out[w] += wP * float(c) / n;
    return out;
}

float PairModel::blendOne(float generic, int count, int total) const {
    if (total <= 0)
        return generic;
    const float wP = float(total) / (float(total) + personalK);
    return (1 - wP) * generic + wP * float(count) / float(total);
}

std::vector<std::string> PairModel::nextWordsMixed(const std::string &prev, size_t keep) const {
    return topOf(nextProb(prev), keep);
}

std::vector<std::string> PairModel::nextWordsFromBooks(const std::string &prev, size_t keep) const {
    std::vector<std::string> out;
    const uint32_t id = m_words.find(prev);
    if (id != Words::None)
        for (const Next *n = m_books.begin(id); n != m_books.end(id) && out.size() < keep; ++n)
            out.emplace_back(m_words.at(n->word));
    return out;
}

} // namespace pairmodel
