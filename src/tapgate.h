#pragma once

#include <QByteArray>
#include <QPointF>
#include <QtGlobal>

// Decides whether a tap landed on a text field.
//
// A focused field stays focused while the rest of its window is tapped, so
// "a field has focus and the screen was tapped" says nothing about where the
// finger was. Apps do say it, though: when a field is tapped they enable or
// commit their text input again as the finger lifts, which is how they ask
// for a keyboard. Taps on blank space, buttons and lists send nothing.
//
// A window or menu that opens because of a tap may focus a field of its own.
// Nobody tapped that field, so a focus change after the finger lifted rules
// the tap out. (Tapping a field in another window moves the focus when the
// finger goes down, before the tap.)
//
// Some apps commit the old field again while such a window is still opening,
// before the focus moves. A field that is really tapped also answers as the
// finger goes down, so an answer without that is worth holding for longer
// (see answeredPress).
//
// Times are milliseconds on any one steady clock.
class TapGate {
public:
    // How long after the finger lifts an app may take to answer. A field
    // getting focus can be slow the first time. One that already has it
    // answers at once; a later message is an app moving on to a field in a
    // window it is still opening.
    static constexpr qint64 FocusAnswerMs = 400;
    static constexpr qint64 AnswerMs = 100;
    // The app's answer and the tap come over different connections, so the
    // answer can be read slightly ahead of the tap.
    static constexpr qint64 EarlyMs = 15;

    void touchDown() {
        m_tap = Never;
        m_down = true;
        m_answeredPress = false;
    }
    // The field answered between the finger going down and lifting.
    bool answeredPress() const { return m_answeredPress; }
    // Each returns true when the keyboard should open.
    bool tapped(qint64 now) {
        m_tap = now;
        m_down = false;
        return m_signal != Never && now - m_signal <= EarlyMs;
    }
    bool fieldFocused(qint64 now) { return answered(now, FocusAnswerMs); }
    bool fieldSignal(qint64 now) { return answered(now, AnswerMs); }
    // The keyboard focus went to another window.
    void focusMoved() { m_tap = Never; }
    void fieldGone() { m_signal = Never; }

private:
    static constexpr qint64 Never = -1;
    bool answered(qint64 now, qint64 limit) {
        m_signal = now;
        if (m_down)
            m_answeredPress = true;
        return m_tap != Never && now - m_tap <= limit;
    }
    qint64 m_tap = Never, m_signal = Never;
    bool m_down = false, m_answeredPress = false;
};

// The screen's rotation as quarter turns, from what autorotate writes: 0-3
// (Hyprland), or "normal", "90", "180", "270" (Wayfire).
inline int quarterTurns(const QByteArray &text) {
    const int value = text.trimmed().toInt();
    return (value >= 90 ? value / 90 : value) & 3;
}

// A point on the touch panel to where that is on the rotated screen, both as
// fractions of width and height.
inline QPointF turned(const QPointF &p, int turns) {
    switch (turns) {
    case 1: return {1 - p.y(), p.x()};
    case 2: return {1 - p.x(), 1 - p.y()};
    case 3: return {p.y(), 1 - p.x()};
    default: return p;
    }
}
