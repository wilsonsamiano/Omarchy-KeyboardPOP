#pragma once

#include <QByteArray>
#include <QLocalSocket>
#include <QObject>
#include <QPointF>

class QJsonArray;

// Reports when Wayfire moves the keyboard focus to another window, and
// whether a tap was inside the active one, from its IPC socket (the ipc and
// ipc-rules plugins). Wayland doesn't tell an input method about either. On
// other compositors it stays quiet.
class FocusWatcher : public QObject {
    Q_OBJECT

public:
    explicit FocusWatcher(QObject *parent = nullptr);
    bool connected() const { return m_socket.state() == QLocalSocket::ConnectedState; }

    // Asks whether this point of the screen, in its pixels as rotated and
    // scaled, is on the active window's own content: not its title bar, and
    // not a panel over it. Answered by activeWindowTapped, or not at all.
    void checkTap(const QPointF &point);
    static bool onActiveWindow(const QJsonArray &views, const QPointF &point);

signals:
    void focusMoved();
    void activeWindowTapped();

private:
    void read();
    void send(const QByteArray &request);

    QLocalSocket m_socket;
    QByteArray m_buffer;
    qint64 m_focused = -1;
    QPointF m_tap;
};
