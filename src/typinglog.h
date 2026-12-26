#pragma once

#include <functional>
#include <string>
#include <unordered_set>
#include <vector>

// The private typing log and "export my swipe data", ported from SafePop
// (Dec 2026). Plain C++, no Qt, so the tests can check it directly.
//
// The log is off until the user turns it on (`keyboardpop typing-log on`).
// When on, each word typed in an ordinary text field adds one line to a
// file in ~/.local/state/keyboardpop on this computer:
//
//   t <tab> word <tab> x,y x,y ...                    (a tapped word)
//   s <tab> word <tab> size <tab> lang <tab> x,y ...  (a glided word)
//
// Points are in key units (one key across, one row down) from the top-left
// letter key, so the log doesn't depend on the screen. No times, no app or
// field names. Password, PIN, e-mail, web address, phone, number, name,
// date and terminal fields are never logged. Nothing here uses the network:
// the only way anything leaves is swipeExport, which the user saves to a
// file, looks over and shares themselves.
namespace typinglog {

constexpr int MaxLines = 20000;
constexpr int MaxPathPoints = 48;

struct P {
    float x = 0, y = 0;
};

// Letters and apostrophes only, 1 to 40 of them.
bool isPlainWord(const std::string &word);

// Pixels to "x,y x,y" in key units from `origin`, thinned evenly to at
// most `max` points (first and last kept).
std::string normalize(const std::vector<P> &points, P origin, float keyW, float keyH, int max = 1 << 30);

// One log line, or "" when the word or points don't qualify.
std::string tapLine(const std::string &word, const std::vector<P> &taps, P origin, float keyW, float keyH);
std::string swipeLine(const std::string &word, const std::vector<P> &path, P origin, float keyW, float keyH,
                      const std::string &size, const std::string &lang);

// Adds a line, keeping the newest MaxLines.
bool append(const std::string &path, const std::string &line);
std::vector<std::string> lines(const std::string &path);
// Tapped and glided words in the log.
std::pair<int, int> counts(const std::vector<std::string> &lines);

// The swipe-data export: glided words only, only dictionary words of two
// letters or more that are not on the names list, each exact line once,
// in shuffled order (so no sentences or word order survive).
std::vector<std::string> swipeExport(const std::vector<std::string> &lines,
                                     const std::function<bool(const std::string &)> &isDictionaryWord,
                                     const std::unordered_set<std::string> &skipNames, unsigned seed);
// The whole export file: a plain header, then one glide a line.
std::string exportText(const std::vector<std::string> &rows);

} // namespace typinglog
