#include "focuswatcher.h"

#include <QDir>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QRectF>
#include <QtEndian>

namespace {

QString socketPath() {
    const QString path = qEnvironmentVariable("WAYFIRE_SOCKET");
    if (!path.isEmpty())
        return path;
    const QString display = qEnvironmentVariable("WAYLAND_DISPLAY");
    const QDir runtime(qEnvironmentVariable("XDG_RUNTIME_DIR"));
    if (display.isEmpty() || runtime.path().isEmpty())
        return {};
    const QStringList found = runtime.entryList({"wayfire-" + display + "-*.socket"}, QDir::System);
    return found.isEmpty() ? QString() : runtime.filePath(found.first());
}

QRectF rect(const QJsonValue &value) {
    return {value["x"].toDouble(), value["y"].toDouble(), value["width"].toDouble(), value["height"].toDouble()};
}

} // namespace

FocusWatcher::FocusWatcher(QObject *parent) : QObject(parent) {
    const QString path = socketPath();
    if (path.isEmpty())
        return;
    connect(&m_socket, &QLocalSocket::readyRead, this, &FocusWatcher::read);
    connect(&m_socket, &QLocalSocket::connected, this, [this] {
        send(R"({"method":"window-rules/events/watch","data":{"events":["view-focused"]}})");
    });
    m_socket.connectToServer(path);
}

// Messages are a little-endian 32-bit length followed by that much JSON.
void FocusWatcher::send(const QByteArray &request) {
    const quint32 size = qToLittleEndian(quint32(request.size()));
    m_socket.write(reinterpret_cast<const char *>(&size), sizeof(size));
    m_socket.write(request);
}

void FocusWatcher::checkTap(const QPointF &point) {
    if (!connected())
        return;
    m_tap = point;
    send(R"({"method":"window-rules/list-views","data":{}})");
}

bool FocusWatcher::onActiveWindow(const QJsonArray &views, const QPointF &point) {
    bool inside = false;
    for (const QJsonValue &view : views) {
        if (!view["mapped"].toBool())
            continue;
        const QString layer = view["layer"].toString();
        if (layer == "workspace") {
            if (view["activated"].toBool() && !view["minimized"].toBool())
                inside = rect(view["base-geometry"]).contains(point);
        } else if (layer != "background" && layer != "bottom" && rect(view["bbox"]).contains(point)) {
            return false;
        }
    }
    return inside;
}

void FocusWatcher::read() {
    m_buffer += m_socket.readAll();
    while (m_buffer.size() >= 4) {
        const qsizetype size = qFromLittleEndian<quint32>(m_buffer.constData());
        if (m_buffer.size() < 4 + size)
            return;
        const QJsonDocument reply = QJsonDocument::fromJson(m_buffer.mid(4, size));
        m_buffer.remove(0, 4 + size);
        // Only the window list is an array.
        if (reply.isArray()) {
            if (onActiveWindow(reply.array(), m_tap))
                emit activeWindowTapped();
            continue;
        }
        const QJsonObject message = reply.object();
        if (message["event"].toString() != "view-focused")
            continue;
        // The same window can be reported again; that is not a move.
        const qint64 id = message["view"].toObject()["id"].toInteger(-1);
        if (id == m_focused)
            continue;
        m_focused = id;
        emit focusMoved();
    }
}
