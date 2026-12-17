// Glide (swipe) typing: the same decoder as PressPop Keyboard's
// SwipeDecoder.kt (MIT, Wilson Samiano).
#include "swipe.h"

#include "dictionary.h"

#include <QMap>
#include <QSet>
#include <algorithm>
#include <cmath>
#include <limits>

namespace {

double distance(QPointF a, QPointF b) {
    return std::hypot(a.x() - b.x(), a.y() - b.y());
}

double pathLength(const QVector<QPointF> &points) {
    double total = 0;
    for (int i = 1; i < points.size(); ++i)
        total += distance(points[i], points[i - 1]);
    return total;
}

} // namespace

QVector<QPointF> resamplePath(const QVector<QPointF> &points, int n) {
    if (points.isEmpty())
        return {};
    const double total = pathLength(points);
    if (points.size() == 1 || total == 0)
        return QVector<QPointF>(n, points.first());
    const double step = total / (n - 1);
    QVector<QPointF> out{points.first()};
    double walked = 0;
    int index = 1;
    while (out.size() < n - 1 && index < points.size()) {
        const double segment = distance(points[index], points[index - 1]);
        if (walked + segment >= step * out.size()) {
            const double ratio = segment == 0 ? 0 : (step * out.size() - walked) / segment;
            out << points[index - 1] + (points[index] - points[index - 1]) * ratio;
        } else {
            walked += segment;
            ++index;
        }
    }
    while (out.size() < n)
        out << points.last();
    return out;
}

// ---- The decoder --------------------------------------------------------
//
// Dec 2026 rewrite (Wilson: "most words I swipe are wrong versus iOS and
// Android"), the same decoder as PressPop's SwipeDecoder.kt, where it is
// benchmarked (SwipeAccuracyTest). The old matcher scored an order-blind
// shape distance, kept only the best few shapes before word frequency
// counted, and dropped anything past a fixed threshold. This one is the
// standard probabilistic approach (SHARK2-style), in key units so it works
// on any screen:
//   cost = letter alignment (each letter, in order, against the closest
//          point of the glide)
//        + coverage (every part of the glide near the word's key path)
//        + point-by-point shape + path length + precise first/last letters
//        + log word frequency - sentence context bonus.
// Lowest cost wins; the next ones are offered in the strip.

namespace {

constexpr int Samples = 48;
constexpr double SigmaAlign = .6;   // letter-to-glide distance
constexpr double SigmaCover = .42;  // glide-to-word-path distance
constexpr double CoverWeight = 10;  // effective points for coverage
constexpr double PropWeight = 2;    // point-by-point shape
constexpr double SigmaProp = .6;
constexpr double SigmaEnd = .4;     // first/last letter vs touch-down/lift
constexpr double SigmaLength = .15; // log ratio of path lengths
constexpr double EndRadius = 1.25;  // how far from the landing key a word may start
constexpr double PersonalRank = 150;
constexpr double MaxLetterError = 1.6;
constexpr double PairWeight = .25;   // word pairs, as in SafePop's SwipeDecoder
constexpr double UnigramNorm = 8.1; // sum of 1/(rank + 30) over the word list

QVector<QPointF> smoothOnce(const QVector<QPointF> &points) {
    if (points.size() < 3)
        return points;
    QVector<QPointF> out{points.first()};
    for (int i = 1; i < points.size() - 1; ++i)
        out << (points[i - 1] + points[i] * 2 + points[i + 1]) / 4;
    out << points.last();
    return out;
}

double d2(QPointF a, QPointF b) {
    const double dx = a.x() - b.x(), dy = a.y() - b.y();
    return dx * dx + dy * dy;
}

double segmentD2(QPointF p, QPointF a, QPointF b) {
    const double dx = b.x() - a.x(), dy = b.y() - a.y();
    const double l = dx * dx + dy * dy;
    const double t = l == 0 ? 0 : std::clamp(((p.x() - a.x()) * dx + (p.y() - a.y()) * dy) / l, 0.0, 1.0);
    return d2(p, QPointF(a.x() + t * dx, a.y() + t * dy));
}

// Key-center path of a word; doubled letters collapse, non-letters skip.
bool wordTemplate(const QString &word, const QHash<QChar, QPointF> &keys, QVector<QPointF> *out) {
    out->clear();
    QChar last;
    for (QChar c : word) {
        if (!c.isLetter() || c == last)
            continue;
        const auto it = keys.find(c);
        if (it == keys.end())
            return false;
        out->push_back(it.value());
        last = c;
    }
    return out->size() >= 2;
}

// Letters matched in order to the glide; first pinned to the touch-down
// point and last to the lift. Sum of squared distances.
double alignCost(const QVector<QPointF> &t, const QVector<QPointF> &g) {
    const int n = g.size();
    const double inf = std::numeric_limits<double>::max();
    QVector<double> prev(n, inf), cur(n);
    prev[0] = d2(t[0], g[0]);
    for (int i = 1; i < t.size(); ++i) {
        double runMin = inf;
        for (int j = 0; j < n; ++j) {
            runMin = std::min(runMin, prev[j]);
            cur[j] = runMin == inf ? inf : runMin + d2(t[i], g[j]);
        }
        std::swap(prev, cur);
    }
    return prev[n - 1];
}

double coverCost(const QVector<QPointF> &g, const QVector<QPointF> &t) {
    double sum = 0;
    for (QPointF p : g) {
        double best = std::numeric_limits<double>::max();
        for (int i = 1; i < t.size(); ++i)
            best = std::min(best, segmentD2(p, t[i - 1], t[i]));
        sum += std::min(best, 4.0);
    }
    return sum / g.size();
}

// Key pitch across and down, from the letter centers themselves.
QPointF keyPitch(const QHash<QChar, QPointF> &centers, double fallback) {
    QMap<int, QVector<double>> rows; // rounded y -> x positions
    for (auto it = centers.begin(); it != centers.end(); ++it)
        rows[qRound(it.value().y())] << it.value().x();
    QVector<double> across;
    for (auto &xs : rows) {
        if (xs.size() < 2)
            continue;
        std::sort(xs.begin(), xs.end());
        across << (xs.last() - xs.first()) / (xs.size() - 1);
    }
    std::sort(across.begin(), across.end());
    const double w = across.isEmpty() ? fallback : across[across.size() / 2];
    const double h = rows.size() >= 2 ? double(rows.lastKey() - rows.firstKey()) / (rows.size() - 1) : fallback;
    return QPointF(w, h);
}

struct Ranked {
    QString word;
    double cost;
};

} // namespace

QStringList matchSwipeShapes(const SwipeTrace &trace, const Dictionary &dictionary, int maxResults) {
    if (trace.points.size() < 2 || trace.centers.size() < 2)
        return {};
    const QPointF pitch = keyPitch(trace.centers, trace.keyWidth);
    const double kw = pitch.x(), kh = pitch.y();
    if (kw <= 0 || kh <= 0)
        return {};
    auto toKeys = [&](QPointF p) { return QPointF(p.x() / kw, p.y() / kh); };
    QHash<QChar, QPointF> keys;
    for (auto it = trace.centers.begin(); it != trace.centers.end(); ++it)
        keys.insert(it.key().toLower(), toKeys(it.value()));
    QVector<QPointF> norm;
    norm.reserve(trace.points.size());
    for (QPointF p : trace.points)
        norm << toKeys(p);
    const QVector<QPointF> glide = smoothOnce(resamplePath(norm, Samples));
    const double glideLength = pathLength(norm);
    const QPointF g0 = glide.first(), gN = glide.last();

    auto near = [&](QPointF p) {
        QSet<QChar> out;
        QChar nearest;
        double best = std::numeric_limits<double>::max();
        for (auto it = keys.begin(); it != keys.end(); ++it) {
            const double d = distance(it.value(), p);
            if (d <= EndRadius)
                out.insert(it.key());
            if (d < best) {
                best = d;
                nearest = it.key();
            }
        }
        if (out.isEmpty())
            out.insert(nearest);
        return out;
    };
    const QSet<QChar> starts = near(g0), ends = near(gN);

    // Sentence context: the backend's predictions in order, then bigrams.
    QHash<QString, int> context;
    for (int i = 0; i < trace.contextWords.size(); ++i)
        if (!context.contains(trace.contextWords[i].toLower()))
            context.insert(trace.contextWords[i].toLower(), i);
    if (!trace.previousWord.isEmpty())
        for (const QString &w : dictionary.bigramNext(trace.previousWord.toLower()))
            if (!context.contains(w.toLower()))
                context.insert(w.toLower(), 5);

    QVector<Ranked> best;
    QSet<QString> seen;
    QVector<QPointF> tmpl;
    auto consider = [&](const QString &display, const QString &lower, double rank) {
        if (seen.contains(lower))
            return;
        seen.insert(lower);
        QString letters;
        for (QChar c : lower)
            if (c.isLetter())
                letters += c;
        if (letters.size() < 2 || !starts.contains(letters.front()) || !ends.contains(letters.back()))
            return;
        if (!wordTemplate(lower, keys, &tmpl))
            return;
        const double tLen = pathLength(tmpl);
        if (tLen > glideLength * 2.2 + 1.5 || tLen < glideLength * .35 - 1.5)
            return;
        const double align = alignCost(tmpl, glide);
        if (std::sqrt(align / tmpl.size()) > MaxLetterError)
            return;
        double cost = align / (2 * SigmaAlign * SigmaAlign)
                      + CoverWeight * coverCost(glide, tmpl) / (2 * SigmaCover * SigmaCover)
                      + (d2(tmpl.first(), g0) + d2(tmpl.last(), gN)) / (2 * SigmaEnd * SigmaEnd);
        const QVector<QPointF> along = resamplePath(tmpl, Samples);
        double ps = 0;
        for (int j = 0; j < Samples; ++j)
            ps += std::min(d2(along[j], glide[j]), 4.0);
        cost += PropWeight * (ps / Samples) / (2 * SigmaProp * SigmaProp);
        const double lr = std::log((tLen + .5) / (glideLength + .5));
        cost += lr * lr / (2 * SigmaLength * SigmaLength);
        cost += std::log(rank + 30);
        // Word pairs, as in the tap check: a bonus on the rank cost, so a
        // word the pair model has never seen keeps exactly its old cost.
        if (!trace.nextProb.empty()) {
            const auto pb = trace.nextProb.find(lower.toStdString());
            if (pb != trace.nextProb.end() && pb->second > 0)
                cost -= std::log(1 + PairWeight * pb->second * (rank + 30) * UnigramNorm);
        }
        const auto ctx = context.constFind(lower);
        if (ctx != context.constEnd())
            cost -= ctx.value() < 3 ? 2.2 : 1.4;
        int i = best.size();
        while (i > 0 && best[i - 1].cost > cost)
            --i;
        if (i >= maxResults)
            return;
        best.insert(i, Ranked{display, cost});
        if (best.size() > maxResults)
            best.removeLast();
    };

    // Personal words first so their stored casing wins; a learned word that
    // is also a common dictionary word keeps its rank.
    for (const QString &w : trace.personalWords) {
        const QString lower = w.toLower();
        const int rank = dictionary.swipeRankOf(lower);
        consider(w, lower, rank >= 0 ? std::min<double>(rank, PersonalRank) : PersonalRank);
    }
    const QStringList &words = dictionary.swipeWords();
    const QStringList &lower = dictionary.swipeWordsLower();
    const QVector<int> &ranks = dictionary.swipeRanks();
    for (int i = 0; i < lower.size(); ++i) {
        const QString &w = lower[i];
        if (w.size() < 2 || !starts.contains(w.front()))
            continue;
        consider(words[i], w, ranks.value(i, i));
    }
    QStringList out;
    for (const Ranked &r : best)
        out << r.word;
    return out;
}

QString matchSwipeShape(const SwipeTrace &trace, const Dictionary &dictionary) {
    return matchSwipeShapes(trace, dictionary, 1).value(0);
}
