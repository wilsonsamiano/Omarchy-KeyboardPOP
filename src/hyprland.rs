//! On Hyprland: decides whether a tap on the touchscreen was a tap on the focused window, the only kind that
//! should bring the keyboard back for a field that already has focus. A terminal or a browser keeps a field
//! focused all the time, so without this a tap on the bar, the charms, or any panel above the window would open
//! the keyboard too. (On Wayfire, `focus` does it.)

use crate::geometry::{Point, Rect, point, rect};
use crate::json::Json;
use crate::system::runtime_dir;
use crate::tapgate::turned;
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// A request in, one reply in JSON out. None without Hyprland.
fn ask(request: &str) -> Option<Json> {
    let instance = env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|name| !name.is_empty())?;
    let mut socket = UnixStream::connect(runtime_dir().join("hypr").join(instance).join(".socket.sock")).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(150))).ok()?;
    socket.set_write_timeout(Some(Duration::from_millis(150))).ok()?;
    socket.write_all(request.as_bytes()).ok()?;
    let mut reply = Vec::new();
    // An error is a reply that takes too long; what has come may still be all of it.
    let _ = socket.read_to_end(&mut reply);
    Json::parse(&String::from_utf8_lossy(&reply))
}

/// How round the corners of windows are, with what the theme and the user set
pub fn rounding() -> Option<f64> {
    ask("j/getoption decoration:rounding")?.number("int").filter(|radius| *radius >= 0.0)
}

/// The program of the window with the focus
pub fn focused_process() -> Option<u32> {
    ask("j/activewindow")?.number("pid").filter(|process| *process > 0.0).map(|process| process as u32)
}

/// A layer above the windows
struct Layer {
    name: String,
    area: Rect,
}

/// Layers that are always there and cover much of the screen while letting touches through to the windows below
/// (their input regions are small), so their size says nothing about where a tap went
fn lets_touches_through(name: &str) -> bool {
    ["omarchy-background", "omarchy-bar", "omarchy-dock", "omarchy-notifications"].contains(&name) || name.starts_with("keyboardpop")
}

/// The name of the panel at this point, if it is not on the windows
fn panel_at(at: Point, layers: &[Layer]) -> Option<&str> {
    layers.iter().find(|layer| !lets_touches_through(&layer.name) && layer.area.contains(at)).map(|layer| layer.name.as_str())
}

fn numbers(list: Option<&Json>) -> (f64, f64) {
    let mut numbers = list.map_or(&[][..], Json::list).iter().map(|number| if let Json::Number(number) = number { *number } else { 0.0 });
    (numbers.next().unwrap_or(0.0), numbers.next().unwrap_or(0.0))
}

/// A point on the panel in the coordinates of windows and layers, on the built-in screen, which is the touchscreen
fn on_screen(monitors: &Json, panel: Point, turns: u32) -> Option<Point> {
    let built_in = |monitor: &&Json| ["eDP", "DSI"].iter().any(|kind| monitor.text("name").starts_with(kind));
    let monitor = monitors.list().iter().find(built_in).or(monitors.list().first())?;
    let number = |name| monitor.number(name).unwrap_or(0.0);
    // Sizes of monitors are in pixels; those of windows and layers are after scaling.
    let scale = monitor.number("scale").unwrap_or(1.0).max(0.1);
    let (mut width, mut height) = (number("width") / scale, number("height") / scale);
    if number("transform") as u32 & 1 == 1 {
        std::mem::swap(&mut width, &mut height);
    }
    let part = turned(panel, turns);
    Some(point(number("x") + part.x * width, number("y") + part.y * height))
}

/// What sits above windows: the top and overlay layers
fn layers_in(reply: &Json) -> Vec<Layer> {
    let Json::Object(monitors) = reply else { return Vec::new() };
    let levels = monitors.iter().filter_map(|(_, monitor)| monitor.get("levels"));
    let layers = levels.flat_map(|levels| ["2", "3"].into_iter().filter_map(|level| levels.get(level))).flat_map(Json::list);
    let number = |layer: &Json, name| layer.number(name).unwrap_or(0.0);
    layers.map(|layer| Layer { name: layer.text("namespace").to_string(), area: rect(number(layer, "x"), number(layer, "y"), number(layer, "w"), number(layer, "h")) }).collect()
}

/// True when the tap was on the focused window and not on a panel over it, or when nobody can tell
pub fn tap_reaches_focused_window(panel: Point, turns: u32) -> bool {
    let answer = || {
        let at = on_screen(&ask("j/monitors")?, panel, turns)?;
        let window = ask("j/activewindow")?;
        let ((x, y), (width, height)) = (numbers(Some(window.get("at")?)), numbers(window.get("size")));
        Some(rect(x, y, width, height).contains(at) && panel_at(at, &layers_in(&ask("j/layers")?)).is_none())
    };
    answer().unwrap_or(true)
}

/// The panel that a finger landed on. None when it landed on the windows, or when nobody can tell.
pub fn panel_under(panel: Point, turns: u32) -> Option<String> {
    let at = on_screen(&ask("j/monitors")?, panel, turns)?;
    panel_at(at, &layers_in(&ask("j/layers")?)).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_panel_under_a_touch() {
        let monitors = Json::parse(r#"[{"name":"HDMI-A-1","width":100,"height":100,"scale":1},{"name":"eDP-1","x":100,"y":0,"width":1920,"height":1280,"scale":1.5,"transform":1}]"#).unwrap();
        // Upright: 853 wide and 1280 high
        let at = on_screen(&monitors, point(0.5, 0.0), 1).unwrap();
        assert!((at.x - 953.33).abs() < 0.01 && (at.y - 640.0).abs() < 0.01, "{at:?}");
        let layers = r#"{"eDP-1":{"levels":{"0":[{"namespace":"wallpaper","x":0,"y":0,"w":2000,"h":2000}],"2":[{"namespace":"omarchy-bar","x":0,"y":0,"w":2000,"h":30}],"3":[{"namespace":"charms","x":900,"y":0,"w":100,"h":1280},{"namespace":"keyboardpop","x":0,"y":900,"w":900,"h":300}]}}}"#;
        let layers = layers_in(&Json::parse(layers).unwrap());
        assert_eq!(layers.len(), 3);
        assert_eq!(panel_at(at, &layers), Some("charms"));
        assert_eq!(panel_at(point(200.0, 10.0), &layers), None);
        assert_eq!(panel_at(point(200.0, 1000.0), &layers), None);
        assert_eq!(numbers(Json::parse("[4, 5]").as_ref()), (4.0, 5.0));
        assert!(on_screen(&Json::parse("[]").unwrap(), at, 0).is_none());
    }
}
