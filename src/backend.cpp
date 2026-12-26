// Ported from PressPop Keyboard's PressPopIME.kt (MIT, Wilson Samiano).
#include "backend.h"

#include "dictionary.h"
#include "personal.h"

#include <QDir>
#include <QFileInfo>
#include <QRegularExpression>
#include <algorithm>
#include <utility>

namespace {

bool isAscii(const QString &word) {
    return std::all_of(word.begin(), word.end(), [](QChar c) { return c.unicode() < 128; });
}

QString trimEnd(const QString &text, const QString &characters = " \t\n\r") {
    int end = text.size();
    while (end > 0 && characters.contains(text[end - 1]))
        --end;
    return text.left(end);
}

// Shift turns on after ". ", "? ", "! " and at the start of a field.
bool isCapitalizeStart(const QString &text) {
    const QString trimmed = trimEnd(text);
    return trimmed.isEmpty() || QStringLiteral(".?!").contains(trimmed.back());
}

bool endsSentence(const QString &text) {
    const QString trimmed = trimEnd(text, " \t");
    return trimmed.isEmpty() || QStringLiteral("\n.?!").contains(trimmed.back());
}

QStringList wordsIn(const QString &text) {
    static const QRegularExpression word("[A-Za-z']+");
    QStringList words;
    for (auto it = word.globalMatch(text); it.hasNext();)
        words << it.next().captured().toLower();
    return words;
}

QString capitalizeFirst(const QString &word) {
    return word.isEmpty() ? word : word.left(1).toUpper() + word.mid(1);
}

// "I" is always a capital in English.
QString pronounI(const QString &word) {
    if (word == "i")
        return "I";
    static const QHash<QString, QString> forms{{"i'm", "I'm"}, {"i've", "I've"}, {"i'll", "I'll"}, {"i'd", "I'd"}};
    return forms.value(word.toLower());
}

bool isWordCharacter(QChar c) {
    return c.isLetter() || c == '\'';
}

const QString Punctuation = QStringLiteral(".,!?;:");
// Marks that close what comes before them: never a space in front.
const QString ClosingMarks = QStringLiteral(".,!?;:)]}");

// Double-tap Space ends a sentence only right after a word or a number:
// after "hi, " it would give "hi,. ", and in an empty field a lone ". ".
bool endsWithWordThenSpaces(const std::optional<QString> &text) {
    if (!text)
        return true; // can't see the field: keep the old behaviour
    const QString trimmed = trimEnd(*text, " ");
    if (trimmed.size() == text->size() || trimmed.isEmpty())
        return false;
    const QChar last = trimmed.back();
    return last.isLetterOrNumber() || last == '\'' || last == '"' || last == ')';
}

} // namespace

Backend::Backend(Dictionary &dictionary, Personal &personal, QObject *parent)
    : QObject(parent), m_dictionary(dictionary), m_personal(personal) {
    m_elapsed.start();
    m_clock = [this] { return m_elapsed.elapsed(); };
}

QString Backend::language() const {
    return m_dictionary.language();
}

void Backend::setLanguage(const QString &code) {
    if (code == m_dictionary.language())
        return;
    m_dictionary.setLanguage(code);
    emit languageChanged();
    refresh();
}

void Backend::cycleLanguage() {
    const QStringList codes = Dictionary::languages();
    setLanguage(codes.value((codes.indexOf(language()) + 1) % codes.size()));
}

void Backend::setStatus(const QString &status, bool error) {
    if (status == m_status && error == m_statusIsError)
        return;
    m_status = status;
    m_statusIsError = error;
    emit statusChanged();
}

bool Backend::password() const {
    return m_sink && m_sink->isPassword();
}

QStringList Backend::personalWords() const {
    return m_personal.allWords();
}

// Apps can report the field a beat late, before the keyboard's last text
// landed ("Testing " sent, "" or "Testing" reported). For half a second
// after sending, a report that ends partway through what was just sent is
// completed with the rest of it, so auto-shift and sentence-start capitals
// read the field as it really is. After that the field is believed again.
std::optional<QString> Backend::before() const {
    if (!m_sink)
        return std::nullopt;
    const auto text = m_sink->textBeforeCursor();
    if (!text || m_sent.isEmpty() || now() - m_lastSendAt >= 500 || text->endsWith(m_sent))
        return text;
    // Down to nothing of it having landed. (An empty field can come as a null
    // string, which endsWith() says doesn't end with anything.)
    for (int keep = m_sent.size() - 1; keep > 0; --keep)
        if (text->endsWith(m_sent.left(keep)))
            return *text + m_sent.mid(keep);
    return *text + m_sent;
}

void Backend::noteSent(const QString &text) {
    if (now() - m_lastSendAt >= 500)
        m_sent.clear();
    m_sent += text;
    m_lastSendAt = now();
}

void Backend::commit(const QString &text) {
    m_sink->commitText(text);
    noteSent(text);
}

void Backend::erase(int characters) {
    m_sink->deleteBefore(characters);
    // What was sent is no longer a simple tail of the field.
    m_sent.clear();
    m_lastSendAt = now();
}

void Backend::reset() {
    flushHeldLog();
    if (m_modifiers) {
        m_modifiers = 0;
        emit modifiersChanged();
    }
    m_typed.clear();
    m_typedHadUpper = false;
    m_autoSpaced = false;
    m_pending.reset();
    m_lastCorrected.reset();
    m_swipeAlternative.reset();
    m_spaceWord.reset();
    m_lastCommitted.clear();
    m_history.clear();
    if (!m_shiftLock)
        setShift(false, false);
    updateAutoShift();
    refresh();
    emit fieldOpened();
}

bool Backend::wantsNumbers() const {
    return m_sink && m_sink->wantsNumbers();
}

void Backend::contextChanged() {
    // The cursor moved, or the app changed the text: a word in progress
    // that is no longer right before the cursor is over, so its
    // suggestions and Space fixes can't land somewhere else.
    if (!m_typed.isEmpty()) {
        const auto text = before();
        // Apps can report the field a beat late, before the last letters
        // landed ("H" typed, "" reported). That is not a cursor move: within
        // half a second of a letter, a report that ends with the start of
        // the word in progress is ignored, or the word would end and the
        // next letter would be capitalized again ("HEllo").
        bool lateReport = false;
        if (text && now() - m_lastLetterAt < 500) {
            const QString word = m_typed.toLower(), shown = text->toLower();
            for (int keep = word.size() - 1; keep >= 0 && !lateReport; --keep)
                lateReport = keep == 0 ? shown.isEmpty() || !isWordCharacter(shown.back())
                                       : shown.endsWith(word.left(keep));
        }
        if (text && !lateReport && !text->endsWith(m_typed, Qt::CaseInsensitive)) {
            m_typed.clear();
            m_pending.reset();
            m_lastCorrected.reset();
            m_swipeAlternative.reset();
            m_autoSpaced = false;
        }
    }
    updateAutoShift();
    refresh();
}

void Backend::setShift(bool on, bool lock) {
    if (on == m_shiftOn && lock == m_shiftLock)
        return;
    m_shiftOn = on;
    m_shiftLock = lock;
    emit shiftChanged();
}

void Backend::toggleShift() {
    // Double-tap is caps lock; a tap while locked turns it all off.
    const qint64 t = now();
    if (m_shiftLock)
        setShift(false, false);
    else if (t - m_lastShift < 350)
        setShift(true, true);
    else
        setShift(!m_shiftOn, false);
    m_lastShift = t;
}

void Backend::updateAutoShift() {
    if (m_shiftLock || !m_sink || m_sink->isPassword() || !m_sink->wantsAutoCapitalization())
        return;
    // A word in progress is never a sentence start. Apps can report the
    // field's text a beat late, from before the first letter landed, which
    // read as an empty field and capitalized the second letter too ("HEllo").
    if (!m_typed.isEmpty())
        return;
    const auto text = before();
    if (text && isCapitalizeStart(*text))
        setShift(true, false);
}

std::optional<QString> Backend::fieldWordBeforeCursor() const {
    const auto text = before();
    if (!text)
        return std::nullopt;
    int start = text->size();
    while (start > 0 && isWordCharacter(text->at(start - 1)))
        --start;
    if (start == text->size())
        return std::nullopt;
    return text->mid(start);
}

QStringList Backend::lastWordsBeforeCursor() const {
    if (password())
        return {};
    if (const auto text = before()) {
        if (endsSentence(*text))
            return {};
        const QStringList words = wordsIn(*text);
        if (!words.isEmpty())
            return words.mid(std::max<qsizetype>(0, words.size() - 4));
    }
    return m_history;
}

QStringList Backend::contextWordsBeforeCurrent() const {
    if (password())
        return {};
    if (const auto text = before()) {
        int start = text->size();
        while (start > 0 && isWordCharacter(text->at(start - 1)))
            --start;
        const QString head = text->left(start);
        if (endsSentence(head))
            return {};
        const QStringList words = wordsIn(head);
        if (!words.isEmpty())
            return words.mid(std::max<qsizetype>(0, words.size() - 4));
    }
    return m_history.mid(std::max<qsizetype>(0, m_history.size() - 4));
}

QStringList Backend::predictedNext(const QStringList &context) const {
    if (context.isEmpty())
        return {};
    const QString previous = context.last();
    const QString previous2 = context.size() >= 2 ? context[context.size() - 2] : QString();
    // The user's own sentences first, then the language model, then the tables.
    QStringList all = m_personal.learnedNextWords(previous) + m_dictionary.ngramNext(context)
                      + m_dictionary.trigramNext(previous2, previous) + m_dictionary.bigramNext(previous);
    // Then the word-pair model (Dec 2026, from SafePop): the dialogue and
    // book pairs mixed, then the book pairs alone. They can carry a
    // fragment or a name, so only real dictionary words are offered.
    if (m_dictionary.language() == "en") {
        const std::string prev = previous.toLower().toStdString();
        const pairmodel::PairModel &pairs = m_dictionary.pairs();
        for (const auto &list : {pairs.nextWordsMixed(prev), pairs.nextWordsFromBooks(prev)})
            for (const std::string &w : list) {
                const QString word = QString::fromStdString(w);
                if ((word.size() > 1 || word == "a" || word == "i") && m_dictionary.isWord(word))
                    all << word;
            }
    }
    all.removeDuplicates();
    return all.mid(0, 12);
}

QString Backend::capitalizeForSentenceStart(const QString &word, int charactersBeforeWord) const {
    if (word.isEmpty() || m_dictionary.isContractionForm(word) || !m_sink || !m_sink->wantsAutoCapitalization())
        return word;
    const auto text = before();
    if (!text)
        return m_typedHadUpper ? capitalizeFirst(word) : word;
    const QString beforeWord = text->left(text->size() - std::min<qsizetype>(charactersBeforeWord, text->size()));
    return isCapitalizeStart(beforeWord) ? capitalizeFirst(word) : word;
}

// A swiped or picked word follows Shift like typed letters do.
QString Backend::applyShift(const QString &word) {
    if (m_shiftLock)
        return word.toUpper();
    if (m_shiftOn) {
        setShift(false, false);
        return capitalizeFirst(word);
    }
    return word;
}

int Backend::trailingSpaces() const {
    const auto text = before();
    if (!text)
        return 0;
    int n = 0;
    while (n < text->size() && text->at(text->size() - 1 - n) == ' ')
        ++n;
    return n;
}

void Backend::replaceBefore(int characters, const QString &text) {
    erase(characters);
    commit(text);
}

void Backend::learnWord(const QString &word) {
    const bool capitalizedMidSentence = !word.isEmpty() && word[0].isUpper()
                                        && !contextWordsBeforeCurrent().isEmpty()
                                        && m_dictionary.specialCasing(word.toLower()) != word;
    m_personal.noteTyped(word, capitalizedMidSentence);
}

void Backend::recordCommittedWord(const QString &word) {
    if (password())
        return;
    const QString w = word.trimmed().toLower();
    if (w.isEmpty())
        return;
    if (!m_lastCommitted.isEmpty())
        m_personal.notePair(m_lastCommitted, w);
    m_lastCommitted = w;
    m_history << w;
    while (m_history.size() > 4)
        m_history.removeFirst();
}

bool Backend::offerRealWordFix(const QString &word) {
    if (word.size() < 2 || password() || !isAscii(word))
        return false;
    if (std::any_of(word.begin() + 1, word.end(), [](QChar c) { return c.isUpper(); }))
        return false;
    if (!m_dictionary.isWord(word) || m_personal.isPersonal(word))
        return false;
    const QString alternative = m_dictionary.contextualAlternative(word, predictedNext(contextWordsBeforeCurrent()));
    if (alternative.isEmpty())
        return false;
    const QString special = m_dictionary.specialCasing(alternative);
    m_pending = Correction{word, special.isEmpty() ? capitalizeForSentenceStart(alternative, word.size()) : special};
    return true;
}

// The fix Space applies by itself, cased for where it lands, or empty.
// Never in password, e-mail, URL, or terminal fields, and never for a
// capitalized word mid-sentence, which is most likely a name.
QString Backend::confidentFix(const QString &word) const {
    if (word.isEmpty() || password() || !m_sink->wantsAutocorrection())
        return {};
    return casedAutoFix(word, m_dictionary.confidentCorrection(word, m_personal.allWords()));
}

// `fix` cased for where it lands, or empty when Space mustn't swap `word`
// for it by itself.
QString Backend::casedAutoFix(const QString &word, const QString &fix) const {
    if (word.isEmpty() || fix.isEmpty() || password() || !m_sink->wantsAutocorrection()
        || !m_dictionary.mayAutoReplace(word, fix))
        return {};
    if (word[0].isUpper()) {
        const auto text = before();
        if (!text || !isCapitalizeStart(text->left(text->size() - std::min<qsizetype>(word.size(), text->size()))))
            return {};
    }
    const QString special = m_dictionary.specialCasing(fix.toLower());
    const QString cased = !special.isEmpty() ? special : word[0].isUpper() ? capitalizeFirst(fix) : fix;
    return cased == word ? QString() : cased;
}

void Backend::noteTap(double x, double y) {
    m_nextTap = tapdecoder::Point{float(x), float(y)};
}

void Backend::setLetterGeometry(const tapdecoder::Geometry &geometry) {
    m_letterGeometry = geometry;
}

QString Backend::touchModelState() const {
    return QString::fromStdString(m_touchModel.serialize());
}

void Backend::setTouchModelState(const QString &state) {
    m_touchModel = tapdecoder::TouchModel::deserialize(state.toStdString());
}

// Which word the taps behind `word` most likely meant, ported from
// SafePop's TapDecoder: where each finger landed, slips, word frequency,
// the sentence so far and the user's own words. False when the word didn't
// come from taps alone (a swipe, a pasted letter, an accent), in other
// languages, and in password fields.
bool Backend::tapDecode(const QString &word, tapdecoder::Result &result) {
    if (m_tapsBroken || password() || m_taps.size() != size_t(word.size()) || !m_letterGeometry.valid()
        || m_dictionary.language() != "en")
        return false;
    for (qsizetype i = 0; i < word.size(); ++i)
        if (char16_t(m_taps[size_t(i)].letter) != word[i].toLower().unicode())
            return false;
    ensureDecoderWords();
    if (!m_decoder.hasWords())
        return false;
    const QStringList before = contextWordsBeforeCurrent();
    // Word pairs: how likely each word is after the one before it.
    const pairmodel::Probs next = before.isEmpty() ? pairmodel::Probs() : pairProbFor(before.last());
    tapdecoder::PairHints hints;
    hints.nextProb = &next;
    return m_decoder.decode(m_taps, m_touchModel.adjusted(m_letterGeometry), result, personalLower(),
                            tapContext(before), 3, hints);
}

void Backend::ensureDecoderWords() {
    if (m_decoderLanguage == m_dictionary.language())
        return;
    std::vector<std::string> words;
    std::vector<int> ranks;
    for (const QString &w : m_dictionary.swipeWordsLower())
        words.push_back(w.toStdString());
    for (int r : m_dictionary.swipeRanks())
        ranks.push_back(r);
    if (ranks.size() != words.size())
        ranks.clear();
    m_decoder.setWords(words, ranks);
    m_decoderLanguage = m_dictionary.language();
}

std::vector<std::string> Backend::personalLower() const {
    std::vector<std::string> personal;
    for (const QString &p : m_personal.allWords())
        personal.push_back(p.toLower().toStdString());
    return personal;
}

// The words the sentence predicts next, best first, as the decoder wants them.
std::unordered_map<std::string, int> Backend::tapContext(const QStringList &wordsBefore) const {
    std::unordered_map<std::string, int> context;
    for (const QString &p : predictedNext(wordsBefore)) {
        const std::string lower = p.toLower().toStdString();
        if (!context.count(lower))
            context.emplace(lower, int(context.size()));
        if (context.size() >= 8)
            break;
    }
    return context;
}

// The general pairs mixed with the user's own (Dec 2026, Wilson picked
// "learn my word pairs" for SafePop): the word this user usually sends
// after the word before it wins close calls. English only, like the rest
// of the pair model.
pairmodel::Probs Backend::pairProbFor(const QString &previous) const {
    if (m_dictionary.language() != "en" || previous.isEmpty())
        return {};
    const QString prev = previous.toLower();
    const QHash<QString, int> own = m_personal.learnedPairCounts(prev);
    std::unordered_map<std::string, int> counts;
    for (auto it = own.begin(); it != own.end(); ++it)
        counts.emplace(it.key().toStdString(), it.value());
    const pairmodel::PairModel &pairs = m_dictionary.pairs();
    return pairs.blendPairs(pairs.nextProb(prev.toStdString()), counts);
}

// Whole-word fix from context (Dec 2026, from SafePop, where Wilson picked
// "fix the whole word"). `earlier` is the word before `next`, left as
// tapped at its own Space. Once `next` is typed it can make a slip clear:
// "I yell you" -> "I tell you", "teh dog" -> "the dog". The earlier
// word's taps are scored again, now also by how well `next` follows each
// candidate; the bar (ReplacePolicy::shouldReplaceWithNext) is the one
// SafePop tuned so no correct word was changed. Where the field allows
// autocorrection both words are swapped at once and Delete or the left
// slot undoes it, as for any fix; otherwise the fix is only offered in the
// strip. Never on a personal word or in a password field, and only while
// the text before the cursor is still exactly the two words.
// ---- The private typing log ----

void Backend::setTypingLogPath(const QString &path) {
    if (path != m_typingLogPath)
        m_heldLog.reset();
    m_typingLogPath = path;
    if (!path.isEmpty())
        QDir().mkpath(QFileInfo(path).absolutePath());
}

void Backend::noteSwipePath(const QVector<QPointF> &points) {
    m_swipePath.clear();
    if (m_typingLogPath.isEmpty())
        return;
    for (const QPointF &p : points)
        m_swipePath.push_back({float(p.x()), float(p.y())});
}

bool Backend::typingLogOn() const {
    return !m_typingLogPath.isEmpty() && m_sink && !password() && m_sink->wantsLearning()
           && m_letterGeometry.valid();
}

void Backend::holdForLog(bool swiped, const QString &word, std::vector<typinglog::P> points) {
    m_heldLog = HeldLog{swiped, word, std::move(points)};
}

void Backend::flushHeldLog() {
    if (!m_heldLog)
        return;
    const HeldLog held = std::move(*m_heldLog);
    m_heldLog.reset();
    if (m_typingLogPath.isEmpty() || !m_letterGeometry.valid())
        return;
    // Measured from the top-left letter key, in keys.
    typinglog::P origin{1e9f, 1e9f};
    for (int k = 0; k < 26; ++k)
        if (m_letterGeometry.known[k]) {
            origin.x = std::min(origin.x, m_letterGeometry.centre[k].x);
            origin.y = std::min(origin.y, m_letterGeometry.centre[k].y);
        }
    const std::string word = held.word.toStdString();
    const float w = m_letterGeometry.keyWidth, h = m_letterGeometry.keyHeight;
    const std::string line =
        held.swiped ? typinglog::swipeLine(word, held.points, origin, w, h, m_keyboardSize.toStdString(),
                                           m_dictionary.language().toStdString())
                    : typinglog::tapLine(word, held.points, origin, w, h);
    if (!line.empty())
        typinglog::append(m_typingLogPath.toStdString(), line);
}

bool Backend::fixEarlierWord(const SpaceWord &e, const QString &next) {
    if (password() || m_dictionary.language() != "en" || !m_dictionary.isWord(next)
        || m_personal.isPersonal(e.typed))
        return false;
    if (const auto field = fieldWordBeforeCursor(); field && *field != next)
        return false;
    const QString pair = e.typed + ' ' + next;
    const auto text = before();
    if (!text || !text->endsWith(pair))
        return false;
    const QString head = text->left(text->size() - pair.size());
    if (!head.isEmpty() && (head.back().isLetterOrNumber() || head.back() == '\''))
        return false;
    if (e.typed[0].isUpper() && !isCapitalizeStart(head))
        return false;
    ensureDecoderWords();
    if (!m_decoder.hasWords())
        return false;

    const std::string nextLower = next.toLower().toStdString();
    const int nextRank = m_dictionary.rankOf(next.toLower());
    tapdecoder::PairHints hints;
    hints.followRank = nextRank >= 0 ? nextRank : 20000;
    hints.followProb = [this, nextLower](const std::string &candidate) {
        const auto [count, total] = m_personal.pairStats(QString::fromStdString(candidate),
                                                         QString::fromStdString(nextLower));
        return m_dictionary.pairs().blendOne(m_dictionary.pairs().pairProb(candidate, nextLower), count, total);
    };
    // The pairs this word just made were learned as it went in, before
    // anyone could tell it was a typo; counted here, they would vote for
    // the typo itself. Left out of this one check, then put back.
    const QString typedLower = e.typed.toLower(), nextLowerQ = next.toLower();
    const QString prevLower = e.before.isEmpty() ? QString() : e.before.last().toLower();
    const bool hadBefore = !prevLower.isEmpty() && m_personal.pairStats(prevLower, typedLower).first > 0;
    const bool hadAfter = m_personal.pairStats(typedLower, nextLowerQ).first > 0;
    if (hadBefore)
        m_personal.forgetPair(prevLower, typedLower);
    if (hadAfter)
        m_personal.forgetPair(typedLower, nextLowerQ);
    const pairmodel::Probs nextProb = prevLower.isEmpty() ? pairmodel::Probs() : pairProbFor(prevLower);
    hints.nextProb = &nextProb;
    tapdecoder::Result r;
    const bool decoded = m_decoder.decode(e.taps, m_touchModel.adjusted(e.geometry), r, personalLower(),
                                          tapContext(e.before), 3, hints);
    if (hadBefore)
        m_personal.notePair(prevLower, typedLower);
    if (hadAfter)
        m_personal.notePair(typedLower, nextLowerQ);
    if (!decoded)
        return false;
    const QString pick = QString::fromStdString(r.word);
    if (!tapdecoder::ReplacePolicy().shouldReplaceWithNext(r) || pick.compare(e.typed, Qt::CaseInsensitive) == 0
        || !m_dictionary.mayAutoReplace(e.typed, pick))
        return false;
    const QString special = m_dictionary.specialCasing(pick);
    const QString fix = !special.isEmpty() ? special : e.typed[0].isUpper() ? capitalizeFirst(pick) : pick;
    const QString fixedPair = fix + ' ' + next;
    if (m_sink->wantsAutocorrection()) {
        replaceBefore(pair.size(), fixedPair);
        m_lastCorrected = Correction{pair, fixedPair};
        swapCommittedWord(e.typed, fix);
    } else {
        m_pending = Correction{pair, fixedPair};
    }
    return true;
}

// An earlier word was swapped (an undo, or a whole-word fix): puts the new
// word in its place in the recent words and moves the word pairs it was
// part of, so a typo that was fixed, or a fix that was undone, is not
// learned as a pair.
void Backend::swapCommittedWord(const QString &oldWord, const QString &newWord) {
    const QString o = oldWord.trimmed().toLower(), n = newWord.trimmed().toLower();
    if (o.isEmpty() || n.isEmpty() || o == n || password())
        return;
    int i = -1;
    for (int k = int(m_history.size()) - 1; k >= std::max(0, int(m_history.size()) - 3); --k)
        if (m_history[k] == o) {
            i = k;
            break;
        }
    if (i < 0)
        return;
    if (i > 0) {
        m_personal.forgetPair(m_history[i - 1], o);
        m_personal.notePair(m_history[i - 1], n);
    }
    if (i + 1 < m_history.size()) {
        m_personal.forgetPair(o, m_history[i + 1]);
        m_personal.notePair(n, m_history[i + 1]);
    }
    m_history[i] = n;
    if (i == m_history.size() - 1)
        m_lastCommitted = n;
}

// After an undo, the recent words and pairs go back to what was typed (one
// word, or the first of a whole-word fix's two).
void Backend::undoCommittedSwap(const Correction &corrected) {
    const QString a = corrected.replacement, b = corrected.original;
    if (a.contains(' ') && b.contains(' '))
        swapCommittedWord(a.section(' ', 0, 0), b.section(' ', 0, 0));
    else if (!a.contains(' ') && !b.contains(' '))
        swapCommittedWord(a, b);
}

// The word that ended up in the text tells the touch model where this
// user's fingers land on each of its letters.
void Backend::learnTouches(const QString &word) {
    if (m_touchModel.learn(m_taps, word.toLower().toStdString(), m_letterGeometry) && ++m_learnsSinceSave >= 20) {
        m_learnsSinceSave = 0;
        emit touchModelLearned();
    }
}

// The word just typed is complete (Space, Enter, punctuation): fix what is
// always fixed, and suggest what might be a typo. Returns the word as it
// now stands in the field.
QString Backend::finishWord() {
    const QString word = m_typed;
    const auto fieldWord = fieldWordBeforeCursor();
    const QString check = fieldWord.value_or(word);
    const bool wholeWord = !fieldWord || fieldWord->toLower() == word.toLower();

    const QString pronoun = pronounI(word);
    if (wholeWord && !pronoun.isEmpty() && word != pronoun) {
        replaceBefore(word.size(), pronoun);
        return pronoun;
    }
    const QString lower = word.toLower();
    const QString contraction = m_dictionary.contraction(lower);
    const QString special = m_dictionary.specialCasing(lower);
    QString personalCased;
    for (const QString &p : m_personal.allWords())
        if (p.toLower() == lower && p != word) {
            personalCased = p;
            break;
        }

    if (wholeWord && !special.isEmpty() && word != special) {
        replaceBefore(word.size(), special);
        return special;
    }
    if (wholeWord && !personalCased.isEmpty()) {
        replaceBefore(word.size(), personalCased);
        return personalCased;
    }
    if (wholeWord && !contraction.isEmpty()) {
        replaceBefore(word.size(), contraction);
        m_lastCorrected = Correction{word, contraction};
        return contraction;
    }
    const bool innerCapital = std::any_of(check.begin() + std::min<qsizetype>(1, check.size()), check.end(),
                                          [](QChar c) { return c.isUpper(); });
    // Where the fingers landed, when every letter came from a tap
    // (SafePop's touch-aware check, Dec 2026).
    tapdecoder::Result taps;
    const bool tapped = wholeWord && !innerCapital && tapDecode(check, taps);
    const QString tapPick = tapped && taps.changed ? QString::fromStdString(taps.word) : QString();
    const bool tapReplaces = !tapPick.isEmpty() && tapdecoder::ReplacePolicy().shouldReplace(taps);
    if (tapped && !m_dictionary.isWord(check) && !m_personal.isPersonal(check)) {
        // A typo: the taps decide. Space fixes it when the word they point
        // to clearly beats the letters as typed; otherwise the best guess
        // waits in the strip and the letters stay.
        const QString fixed = tapReplaces ? casedAutoFix(check, tapPick) : QString();
        if (!fixed.isEmpty()) {
            replaceBefore(check.size(), fixed);
            m_lastCorrected = Correction{check, fixed};
            learnTouches(fixed);
            return fixed;
        }
        const QString offer = !tapPick.isEmpty() ? tapPick : m_dictionary.bestCorrection(check, m_personal.allWords());
        if (!offer.isEmpty()) {
            const QString offerCasing = m_dictionary.specialCasing(offer);
            m_pending = Correction{check, offerCasing.isEmpty() ? capitalizeForSentenceStart(offer, check.size())
                                                                : offerCasing};
        }
        learnWord(check);
        learnTouches(check);
        return check;
    }
    if (tapped && tapReplaces && !m_personal.isPersonal(check)) {
        // A real word, but the taps landed so far from its keys that
        // another word is overwhelmingly more likely; a tap near a key's
        // centre never gets here. Delete puts it back.
        const QString fixed = casedAutoFix(check, tapPick);
        if (!fixed.isEmpty()) {
            replaceBefore(check.size(), fixed);
            m_lastCorrected = Correction{check, fixed};
            learnTouches(fixed);
            return fixed;
        }
    }
    if (tapped)
        learnTouches(check);
    if (!m_dictionary.isWord(check) && !m_personal.isPersonal(check) && isAscii(check) && !innerCapital) {
        // A clear typo is fixed right away (Wilson, Dec 2026: "only
        // confident fixes, one-tap undo"); the typed word stays in the
        // left slot, and Delete or a tap on it puts it back and learns it.
        const QString fixed = confidentFix(check);
        if (!fixed.isEmpty()) {
            replaceBefore(check.size(), fixed);
            m_lastCorrected = Correction{check, fixed};
            return fixed;
        }
        // Anything less sure is suggested in the strip, never replaced: a
        // tap applies it, and turning it down counts towards learning it.
        const QString correction = m_dictionary.bestCorrection(check, m_personal.allWords());
        if (!correction.isEmpty()) {
            const QString correctionCasing = m_dictionary.specialCasing(correction);
            m_pending = Correction{check, correctionCasing.isEmpty()
                                              ? capitalizeForSentenceStart(correction, check.size())
                                              : correctionCasing};
        }
        learnWord(check);
    } else {
        learnWord(check);
        offerRealWordFix(check);
    }
    return check;
}

void Backend::typeCharacter(const QString &text) {
    if (!m_sink || text.isEmpty())
        return;
    // Shortcuts use the plain key. Shift stays out of them: it is often on
    // by itself at the start of a field, which would turn Ctrl+C into
    // Ctrl+Shift+C.
    if (m_modifiers && sendLatched(text.toLower())) {
        m_nextTap.reset();
        return;
    }
    m_lastCorrected.reset();
    m_swipeAlternative.reset();
    const QChar first = text.front();
    const auto tapAt = std::exchange(m_nextTap, std::nullopt);
    const bool continuesWord = first.isLetter() || (!m_typed.isEmpty() && (first == '\'' || first.isDigit()));

    if (continuesWord) {
        if (m_typed.isEmpty()) {
            m_typedHadUpper = false;
            m_taps.clear();
            m_tapsBroken = false;
        }
        const char16_t lower = first.toLower().unicode();
        if (tapAt && text.size() == 1 && lower >= u'a' && lower <= u'z')
            m_taps.push_back({tapAt->x, tapAt->y, char(lower)});
        else
            m_tapsBroken = true;
        m_pending.reset();
        m_typed += text;
        m_lastLetterAt = now();
        m_typedHadUpper = m_typedHadUpper || first.isUpper();
        commit(text);
        m_autoSpaced = false;
        if (m_shiftOn && !m_shiftLock)
            setShift(false, false);
    } else {
        m_spaceWord.reset();
        if (!m_typed.isEmpty() && !password() && Punctuation.contains(first)) {
            const QString committed = finishWord();
            recordCommittedWord(committed);
        } else {
            m_pending.reset();
        }
        m_typed.clear();
        // "word " + "." reads "word. ": the space a swipe or a pick added
        // moves after the mark.
        if (m_autoSpaced && Punctuation.contains(first) && text.size() == 1) {
            erase(1);
            commit(text + ' ');
        } else if (ClosingMarks.contains(first) && text.size() == 1 && !password()
                   && trailingSpaces() > 0) {
            // A Space typed by hand before a closing mark goes too, as on
            // PressPop: "word ," reads "word,".
            erase(trailingSpaces());
            commit(text);
            m_autoSpaced = false;
        } else {
            commit(text);
            m_autoSpaced = false;
        }
    }
    updateAutoShift();
    refresh();
}

void Backend::space() {
    if (!m_sink || sendLatched("space"))
        return;
    const qint64 t = now();
    // Double-tap Space ends the sentence.
    if (m_typed.isEmpty() && t - m_lastSpace < 400 && !password() && endsWithWordThenSpaces(before())) {
        int spaces = 1;
        if (const auto text = before()) {
            int trailing = 0;
            while (trailing < text->size() && text->at(text->size() - 1 - trailing) == ' ')
                ++trailing;
            if (trailing > 0)
                spaces = trailing;
        }
        erase(spaces);
        commit(". ");
        m_lastSpace = -100000;
        m_pending.reset();
        m_autoSpaced = true;
        updateAutoShift();
        refresh();
        return;
    }
    m_lastSpace = t;
    m_pending.reset();
    if (password()) {
        commit(" ");
        m_typed.clear();
        refresh();
        return;
    }
    if (!m_typed.isEmpty()) {
        // The word before this one, if Space left it as tapped: checked
        // again below, now that this word is known.
        const std::optional<SpaceWord> earlier = std::exchange(m_spaceWord, std::nullopt);
        const QString typed = m_typed;
        QStringList wordsBefore = contextWordsBeforeCurrent();
        const std::vector<tapdecoder::Tap> taps = m_taps;
        const bool tapsWhole = !m_tapsBroken && taps.size() == size_t(typed.size()) && m_letterGeometry.valid();
        const QString committed = finishWord();
        recordCommittedWord(committed);
        const bool leftAsTyped = committed == typed && !m_lastCorrected;
        if (leftAsTyped && earlier && !m_pending && fixEarlierWord(*earlier, committed) && !wordsBefore.isEmpty()
            && m_lastCorrected) {
            wordsBefore.last() = m_lastCorrected->replacement.section(' ', 0, 0).toLower();
            if (m_heldLog && !m_heldLog->swiped)
                m_heldLog->word = m_lastCorrected->replacement.section(' ', 0, 0);
        }
        // The word before is kept now; this one waits for the next.
        flushHeldLog();
        if (tapsWhole && typingLogOn()) {
            std::vector<typinglog::P> points;
            for (const auto &tap : taps)
                points.push_back({tap.x, tap.y});
            holdForLog(false, committed, std::move(points));
        }
        // Keep this word for the same check at the next Space, if it went
        // in exactly as tapped.
        const auto field = fieldWordBeforeCursor();
        if (leftAsTyped && tapsWhole && m_dictionary.language() == "en" && (!field || *field == typed)
            && isAscii(typed) && std::all_of(typed.begin(), typed.end(), [](QChar c) { return c.isLetter(); })
            && std::none_of(typed.begin() + 1, typed.end(), [](QChar c) { return c.isUpper(); })
            && !m_personal.isPersonal(typed))
            m_spaceWord = SpaceWord{typed, taps, m_letterGeometry, wordsBefore};
    }
    commit(" ");
    m_typed.clear();
    m_autoSpaced = false;
    updateAutoShift();
    refresh();
}

bool Backend::tryUndoLastCorrection() {
    if (password() || !m_lastCorrected || !m_typed.isEmpty())
        return false;
    const auto text = before();
    const Correction corrected = *m_lastCorrected;
    QString terminator;
    if (text && text->endsWith(corrected.replacement + ' '))
        terminator = " ";
    else if (text && text->endsWith(corrected.replacement + '\n'))
        terminator = "\n";
    else
        return false;
    replaceBefore(corrected.replacement.size() + 1, corrected.original + terminator);
    // A whole-word fix holds two words ("yell you" -> "tell you"); only
    // the first was changed, so only it is learned.
    m_personal.addManual(corrected.original.section(' ', 0, 0));
    undoCommittedSwap(corrected);
    m_lastCorrected.reset();
    m_spaceWord.reset();
    refresh();
    return true;
}

void Backend::backspace() {
    if (!m_sink)
        return;
    // Deleting straight after a word: it wasn't kept, so it isn't logged.
    if (m_typed.isEmpty())
        m_heldLog.reset();
    if (sendLatched("BackSpace") || tryUndoLastCorrection())
        return;
    m_sink->sendKey(TextSink::Key::BackSpace);
    m_spaceWord.reset();
    m_sent.clear();
    if (!m_typed.isEmpty())
        m_typed.chop(m_typed.size() >= 2 && m_typed.back().isLowSurrogate() ? 2 : 1);
    if (m_taps.size() > size_t(m_typed.size()))
        m_taps.resize(size_t(m_typed.size()));
    m_autoSpaced = false;
    m_swipeAlternative.reset();
    updateAutoShift();
    refresh();
}

void Backend::deleteWord() {
    if (!m_sink)
        return;
    if (m_typed.isEmpty())
        m_heldLog.reset();
    m_spaceWord.reset();
    if (const auto text = before(); text && !text->isEmpty()) {
        // The spaces before the cursor, then the word before them.
        int n = text->size();
        while (n > 0 && text->at(n - 1).isSpace())
            --n;
        while (n > 0 && (text->at(n - 1).isLetterOrNumber() || text->at(n - 1) == '\''))
            --n;
        erase(std::max<qsizetype>(1, text->size() - n));
    } else {
        m_sink->sendKey(TextSink::Key::BackSpace, true);
        m_sent.clear();
    }
    m_typed.clear();
    m_pending.reset();
    m_lastCorrected.reset();
    m_swipeAlternative.reset();
    m_autoSpaced = false;
    updateAutoShift();
    refresh();
}

void Backend::enter() {
    if (!m_sink || sendLatched("Return"))
        return;
    flushHeldLog();
    m_spaceWord.reset();
    m_pending.reset();
    if (!m_typed.isEmpty() && !password())
        recordCommittedWord(finishWord());
    m_sink->sendKey(TextSink::Key::Return);
    noteSent(QStringLiteral("\n"));
    m_typed.clear();
    m_autoSpaced = false;
    updateAutoShift();
    refresh();
}

void Backend::moveCursor(int columns, int lines) {
    if (!m_sink)
        return;
    flushHeldLog();
    m_spaceWord.reset();
    m_sent.clear();
    for (int i = 0; i < std::abs(columns); ++i)
        m_sink->sendKey(columns < 0 ? TextSink::Key::Left : TextSink::Key::Right);
    for (int i = 0; i < std::abs(lines); ++i)
        m_sink->sendKey(lines < 0 ? TextSink::Key::Up : TextSink::Key::Down);
    m_typed.clear();
    m_pending.reset();
    m_lastCorrected.reset();
    m_swipeAlternative.reset();
    m_autoSpaced = false;
    refresh();
}

void Backend::swipeWord(const QString &word, const QStringList &alternatives) {
    if (!m_sink || word.isEmpty())
        return;
    if (!m_typed.isEmpty())
        space();
    flushHeldLog();
    m_spaceWord.reset();
    m_pending.reset();
    m_lastCorrected.reset();

    const QString base = m_dictionary.contraction(word.toLower()).isEmpty() ? word : m_dictionary.contraction(word.toLower());
    QString swiped = pronounI(base);
    if (swiped.isEmpty())
        swiped = m_dictionary.specialCasing(base);
    if (swiped.isEmpty())
        swiped = base;
    const QString committed = applyShift(capitalizeForSentenceStart(swiped, 0));

    // A glide straight after a mark ("Hi," + glide) still gets its space.
    if (const auto text = before(); text && !password() && !text->isEmpty() && Punctuation.contains(text->back()))
        commit(" ");
    commit(password() ? committed : committed + ' ');
    m_autoSpaced = !password();
    if (typingLogOn() && m_swipePath.size() >= 2)
        holdForLog(true, swiped, std::move(m_swipePath));
    m_swipePath.clear();

    // "well" and "we'll" glide the same; offer the other in the strip.
    // Otherwise offer the glide's runner-up word, as Gboard does: one tap
    // swaps it in.
    QString other = m_dictionary.apostropheTwin(word);
    if (other.isEmpty()) {
        for (const QString &alt : alternatives) {
            if (alt.compare(word, Qt::CaseInsensitive) == 0)
                continue;
            const QString altBase = m_dictionary.contraction(alt.toLower()).isEmpty() ? alt : m_dictionary.contraction(alt.toLower());
            QString cased = pronounI(altBase);
            if (cased.isEmpty())
                cased = m_dictionary.specialCasing(altBase);
            other = cased.isEmpty() ? altBase : cased;
            break;
        }
    }
    if (!other.isEmpty() && !password())
        m_swipeAlternative = Correction{committed, capitalizeForSentenceStart(other, committed.size() + 1)};
    else
        m_swipeAlternative.reset();
    recordCommittedWord(committed);
    m_typed.clear();
    updateAutoShift();
    refresh();
}

void Backend::pickSuggestion(int index) {
    if (!m_sink || password())
        return;
    m_spaceWord.reset();
    const QString picked = m_suggestions.value(index);
    if (picked.isEmpty())
        return;
    const auto text = before();

    if (m_pending && m_typed.isEmpty()) {
        const Correction pending = *m_pending;
        m_pending.reset();
        if (index == 0) {
            // Keeping the word as typed teaches it faster.
            m_personal.noteKept(pending.original);
            refresh();
            return;
        }
        if (index == 1) {
            for (const QString &terminator : {QStringLiteral(" "), QStringLiteral("\n")})
                if (text && text->endsWith(pending.original + terminator)) {
                    replaceBefore(pending.original.size() + 1, pending.replacement + terminator);
                    m_lastCorrected = Correction{pending.original, pending.replacement};
                    break;
                }
            refresh();
            return;
        }
        // The third slot is a predicted next word, picked as usual below.
    }

    if (index == 0 && m_lastCorrected && m_typed.isEmpty() && picked == m_lastCorrected->original) {
        tryUndoLastCorrection();
        return;
    }
    if (index == 0 && m_swipeAlternative && m_typed.isEmpty() && picked == m_swipeAlternative->replacement) {
        const Correction alternative = *m_swipeAlternative;
        m_swipeAlternative.reset();
        if (text && text->endsWith(alternative.original + ' ')) {
            replaceBefore(alternative.original.size() + 1, alternative.replacement + ' ');
            if (m_heldLog && m_heldLog->swiped)
                m_heldLog->word = alternative.replacement;
            if (!m_history.isEmpty())
                m_history.last() = alternative.replacement.toLower();
            m_lastCommitted = alternative.replacement.toLower();
        }
        refresh();
        return;
    }

    if (!m_typed.isEmpty()) {
        if (index == 0 && picked == m_typed) {
            m_personal.noteKept(m_typed);
            commit(" ");
            recordCommittedWord(m_typed);
        } else {
            const int characters = fieldWordBeforeCursor().value_or(m_typed).size();
            const QString contraction = m_dictionary.contraction(picked.toLower());
            QString word = pronounI(contraction.isEmpty() ? picked : contraction);
            if (word.isEmpty())
                word = contraction.isEmpty() ? picked : contraction;
            word = capitalizeForSentenceStart(word, characters);
            if (m_typedHadUpper)
                word = capitalizeFirst(word);
            replaceBefore(characters, word + ' ');
            m_autoSpaced = true;
            recordCommittedWord(word);
        }
        m_typed.clear();
    } else {
        // A predicted next word.
        if (text && !text->isEmpty() && !text->back().isSpace())
            commit(" ");
        const QString word = applyShift(capitalizeForSentenceStart(picked, 0));
        commit(word + ' ');
        m_autoSpaced = true;
        recordCommittedWord(word);
    }
    updateAutoShift();
    refresh();
}

void Backend::refresh() {
    QStringList next{"", "", ""};
    if (password()) {
        if (next != m_suggestions) {
            m_suggestions = next;
            emit suggestionsChanged();
        }
        return;
    }
    const QString word = m_typed;
    const QStringList personal = m_personal.allWords();
    const QStringList predicted = word.isEmpty() ? predictedNext(lastWordsBeforeCursor())
                                  : word.size() >= 2 ? predictedNext(contextWordsBeforeCurrent())
                                                     : QStringList();
    if (word.isEmpty()) {
        const QStringList last = lastWordsBeforeCursor();
        m_previousWord = last.isEmpty() ? QString() : last.last();
        m_contextWords = predicted;
    }
    const QStringList nextWords = word.isEmpty() ? predicted.mid(0, 2) : QStringList();
    QStringList completions = word.size() >= 2 ? m_dictionary.completions(word, personal, predicted) : QStringList();
    if (word.size() >= 3 && completions.size() < 2) {
        const QString fix = m_dictionary.bestCorrection(word, personal, predicted);
        if (!fix.isEmpty() && !completions.contains(fix))
            completions << fix;
    }

    // Offers about the last word stay only while the cursor is still right
    // after it.
    const auto text = before();
    auto stillAfter = [&](const QString &w) {
        return !text || text->endsWith(w + ' ') || text->endsWith(w + '\n');
    };
    if (!word.isEmpty() || (m_swipeAlternative && !stillAfter(m_swipeAlternative->original)))
        m_swipeAlternative.reset();
    if (!word.isEmpty() || (m_pending && !stillAfter(m_pending->original)))
        m_pending.reset();
    if (m_lastCorrected && !stillAfter(m_lastCorrected->replacement))
        m_lastCorrected.reset();

    if (m_pending && word.isEmpty()) {
        next = {m_pending->original, m_pending->replacement, nextWords.value(0)};
    } else if (word.isEmpty()) {
        QString left;
        if (m_lastCorrected)
            left = m_lastCorrected->original;
        else if (m_swipeAlternative)
            left = m_swipeAlternative->replacement;
        next = {left, nextWords.value(0), nextWords.value(1)};
    } else {
        next = {word, completions.value(0), completions.value(1)};
    }
    if (next != m_suggestions) {
        m_suggestions = next;
        emit suggestionsChanged();
    }
}

bool Backend::sendLatched(const QString &key) {
    if (!m_modifiers || !m_sink)
        return false;
    m_sink->sendCombo(key, m_modifiers);
    m_sent.clear();
    m_modifiers = 0;
    emit modifiersChanged();
    // Whatever the shortcut did, the word in progress is over.
    m_typed.clear();
    m_pending.reset();
    m_autoSpaced = false;
    refresh();
    return true;
}

void Backend::toggleModifier(int modifier) {
    m_modifiers ^= modifier;
    emit modifiersChanged();
}

void Backend::controlKey(const QString &key) {
    if (!m_sink)
        return;
    if (sendLatched(key))
        return;
    m_sink->sendCombo(key, 0);
    m_sent.clear();
    m_typed.clear();
    m_pending.reset();
    m_autoSpaced = false;
    refresh();
}
