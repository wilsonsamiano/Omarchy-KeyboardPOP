#pragma once

#include <cstdint>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

// Word pairs: how likely each word is right after another, ported from
// SafePop's NgramModel.kt (Dec 2026, Wilson picked "learn my word pairs"
// and "better next-word suggestions"). Plain C++ with no Qt, so the
// simulator and tests can use it with nothing but a compiler.
//
// Two sources, mixed:
// - Dialogue pairs, from the same ngram_model.txt the keyboard already
//   ships: every line votes for its next words under its last word (the
//   first-listed next word 3 votes, the second 2, the rest 1), normalized.
// - Book pairs, from books_pairs.txt: for each dictionary word, the words
//   that most often follow it in English books published since 1980, from
//   the Google Books Ngram Viewer English 2-grams, version 3 (2020),
//   licensed CC BY 3.0 (credit in the README). One line per word:
//   "word|next:p,next:p" with p in ten-thousandths, most likely first.
//
// The user's own pairs (counted by Personal) can be blended in on top:
// with n pairs seen after a word, their share is n / (n + personalK).
namespace pairmodel {

using Probs = std::unordered_map<std::string, float>;

class PairModel {
public:
    // One line of ngram_model.txt: "w1 w2 w3|next1,next2,...".
    void addNgramLine(const std::string &line);
    // Call once after the last ngram line.
    void finishNgrams();
    // One line of books_pairs.txt; lines starting with '#' are skipped.
    void addBooksLine(const std::string &line);
    void clear();

    // How much the book pairs count against the dialogue pairs (0..1).
    float booksWeight = .3f;
    // How fast the user's own pairs take over (see above).
    float personalK = 4.f;

    // P(next | prev) for every known next word; empty when unknown.
    Probs nextProb(const std::string &prev) const;
    // P(next | prev) for one pair, without building the whole map.
    float pairProb(const std::string &prev, const std::string &next) const;
    // General pair probabilities mixed with the user's own counts after
    // the same word.
    Probs blendPairs(const Probs &generic, const std::unordered_map<std::string, int> &personal) const;
    // One pair's mixed probability: generic P(next | prev) with the user's
    // own count of that pair out of total pairs after prev.
    float blendOne(float generic, int count, int total) const;
    // The likeliest next words after prev, dialogue and books mixed.
    std::vector<std::string> nextWordsMixed(const std::string &prev, size_t keep = 8) const;
    // The words that most often follow prev in books.
    std::vector<std::string> nextWordsFromBooks(const std::string &prev, size_t keep = 8) const;

    bool hasDialogue() const { return !m_dialogue.next.empty(); }
    bool hasBooks() const { return !m_books.next.empty(); }

private:
    // Every word is kept once and known by its number. As maps of maps of
    // strings the pairs took 35 MB, in a program that is always running.
    class Words {
    public:
        static constexpr uint32_t None = UINT32_MAX;
        uint32_t add(std::string_view word);
        uint32_t find(std::string_view word) const;
        std::string_view at(uint32_t id) const {
            return std::string_view(m_text).substr(m_starts[id], m_starts[id + 1] - m_starts[id]);
        }

    private:
        size_t slotOf(std::string_view word) const;
        std::string m_text;
        std::vector<uint32_t> m_starts{0};
        std::vector<uint32_t> m_slots; // hash table of word numbers
    };
    struct Next {
        uint32_t word;
        float p;
    };
    // For each word, a run of next words.
    struct Table {
        struct Row {
            uint32_t first = 0, count = 0;
        };
        std::vector<Row> rows; // by word number
        std::vector<Next> next;
        void set(uint32_t prev, const std::vector<Next> &items);
        const Next *begin(uint32_t prev) const { return next.data() + (prev < rows.size() ? rows[prev].first : 0); }
        const Next *end(uint32_t prev) const { return begin(prev) + (prev < rows.size() ? rows[prev].count : 0); }
        const Next *find(uint32_t prev, uint32_t word) const;
        bool has(uint32_t prev) const { return begin(prev) != end(prev); }
    };
    Probs probsOf(const Table &table, uint32_t prev) const;

    std::unordered_map<std::string, std::unordered_map<std::string, int>> m_votes;
    Words m_words;
    Table m_dialogue, m_books; // the book rows are most likely first
};

} // namespace pairmodel
