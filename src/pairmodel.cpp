#include "pairmodel.h"

#include <algorithm>
#include <cstdlib>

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
    m_dialogue.clear();
    m_dialogue.reserve(m_votes.size());
    for (const auto &[prev, votes] : m_votes) {
        float total = 0;
        for (const auto &v : votes)
            total += float(v.second);
        if (total <= 0)
            continue;
        Probs probs;
        probs.reserve(votes.size());
        for (const auto &[word, v] : votes)
            probs[word] = float(v) / total;
        m_dialogue.emplace(prev, std::move(probs));
    }
    m_votes.clear();
}

void PairModel::addBooksLine(const std::string &raw) {
    const std::string line = trimmed(raw);
    const size_t bar = line.find('|');
    if (line.empty() || line[0] == '#' || bar == std::string::npos || bar == 0)
        return;
    Probs probs;
    std::vector<std::string> order;
    for (const std::string &item : split(line.substr(bar + 1), ',')) {
        const size_t colon = item.find(':');
        if (colon == std::string::npos || colon == 0)
            continue;
        char *end = nullptr;
        const long p = std::strtol(item.c_str() + colon + 1, &end, 10);
        if (end == item.c_str() + colon + 1 || *end)
            continue;
        const std::string word = item.substr(0, colon);
        if (!probs.count(word))
            order.push_back(word);
        probs[word] = float(p) / 10000.f;
    }
    if (probs.empty())
        return;
    const std::string prev = line.substr(0, bar);
    m_books[prev] = std::move(probs);
    m_booksTop[prev] = std::move(order); // already most likely first
}

void PairModel::clear() {
    m_votes.clear();
    m_dialogue.clear();
    m_books.clear();
    m_booksTop.clear();
}

Probs PairModel::nextProb(const std::string &prev) const {
    const auto d = m_dialogue.find(prev);
    const auto b = m_books.find(prev);
    if (b == m_books.end() || booksWeight <= 0)
        return d == m_dialogue.end() ? Probs() : d->second;
    if (d == m_dialogue.end())
        return b->second;
    Probs mixed;
    mixed.reserve(d->second.size() + b->second.size());
    for (const auto &[w, p] : d->second)
        mixed[w] = (1 - booksWeight) * p;
    for (const auto &[w, p] : b->second)
        mixed[w] += booksWeight * p;
    return mixed;
}

float PairModel::pairProb(const std::string &prev, const std::string &next) const {
    const auto d = m_dialogue.find(prev);
    float dp = 0;
    if (d != m_dialogue.end()) {
        const auto it = d->second.find(next);
        if (it != d->second.end())
            dp = it->second;
    }
    if (booksWeight <= 0)
        return dp;
    const auto b = m_books.find(prev);
    if (b == m_books.end())
        return dp;
    // As SafePop does: a next word the books don't list keeps its
    // dialogue probability as it is.
    const auto it = b->second.find(next);
    if (it == b->second.end())
        return dp;
    return d == m_dialogue.end() ? it->second : (1 - booksWeight) * dp + booksWeight * it->second;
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
    const auto it = m_booksTop.find(prev);
    if (it == m_booksTop.end())
        return {};
    return std::vector<std::string>(it->second.begin(), it->second.begin() + long(std::min(keep, it->second.size())));
}

} // namespace pairmodel
