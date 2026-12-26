#pragma once

#include <optional>

#include <QByteArray>
#include <QHash>
#include <QList>
#include <QSet>
#include <QString>
#include <QStringList>

#include "pairmodel.h"

// The word knowledge behind suggestions, autocorrect, and swipe typing,
// ported from PressPop's Dictionary.kt and NgramModel.kt. Everything is
// on-device: the word lists and phrase tables are compiled into the binary.
class Dictionary {
public:
    // Loads from a directory holding words_<code>.txt, tables.json,
    // ngram_model.txt and books_pairs.txt; the app uses the compiled-in
    // ":/data".
    explicit Dictionary(const QString &dataDirectory = ":/data");

    QString language() const { return m_language; }
    void setLanguage(const QString &code);
    static QStringList languages() { return {"en", "tl", "es"}; }

    bool isWord(const QString &word) const;
    // Mostly names of people and places, kept out of the swipe-data export
    // (export_skip_names.txt), lowercase.
    QStringList exportSkipNames() const;
    int rankOf(const QString &lowerWord) const; // -1 when not a word

    // Up to five words starting with prefix: personal first, then the
    // context's predictions, then apostrophe forms, then by frequency.
    QStringList completions(const QString &prefix, const QStringList &personal = {},
                            const QStringList &boost = {}) const;
    // The closest word for a typo, or empty when it is a word or nothing is close.
    QString bestCorrection(const QString &word, const QStringList &personal = {},
                           const QStringList &boost = {}) const;
    // The fix Space may apply by itself: at most one slip away, a common
    // word, and clearly better than the next candidate. Empty when the
    // keyboard should only suggest (Wilson, Dec 2026: "only confident
    // fixes, one-tap undo").
    QString confidentCorrection(const QString &word, const QStringList &personal = {},
                                const QStringList &boost = {}) const;
    // Whether Space may swap `word` for `fix` by itself: never for the
    // words people type on purpose (ok, lol...) or for a plural, past
    // tense or other ending of the fix.
    bool mayAutoReplace(const QString &word, const QString &fix) const;
    // A valid word the context says is probably another (form/from, their/there).
    QString contextualAlternative(const QString &word, const QStringList &predicted) const;
    // The word a traced letter sequence most likely spells, by letters only.
    QString bestSwipeMatch(const QString &traced, const QStringList &personal = {}) const;
    // "well" -> "we'll": a swipe cannot see the apostrophe.
    QString apostropheTwin(const QString &word) const;

    // Rank abbreviations and brand names, or empty.
    QString specialCasing(const QString &word) const;
    QString contraction(const QString &lowerWord) const { return m_contractions.value(lowerWord); }
    bool isContractionForm(const QString &word) const;

    // Next words for the words before the cursor (n-gram, then the phrase
    // and pair tables).
    QStringList ngramNext(const QStringList &words) const;
    QStringList trigramNext(const QString &previous2, const QString &previous) const;
    QStringList bigramNext(const QString &previous) const { return m_bigrams.value(previous); }
    // Word pairs from the dialogue model and English books (Dec 2026,
    // from SafePop), English only; see pairmodel.h.
    const pairmodel::PairModel &pairs() const { return m_pairs; }

    // Swipe candidates in frequency order, original casing and lowercase.
    const QStringList &swipeWords() const { return m_poolOriginal; }
    const QStringList &swipeWordsLower() const { return m_poolLower; }
    // Rank for swipe scoring, same order: the list position, except that
    // hand-added everyday words (swipe, don't, i'm...) count as ordinary.
    const QVector<int> &swipeRanks() const { return m_swipeRanks; }
    int swipeRankOf(const QString &lowerWord) const { return m_swipeRankOf.value(lowerWord, -1); }

    static int levenshtein(const QString &a, const QString &b);
    // A missed or extra doubled letter ("realy", "untill") costs
    // doubledLetterCost instead of a whole edit.
    static float weightedDistance(const QString &a, const QString &b, float limit,
                                  float doubledLetterCost = 1.f);

private:
    struct Ranked {
        QString word;
        float score = 0, distance = 0, runnerUpScore = 0;
        int rank = 0, runnerUpRank = 0;
    };
    std::optional<Ranked> rankCorrection(const QString &word, const QStringList &personal,
                                         const QStringList &boost) const;
    bool looksLikeInflection(const QString &word, const QString &fix) const;
    void rebuildIndex();

    QString m_directory;
    QString m_language = "en";
    QHash<QString, QStringList> m_lists; // language -> words by frequency
    QHash<QString, QString> m_contractions, m_rankCasing, m_brandCasing;
    QHash<QString, QStringList> m_bigrams, m_trigrams;
    QHash<QString, QSet<QString>> m_confusables;
    pairmodel::PairModel m_pairs;

    // The phrase model stays as its file text, with the start of every line
    // sorted by phrase. As a hash of strings its 131,000 lines took ten times
    // the memory, in a program that is always running.
    QStringList ngramLookup(const QString &phrase) const;
    QByteArray m_ngramText;
    QList<quint32> m_ngramLines;

    // Index of the active list plus brand names.
    QSet<QString> m_wordSet;
    QHash<QString, int> m_rank;
    QStringList m_sorted, m_poolOriginal, m_poolLower;
    QVector<int> m_swipeRanks;
    QHash<QString, int> m_swipeRankOf;
};
