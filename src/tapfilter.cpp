#include "tapfilter.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalSocket>
#include <QtGlobal>

namespace TapFilter {

namespace {

// Hyprland's IPC socket: a request in, one JSON reply out.
QJsonDocument hyprland(const QByteArray &request) {
    const QByteArray runtime = qgetenv("XDG_RUNTIME_DIR");
    const QByteArray instance = qgetenv("HYPRLAND_INSTANCE_SIGNATURE");
    if (runtime.isEmpty() || instance.isEmpty())
        return {};
    QLocalSocket socket;
    socket.connectToServer(QString::fromUtf8(runtime + "/hypr/" + instance + "/.socket.sock"));
    if (!socket.waitForConnected(150))
        return {};
    socket.write(request);
    socket.flush();
    QByteArray reply;
    while (socket.waitForReadyRead(150))
        reply += socket.readAll();
    reply += socket.readAll();
    return QJsonDocument::fromJson(reply);
}

QRectF rectOf(const QJsonArray &at, const QJsonArray &size) {
    return QRectF(at.at(0).toDouble(), at.at(1).toDouble(), size.at(0).toDouble(), size.at(1).toDouble());
}

} // namespace

QPointF panelToScreen(QPointF panel, int transform) {
    const double x = panel.x(), y = panel.y();
    switch (transform & 3) {
    case 1: return {1 - y, x};
    case 2: return {1 - x, 1 - y};
    case 3: return {y, 1 - x};
    default: return panel;
    }
}

bool isPassThroughLayer(const QString &name) {
    return name == "omarchy-background" || name == "omarchy-bar" || name == "omarchy-dock"
           || name == "omarchy-notifications" || name.startsWith("keyboardpop");
}

bool tapReachesWindow(QPointF point, const QRectF &window, const QVector<Layer> &overlays) {
    return window.contains(point) && panelAt(point, overlays).isEmpty();
}

namespace {

// The built-in panel, the touchscreen.
QJsonObject builtInMonitor() {
    const QJsonArray monitors = hyprland("j/monitors").array();
    QJsonObject monitor;
    for (const QJsonValue &m : monitors) {
        const QString name = m.toObject().value("name").toString();
        if (monitor.isEmpty() || name.startsWith("eDP") || name.startsWith("DSI"))
            monitor = m.toObject();
        if (name.startsWith("eDP") || name.startsWith("DSI"))
            break;
    }
    return monitor;
}

// A point on the panel in the compositor's (logical) coordinates.
QPointF screenPoint(const QJsonObject &monitor, QPointF panel, int transform) {
    // Monitor sizes are in pixels; windows and layers are in scaled
    // (logical) coordinates.
    const double scale = qMax(0.1, monitor.value("scale").toDouble(1));
    double width = monitor.value("width").toDouble() / scale;
    double height = monitor.value("height").toDouble() / scale;
    if (monitor.value("transform").toInt() & 1)
        std::swap(width, height);
    const QPointF fraction = panelToScreen(panel, transform);
    return QPointF(monitor.value("x").toDouble() + fraction.x() * width,
                   monitor.value("y").toDouble() + fraction.y() * height);
}

// What sits above windows: the top and overlay layers.
QVector<Layer> overlayLayers() {
    QVector<Layer> overlays;
    const QJsonObject layers = hyprland("j/layers").object();
    for (const QJsonValue &perMonitor : layers) {
        const QJsonObject levels = perMonitor.toObject().value("levels").toObject();
        for (const char *level : {"2", "3"}) {
            for (const QJsonValue &l : levels.value(level).toArray()) {
                const QJsonObject o = l.toObject();
                overlays.append({o.value("namespace").toString(),
                                 QRectF(o.value("x").toDouble(), o.value("y").toDouble(),
                                        o.value("w").toDouble(), o.value("h").toDouble())});
            }
        }
    }
    return overlays;
}

} // namespace

bool tapReachesFocusedWindow(QPointF panel, int transform) {
    const QJsonObject monitor = builtInMonitor();
    const QJsonObject window = hyprland("j/activewindow").object();
    if (monitor.isEmpty() || !window.contains("at"))
        return true;
    return tapReachesWindow(screenPoint(monitor, panel, transform),
                            rectOf(window.value("at").toArray(), window.value("size").toArray()), overlayLayers());
}

QString panelAt(QPointF point, const QVector<Layer> &overlays) {
    for (const Layer &layer : overlays) {
        if (!isPassThroughLayer(layer.name) && layer.rect.contains(point))
            return layer.name;
    }
    return {};
}

Landing landingAt(QPointF panel, int transform) {
    const QJsonObject monitor = builtInMonitor();
    if (monitor.isEmpty())
        return {};
    const QPointF point = screenPoint(monitor, panel, transform);
    return {point, panelAt(point, overlayLayers())};
}

} // namespace TapFilter
