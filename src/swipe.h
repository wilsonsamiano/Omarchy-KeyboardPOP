#pragma once

#include <QHash>
#include <QPointF>
#include <QStringList>
#include <QVector>

#include "pairmodel.h"

class Dictionary;

// One glide across the letters, in item coordinates.
struct SwipeTrace {
    QVector<QPointF> points;
    QVector<qint64> times;            // milliseconds, one per point
    QHash<QChar, QPointF> centers;    // letter -> key center
    double keyWidth = 60;
    QString previousWord;
    QStringList contextWords;         // predicted next words, best first
    QStringList personalWords;
    // P(word | the word before), 0..1 (Dec 2026, from SafePop: word pairs
    // from dialogue, books and this user's own typing).
    pairmodel::Probs nextProb;
};

// The words a glide most likely spells, best first (the same decoder as
// PressPop's SwipeDecoder.kt); empty when nothing is close.
QStringList matchSwipeShapes(const SwipeTrace &trace, const Dictionary &dictionary, int maxResults = 3);
// Just the best one.
QString matchSwipeShape(const SwipeTrace &trace, const Dictionary &dictionary);

// Path helpers, public for tests.
QVector<QPointF> resamplePath(const QVector<QPointF> &points, int n);
