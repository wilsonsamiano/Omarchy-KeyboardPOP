#include <QDir>
#include <QFile>
#include <QTemporaryDir>
#include <QQuickWindow>
#include <QtTest>

#include "backend.h"
#include "dictionary.h"
#include "focuswatcher.h"
#include "keyboardview.h"
#include "pairmodel.h"
#include "typinglog.h"
#include "personal.h"
#include "swipe.h"
#include "tapfilter.h"
#include "tapgate.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QRegularExpression>
#include <random>
#include <unordered_set>
#include "textsink.h"
#include "theme.h"
#include "translator.h"

// A text field with the cursor at the end.
class FakeField : public TextSink {
public:
    QString text;
    bool known = true;
    bool secret = false;
    // What the app reports when it is a beat behind, if it is.
    std::optional<QString> stale;
    int returns = 0; // Enter presses, which a held Delete may erase again

    void commitText(const QString &t) override { text += t; }
    void deleteBefore(int n) override { text.chop(std::min<qsizetype>(n, text.size())); }
    void sendKey(Key key, bool control) override {
        if (key == Key::Return) {
            text += '\n';
            ++returns;
        }
        else if (key == Key::BackSpace && !control)
            text.chop(1);
    }
    std::optional<QString> textBeforeCursor() const override {
        if (stale)
            return stale;
        return known ? std::optional<QString>(text) : std::nullopt;
    }
    bool isPassword() const override { return secret; }
    bool noAutocorrect = false;
    bool wantsAutocorrection() const override { return !secret && !noAutocorrect; }
    QStringList combos;
    void sendCombo(const QString &key, int modifiers) override {
        combos << QString("%1+%2").arg(modifiers).arg(key);
    }
};

class KeyboardpopTests : public QObject {
    Q_OBJECT

    // The dictionary takes a moment to load, so tests share one.
    Dictionary *dictionary = nullptr;
    QTemporaryDir home;
    qint64 time = 100000;

    struct Keyboard {
        FakeField field;
        Personal personal;
        Backend backend;
        Keyboard(Dictionary &d, const QString &path, qint64 *time) : personal(d, path), backend(d, personal) {
            backend.setClock([time] { return *time; });
            backend.setSink(&field);
            backend.reset();
        }
        void type(const QString &letters) {
            for (QChar c : letters) {
                if (c == ' ')
                    backend.space();
                else
                    backend.typeCharacter(QString(c));
            }
        }
    };
    std::unique_ptr<Keyboard> keyboard() {
        time += 10000; // far from any earlier tap, so nothing counts as a double tap
        return std::make_unique<Keyboard>(*dictionary, home.filePath(QString("personal-%1.json").arg(time)), &time);
    }

private slots:
    void initTestCase() {
        dictionary = new Dictionary(DATA_DIR);
        QVERIFY(dictionary->isWord("the"));
    }
    void cleanupTestCase() { delete dictionary; }

    // ---- Dictionary ----

    void dictionaryKnowsWords() {
        QVERIFY(dictionary->isWord("Hello"));
        QVERIFY(!dictionary->isWord("helllo"));
        QCOMPARE(dictionary->rankOf("the"), 0);
    }

    void correctsTyposByKeyboardDistance() {
        QCOMPARE(dictionary->bestCorrection("teh"), QString("the"));
        QCOMPARE(dictionary->bestCorrection("keybaord"), QString("keyboard"));
        QCOMPARE(dictionary->bestCorrection("helo"), QString("hello")); // a doubled letter typed once
        QCOMPARE(dictionary->bestCorrection("realy"), QString("really"));
        QCOMPARE(dictionary->bestCorrection("sory"), QString("sorry"));
        QCOMPARE(dictionary->bestCorrection("finaly"), QString("finally"));
        QVERIFY(dictionary->bestCorrection("the").isEmpty());
        QVERIFY(dictionary->bestCorrection("café").isEmpty()); // accented words are left alone
        QCOMPARE(Dictionary::levenshtein("teh", "the"), 1);
    }

    void onlyClearFixesAreConfident() {
        for (const auto &[typo, want] : std::vector<std::pair<QString, QString>>{
                 {"teh", "the"}, {"adn", "and"}, {"jsut", "just"}, {"realy", "really"},
                 {"occured", "occurred"}, {"becuase", "because"}, {"recieve", "receive"},
                 {"tgis", "this"}, {"tgjs", "this"}}) // Wilson's taps on the Surface
            QCOMPARE(dictionary->confidentCorrection(typo), want);
        QVERIFY(dictionary->confidentCorrection("waht").isEmpty()); // what or want
        QVERIFY(dictionary->confidentCorrection("hwo").isEmpty());  // who or how
        for (const QString &w : {"texting", "googled", "emailing", "zoomed", "lol", "wifi", "whoa", "thx", "wyd", "bff"})
            QVERIFY2(dictionary->confidentCorrection(w).isEmpty(), qPrintable(w));
        QVERIFY(dictionary->confidentCorrection("the").isEmpty());
        QVERIFY(dictionary->confidentCorrection("guinard", {"Guinard"}).isEmpty());
    }

    void completesByFrequencyAndContext() {
        // Apostrophe forms come before plain words, as on Android.
        QCOMPARE(dictionary->completions("th").first(), QString("that's"));
        QCOMPARE(dictionary->completions("th", {}, {"the"}).first(), QString("the")); // unless context says otherwise
        QCOMPARE(dictionary->completions("th", {"Thalia"}).first(), QString("Thalia"));
        QVERIFY(dictionary->completions("t").isEmpty());
        QCOMPARE(dictionary->completions("sg").first(), QString("SGT"));
    }

    void predictsNextWords() {
        QVERIFY(dictionary->bigramNext("thank").contains("you"));
        QVERIFY(!dictionary->ngramNext({"a", "bit", "of", "a"}).isEmpty());
        QVERIFY(dictionary->ngramNext({"zq", "zq", "zq", "zq"}).isEmpty());
        QVERIFY(dictionary->ngramNext({}).isEmpty());
    }

    void findsEveryLineOfThePhraseModel() {
        QFile file(QString(DATA_DIR) + "/ngram_model.txt");
        QVERIFY(file.open(QIODevice::ReadOnly));
        int lines = 0;
        while (!file.atEnd()) {
            const QStringList parts = QString::fromUtf8(file.readLine()).trimmed().split('|');
            if (parts.size() != 2 || parts.at(1).isEmpty())
                continue;
            const QStringList phrase = parts.at(0).split(' ');
            if (phrase.size() < 3 || phrase.size() > 4)
                continue;
            if (dictionary->ngramNext(phrase) != parts.at(1).split(',', Qt::SkipEmptyParts))
                QFAIL(qPrintable("wrong next words for: " + parts.at(0)));
            ++lines;
        }
        QVERIFY(lines > 100000);
    }

    void suggestsKnownMixUps() {
        QCOMPARE(dictionary->contextualAlternative("there", {"their", "own"}), QString("their"));
        QVERIFY(dictionary->contextualAlternative("their", {"their", "own"}).isEmpty());
    }

    void matchesTracedLetters() {
        QCOMPARE(dictionary->bestSwipeMatch("hello"), QString("hello"));
        QCOMPARE(dictionary->bestSwipeMatch("hrello"), QString("hello"));
        QCOMPARE(dictionary->apostropheTwin("well"), QString("we'll"));
    }

    void switchesLanguage() {
        dictionary->setLanguage("tl");
        QVERIFY(dictionary->isWord("ako"));
        QVERIFY(!dictionary->isWord("the"));
        dictionary->setLanguage("en");
        QVERIFY(dictionary->isWord("the"));
    }

    // ---- Swipe ----

    // ---- Control row ----

    // A latched modifier turns the next key into a shortcut, then lets go.
    void latchedModifiersSendShortcuts() {
        auto kb = keyboard();
        kb->type("hi");
        kb->backend.toggleModifier(TextSink::ControlModifier);
        QCOMPARE(kb->backend.modifiers(), int(TextSink::ControlModifier));
        kb->backend.typeCharacter("C"); // Shift doesn't come along
        QCOMPARE(kb->field.combos, QStringList{"4+c"});
        QCOMPARE(kb->field.text, QString("hi"));
        QCOMPARE(kb->backend.modifiers(), 0);
        kb->backend.typeCharacter("x"); // plain typing again
        QCOMPARE(kb->field.text, QString("hix"));

        kb->backend.toggleModifier(TextSink::SuperModifier);
        kb->backend.space();
        kb->backend.toggleModifier(TextSink::AltModifier);
        kb->backend.toggleModifier(TextSink::AltModifier); // tapped twice: off
        kb->backend.enter();
        QCOMPARE(kb->field.combos, (QStringList{"4+c", "64+space"}));
        QVERIFY(kb->field.text.endsWith('\n'));
    }

    void controlKeysSendNonTextKeys() {
        auto kb = keyboard();
        kb->backend.controlKey("Escape");
        kb->backend.toggleModifier(TextSink::ControlModifier);
        kb->backend.controlKey("Left");
        QCOMPARE(kb->field.combos, (QStringList{"0+Escape", "4+Left"}));
        QCOMPARE(kb->backend.modifiers(), 0);
    }

    void everyPageHasTheControlRow() {
        KeyboardView view;
        view.setSize(QSizeF(1200, 300));
        for (auto mode : {KeyboardView::Mode::Letters, KeyboardView::Mode::Numbers, KeyboardView::Mode::Symbols,
                          KeyboardView::Mode::Emoji, KeyboardView::Mode::Numpad}) {
            view.setMode(mode);
            QStringList outputs;
            for (const auto &placed : view.keys())
                if (placed.key.action == KeyboardView::Action::Control)
                    outputs << placed.key.output;
            QCOMPARE(outputs, (QStringList{"Escape", "Tab", "Left", "Up", "Down", "Right"}));
            // It sits above the typing rows.
            QCOMPARE(view.keys().first().key.output, QString("Escape"));
        }
    }

    // Holding an arrow repeats it, and letting go adds no extra press.
    void heldArrowRepeats() {
        auto kb = keyboard();
        QQuickWindow window;
        window.resize(1200, 300);
        auto *view = new KeyboardView;
        view->setParentItem(window.contentItem());
        view->setSize(QSizeF(1200, 300));
        view->setBackend(&kb->backend);
        window.show();
        QVERIFY(QTest::qWaitForWindowExposed(&window));
        QPointF leftAt;
        for (const auto &placed : view->keys())
            if (placed.key.action == KeyboardView::Action::Control && placed.key.output == "Left")
                leftAt = placed.rect.center();
        QPointingDevice *device = QTest::createTouchDevice();

        QTest::touchEvent(&window, device).press(0, leftAt.toPoint());
        QTest::touchEvent(&window, device).release(0, leftAt.toPoint());
        QCOMPARE(kb->field.combos, QStringList{"0+Left"}); // a tap is one press

        QTest::touchEvent(&window, device).press(0, leftAt.toPoint());
        QTest::qWait(700);
        QTest::touchEvent(&window, device).release(0, leftAt.toPoint());
        const int presses = kb->field.combos.size() - 1;
        QVERIFY2(presses >= 3, qPrintable(QString::number(presses)));
        QVERIFY(kb->field.combos.count("0+Left") == kb->field.combos.size());
    }

    // A real glide on the view is decoded, and logged only when the log
    // file exists.
    void glideOnTheViewTypesAndLogs() {
        auto kb = keyboard();
        QQuickWindow window;
        window.resize(1200, 300);
        auto *view = new KeyboardView;
        view->setParentItem(window.contentItem());
        view->setSize(QSizeF(1200, 300));
        view->setBackend(&kb->backend);
        window.show();
        QVERIFY(QTest::qWaitForWindowExposed(&window));
        QHash<QChar, QPointF> at;
        for (const auto &placed : view->keys())
            if (placed.key.output.size() == 1 && placed.key.output[0].isLetter())
                at.insert(placed.key.output[0].toLower(), placed.rect.center());
        QPointingDevice *device = QTest::createTouchDevice();
        auto glide = [&](const QString &word) {
            QTest::touchEvent(&window, device).press(0, at.value(word[0]).toPoint());
            for (int i = 1; i < word.size(); ++i)
                for (int s = 1; s <= 8; ++s) {
                    const QPointF a = at.value(word[i - 1]), b = at.value(word[i]);
                    QTest::qWait(4);
                    QTest::touchEvent(&window, device).move(0, (a + (b - a) * (s / 8.0)).toPoint());
                }
            QTest::touchEvent(&window, device).release(0, at.value(word.back()).toPoint());
        };
        const QByteArray oldState = qgetenv("XDG_STATE_HOME");
        qputenv("XDG_STATE_HOME", home.path().toUtf8());
        const QString log = home.filePath("keyboardpop/swipes.jsonl");
        glide("swipe"); // no log file yet: nothing written
        QVERIFY(!QFile::exists(log));
        QVERIFY(QDir().mkpath(home.filePath("keyboardpop")));
        QFile(log).open(QIODevice::WriteOnly);
        glide("works");
        if (oldState.isEmpty())
            qunsetenv("XDG_STATE_HOME");
        else
            qputenv("XDG_STATE_HOME", oldState);
        QCOMPARE(kb->field.text.toLower(), QString("swipe works "));
        QFile file(log);
        QVERIFY(file.open(QIODevice::ReadOnly));
        const QList<QByteArray> lines = file.readAll().trimmed().split('\n');
        QCOMPARE(lines.size(), 1);
        const QJsonObject line = QJsonDocument::fromJson(lines[0]).object();
        QCOMPARE(line.value("picked").toArray().first().toString(), QString("works"));
        QVERIFY(line.value("points").toArray().size() > 10);
        QCOMPARE(line.value("centers").toObject().size(), 26);
    }

    // Wilson, Dec 14, 2026: glides starting on "t" typed "5". A glide that
    // starts straight down (like the pull-down flick) is still a glide,
    // and a short pull still types the corner symbol.
    void glideStartingDownIsNotAFlick() {
        auto kb = keyboard();
        QQuickWindow window;
        window.resize(1200, 300);
        auto *view = new KeyboardView;
        view->setParentItem(window.contentItem());
        view->setSize(QSizeF(1200, 300));
        view->setBackend(&kb->backend);
        window.show();
        QVERIFY(QTest::qWaitForWindowExposed(&window));
        QHash<QChar, QPointF> at;
        for (const auto &placed : view->keys())
            if (placed.key.output.size() == 1 && placed.key.output[0].isLetter())
                at.insert(placed.key.output[0].toLower(), placed.rect.center());
        QPointingDevice *device = QTest::createTouchDevice();
        auto moveTo = [&](QPointF from, QPointF to, int steps) {
            for (int s = 1; s <= steps; ++s) {
                QTest::qWait(4);
                QTest::touchEvent(&window, device).move(0, (from + (to - from) * (double(s) / steps)).toPoint());
            }
        };
        // Straight down out of "t" first, the way a fast t -> h glide starts.
        const QPointF t = at.value('t'), below(t.x(), at.value('g').y());
        QTest::touchEvent(&window, device).press(0, t.toPoint());
        moveTo(t, below, 4);
        moveTo(below, at.value('h'), 4);
        moveTo(at.value('h'), at.value('i'), 8);
        moveTo(at.value('i'), at.value('s'), 8);
        QTest::touchEvent(&window, device).release(0, at.value('s').toPoint());
        QCOMPARE(kb->field.text.toLower(), QString("this "));

        // A short quick pull on "t" is still the "5" flick.
        kb->field.text.clear();
        QTest::touchEvent(&window, device).press(0, t.toPoint());
        moveTo(t, t + QPointF(0, 36), 3);
        QTest::touchEvent(&window, device).release(0, (t + QPointF(0, 36)).toPoint());
        QCOMPARE(kb->field.text, QString("5"));
    }

    // ---- Multitouch ----

    // A second finger taps its own key while the first holds Delete.
    void secondFingerTapsWhileDeleteRepeats() {
        auto kb = keyboard();
        kb->field.text = "hello world, this is long";
        QQuickWindow window;
        window.resize(1200, 300);
        auto *view = new KeyboardView;
        view->setParentItem(window.contentItem());
        view->setSize(QSizeF(1200, 300));
        view->setBackend(&kb->backend);
        window.show();
        QVERIFY(QTest::qWaitForWindowExposed(&window));

        QPointF deleteAt, enterAt;
        for (const auto &placed : view->keys()) {
            if (placed.key.action == KeyboardView::Action::Delete)
                deleteAt = placed.rect.center();
            if (placed.key.action == KeyboardView::Action::Enter)
                enterAt = placed.rect.center();
        }
        QVERIFY(!deleteAt.isNull() && !enterAt.isNull());

        QPointingDevice *device = QTest::createTouchDevice();
        QTest::touchEvent(&window, device).press(0, deleteAt.toPoint());
        QTest::qWait(700); // Delete starts repeating
        const QString afterRepeat = kb->field.text;
        QVERIFY(afterRepeat.size() < 25);
        QTest::touchEvent(&window, device).stationary(0).press(1, enterAt.toPoint());
        QTest::touchEvent(&window, device).stationary(0).release(1, enterAt.toPoint());
        // Counted, not looked for in the text: Delete is still held, and its
        // next repeat may already have erased the new line again.
        QCOMPARE(kb->field.returns, 1);
        QTest::touchEvent(&window, device).release(0, deleteAt.toPoint());
    }

    void matchesGlideShapes() {
        KeyboardView view;
        view.setSize(QSizeF(1200, 300));
        SwipeTrace trace;
        for (const auto &placed : view.keys())
            if (placed.key.output.size() == 1 && placed.key.output[0].isLetter()) {
                trace.centers.insert(placed.key.output[0], placed.rect.center());
                trace.keyWidth = std::min(placed.rect.width(), placed.rect.height());
            }
        auto glide = [&](const QString &word) {
            trace.points.clear();
            trace.times.clear();
            qint64 t = 0;
            for (int i = 1; i < word.size(); ++i) {
                const QPointF a = trace.centers.value(word[i - 1]), b = trace.centers.value(word[i]);
                for (int s = 0; s < 10; ++s) {
                    trace.points << a + (b - a) * (s / 10.0);
                    trace.times << (t += 8);
                }
            }
            trace.points << trace.centers.value(word.back());
            trace.times << (t += 8);
            return matchSwipeShape(trace, *dictionary);
        };
        QCOMPARE(glide("hello"), QString("hello"));
        QCOMPARE(glide("keyboard"), QString("keyboard"));
        QCOMPARE(glide("world"), QString("world"));
        QCOMPARE(glide("people"), QString("people"));
        // Wilson, Dec 14, 2026, Surface Go 2: "works" came out "wishes".
        QCOMPARE(glide("works"), QString("works"));
        QCOMPARE(glide("the"), QString("the"));
        // And "swipe" came out "store".
        QCOMPARE(glide("swipe"), QString("swipe"));
    }

    // Simulated human glides (the same model as PressPop's
    // SwipeAccuracyTest): each key aimed at with some scatter, the whole
    // glide landing a little low, corners cut, touch events every 8-32% of
    // a key. Run on this keyboard's own layout, phone and tablet shaped.
    // Measured Dec 14, 2026 on the 300 most common words at 0.3-key
    // scatter: old matcher 84% (phone) / 79% (tablet), new 95% / 96%.
    double glideAccuracy(QSizeF size, double sigma, int count, const QStringList &only = {}) {
        KeyboardView view;
        view.setSize(size);
        SwipeTrace trace;
        for (const auto &placed : view.keys())
            if (placed.key.output.size() == 1 && placed.key.output[0].isLetter()) {
                trace.centers.insert(placed.key.output[0].toLower(), placed.rect.center());
                trace.keyWidth = std::min(placed.rect.width(), placed.rect.height());
            }
        const QPointF q = trace.centers.value('q'), p = trace.centers.value('p'), a = trace.centers.value('a');
        const double w = (p.x() - q.x()) / 9, h = a.y() - q.y();
        std::mt19937 rng(42);
        std::normal_distribution<double> gauss;
        std::uniform_real_distribution<double> uni;
        int ok = 0, tested = 0;
        QStringList todo;
        for (int r = 0; r < count && !only.isEmpty(); ++r)
            todo += only;
        for (const QString &word : only.isEmpty() ? dictionary->swipeWordsLower() : todo) {
            if (only.isEmpty() && tested >= count)
                break;
            QString letters;
            for (QChar c : word)
                if (c >= 'a' && c <= 'z' && (letters.isEmpty() || letters.back() != c))
                    letters += c;
            if (word.size() < 2 || letters.size() != word.size() - word.count(QRegularExpression("(.)(?=\\1)")))
                continue;
            if (letters.size() < 2)
                continue;
            ++tested;
            const double bx = gauss(rng) * .08 * w, by = (.10 + gauss(rng) * .08) * h;
            QVector<QPointF> aim;
            for (int i = 0; i < letters.size(); ++i) {
                const double e = (i == 0 || i == letters.size() - 1) ? .75 : 1.0;
                const QPointF c = trace.centers.value(letters[i]);
                aim << QPointF(c.x() + bx + gauss(rng) * sigma * e * w, c.y() + by + gauss(rng) * sigma * e * h * .8);
            }
            // Smooth curve through the aimed points, then cut corners.
            QVector<QPointF> dense;
            for (int i = 0; i + 1 < aim.size(); ++i) {
                const QPointF p0 = aim[std::max(0, i - 1)], p1 = aim[i], p2 = aim[i + 1],
                              p3 = aim[std::min<int>(aim.size() - 1, i + 2)];
                for (int s = 0; s < 20; ++s) {
                    const double t = s / 20.0, t2 = t * t, t3 = t2 * t;
                    dense << .5 * (2 * p1 + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t2
                                   + (3 * p1 - p0 - 3 * p2 + p3) * t3);
                }
            }
            dense << aim.last();
            double len = 0;
            for (int i = 1; i < dense.size(); ++i)
                len += QLineF(dense[i - 1], dense[i]).length();
            const QVector<QPointF> even = resamplePath(dense, std::max(10, int(len / (w / 20))));
            const int win = std::max(1, int((uni(rng) * .5 + .2) * 10));
            trace.points.clear();
            trace.times.clear();
            double walked = 0, next = (.2 + uni(rng) * .6) * w;
            qint64 time = 0;
            for (int i = 0; i < even.size(); ++i) {
                QPointF pt = even[i];
                if (i > 0 && i < even.size() - 1) {
                    QPointF sum;
                    const int lo = std::max(0, i - win), hi = std::min<int>(even.size() - 1, i + win);
                    for (int k = lo; k <= hi; ++k)
                        sum += even[k];
                    pt = sum / (hi - lo + 1);
                }
                if (i > 0)
                    walked += QLineF(even[i - 1], even[i]).length();
                if (i == 0 || walked >= next || i == even.size() - 1) {
                    trace.points << pt;
                    trace.times << (time += 8);
                    walked = 0;
                    next = (.2 + uni(rng) * .6) * w;
                }
            }
            if (matchSwipeShape(trace, *dictionary) == word)
                ++ok;
        }
        return 100.0 * ok / tested;
    }

    void glidesLandOnPhoneAndTablet() {
        const double phone = glideAccuracy(QSizeF(400, 220), .3, 300);
        const double tablet = glideAccuracy(QSizeF(1200, 300), .3, 300);
        qInfo("glide accuracy: phone %.1f%%, tablet %.1f%%", phone, tablet);
        QVERIFY2(phone >= 88, qPrintable(QString::number(phone)));
        QVERIFY2(tablet >= 88, qPrintable(QString::number(tablet)));
        // Wilson's real misses, glided sloppily 50 times each.
        for (const QString &word : {QString("swipe"), QString("works")}) {
            const double hit = glideAccuracy(QSizeF(1200, 300), .3, 50, {word});
            qInfo("%s: %.0f%%", qPrintable(word), hit);
            QVERIFY2(hit >= 80, qPrintable(word + " " + QString::number(hit)));
        }
    }

    // The micro size (Dec 2026): a much smaller floating card, mainly
    // for gliding. The keys are smaller, so glides are measured there too.
    void glidesLandAtMicroSize() {
        const double micro = glideAccuracy(QSizeF(420, 130), .3, 300);
        qInfo("glide accuracy: micro %.1f%%", micro);
        QVERIFY2(micro >= 85, qPrintable(QString::number(micro)));
    }

    void resamplesEvenly() {
        const auto points = resamplePath({QPointF(0, 0), QPointF(100, 0)}, 5);
        QCOMPARE(points.size(), 5);
        QCOMPARE(points[2], QPointF(50, 0));
    }

    // ---- Personal dictionary ----

    void learnsWordsTypedOften() {
        Personal personal(*dictionary, home.filePath("learn.json"));
        for (int i = 0; i < Personal::LearnAt - 1; ++i)
            QVERIFY(!personal.noteTyped("omarchy"));
        QVERIFY(!personal.isPersonal("omarchy"));
        QVERIFY(personal.noteTyped("omarchy"));
        QVERIFY(personal.isPersonal("omarchy"));
        QVERIFY(!personal.noteTyped("the")); // dictionary words aren't counted
    }

    void keptCorrectionsCountMore() {
        Personal personal(*dictionary, home.filePath("kept.json"));
        for (int i = 0; i < 7; ++i)
            personal.noteKept("hyprland");
        QVERIFY(!personal.isPersonal("hyprland"));
        personal.noteKept("hyprland");
        QVERIFY(personal.isPersonal("hyprland"));
    }

    void savesAndImportsAndroidBackups() {
        const QString path = home.filePath("saved.json");
        {
            Personal personal(*dictionary, path);
            personal.addManual("Samiano");
            personal.notePair("good", "morning");
        }
        Personal reloaded(*dictionary, path);
        QVERIFY(reloaded.isPersonal("samiano"));
        QCOMPARE(reloaded.learnedNextWords("good"), QStringList{"morning"});

        Personal imported(*dictionary, home.filePath("imported.json"));
        const int added = imported.importJson(R"({"format":"safepop-backup","version":1,"manual":["Eala"],
            "counts":["lumpia:80","typo:2"],"caps":[],"bigrams":["see:you:3"]})");
        QCOMPARE(added, 2);
        QVERIFY(imported.isPersonal("lumpia"));
        QVERIFY(!imported.isPersonal("typo"));
        QCOMPARE(imported.learnedNextWords("see"), QStringList{"you"});
    }

    // ---- Typing ----

    void capitalizesSentenceStarts() {
        auto k = keyboard();
        QVERIFY(k->backend.shiftOn());
        k->type("H");
        QVERIFY(!k->backend.shiftOn());
        k->type("i. ");
        QVERIFY(k->backend.shiftOn());
    }

    void lateFieldTextKeepsSecondLetterLowercase() {
        auto k = keyboard();
        k->type("H");
        // The app reports the field as it was before "H" landed.
        k->field.stale = QString();
        k->backend.contextChanged();
        QVERIFY(!k->backend.shiftOn());
        k->field.stale.reset();
        k->type("ello. ");
        QCOMPARE(k->field.text, QString("Hello. "));
        QVERIFY(k->backend.shiftOn());
    }

    void fixesPronounAndContractions() {
        auto k = keyboard();
        k->backend.toggleShift(); // off: type lowercase on purpose
        k->type("i think im sure ");
        QCOMPARE(k->field.text, QString("I think I'm sure "));
        k->field.text.clear();
        k->type("dont ");
        QCOMPARE(k->field.text, QString("don't "));
    }

    void deleteUndoesAContraction() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("cant ");
        QCOMPARE(k->field.text, QString("can't "));
        QCOMPARE(k->backend.suggestions().first(), QString("cant"));
        k->backend.backspace();
        QCOMPARE(k->field.text, QString("cant "));
        QVERIFY(k->personal.isPersonal("cant"));
    }

    void doubleSpaceEndsTheSentence() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("hi");
        k->backend.space();
        time += 200;
        k->backend.space();
        QCOMPARE(k->field.text, QString("hi. "));
        QVERIFY(k->backend.shiftOn());
    }

    void fixesClearTyposOnSpace() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("see teh ");
        QCOMPARE(k->field.text, QString("see the "));
        QCOMPARE(k->backend.suggestions().first(), QString("teh")); // one tap puts it back
        k->backend.backspace();
        QCOMPARE(k->field.text, QString("see teh "));
        QVERIFY(k->personal.isPersonal("teh"));
        k->field.text.clear();
        k->backend.reset();
        k->type("teh ");
        QCOMPARE(k->field.text, QString("teh ")); // learned: left alone now
        auto fresh = keyboard();
        fresh->type("Teh ");
        QCOMPARE(fresh->field.text, QString("The ")); // a sentence start keeps its capital
    }

    void suggestsUnsureFixesWithoutReplacing() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("see waht ");
        QCOMPARE(k->field.text, QString("see waht ")); // what or want?
        QCOMPARE(k->backend.suggestions().value(1), QString("what"));
        k->backend.pickSuggestion(1);
        QCOMPARE(k->field.text, QString("see what "));
    }

    void neverFixesInPasswordsOrNames() {
        auto k = keyboard();
        k->field.secret = true;
        k->type("teh ");
        QCOMPARE(k->field.text, QString("teh "));
        auto n = keyboard();
        n->backend.toggleShift();
        n->type("ask Teh ");
        QCOMPARE(n->field.text, QString("ask Teh ")); // a capital mid-sentence is a name
    }

    void doubleSpaceOnlyAfterAWord() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("hi,");
        k->backend.space();
        time += 200;
        k->backend.space();
        QCOMPARE(k->field.text, QString("hi,  "));
        auto empty = keyboard();
        empty->backend.space();
        time += 200;
        empty->backend.space();
        QCOMPARE(empty->field.text, QString("  "));
    }

    void closingMarksDropTheSpaceBefore() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("well ,");
        QCOMPARE(k->field.text, QString("well,"));
        k->type(" ok .");
        QCOMPARE(k->field.text, QString("well, ok."));
    }

    void lateFieldTextKeepsTheWordGoing() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("see Hel");
        // The app reports the field before the last two letters landed.
        k->field.stale = QString("see H");
        k->backend.contextChanged();
        k->field.stale.reset();
        QCOMPARE(k->backend.suggestions().value(0), QString("Hel")); // still the same word
        QVERIFY(!k->backend.shiftOn());
        k->type("lo ");
        QCOMPARE(k->field.text, QString("see Hello "));
    }

    void lateFieldTextAfterAWordKeepsShiftOff() {
        for (const QString &late : {QString(""), QString("Testing")}) {
            auto k = keyboard();
            k->type("Testing ");
            // The app reports the field from before "Testing " landed.
            k->field.stale = late;
            k->backend.contextChanged();
            QVERIFY2(!k->backend.shiftOn(), qPrintable(late));
            k->backend.swipeWord("this");
            k->field.stale.reset();
            QCOMPARE(k->field.text, QString("Testing this "));
        }
    }

    void movingTheCursorEndsTheWord() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("hello wor");
        QCOMPARE(k->backend.suggestions().value(0), QString("wor"));
        time += 2000;
        k->field.text = "hello "; // the cursor went somewhere else
        k->backend.contextChanged();
        QCOMPARE(k->backend.suggestions().value(0), QString());
        k->type("i ");
        QCOMPARE(k->field.text, QString("hello I "));
    }

    void completesTheWordBeingTyped() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("my keyb");
        QCOMPARE(k->backend.suggestions().value(0), QString("keyb"));
        QCOMPARE(k->backend.suggestions().value(1), QString("keyboard"));
        k->backend.pickSuggestion(1);
        QCOMPARE(k->field.text, QString("my keyboard "));
    }

    void predictsTheNextWord() {
        auto k = keyboard();
        k->type("Thank ");
        QVERIFY(k->backend.suggestions().contains("you"));
        k->backend.pickSuggestion(int(k->backend.suggestions().indexOf("you")));
        QCOMPARE(k->field.text, QString("Thank you "));
    }

    void glidedWordsGetSpacesAndCapitals() {
        auto k = keyboard();
        k->backend.swipeWord("hello");
        QCOMPARE(k->field.text, QString("Hello "));
        k->type(",");
        QCOMPARE(k->field.text, QString("Hello, "));
        k->backend.swipeWord("well");
        QCOMPARE(k->field.text, QString("Hello, well "));
        QCOMPARE(k->backend.suggestions().value(0), QString("we'll"));
        k->backend.pickSuggestion(0);
        QCOMPARE(k->field.text, QString("Hello, we'll "));
    }

    void ranksKeepTheirCasing() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("ask sgt smith");
        k->backend.enter();
        QCOMPARE(k->field.text, QString("ask SGT smith\n"));
    }

    void doubleShiftLocksCaps() {
        auto k = keyboard();
        k->backend.toggleShift(); // auto-shift was on; now off
        time += 1000;
        k->backend.toggleShift();
        time += 100;
        k->backend.toggleShift();
        QVERIFY(k->backend.shiftLock());
        k->backend.swipeWord("ok");
        QCOMPARE(k->field.text, QString("OK "));
    }

    void passwordsStayPlain() {
        auto k = keyboard();
        k->field.secret = true;
        k->backend.reset();
        k->type("teh");
        k->backend.space();
        QCOMPARE(k->field.text, QString("teh "));
        QCOMPARE(k->backend.suggestions(), QStringList({"", "", ""}));
    }

    void deletesWholeWords() {
        auto k = keyboard();
        k->field.text = "one two  ";
        k->backend.deleteWord();
        QCOMPARE(k->field.text, QString("one "));
    }

    // ---- Theme and language (from the Omarchy app template) ----

    void themeFallsBack() {
        QTemporaryDir dir;
        Theme theme(dir.path());
        QCOMPARE(theme.accent(), QString("#FFD60A"));
        QCOMPARE(theme.accentForeground(), QString("black"));
    }

    void themeReadsAccent() {
        QTemporaryDir dir;
        QDir(dir.path()).mkpath("theme");
        write(dir.path() + "/theme/colors.toml", "accent = \"#112233\"\n");
        Theme theme(dir.path());
        QCOMPARE(theme.accent(), QString("#112233"));
        QCOMPARE(theme.accentForeground(), QString("white"));
    }

    void themePaletteFollowsOmarchyColors() {
        QTemporaryDir dir;
        QDir(dir.path()).mkpath("theme");
        write(dir.path() + "/theme/colors.toml",
              "mode = \"dark\"\naccent = \"#7aa2f7\"\nbackground = \"#1a1b26\"\n"
              "dark_background = \"#13141c\"\nlighter_background = \"#24283b\"\n"
              "foreground = \"#a9b1d6\"\nbright_foreground = \"#c0caf5\"\n"
              "dark_foreground = \"#565f89\"\nred = \"#f7768e\"\n");
        Theme theme(dir.path());
        QCOMPARE(theme.style(), QString("omarchy"));
        const auto palette = theme.palette();
        QCOMPARE(palette.value("strip").value<QColor>(), QColor("#1a1b26"));
        QCOMPARE(palette.value("background").value<QColor>(), QColor("#13141c"));
        QCOMPARE(palette.value("keyTop").value<QColor>(), QColor("#24283b"));
        QCOMPARE(palette.value("label").value<QColor>(), QColor("#c0caf5"));
        QCOMPARE(palette.value("hint").value<QColor>(), QColor("#565f89"));
        QCOMPARE(palette.value("error").value<QColor>(), QColor("#f7768e"));

        theme.setStyle("classic");
        QCOMPARE(theme.palette().value("keyTop").value<QColor>(), QColor("#3a3a40"));
        QCOMPARE(theme.accent(), QString("#7aa2f7")); // classic keeps the theme's accent
    }

    void themePaletteDerivesMissingColors() {
        // An older or minimal theme with only background and foreground, light.
        QTemporaryDir dir;
        QDir(dir.path()).mkpath("theme");
        write(dir.path() + "/theme/colors.toml", "background = \"#f5f5f5\"\nforeground = \"#222222\"\n");
        Theme theme(dir.path());
        const auto palette = theme.palette();
        QCOMPARE(palette.value("strip").value<QColor>(), QColor("#f5f5f5"));
        QCOMPARE(palette.value("label").value<QColor>(), QColor("#222222"));
        // Light theme: keys are lighter than the keyboard behind them.
        QVERIFY(palette.value("keyTop").value<QColor>().lightnessF()
                > palette.value("background").value<QColor>().lightnessF());
    }

    void themeWithoutColorsIsClassic() {
        QTemporaryDir dir;
        Theme theme(dir.path());
        QCOMPARE(theme.palette().value("background").value<QColor>(), QColor("#151517"));
    }

    void translatorFollowsTheLanguageFile() {
        QTemporaryDir dir;
        write(dir.path() + "/language", "pt-BR\n");
        Translator translator(dir.path() + "/language", QFINDTESTDATA("../src/i18n"));
        QCOMPARE(translator.language(), QString("pt-BR"));
        QCOMPARE(translator.translate("KeyboardView", "space"), QString("espaço")); // from pt
        QVERIFY(translator.translate("KeyboardView", "missing").isNull());
    }

    void catalogsMatchTheSource() {
        // Every catalog key must be a string the app actually shows.
        QStringList sources;
        for (const QString &file : {"../src/main.cpp", "../src/keyboardview.cpp", "../src/Main.qml"}) {
            QFile f(QFINDTESTDATA(file));
            QVERIFY(f.open(QIODevice::ReadOnly));
            sources << QString::fromUtf8(f.readAll());
        }
        const QString all = sources.join('\n');
        const QDir catalogs(QFINDTESTDATA("../src/i18n"));
        for (const QString &name : catalogs.entryList({"*.json"})) {
            QFile f(catalogs.filePath(name));
            QVERIFY(f.open(QIODevice::ReadOnly));
            const auto keys = QJsonDocument::fromJson(f.readAll()).object().keys();
            for (const QString &key : keys)
                QVERIFY2(all.contains('"' + key + '"') || all.contains(key.left(40)),
                         qPrintable(name + ": " + key));
        }
    }

    // ---- Taps (SafePop's touch-aware check at Space) ----

    // A plain QWERTY grid, keys 40 px apart, so tests can tap a key's
    // centre or its edge.
    static tapdecoder::Geometry grid() {
        tapdecoder::Geometry g;
        const char *rows[3] = {"qwertyuiop", "asdfghjkl", "zxcvbnm"};
        const float left[3] = {20, 40, 80};
        for (int r = 0; r < 3; ++r)
            for (int i = 0; rows[r][i]; ++i) {
                const int k = rows[r][i] - 'a';
                g.centre[k] = {left[r] + 40.f * i, 20.f + 40.f * r};
                g.known[k] = true;
            }
        g.keyWidth = g.keyHeight = 40;
        return g;
    }
    // Taps each letter of `word`, at its centre plus `nudge` px across for
    // the letters listed in `nudged` (by position).
    static void tap(Keyboard &k, const QString &word, float nudge = 0, const QList<int> &nudged = {}) {
        const tapdecoder::Geometry g = grid();
        for (int i = 0; i < word.size(); ++i) {
            const auto centre = g.centre[word[i].toLower().unicode() - u'a'];
            k.backend.noteTap(centre.x + (nudged.contains(i) ? nudge : 0), centre.y);
            k.backend.typeCharacter(QString(word[i]));
        }
    }

    void tapsOnRealWordsStay() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        for (QString w : {"form", "the", "were"}) {
            tap(*k, w);
            k->backend.space();
        }
        QCOMPARE(k->field.text, QString("form the were "));
    }

    void edgeTapsFollowTheWord() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        // The last tap landed on W's right edge, next to E.
        tap(*k, "thw", 17, {2});
        k->backend.space();
        QCOMPARE(k->field.text, QString("the "));
        // Delete puts the letters back, as for any automatic fix.
        k->backend.backspace();
        QCOMPARE(k->field.text, QString("thw "));
    }

    void tapsFixEdgeTypos() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        // W's right edge again: "hwllo" is two slips from anything for the
        // letters-only check, one edge tap from "hello" for the taps.
        tap(*k, "hwllo", 17, {1});
        k->backend.space();
        QCOMPARE(k->field.text, QString("hello "));
    }

    void unknownWordsTappedCleanlyStay() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        tap(*k, "hyprland");
        k->backend.space();
        tap(*k, "waybar");
        k->backend.space();
        QCOMPARE(k->field.text, QString("hyprland waybar "));
    }

    void tapsAreIgnoredInPasswordsAndWithoutPositions() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        k->field.secret = true;
        tap(*k, "thw", 17, {2});
        k->backend.space();
        QCOMPARE(k->field.text, QString("thw "));
        auto plain = keyboard();
        plain->backend.setLetterGeometry(grid());
        plain->type("hyprland "); // no positions: the old letters-only check
        QCOMPARE(plain->field.text, QString("hyprland "));
    }

    // ---- Word pairs and the earlier-word fix ----

    void pairModelMixesDialogueAndBooks() {
        pairmodel::PairModel m;
        m.addNgramLine("i want|to,it");
        m.addNgramLine("you want|to");
        m.finishNgrams();
        QVERIFY(m.hasDialogue());
        QVERIFY(m.pairProb("want", "to") > m.pairProb("want", "it"));
        QCOMPARE(m.pairProb("want", "zebra"), 0.f);
        m.addBooksLine("# header");
        m.addBooksLine("want|to:6000,more:2000");
        QVERIFY(m.hasBooks());
        // Books mix in: a word only the books know still gets some weight.
        QVERIFY(m.pairProb("want", "more") > 0);
        QVERIFY(m.pairProb("want", "to") > m.pairProb("want", "more"));
        QCOMPARE(m.nextWordsFromBooks("want").front(), std::string("to"));
        // Pairs the user typed count more the more often they come up.
        const float generic = m.pairProb("want", "it");
        QVERIFY(m.blendOne(generic, 8, 10) > generic);
        QCOMPARE(m.blendOne(generic, 0, 0), generic);
    }

    void personalPairsCountAndForget() {
        auto k = keyboard();
        k->personal.notePair("tell", "you");
        k->personal.notePair("tell", "you");
        k->personal.notePair("tell", "me");
        QCOMPARE(k->personal.pairStats("tell", "you"), std::make_pair(2, 3));
        k->personal.forgetPair("tell", "you");
        k->personal.forgetPair("tell", "me");
        QCOMPARE(k->personal.pairStats("tell", "you"), std::make_pair(1, 1));
        QCOMPARE(k->personal.pairStats("tell", "me").first, 0);
    }

    void predictsNextWordsFromBooks() {
        auto k = keyboard();
        k->backend.toggleShift();
        k->type("the united ");
        QVERIFY2(k->backend.suggestions().contains("states"), qPrintable(k->backend.suggestions().join(',')));
    }

    void nextWordFixesTheWordBefore() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        k->backend.toggleShift();
        k->type("i ");
        // The first tap of "yell" landed on Y's left edge, next to T: a real
        // word, so Space leaves it; "you" after it shows "tell" was meant.
        tap(*k, "yell", -17, {0});
        k->backend.space();
        QCOMPARE(k->field.text, QString("I yell "));
        tap(*k, "you");
        k->backend.space();
        QCOMPARE(k->field.text, QString("I tell you "));
        // Delete puts both words back, and keeps "yell" from now on.
        k->backend.backspace();
        QCOMPARE(k->field.text, QString("I yell you "));
        QVERIFY(k->personal.isPersonal("yell"));
    }

    void earlierWordFixIsOnlyOfferedWhereAutocorrectIsOff() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        k->field.noAutocorrect = true;
        k->type("i ");
        tap(*k, "yell", -17, {0});
        k->backend.space();
        tap(*k, "you");
        k->backend.space();
        QCOMPARE(k->field.text, QString("I yell you "));
        QVERIFY2(k->backend.suggestions().contains("tell you"), qPrintable(k->backend.suggestions().join(',')));
    }

    void earlierWordFixLeavesPersonalWordsAndPasswords() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        k->personal.addManual("yell");
        k->type("i ");
        tap(*k, "yell", -17, {0});
        k->backend.space();
        tap(*k, "you");
        k->backend.space();
        QCOMPARE(k->field.text, QString("I yell you "));
        auto p = keyboard();
        p->backend.setLetterGeometry(grid());
        p->field.secret = true;
        p->type("i ");
        tap(*p, "yell", -17, {0});
        p->backend.space();
        tap(*p, "you");
        p->backend.space();
        QCOMPARE(p->field.text, QString("i yell you "));
    }

    // ---- The private typing log and the swipe export ----

    void typingLogIsOffUntilTurnedOn() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        tap(*k, "hello");
        k->backend.space();
        tap(*k, "there");
        k->backend.space();
        QCOMPARE(k->backend.typingLogPath(), QString());
        QVERIFY(!QFile::exists(home.filePath("typing_log_never.txt")));
    }

    void typingLogKeepsKeptWordsOnly() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        const QString log = home.filePath(QString("log-%1/typing_log.txt").arg(time));
        k->backend.setTypingLogPath(log);
        tap(*k, "hello");
        k->backend.space();
        tap(*k, "thx");      // deleted right away: never logged
        k->backend.space();
        k->backend.backspace();
        k->backend.backspace();
        k->backend.backspace();
        k->backend.backspace();
        tap(*k, "world");
        k->backend.space();
        tap(*k, "again");
        k->backend.enter();
        const auto lines = typinglog::lines(log.toStdString());
        QCOMPARE(int(lines.size()), 2); // "world" waits for the next word
        QVERIFY2(QString::fromStdString(lines[0]).startsWith("t\thello\t"), lines[0].c_str());
        QVERIFY(QString::fromStdString(lines[1]).startsWith("t\tworld\t"));
        // A secret field logs nothing.
        k->field.secret = true;
        k->type("hunter ");
        k->type("two ");
        QCOMPARE(int(typinglog::lines(log.toStdString()).size()), 2);
    }

    void typingLogSkipsFieldsThatAreNotPlainText() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        k->field.noAutocorrect = true; // an e-mail, URL, number or terminal field
        const QString log = home.filePath(QString("log-%1/typing_log.txt").arg(time));
        k->backend.setTypingLogPath(log);
        for (int i = 0; i < 3; ++i) {
            tap(*k, "hello");
            k->backend.space();
        }
        QVERIFY(typinglog::lines(log.toStdString()).empty());
    }

    void typingLogKeepsGlidesAsKept() {
        auto kb = keyboard();
        QQuickWindow window;
        window.resize(1200, 300);
        auto *view = new KeyboardView;
        view->setParentItem(window.contentItem());
        view->setSize(QSizeF(1200, 300));
        view->setBackend(&kb->backend);
        window.show();
        QVERIFY(QTest::qWaitForWindowExposed(&window));
        const QString log = home.filePath(QString("log-%1/typing_log.txt").arg(time));
        kb->backend.setTypingLogPath(log);
        kb->backend.setKeyboardSize("micro");
        QHash<QChar, QPointF> at;
        for (const auto &placed : view->keys())
            if (placed.key.output.size() == 1 && placed.key.output[0].isLetter())
                at.insert(placed.key.output[0].toLower(), placed.rect.center());
        QPointingDevice *device = QTest::createTouchDevice();
        auto glide = [&](const QString &word) {
            QTest::touchEvent(&window, device).press(0, at.value(word[0]).toPoint());
            for (int i = 1; i < word.size(); ++i)
                for (int s = 1; s <= 8; ++s) {
                    const QPointF a = at.value(word[i - 1]), b = at.value(word[i]);
                    QTest::qWait(4);
                    QTest::touchEvent(&window, device).move(0, (a + (b - a) * (s / 8.0)).toPoint());
                }
            QTest::touchEvent(&window, device).release(0, at.value(word.back()).toPoint());
        };
        glide("swipe");
        glide("works");
        kb->backend.deleteWord(); // "works" taken back: not logged
        glide("great");
        kb->backend.enter();
        QCOMPARE(kb->field.text.toLower().simplified(), QString("swipe great"));
        const auto lines = typinglog::lines(log.toStdString());
        QCOMPARE(int(lines.size()), 2);
        QVERIFY(QString::fromStdString(lines[0]).startsWith("s\tswipe\tmicro\ten\t"));
        QVERIFY(QString::fromStdString(lines[1]).startsWith("s\tgreat\tmicro\ten\t"));
        // Paths are thinned to at most 48 points.
        QVERIFY(QString::fromStdString(lines[0]).section('\t', 4).split(' ').size() <= typinglog::MaxPathPoints);
    }

    void swipeExportKeepsOnlyDictionaryGlides() {
        const std::vector<std::string> lines{
            "t\thello\t0,0 1,0",                      // tapped: never exported
            "s\tswipe\tdocked\ten\t0,0 1,1 2,0",
            "s\tswipe\tdocked\ten\t0,0 1,1 2,0",     // the same line once
            "s\tqwzx\tdocked\ten\t0,0 1,1",         // not a word
            "s\taaron\tdocked\ten\t0,0 1,1",        // a name
            "s\ta\tdocked\ten\t0,0 1,1",            // too short
            "s\tworks\tmicro\ten\t0,0 oops",        // a broken path
            "s\tgreat\tmicro\ten\t0.5,-0.25 3,1",
        };
        std::unordered_set<std::string> names;
        for (const QString &n : dictionary->exportSkipNames())
            names.insert(n.toStdString());
        QVERIFY(names.count("aaron"));
        const auto rows = typinglog::swipeExport(
            lines, [&](const std::string &w) { return dictionary->isWord(QString::fromStdString(w)); }, names, 7);
        QStringList got;
        for (const auto &r : rows)
            got << QString::fromStdString(r);
        got.sort();
        QCOMPARE(got, QStringList({"great\tmicro\ten\t0.5,-0.25 3,1", "swipe\tdocked\ten\t0,0 1,1 2,0"}));
        const QString text = QString::fromStdString(typinglog::exportText(rows));
        QVERIFY(text.startsWith("# KeyboardPOP swipe data export"));
        QCOMPARE(text.count('\n'), 6 + 2);
    }

    void backspaceKeepsTapsInStep() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        tap(*k, "thx");
        k->backend.backspace();
        tap(*k, "w", 17, {0});
        k->backend.space();
        QCOMPARE(k->field.text, QString("the "));
    }

    void touchModelLearnsAndSurvivesASave() {
        auto k = keyboard();
        k->backend.setLetterGeometry(grid());
        int saves = 0;
        connect(&k->backend, &Backend::touchModelLearned, this, [&] { ++saves; });
        // Every tap a little low and to the right, as most people's are.
        const tapdecoder::Geometry g = grid();
        for (int n = 0; n < 40; ++n)
            for (QString w : {"the ", "and "}) {
                for (QChar c : w) {
                    if (c == ' ') {
                        k->backend.space();
                        continue;
                    }
                    const auto centre = g.centre[c.unicode() - u'a'];
                    k->backend.noteTap(centre.x + 6, centre.y + 8);
                    k->backend.typeCharacter(QString(c));
                }
            }
        QVERIFY(saves >= 3);
        const QString state = k->backend.touchModelState();
        QVERIFY(!state.isEmpty());
        auto again = keyboard();
        again->backend.setTouchModelState(state);
        QCOMPARE(again->backend.touchModelState(), state);
        // A damaged setting starts over instead of failing.
        again->backend.setTouchModelState("v1;garbage");
        auto fresh = keyboard();
        QCOMPARE(again->backend.touchModelState(), fresh->backend.touchModelState());
    }

    void keyboardViewPublishesLetterKeys() {
        Dictionary &d = *dictionary;
        Personal personal(d, home.filePath("view-personal.json"));
        Backend backend(d, personal);
        FakeField field;
        backend.setSink(&field);
        backend.reset();
        KeyboardView view;
        view.setSize(QSizeF(960, 200));
        view.setBackend(&backend);
        // A tap at a letter's centre through the view's own geometry: if
        // the view told the backend nothing, "thw" would stay.
        int t = -1, h = -1, w = -1;
        for (int i = 0; i < view.keys().size(); ++i) {
            const QString out = view.keys()[i].key.output.toLower(); // Shift may be on
            if (out == "t") t = i;
            if (out == "h") h = i;
            if (out == "w") w = i;
        }
        QVERIFY(t >= 0 && h >= 0 && w >= 0);
        const auto at = [&](int i, double nudge = 0) {
            const QRectF r = view.keys()[i].rect;
            backend.noteTap(r.center().x() + nudge, r.center().y());
            backend.typeCharacter(view.keys()[i].key.output.toLower());
        };
        at(t);
        at(h);
        at(w, view.keys()[w].rect.width() * .45);
        backend.space();
        QCOMPARE(field.text, QString("the "));
    }

    // A tap opens the keyboard only when the app answers it as a tap on a
    // text field, not just because some field has focus.
    void onlyTapsOnFieldsOpenTheKeyboard() {
        TapGate gate;
        // The field focuses itself with no touch at all.
        QVERIFY(!gate.fieldSignal(1000));
        // Blank space, while that field still has focus.
        gate.touchDown();
        QVERIFY(!gate.tapped(5060));
        // The field: it answers at touch-down and again as the finger lifts.
        gate.touchDown();
        QVERIFY(!gate.fieldSignal(8002));
        QVERIFY(!gate.tapped(8060));
        QVERIFY(gate.fieldSignal(8062));
        // The answer read just before the tap.
        gate.touchDown();
        QVERIFY(!gate.fieldSignal(9058));
        QVERIFY(gate.tapped(9060));
        // A field getting focus for the first time may take a while.
        gate.touchDown();
        QVERIFY(!gate.tapped(10060));
        QVERIFY(gate.fieldFocused(10190));
        // One that has focus answers at once: this is an app moving on to a
        // field in a window it is opening.
        gate.touchDown();
        QVERIFY(!gate.tapped(11060));
        QVERIFY(!gate.fieldSignal(11190));
        // Typing long after a tap is no answer to it.
        gate.touchDown();
        QVERIFY(!gate.tapped(12000));
        QVERIFY(!gate.fieldSignal(12000 + TapGate::AnswerMs + 1));
    }

    void fieldsFocusedByANewWindowStayQuiet() {
        TapGate gate;
        // Tapping a button opens a menu that focuses its search box.
        gate.touchDown();
        QVERIFY(!gate.tapped(1060));
        gate.focusMoved();
        QVERIFY(!gate.fieldSignal(1090));
        // Tapping a field in another window moves the focus first.
        gate.touchDown();
        gate.focusMoved();
        QVERIFY(!gate.tapped(3060));
        QVERIFY(gate.fieldSignal(3062));
        // Tapping blank space in another window: its field gets focus as
        // the finger goes down, and nothing follows.
        gate.touchDown();
        gate.focusMoved();
        QVERIFY(!gate.fieldSignal(5002));
        QVERIFY(!gate.tapped(5060));
    }

    // A terminal is one big text field, but its title bar, the taskbar and
    // whatever lies over it are not part of it.
    void terminalTapsCountOnlyInsideTheTerminal() {
        const QJsonArray desktop = QJsonDocument::fromJson(R"([
            {"mapped":true,"layer":"background","activated":false,"bbox":{"x":0,"y":0,"width":1280,"height":853}},
            {"mapped":true,"layer":"workspace","activated":true,"minimized":false,
             "base-geometry":{"x":3,"y":31,"width":1274,"height":778},"bbox":{"x":0,"y":0,"width":1280,"height":812}},
            {"mapped":true,"layer":"workspace","activated":false,"minimized":false,
             "base-geometry":{"x":0,"y":0,"width":1280,"height":812},"bbox":{"x":0,"y":0,"width":1280,"height":812}},
            {"mapped":true,"layer":"top","activated":false,"bbox":{"x":0,"y":812,"width":1280,"height":41}},
            {"mapped":true,"layer":"overlay","activated":false,"bbox":{"x":1180,"y":0,"width":100,"height":853}},
            {"mapped":false,"layer":"overlay","activated":false,"bbox":{"x":0,"y":0,"width":1280,"height":853}}
        ])").array();
        QCOMPARE(desktop.size(), 6);
        QVERIFY(FocusWatcher::onActiveWindow(desktop, {600, 400}));
        QVERIFY(!FocusWatcher::onActiveWindow(desktop, {600, 15}));   // title bar
        QVERIFY(!FocusWatcher::onActiveWindow(desktop, {600, 830}));  // taskbar
        QVERIFY(!FocusWatcher::onActiveWindow(desktop, {1230, 400})); // side rail
        QVERIFY(!FocusWatcher::onActiveWindow({}, {600, 400}));
    }

    void touchesFollowTheScreenRotation() {
        QCOMPARE(quarterTurns("normal\n"), 0);
        QCOMPARE(quarterTurns("90\n"), 1);
        QCOMPARE(quarterTurns("180\n"), 2);
        QCOMPARE(quarterTurns("270\n"), 3);
        QCOMPARE(quarterTurns("3\n"), 3);
        const QPointF p(.25, .125);
        QCOMPARE(turned(p, 0), QPointF(.25, .125));
        QCOMPARE(turned(p, 1), QPointF(.875, .25));
        QCOMPARE(turned(p, 2), QPointF(.75, .875));
        QCOMPARE(turned(p, 3), QPointF(.125, .75));
    }

    void passwordFieldsOpenOnTheNumberPad() {
        auto kb = keyboard();
        KeyboardView view;
        view.setSize(QSizeF(1200, 300));
        view.setBackend(&kb->backend);
        kb->field.secret = true;
        kb->backend.reset();
        QCOMPARE(view.mode(), KeyboardView::Mode::Numpad);
        kb->field.secret = false;
        kb->backend.reset();
        QCOMPARE(view.mode(), KeyboardView::Mode::Letters);
    }

    void tapRotation() {
        const QPointF p(0.25, 0.1);
        QCOMPARE(TapFilter::panelToScreen(p, 0), p);
        QCOMPARE(TapFilter::panelToScreen(p, 1), QPointF(0.9, 0.25));
        QCOMPARE(TapFilter::panelToScreen(p, 2), QPointF(0.75, 0.9));
        QCOMPARE(TapFilter::panelToScreen(p, 3), QPointF(0.1, 0.75));
    }

    void tapOnlyOnFocusedWindow() {
        const QRectF window(0, 0, 1536, 998);
        // The bar, dock, and notifications cover the screen but let taps through.
        const QVector<TapFilter::Layer> idle = {{"omarchy-bar", {0, 0, 1536, 1024}},
                                                {"omarchy-dock", {0, 791, 1536, 207}},
                                                {"omarchy-notifications", {1142, 0, 394, 1024}},
                                                {"omarchy-charms-edge", {1528, 40, 8, 984}}};
        QVERIFY(TapFilter::tapReachesWindow({700, 500}, window, idle));
        QVERIFY(TapFilter::tapReachesWindow({700, 900}, window, idle));
        // The bar strip below the window, and the charms edge.
        QVERIFY(!TapFilter::tapReachesWindow({700, 1010}, window, idle));
        QVERIFY(!TapFilter::tapReachesWindow({1532, 500}, window, idle));
        // An open charms panel over the window.
        QVector<TapFilter::Layer> open = idle;
        open.append({"omarchy-charms", {1336, 0, 200, 1024}});
        QVERIFY(!TapFilter::tapReachesWindow({1400, 500}, window, open));
        QVERIFY(TapFilter::tapReachesWindow({700, 500}, window, open));
    }

    void panelUnderTouch() {
        const QVector<TapFilter::Layer> open = {{"omarchy-bar", {0, 0, 1536, 1024}},
                                                {"omarchy-charms-edge", {1528, 40, 8, 984}},
                                                {"omarchy-charms", {1336, 0, 200, 1024}}};
        QCOMPARE(TapFilter::panelAt({1400, 500}, open), QString("omarchy-charms"));
        // The pass-through bar doesn't count as a panel.
        QCOMPARE(TapFilter::panelAt({700, 500}, open), QString());
    }

    void lateFieldTextKeepsSwipedWordLowercase() {
        for (const QString &late : {QString(), QString("Testing")}) {
            auto k = keyboard();
            k->type("Testing ");
            QCOMPARE(k->field.text, QString("Testing "));
            // The app reports the field as it was before "Testing " landed.
            k->field.stale = late;
            k->backend.contextChanged();
            QVERIFY(!k->backend.shiftOn());
            k->backend.swipeWord("this", {});
            k->field.stale.reset();
            QCOMPARE(k->field.text, QString("Testing this "));
        }
    }

    void lateFieldTextExpiresAfterAMoment() {
        auto k = keyboard();
        k->type("Testing ");
        time += 2000;
        // Long after, a shorter field is the user's doing: believe it.
        k->field.text.clear();
        k->backend.contextChanged();
        QVERIFY(k->backend.shiftOn());
    }

private:
    static void write(const QString &path, const QByteArray &contents) {
        QFile file(path);
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write(contents);
    }
};

QTEST_MAIN(KeyboardpopTests)
#include "keyboardpop_tests.moc"
