#pragma once

#include <QElapsedTimer>
#include <QObject>
#include <QPointF>
#include <QVector>
#include <QStringList>
#include <functional>
#include <optional>

#include "pairmodel.h"
#include "typinglog.h"
#include "tapdecoder.h"
#include "textsink.h"

class Dictionary;
class Personal;

// What happens when a key is pressed, ported from PressPop's
// PressPopIME.kt: the word being typed, auto-capitalization, Space-time
// fixes (I, contractions, rank and brand casing), suggested corrections,
// next-word prediction, and learning. Exposed to QML as `backend`; the
// text itself goes to a TextSink.
class Backend : public QObject {
    Q_OBJECT
    Q_PROPERTY(QStringList suggestions READ suggestions NOTIFY suggestionsChanged)
    Q_PROPERTY(bool shiftOn READ shiftOn NOTIFY shiftChanged)
    Q_PROPERTY(bool shiftLock READ shiftLock NOTIFY shiftChanged)
    Q_PROPERTY(QString language READ language NOTIFY languageChanged)
    Q_PROPERTY(QString status READ status NOTIFY statusChanged)
    Q_PROPERTY(bool statusIsError READ statusIsError NOTIFY statusChanged)
    Q_PROPERTY(bool password READ password NOTIFY suggestionsChanged)
    Q_PROPERTY(int modifiers READ modifiers NOTIFY modifiersChanged)

public:
    Backend(Dictionary &dictionary, Personal &personal, QObject *parent = nullptr);

    void setSink(TextSink *sink) { m_sink = sink; }
    // Tests drive time by hand; the app uses a monotonic clock.
    void setClock(std::function<qint64()> clock) { m_clock = std::move(clock); }

    const Dictionary &dictionary() const { return m_dictionary; }
    QStringList suggestions() const { return m_suggestions; }
    bool shiftOn() const { return m_shiftOn; }
    bool shiftLock() const { return m_shiftLock; }
    // Ctrl, Alt, and Super latched from the control row (TextSink bits):
    // the next key goes out with them held, then they let go.
    int modifiers() const { return m_modifiers; }
    QString language() const;
    QString status() const { return m_status; }
    bool statusIsError() const { return m_statusIsError; }
    bool password() const;
    bool wantsNumbers() const;
    QString typedWord() const { return m_typed; }

    // What the swipe matcher needs to know about the context.
    QStringList personalWords() const;
    QString previousWord() const { return m_previousWord; }
    QStringList contextWords() const { return m_contextWords; }

    // Where the finger landed for the letter about to be typed, in the
    // keyboard view's coordinates; the next typeCharacter takes it. Space
    // uses the taps to tell which word was meant.
    void noteTap(double x, double y);
    // Letter key centres and sizes, from the keyboard view's layout.
    void setLetterGeometry(const tapdecoder::Geometry &geometry);

    // The private typing log (off unless a path is set; see typinglog.h).
    void setTypingLogPath(const QString &path);
    QString typingLogPath() const { return m_typingLogPath; }
    // "docked", "floating" or "micro", written with each glide in the log.
    void setKeyboardSize(const QString &size) { m_keyboardSize = size; }
    // The glide's touch points, in the same coordinates as the letter
    // geometry, just before swipeWord; logged with the word that is kept.
    void noteSwipePath(const QVector<QPointF> &points);
    // What the keyboard has learned about where this user's fingers land,
    // as text for the settings file.
    QString touchModelState() const;
    // How likely each word is right after `previous`: the dialogue and
    // book pairs mixed with this user's own pairs. English only; empty
    // otherwise. Used by the tap and swipe checks.
    pairmodel::Probs pairProbFor(const QString &previous) const;
    void setTouchModelState(const QString &state);

    Q_INVOKABLE void typeCharacter(const QString &text);
    Q_INVOKABLE void space();
    Q_INVOKABLE void backspace();
    Q_INVOKABLE void deleteWord();
    Q_INVOKABLE void enter();
    // alternatives: the glide's runner-up words, best first, for the strip.
    Q_INVOKABLE void swipeWord(const QString &word, const QStringList &alternatives = {});
    Q_INVOKABLE void moveCursor(int columns, int lines);
    Q_INVOKABLE void pickSuggestion(int index);
    Q_INVOKABLE void toggleShift();
    Q_INVOKABLE void toggleModifier(int modifier);
    // A key from the control row: an XKB keysym name like "Escape" or "Left".
    Q_INVOKABLE void controlKey(const QString &key);
    Q_INVOKABLE void cycleLanguage();

    // A new field or a freshly shown keyboard: forget the word in progress.
    void reset();
    // The text around the cursor changed outside the keyboard.
    void contextChanged();
    void setStatus(const QString &status, bool error = false);
    void setLanguage(const QString &code);

signals:
    void suggestionsChanged();
    void shiftChanged();
    void modifiersChanged();
    // The keyboard was opened on a field (see reset()).
    void fieldOpened();
    void languageChanged();
    void statusChanged();
    // The touch model learned another 20 words: a good time to save it.
    void touchModelLearned();

private:
    // Sends `key` as a shortcut when a modifier is latched, then lets the
    // modifiers go. False when nothing is latched.
    bool sendLatched(const QString &key);
    int m_modifiers = 0;
    struct Correction { QString original, replacement; };
    // The last word Space left exactly as tapped, with where each letter
    // landed, kept until the NEXT Space so it can be checked again once
    // the word after it is known ("I yell you" -> "I tell you").
    struct SpaceWord {
        QString typed;
        std::vector<tapdecoder::Tap> taps;
        tapdecoder::Geometry geometry;
        QStringList before;
    };

    std::optional<QString> before() const;
    void commit(const QString &text);
    void erase(int characters);
    void noteSent(const QString &text);
    QString finishWord();
    void replaceBefore(int characters, const QString &text);
    int trailingSpaces() const;
    QString confidentFix(const QString &word) const;
    QString casedAutoFix(const QString &word, const QString &fix) const;
    bool tapDecode(const QString &word, tapdecoder::Result &result);
    std::unordered_map<std::string, int> tapContext(const QStringList &wordsBefore) const;
    std::vector<std::string> personalLower() const;
    void ensureDecoderWords();
    bool fixEarlierWord(const SpaceWord &earlier, const QString &next);
    void swapCommittedWord(const QString &oldWord, const QString &newWord);
    void undoCommittedSwap(const Correction &corrected);
    void learnTouches(const QString &word);
    void recordCommittedWord(const QString &word);
    void learnWord(const QString &word);
    bool offerRealWordFix(const QString &word);
    bool tryUndoLastCorrection();
    QString capitalizeForSentenceStart(const QString &word, int charactersBeforeWord) const;
    QString applyShift(const QString &word);
    std::optional<QString> fieldWordBeforeCursor() const;
    QStringList lastWordsBeforeCursor() const;
    QStringList contextWordsBeforeCurrent() const;
    QStringList predictedNext(const QStringList &context) const;
    void setShift(bool on, bool lock);
    void updateAutoShift();
    void refresh();
    qint64 now() const { return m_clock(); }

    Dictionary &m_dictionary;
    Personal &m_personal;
    TextSink *m_sink = nullptr;
    std::function<qint64()> m_clock;
    QElapsedTimer m_elapsed;

    QString m_typed;
    // One tap per letter of m_typed, while every letter came from a tap.
    std::vector<tapdecoder::Tap> m_taps;
    bool m_tapsBroken = false;
    std::optional<tapdecoder::Point> m_nextTap;
    tapdecoder::Geometry m_letterGeometry;
    tapdecoder::Decoder m_decoder;
    QString m_decoderLanguage;
    tapdecoder::TouchModel m_touchModel;
    int m_learnsSinceSave = 0;
    bool m_typedHadUpper = false;
    bool m_autoSpaced = false; // a space this keyboard added after a word
    bool m_shiftOn = false, m_shiftLock = false;
    qint64 m_lastSpace = -100000, m_lastShift = -100000, m_lastLetterAt = -100000;
    // Text sent in the last half second, for late field reports.
    QString m_sent;
    qint64 m_lastSendAt = -100000;

    std::optional<Correction> m_pending;        // suggested, not applied
    std::optional<Correction> m_lastCorrected;  // applied; Delete undoes it
    std::optional<Correction> m_swipeAlternative;
    std::optional<SpaceWord> m_spaceWord;

    // The last word for the typing log, held until the next word shows it
    // was kept: a word deleted right away is never logged, and a word
    // swapped (the glide's runner-up, the earlier-word fix) is logged as
    // the word that stayed.
    struct HeldLog {
        bool swiped = false;
        QString word;
        std::vector<typinglog::P> points;
    };
    bool typingLogOn() const;
    void holdForLog(bool swiped, const QString &word, std::vector<typinglog::P> points);
    void flushHeldLog();
    QString m_typingLogPath;
    QString m_keyboardSize = QStringLiteral("docked");
    std::optional<HeldLog> m_heldLog;
    std::vector<typinglog::P> m_swipePath;

    QString m_lastCommitted;
    QStringList m_history;
    QString m_previousWord;
    QStringList m_contextWords;
    QStringList m_suggestions{"", "", ""};
    QString m_status;
    bool m_statusIsError = false;
};
