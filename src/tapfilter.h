#pragma once

#include <QPointF>
#include <QRectF>
#include <QString>
#include <QVector>

// Decides whether a tap on the touchscreen was a tap on the focused window,
// the only kind that should bring the keyboard back for a field that already
// has focus. A terminal or a browser keeps a field focused all the time, so
// without this a tap on the bar, the charms, or any panel above the window
// would open the keyboard too.
namespace TapFilter {

// Turns a point on the panel (fractions of its width and height, before any
// rotation) into a fraction of the screen as it is rotated. `transform` is
// the autorotate transform: 0 normal, 1 90°, 2 180°, 3 270° (the same
// mapping as touchswipe and Placement::followFinger).
QPointF panelToScreen(QPointF panel, int transform);

struct Layer {
    QString name;
    QRectF rect;
};

// Layers that are always there and cover much of the screen while letting
// touches through to the windows below (their input regions are small), so
// their rectangles say nothing about where a tap went.
bool isPassThroughLayer(const QString &name);

// True when `point` (screen coordinates) is in the focused window and not on
// a panel opened over it.
bool tapReachesWindow(QPointF point, const QRectF &window, const QVector<Layer> &overlays);

// The check against the running compositor. True when it can't be asked,
// so the keyboard still works without Hyprland.
bool tapReachesFocusedWindow(QPointF panel, int transform);

// The panel (a top or overlay layer that isn't pass-through) under `point`,
// or an empty name when the point is on the windows.
QString panelAt(QPointF point, const QVector<Layer> &overlays);

// Where a finger landed: the screen point and the panel it landed on.
struct Landing {
    QPointF point;
    QString panel;
};

// Asks the compositor which panel a finger landed on. An empty panel when it
// landed on the windows or the compositor can't be asked.
Landing landingAt(QPointF panel, int transform);

} // namespace TapFilter
