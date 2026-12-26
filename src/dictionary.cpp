// Ported from PressPop Keyboard's Dictionary.kt and NgramModel.kt
// (MIT, Wilson Samiano). The algorithms and their thresholds are kept as
// they are on Android, so both keyboards suggest and correct alike.
#include "dictionary.h"

#include <QFile>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QRegularExpression>
#include <QTextStream>
#include <algorithm>
#include <climits>
#include <cmath>
#include <string_view>
#include <vector>

namespace {

QStringList readLines(const QString &path) {
    QStringList lines;
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly | QIODevice::Text))
        return lines;
    QTextStream stream(&file);
    while (!stream.atEnd()) {
        const QString line = stream.readLine().trimmed();
        if (!line.isEmpty())
            lines << line;
    }
    return lines;
}

QHash<QString, QString> stringMap(const QJsonObject &object) {
    QHash<QString, QString> map;
    for (auto it = object.begin(); it != object.end(); ++it)
        map.insert(it.key(), it.value().toString());
    return map;
}

QHash<QString, QStringList> listMap(const QJsonObject &object) {
    QHash<QString, QStringList> map;
    for (auto it = object.begin(); it != object.end(); ++it) {
        QStringList words;
        for (const auto &value : it.value().toArray())
            words << value.toString();
        map.insert(it.key(), words);
    }
    return map;
}

bool isAscii(const QString &word) {
    for (QChar c : word)
        if (c.unicode() > 127)
            return false;
    return true;
}

// Key positions on a QWERTY layout, rows offset like the real keyboard.
struct KeyPosition { float x = 0, y = 0; bool known = false; };

KeyPosition keyPosition(QChar c) {
    static const char *rows[] = {"qwertyuiop", "asdfghjkl", "zxcvbnm"};
    static const float offsets[] = {0.f, .25f, .75f};
    for (int r = 0; r < 3; ++r) {
        const char *hit = std::strchr(rows[r], c.toLatin1());
        if (c.unicode() < 128 && c.unicode() != 0 && hit)
            return {float(hit - rows[r]) + offsets[r], float(r), true};
    }
    return {};
}

// 0 for the same key, 0.6 for physically adjacent keys, 1 otherwise.
float substitutionCost(QChar a, QChar b) {
    if (a == b)
        return 0.f;
    const KeyPosition pa = keyPosition(a), pb = keyPosition(b);
    if (!pa.known || !pb.known)
        return 1.f;
    const float dx = pa.x - pb.x, dy = pa.y - pb.y;
    return dx * dx + dy * dy <= 2.f ? .6f : 1.f;
}

// The part before the bar of the phrase model line that starts there.
std::string_view phraseAt(const QByteArray &text, quint32 start) {
    return {text.constData() + start, size_t(text.indexOf('|', start) - start)};
}

} // namespace

Dictionary::Dictionary(const QString &dataDirectory) : m_directory(dataDirectory) {
    for (const QString &code : languages())
        m_lists.insert(code, readLines(m_directory + "/words_" + code + ".txt"));

    QFile tablesFile(m_directory + "/tables.json");
    if (tablesFile.open(QIODevice::ReadOnly)) {
        const QJsonObject tables = QJsonDocument::fromJson(tablesFile.readAll()).object();
        m_contractions = stringMap(tables.value("contractions").toObject());
        m_rankCasing = stringMap(tables.value("rankCasing").toObject());
        m_brandCasing = stringMap(tables.value("brandCasing").toObject());
        m_bigrams = listMap(tables.value("bigrams").toObject());
        m_trigrams = listMap(tables.value("trigrams").toObject());
        for (const auto &groupValue : tables.value("confusables").toArray()) {
            QStringList group;
            for (const auto &w : groupValue.toArray())
                group << w.toString();
            for (const QString &w : group) {
                QSet<QString> others(group.begin(), group.end());
                others.remove(w);
                m_confusables.insert(w, others);
            }
        }
    }

    // "a bit of a|mess,problem,false": the last three or four words, then
    // the likely next words in order.
    QFile ngrams(m_directory + "/ngram_model.txt");
    if (ngrams.open(QIODevice::ReadOnly)) {
        m_ngramText = ngrams.readAll();
        m_ngramLines.reserve(m_ngramText.count('\n') + 1);
        for (qsizetype start = 0; start < m_ngramText.size();) {
            qsizetype end = m_ngramText.indexOf('\n', start);
            if (end < 0)
                end = m_ngramText.size();
            const QByteArrayView line = QByteArrayView(m_ngramText).sliced(start, end - start);
            if (line.indexOf('|') > 0) {
                m_ngramLines << quint32(start);
                m_pairs.addNgramLine(std::string(line.data(), size_t(line.size())));
            }
            start = end + 1;
        }
        std::sort(m_ngramLines.begin(), m_ngramLines.end(), [this](quint32 a, quint32 b) {
            return phraseAt(m_ngramText, a) < phraseAt(m_ngramText, b);
        });
        m_pairs.finishNgrams();
    }

    // Book word pairs (Google Books Ngram Viewer English 2-grams v3,
    // CC BY 3.0; credit in the README). Without the file the dialogue
    // pairs carry on alone.
    QFile books(m_directory + "/books_pairs.txt");
    if (books.open(QIODevice::ReadOnly))
        for (const QByteArray &line : books.readAll().split('\n'))
            m_pairs.addBooksLine(line.toStdString());

    rebuildIndex();
}

void Dictionary::setLanguage(const QString &code) {
    const QString language = m_lists.contains(code) ? code : "en";
    if (language == m_language)
        return;
    m_language = language;
    rebuildIndex();
}

void Dictionary::rebuildIndex() {
    // Brand names join the pool so they can be swiped and completed.
    QStringList pool = m_lists.value(m_language);
    QStringList brands = m_brandCasing.keys();
    std::sort(brands.begin(), brands.end());
    pool += brands;

    m_wordSet.clear();
    m_rank.clear();
    m_poolOriginal.clear();
    m_poolLower.clear();
    for (int i = 0; i < pool.size(); ++i) {
        const QString lower = pool[i].toLower();
        if (!m_rank.contains(lower)) {
            m_rank.insert(lower, i);
            m_poolOriginal << pool[i];
            m_poolLower << lower;
        }
        m_wordSet.insert(lower);
    }
    m_sorted = QStringList(m_wordSet.begin(), m_wordSet.end());

    // Dec 2026 (Wilson glided "swipe" and got "store"): the English list
    // is the web frequency list followed by hand-added everyday words
    // (android, can't, don't, i'm, swipe, they're...) and military ranks.
    // The hand-added words sit at 17,000+ only because they were appended,
    // so glide scoring treated "swipe" and "don't" as rarer than almost
    // anything. For glides they count as mid-frequency words; rank
    // abbreviations keep their tail rank so "ssg" never steals a glide.
    constexpr int HandAddedRank = 1500;
    m_swipeRanks.resize(m_poolLower.size());
    int handAddedFrom = -1;
    for (int i = 0; i < m_poolLower.size(); ++i) {
        m_swipeRanks[i] = i;
        if (handAddedFrom < 0 && i > 0 && m_poolLower[i] == "android" && m_poolLower[i - 1] == "amaze")
            handAddedFrom = i;
        if (handAddedFrom >= 0 && !m_rankCasing.contains(m_poolLower[i]) && !m_brandCasing.contains(m_poolLower[i]))
            m_swipeRanks[i] = std::min(i, HandAddedRank);
    }
    m_swipeRankOf.clear();
    for (int i = 0; i < m_poolLower.size(); ++i)
        m_swipeRankOf.insert(m_poolLower[i], m_swipeRanks[i]);
    std::sort(m_sorted.begin(), m_sorted.end());
}

bool Dictionary::isWord(const QString &word) const {
    return m_wordSet.contains(word.toLower());
}

QStringList Dictionary::exportSkipNames() const {
    QStringList out;
    for (const QString &line : readLines(m_directory + "/export_skip_names.txt")) {
        const QString name = line.trimmed().toLower();
        if (!name.isEmpty() && !name.startsWith('#'))
            out << name;
    }
    return out;
}

int Dictionary::rankOf(const QString &lowerWord) const {
    return m_rank.value(lowerWord, -1);
}

QString Dictionary::specialCasing(const QString &word) const {
    const QString lower = word.toLower();
    if (m_rankCasing.contains(lower))
        return m_rankCasing.value(lower);
    // A brand that is also an ordinary word ("apple") is never forced; only
    // a tap on its suggestion picks the company.
    if (m_brandCasing.contains(lower) && !m_lists.value(m_language).contains(lower))
        return m_brandCasing.value(lower);
    return {};
}

bool Dictionary::isContractionForm(const QString &word) const {
    const QString lower = word.toLower();
    for (const QString &value : m_contractions)
        if (value.toLower() == lower)
            return true;
    return false;
}

QString Dictionary::apostropheTwin(const QString &word) const {
    const QString lower = word.toLower();
    if (lower.contains('\''))
        return {};
    for (const QString &candidate : m_poolOriginal)
        if (candidate.contains('\'') && QString(candidate).remove('\'') == lower)
            return candidate;
    return {};
}

QStringList Dictionary::completions(const QString &prefix, const QStringList &personal,
                                    const QStringList &boost) const {
    if (prefix.size() < 2)
        return {};
    const QString p = prefix.toLower();

    // Personal words keep their own casing ("Angel").
    QSet<QString> personalLower;
    QStringList personalHits;
    for (const QString &word : personal) {
        const QString lower = word.toLower();
        personalLower.insert(lower);
        if (lower.startsWith(p))
            personalHits << word;
    }
    QStringList boosted;
    for (const QString &word : boost) {
        const QString lower = word.toLower();
        if (lower.startsWith(p) && !personalLower.contains(lower) && m_wordSet.contains(lower)
            && !boosted.contains(lower))
            boosted << lower;
    }

    auto it = std::lower_bound(m_sorted.begin(), m_sorted.end(), p);
    QStringList hits;
    for (; it != m_sorted.end() && it->startsWith(p); ++it)
        if (!personalLower.contains(*it) && !boosted.contains(*it))
            hits << *it;
    std::stable_sort(hits.begin(), hits.end(), [this](const QString &a, const QString &b) {
        return m_rank.value(a, INT_MAX) < m_rank.value(b, INT_MAX);
    });
    QStringList apostrophe, common;
    for (const QString &word : hits)
        (word.contains('\'') ? apostrophe : common) << word;

    QStringList result;
    for (const QString &word : personalHits + boosted + apostrophe + common) {
        const QString lower = word.toLower();
        const QString cased = m_rankCasing.value(lower, m_brandCasing.value(lower, word));
        if (!result.contains(cased))
            result << cased;
        if (result.size() == 5)
            break;
    }
    return result;
}

int Dictionary::levenshtein(const QString &a, const QString &b) {
    // Optimal string alignment: an adjacent transposition is one edit, so
    // "teh" is one edit from "the".
    std::vector<std::vector<int>> dp(a.size() + 1, std::vector<int>(b.size() + 1));
    for (int i = 0; i <= a.size(); ++i) dp[i][0] = i;
    for (int j = 0; j <= b.size(); ++j) dp[0][j] = j;
    for (int i = 1; i <= a.size(); ++i)
        for (int j = 1; j <= b.size(); ++j) {
            dp[i][j] = std::min({dp[i - 1][j] + 1, dp[i][j - 1] + 1,
                                 dp[i - 1][j - 1] + (a[i - 1] == b[j - 1] ? 0 : 1)});
            if (i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1])
                dp[i][j] = std::min(dp[i][j], dp[i - 2][j - 2] + 1);
        }
    return dp[a.size()][b.size()];
}

float Dictionary::weightedDistance(const QString &a, const QString &b, float limit, float doubledLetterCost) {
    // Keyboard-aware OSA distance with three rolling rows and an early exit
    // once two consecutive rows are past the limit (a transposition reads
    // two rows back).
    const int n = a.size(), m = b.size();
    std::vector<float> prev2(m + 1), prev(m + 1), cur(m + 1);
    for (int j = 0; j <= m; ++j) prev[j] = float(j);
    float previousMin = 0.f;
    for (int i = 1; i <= n; ++i) {
        cur[0] = float(i);
        float rowMin = cur[0];
        for (int j = 1; j <= m; ++j) {
            // A doubled letter typed once, or a single letter typed twice,
            // is the most common slip there is.
            const float extra = i > 1 && a[i - 1] == a[i - 2] ? doubledLetterCost : 1.f;
            const float missing = j > 1 && b[j - 1] == b[j - 2] ? doubledLetterCost : 1.f;
            float v = std::min({prev[j] + extra, cur[j - 1] + missing,
                                prev[j - 1] + substitutionCost(a[i - 1], b[j - 1])});
            if (i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1])
                v = std::min(v, prev2[j - 2] + .6f);
            cur[j] = v;
            rowMin = std::min(rowMin, v);
        }
        if (rowMin > limit && previousMin > limit)
            return std::numeric_limits<float>::max();
        previousMin = rowMin;
        std::swap(prev2, prev);
        std::swap(prev, cur);
    }
    return prev[m];
}

namespace {
// Measured on the typo list in the tests (Dec 2026), shared with PressPop's
// Dictionary.kt: a missed doubled letter at 0.4 took it from 89% to 95%.
constexpr float DoubledLetterCost = .4f;
constexpr float FrequencyWeight = .5f;
// 1.2: two neighbouring-key slips in a short word ("tgjs" for "this",
// tapped on the Surface, Dec 14, 2026) still count as one clear fix.
constexpr float ConfidentMaxDistance = 1.2f;
constexpr int ConfidentMaxRank = 6000;
constexpr float ConfidentMargin = .2f;
constexpr float ConfidentRareMargin = .1f;
// Everyday words the list lacks: suggested a fix at most, never replaced.
const QSet<QString> &neverAutocorrect() {
    static const QSet<QString> words{
        "wifi", "irl", "thx", "vlog", "pwned", "lol", "lmao", "omg", "btw", "idk",
        "tbh", "imo", "imho", "fyi", "asap", "brb", "ttyl", "lmk", "nvm", "ikr",
        "smh", "rn", "tmrw", "tmr", "bday", "convo", "hmm", "hmmm", "woah", "whoa", "async",
        "npm", "plz", "pls", "gonna", "wanna", "gotta", "kinda", "sorta", "dunno",
        "lemme", "gimme", "yall", "ya", "yep", "nope", "nah", "yay", "ugh", "uhh",
        "haha", "hahaha", "lolol", "xd", "jk", "np", "ty", "tysm", "ok", "okk", "kk",
        "wyd", "hbu", "wbu", "bff", "tmi", "ily", "ngl", "istg", "ofc", "obv", "afaik", "fwiw"};
    return words;
}
} // namespace

std::optional<Dictionary::Ranked> Dictionary::rankCorrection(const QString &word, const QStringList &personal,
                                                             const QStringList &boost) const {
    const QString w = word.toLower();
    if (w.size() < 3 || !isAscii(w) || m_wordSet.contains(w))
        return std::nullopt;
    for (const QString &p : personal)
        if (p.toLower() == w)
            return std::nullopt;

    // Frequency only breaks ties inside one edit-cost step: a two-edit word
    // never beats a one-edit word.
    const float limit = w.size() <= 4 ? 1.2f : 2.f; // 1.2: two neighbouring-key slips ("tgjs")
    const int maxLengthGap = int(limit);
    const float rankScale = std::log(1.f + m_wordSet.size());
    QSet<QString> boostLower;
    for (const QString &b : boost)
        boostLower.insert(b.toLower());

    Ranked best;
    best.score = best.runnerUpScore = std::numeric_limits<float>::max();
    best.runnerUpRank = INT_MAX;
    auto consider = [&](const QString &candidate, int rank, bool isPersonal) {
        const QString lower = candidate.toLower();
        if (std::abs(lower.size() - w.size()) > maxLengthGap)
            return;
        const float distance = weightedDistance(w, lower, limit, DoubledLetterCost);
        if (distance > limit)
            return;
        const float frequencyPenalty = rank < 0 ? FrequencyWeight : FrequencyWeight * std::log(1.f + rank) / rankScale;
        float score = distance + frequencyPenalty - (isPersonal ? .2f : 0.f);
        if (boostLower.contains(lower))
            score -= .35f;
        const int effectiveRank = std::max(rank, 0);
        if (!best.word.isEmpty() && best.word.toLower() == lower) {
            // The same word twice (personal and dictionary) is no rival.
            if (score < best.score) {
                best.score = score;
                best.distance = distance;
                best.word = candidate;
                best.rank = effectiveRank;
            }
            return;
        }
        if (score < best.score) {
            best.runnerUpScore = best.score;
            best.runnerUpRank = best.word.isEmpty() ? INT_MAX : best.rank;
            best.score = score;
            best.distance = distance;
            best.word = candidate;
            best.rank = effectiveRank;
        } else if (score < best.runnerUpScore) {
            best.runnerUpScore = score;
            best.runnerUpRank = effectiveRank;
        }
    };
    for (const QString &p : personal)
        consider(p, -1, true);
    for (int i = 0; i < m_poolLower.size(); ++i)
        consider(m_poolOriginal[i], i, false);
    if (best.word.isEmpty())
        return std::nullopt;
    return best;
}

QString Dictionary::bestCorrection(const QString &word, const QStringList &personal,
                                   const QStringList &boost) const {
    const auto ranked = rankCorrection(word, personal, boost);
    return ranked ? ranked->word : QString();
}

// A word the list lacks but that is a known word plus an ending ("texting",
// "googled", "apps") is probably real, not a typo. A fix that keeps the same
// stem and ending is still a spelling fix of that form ("occured").
bool Dictionary::looksLikeInflection(const QString &w, const QString &fix) const {
    static const QStringList endings{"ing", "ed", "d", "es", "s", "er", "ers", "y", "ly", "ies", "ied"};
    static const QStringList verbEndings{"ing", "ed", "er", "ers"};
    for (const QString &e : endings) {
        if (w.size() - e.size() < 3 || !w.endsWith(e))
            continue;
        const QString stem = w.left(w.size() - e.size());
        const bool known = m_wordSet.contains(stem)
                           || (verbEndings.contains(e) && m_wordSet.contains(stem + 'e'))
                           || ((e == "ies" || e == "ied") && m_wordSet.contains(stem + 'y'));
        if (!known)
            continue;
        const bool sameForm = fix.startsWith(stem.left(stem.size() - 1)) && fix.endsWith(e);
        if (!sameForm)
            return true;
    }
    return false;
}

QString Dictionary::confidentCorrection(const QString &word, const QStringList &personal,
                                        const QStringList &boost) const {
    const QString w = word.toLower();
    if (neverAutocorrect().contains(w))
        return {};
    const auto r = rankCorrection(word, personal, boost);
    if (!r || looksLikeInflection(w, r->word.toLower()))
        return {};
    if (r->rank > ConfidentMaxRank || r->distance > ConfidentMaxDistance)
        return {};
    const float margin = r->runnerUpScore - r->score;
    const bool rivalIsRare = qint64(r->runnerUpRank) > 8LL * r->rank + 5000;
    if (margin < ConfidentMargin && !(rivalIsRare && margin >= ConfidentRareMargin))
        return {};
    return r->word;
}

bool Dictionary::mayAutoReplace(const QString &word, const QString &fix) const {
    const QString w = word.toLower();
    return !neverAutocorrect().contains(w) && !looksLikeInflection(w, fix.toLower());
}

QString Dictionary::contextualAlternative(const QString &word, const QStringList &predicted) const {
    const QString w = word.toLower();
    if (w.size() < 2 || predicted.isEmpty() || !m_wordSet.contains(w))
        return {};
    QStringList top;
    for (const QString &p : predicted) {
        const QString lower = p.toLower();
        if (!top.contains(lower))
            top << lower;
        if (top.size() >= 8)
            break;
    }
    if (top.contains(w))
        return {};
    const int wordRank = m_rank.value(w, INT_MAX);
    const QSet<QString> confusables = m_confusables.value(w);
    for (const QString &candidate : top) {
        if (candidate == w)
            continue;
        // Known mix-ups (their/there) are the point, even for common words.
        if (confusables.contains(candidate))
            return candidate;
        if (!m_wordSet.contains(candidate) || wordRank < 150 || w.size() < 3 || candidate.size() < 3)
            continue;
        if (std::abs(candidate.size() - w.size()) > 1)
            continue;
        const int candidateRank = m_rank.value(candidate, INT_MAX);
        if (candidateRank >= wordRank)
            continue;
        if (weightedDistance(w, candidate, .6f) <= .6f)
            return candidate;
    }
    return {};
}

QString Dictionary::bestSwipeMatch(const QString &traced, const QStringList &personal) const {
    const QString t = traced.toLower();
    if (t.size() < 3)
        return {};
    if (m_wordSet.contains(t))
        return m_poolOriginal.value(m_rank.value(t), t);
    for (const QString &p : personal)
        if (p.toLower() == t)
            return p;

    const QStringList candidates = personal + m_poolOriginal;
    QString best;
    int bestDistance = INT_MAX;
    for (const QString &candidate : candidates) {
        const QString lower = candidate.toLower();
        if (lower.isEmpty() || lower.front() != t.front() || lower.back() != t.back())
            continue;
        const int d = levenshtein(t, lower);
        if (d < bestDistance) {
            bestDistance = d;
            best = candidate;
        }
    }
    if (bestDistance <= 2)
        return best;

    // A trace crosses extra keys on the way, so look for a word that appears
    // in order inside it, starting on the first traced letter; the most
    // compact span wins, then the longest word.
    QString subBest;
    int subBestSpan = INT_MAX;
    for (const QString &candidate : candidates) {
        const QString c = candidate.toLower();
        if (c.size() < 3 || c.front() != t.front())
            continue;
        int ti = 0, first = -1, last = -1;
        bool matched = true;
        for (QChar ch : c) {
            while (ti < t.size() && t[ti] != ch)
                ++ti;
            if (ti >= t.size()) {
                matched = false;
                break;
            }
            if (first < 0)
                first = ti;
            last = ti++;
        }
        if (!matched)
            continue;
        const int span = last - first;
        if (subBest.isEmpty() || span < subBestSpan || (span == subBestSpan && c.size() > subBest.size())) {
            subBest = c;
            subBestSpan = span;
        }
    }
    return subBest;
}

QStringList Dictionary::ngramLookup(const QString &phrase) const {
    const QByteArray key = phrase.toUtf8();
    const std::string_view wanted(key.constData(), size_t(key.size()));
    const auto it = std::lower_bound(m_ngramLines.begin(), m_ngramLines.end(), wanted,
                                     [this](quint32 line, std::string_view value) {
                                         return phraseAt(m_ngramText, line) < value;
                                     });
    if (it == m_ngramLines.end() || phraseAt(m_ngramText, *it) != wanted)
        return {};
    const qsizetype start = *it + key.size() + 1;
    qsizetype end = m_ngramText.indexOf('\n', start);
    if (end < 0)
        end = m_ngramText.size();
    return QString::fromUtf8(QByteArrayView(m_ngramText).sliced(start, end - start)).split(',', Qt::SkipEmptyParts);
}

QStringList Dictionary::ngramNext(const QStringList &words) const {
    if (words.size() >= 4) {
        const QStringList next = ngramLookup(words.mid(words.size() - 4).join(' '));
        if (!next.isEmpty())
            return next;
    }
    if (words.size() >= 3)
        return ngramLookup(words.mid(words.size() - 3).join(' '));
    return {};
}

QStringList Dictionary::trigramNext(const QString &previous2, const QString &previous) const {
    if (previous2.isEmpty())
        return {};
    return m_trigrams.value(previous2 + ' ' + previous);
}
