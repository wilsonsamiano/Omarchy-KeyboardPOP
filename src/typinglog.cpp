#include "typinglog.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <random>
#include <regex>
#include <sstream>
#include <unordered_set>

namespace typinglog {

bool isPlainWord(const std::string &word) {
    if (word.empty() || word.size() > 40)
        return false;
    return std::all_of(word.begin(), word.end(),
                       [](char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '\''; });
}

namespace {

std::string fmt(float v) {
    const float r = std::round(v * 100.f) / 100.f;
    if (r == 0.f)
        return "0";
    char buf[32];
    std::snprintf(buf, sizeof buf, "%.2f", double(r));
    std::string s = buf;
    while (!s.empty() && s.back() == '0')
        s.pop_back();
    if (!s.empty() && s.back() == '.')
        s.pop_back();
    return s;
}

std::string lower(std::string s) {
    for (char &c : s)
        if (c >= 'A' && c <= 'Z')
            c = char(c - 'A' + 'a');
    return s;
}

std::string clean(const std::string &s) {
    std::string out;
    for (char c : s)
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_')
            out += c;
    return out.empty() ? "full" : out;
}

std::vector<std::string> split(const std::string &s, char sep) {
    std::vector<std::string> out;
    std::string cur;
    for (char c : s) {
        if (c == sep) {
            out.push_back(cur);
            cur.clear();
        } else {
            cur += c;
        }
    }
    out.push_back(cur);
    return out;
}

} // namespace

std::string normalize(const std::vector<P> &points, P origin, float keyW, float keyH, int max) {
    if (keyW <= 0 || keyH <= 0 || points.empty() || max < 2)
        return {};
    std::vector<P> src;
    if (int(points.size()) <= max) {
        src = points;
    } else {
        const float step = float(points.size() - 1) / float(max - 1);
        for (int i = 0; i < max; ++i)
            src.push_back(points[std::clamp<size_t>(size_t(std::lround(i * step)), 0, points.size() - 1)]);
    }
    std::string out;
    for (const P &p : src) {
        if (!out.empty())
            out += ' ';
        out += fmt((p.x - origin.x) / keyW) + ',' + fmt((p.y - origin.y) / keyH);
    }
    return out;
}

std::string tapLine(const std::string &word, const std::vector<P> &taps, P origin, float keyW, float keyH) {
    if (!isPlainWord(word) || taps.size() != word.size())
        return {};
    const std::string pts = normalize(taps, origin, keyW, keyH);
    return pts.empty() ? std::string() : "t\t" + lower(word) + '\t' + pts;
}

std::string swipeLine(const std::string &word, const std::vector<P> &path, P origin, float keyW, float keyH,
                      const std::string &size, const std::string &lang) {
    if (!isPlainWord(word) || path.size() < 2)
        return {};
    const std::string pts = normalize(path, origin, keyW, keyH, MaxPathPoints);
    return pts.empty() ? std::string()
                       : "s\t" + lower(word) + '\t' + clean(size) + '\t' + clean(lang) + '\t' + pts;
}

bool append(const std::string &path, const std::string &line) {
    std::string one = line;
    std::replace(one.begin(), one.end(), '\n', ' ');
    {
        std::ofstream out(path, std::ios::app);
        if (!out)
            return false;
        out << one << '\n';
        if (!out)
            return false;
    }
    // About 60 bytes a line: trim once the file is well past the cap.
    std::ifstream in(path, std::ios::ate);
    if (in && in.tellg() > std::streamoff(MaxLines) * 90) {
        in.close();
        auto all = lines(path);
        if (int(all.size()) > MaxLines) {
            std::ofstream out(path, std::ios::trunc);
            for (size_t i = all.size() - MaxLines; i < all.size(); ++i)
                out << all[i] << '\n';
        }
    }
    return true;
}

std::vector<std::string> lines(const std::string &path) {
    std::vector<std::string> out;
    std::ifstream in(path);
    std::string line;
    while (std::getline(in, line))
        if (!line.empty())
            out.push_back(line);
    return out;
}

std::pair<int, int> counts(const std::vector<std::string> &all) {
    int t = 0, s = 0;
    for (const std::string &l : all) {
        t += l.rfind("t\t", 0) == 0;
        s += l.rfind("s\t", 0) == 0;
    }
    return {t, s};
}

std::vector<std::string> swipeExport(const std::vector<std::string> &all,
                                     const std::function<bool(const std::string &)> &isDictionaryWord,
                                     const std::unordered_set<std::string> &skipNames, unsigned seed) {
    static const std::regex pathShape("^-?[0-9.]+,-?[0-9.]+( -?[0-9.]+,-?[0-9.]+)*$");
    std::vector<std::string> out;
    std::unordered_set<std::string> seen;
    for (const std::string &l : all) {
        const auto parts = split(l, '\t');
        if (parts.size() != 5 || parts[0] != "s")
            continue;
        const std::string &word = parts[1];
        if (!isPlainWord(word) || word.size() < 2 || skipNames.count(word) || !isDictionaryWord(word))
            continue;
        if (!std::regex_match(parts[4], pathShape))
            continue;
        std::string row = word + '\t' + parts[2] + '\t' + parts[3] + '\t' + parts[4];
        if (seen.insert(row).second)
            out.push_back(std::move(row));
    }
    std::mt19937 rnd(seed);
    std::shuffle(out.begin(), out.end(), rnd);
    return out;
}

std::string exportText(const std::vector<std::string> &rows) {
    std::string out = "# KeyboardPOP swipe data export\n"
                      "# Each line: word, keyboard size, language, then the swipe path.\n"
                      "# Path points are in key units from the top-left letter key\n"
                      "# (1.0 = one key across or one row down).\n"
                      "# Only dictionary words. No names, numbers, passwords, sentences,\n"
                      "# word order, times, app names or device IDs.\n";
    for (const std::string &r : rows)
        out += r + '\n';
    return out;
}

} // namespace typinglog
