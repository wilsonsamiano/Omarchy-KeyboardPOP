//! Drawing with Cairo and Pango. What is on the keyboard is a list of parts; only those that are different from
//! the picture before are drawn again.

use crate::geometry::{Point, Rect, point, rect};
use crate::theme::Color;
use std::ffi::{c_char, c_int, c_uint, c_void};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Center,
    /// In the corner at the top right
    TopRight,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub text: String,
    pub area: Rect,
    /// The height of the letters, in points of the screen
    pub size: f64,
    pub color: Color,
    /// A little bolder
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    /// How many lines it may take; what doesn't fit ends in "…". 0: one line that may be wider than the area
    pub lines: u8,
}

impl Text {
    pub fn new(text: impl Into<String>, area: Rect, size: f64, color: Color) -> Self {
        Self { text: text.into(), area, size, color, bold: false, italic: false, align: Align::Center, lines: 0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Filled from the color at the top to the one at the bottom, with the corners (at the top only) rounded
    Box { area: Rect, radius: f64, top: Color, bottom: Color, only_top: bool },
    /// The line around an area, on the inside
    Frame { area: Rect, radius: f64, width: f64, color: Color },
    /// A line with round ends through these points
    Line { points: Vec<Point>, width: f64, color: Color },
    /// The popup above a key: the bubble, a neck, and the lower part of the key, as one shape
    Popup { bubble: Rect, key: Rect, radius: f64, top: Color, bottom: Color },
    Text(Text),
}

impl Shape {
    pub fn solid(area: Rect, radius: f64, color: Color) -> Self {
        Self::Box { area, radius, top: color, bottom: color, only_top: false }
    }
}

/// Things that are drawn together, such as a key
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Nothing is drawn outside of this.
    pub area: Rect,
    pub shapes: Vec<Shape>,
}

/// How much of the end of the trail is bright. This changes with every point that is added.
pub const BRIGHT_POINTS: usize = 20;

fn around(points: &[Point]) -> Option<Rect> {
    let area = points.iter().map(|at| rect(at.x, at.y, 0.0, 0.0)).reduce(Rect::with)?;
    Some(area.inset(-4.0, -4.0))
}

/// Where a trail that became longer has to be drawn again
fn growth(old: &Part, new: &Part) -> Option<Rect> {
    let [Shape::Line { points: before, width: 5.0, .. }, _] = &old.shapes[..] else { return None };
    let [Shape::Line { points: now, width: 5.0, .. }, _] = &new.shapes[..] else { return None };
    now.starts_with(before).then(|| around(&now[before.len().saturating_sub(BRIGHT_POINTS + 1)..]))?
}

/// What has to be drawn again to get from one picture to another
pub fn changes(old: &[Part], new: &[Part]) -> Vec<Rect> {
    let mut areas = Vec::new();
    for i in 0..old.len().max(new.len()) {
        match (old.get(i), new.get(i)) {
            (Some(old), Some(new)) if old == new => {}
            (Some(old), Some(new)) => match growth(old, new) {
                Some(area) => areas.push(area),
                None => areas.extend([old.area, new.area]),
            },
            (old, new) => areas.extend(old.or(new).map(|part| part.area)),
        }
    }
    areas
}

type Cairo = *mut c_void;

/// Draws into memory, with text that is laid out by Pango
pub struct Pen {
    cairo: Cairo,
    layout: *mut c_void,
    font: *mut c_void,
}

impl Pen {
    /// # Safety
    /// `pixels` must have room for `width` by `height` pixels of 4 bytes, and must live longer than this.
    pub unsafe fn new(pixels: *mut u8, width: usize, height: usize, scale: f64) -> Self {
        // SAFETY: the memory is as large as the caller promises. Cairo and Pango never give null here: a failure
        // makes an object that ignores everything.
        unsafe {
            // Format 0: blue, green, red and how solid, each 8 bits; the colors are multiplied by the last one.
            let surface = cairo_image_surface_create_for_data(pixels, 0, width as c_int, height as c_int, width as c_int * 4);
            let cairo = cairo_create(surface);
            cairo_surface_destroy(surface);
            cairo_scale(cairo, scale, scale);
            let layout = pango_cairo_create_layout(cairo);
            let font = pango_font_description_from_string(c"Adwaita Sans,Inter,Sans".as_ptr());
            Self { cairo, layout, font }
        }
    }

    /// Draws the parts that are in these areas, and nothing outside of them.
    pub fn draw(&self, parts: &[Part], areas: &[Rect], scale: f64) {
        // Whole pixels, so that nothing is mixed with what was there before
        let whole = |area: &Rect| {
            let (x, y) = ((area.x * scale).floor() / scale, (area.y * scale).floor() / scale);
            rect(x, y, (area.right() * scale).ceil() / scale - x, (area.bottom() * scale).ceil() / scale - y)
        };
        let areas: Vec<Rect> = areas.iter().map(whole).collect();
        // SAFETY: the object of Cairo lives as long as this one.
        unsafe {
            cairo_save(self.cairo);
            for area in &areas {
                cairo_rectangle(self.cairo, area.x, area.y, area.width, area.height);
            }
            cairo_clip(self.cairo);
            cairo_set_operator(self.cairo, 0); // clear
            cairo_paint(self.cairo);
            cairo_set_operator(self.cairo, 2); // over
        }
        for part in parts.iter().filter(|part| areas.iter().any(|area| area.overlaps(part.area))) {
            // SAFETY: as above
            unsafe {
                cairo_save(self.cairo);
                cairo_rectangle(self.cairo, part.area.x, part.area.y, part.area.width, part.area.height);
                cairo_clip(self.cairo);
            }
            for shape in &part.shapes {
                self.shape(shape);
            }
            // SAFETY: as above
            unsafe { cairo_restore(self.cairo) };
        }
        // SAFETY: as above
        unsafe { cairo_restore(self.cairo) };
    }

    fn round(&self, area: Rect, radius: f64, only_top: bool) {
        use std::f64::consts::FRAC_PI_2;
        let radius = radius.min(area.width / 2.0).min(area.height / 2.0).max(0.0);
        let low = if only_top { 0.0 } else { radius };
        // SAFETY: the object of Cairo lives as long as this one.
        unsafe {
            cairo_new_sub_path(self.cairo);
            for (corner, (x, y, radius)) in [
                (area.x + radius, area.y + radius, radius),
                (area.right() - radius, area.y + radius, radius),
                (area.right() - low, area.bottom() - low, low),
                (area.x + low, area.bottom() - low, low),
            ].into_iter().enumerate() {
                let from = (corner as f64 + 2.0) * FRAC_PI_2;
                cairo_arc(self.cairo, x, y, radius, from, from + FRAC_PI_2);
            }
            cairo_close_path(self.cairo);
        }
    }

    fn color(&self, color: Color) {
        let [r, g, b, a] = color.0;
        // SAFETY: the object of Cairo lives as long as this one.
        unsafe { cairo_set_source_rgba(self.cairo, r, g, b, a) };
    }

    /// Fills the path with a color that changes from top to bottom.
    fn fill(&self, area: Rect, top: Color, bottom: Color) {
        // SAFETY: the pattern is given back after its last use.
        unsafe {
            if top == bottom {
                self.color(top);
                cairo_fill(self.cairo);
                return;
            }
            let pattern = cairo_pattern_create_linear(0.0, area.y, 0.0, area.bottom());
            for (at, color) in [(0.0, top), (1.0, bottom)] {
                let [r, g, b, a] = color.0;
                cairo_pattern_add_color_stop_rgba(pattern, at, r, g, b, a);
            }
            cairo_set_source(self.cairo, pattern);
            cairo_pattern_destroy(pattern);
            cairo_fill(self.cairo);
        }
    }

    /// All its outlines go around the same way, so together they are one shape.
    fn popup(&self, bubble: Rect, key: Rect, radius: f64, down: f64) {
        let moved = |area: Rect| rect(area.x, area.y + down, area.width, area.height);
        self.round(moved(bubble), radius.max(2.0), false);
        let (side, middle) = ((radius + 4.0).min(8.0), key.y + key.height * 0.55 + down);
        let neck = [(bubble.x + side, bubble.bottom() - 1.0 + down), (bubble.right() - side, bubble.bottom() - 1.0 + down), (key.right(), middle), (key.x, middle)];
        // SAFETY: the object of Cairo lives as long as this one.
        unsafe {
            cairo_new_sub_path(self.cairo);
            for (x, y) in neck {
                cairo_line_to(self.cairo, x, y);
            }
            cairo_close_path(self.cairo);
        }
        self.round(moved(rect(key.x, key.y + key.height * 0.4, key.width, key.height * 0.6)), radius, false);
    }

    fn shape(&self, shape: &Shape) {
        match shape {
            Shape::Box { area, radius, top, bottom, only_top } => {
                self.round(*area, *radius, *only_top);
                self.fill(*area, *top, *bottom);
            }
            Shape::Frame { area, radius, width, color } => {
                self.round(area.inset(width / 2.0, width / 2.0), radius - width / 2.0, false);
                self.color(*color);
                // SAFETY: the object of Cairo lives as long as this one.
                unsafe {
                    cairo_set_line_width(self.cairo, *width);
                    cairo_stroke(self.cairo);
                }
            }
            Shape::Line { points, width, color } => {
                self.color(*color);
                // SAFETY: the object of Cairo lives as long as this one.
                unsafe {
                    cairo_new_sub_path(self.cairo);
                    for at in points {
                        cairo_line_to(self.cairo, at.x, at.y);
                    }
                    cairo_set_line_width(self.cairo, *width);
                    cairo_set_line_cap(self.cairo, 1); // round, and round where parts meet
                    cairo_set_line_join(self.cairo, 1);
                    cairo_stroke(self.cairo);
                }
            }
            Shape::Popup { bubble, key, radius, top, bottom } => {
                self.popup(*bubble, *key, *radius, 3.0);
                let shadow = Color::BLACK.alpha(110.0 / 255.0);
                self.fill(*bubble, shadow, shadow);
                self.popup(*bubble, *key, *radius, 0.0);
                self.fill(rect(0.0, bubble.y, 0.0, key.bottom() - bubble.y), *top, *bottom);
            }
            Shape::Text(text) => self.text(text),
        }
    }

    fn text(&self, text: &Text) {
        const UNITS: f64 = 1024.0;
        let wide = (text.area.width * UNITS) as c_int;
        // SAFETY: the objects live as long as this one, and the text goes with its length.
        unsafe {
            pango_font_description_set_absolute_size(self.font, text.size * UNITS);
            pango_font_description_set_weight(self.font, if text.bold { 500 } else { 400 });
            pango_font_description_set_style(self.font, if text.italic { 2 } else { 0 });
            pango_layout_set_font_description(self.layout, self.font);
            pango_layout_set_text(self.layout, text.text.as_ptr().cast(), text.text.len() as c_int);
            pango_layout_set_width(self.layout, if text.lines > 0 { wide } else { -1 });
            pango_layout_set_ellipsize(self.layout, if text.lines > 0 { 3 } else { 0 }); // at the end
            pango_layout_set_height(self.layout, -c_int::from(text.lines.max(1)));
            pango_layout_set_alignment(self.layout, 1); // the lines are centered
            pango_layout_set_wrap(self.layout, 2); // between words, or characters if a word is too long
            pango_cairo_update_layout(self.cairo, self.layout);
            let (mut width, mut height) = (0, 0);
            pango_layout_get_size(self.layout, &mut width, &mut height);
            let (width, height) = (if text.lines > 0 { text.area.width } else { f64::from(width) / UNITS }, f64::from(height) / UNITS);
            let at = match text.align {
                Align::Center => point(text.area.x + (text.area.width - width) / 2.0, text.area.y + (text.area.height - height) / 2.0),
                Align::TopRight => point(text.area.right() - width, text.area.y),
            };
            self.color(text.color);
            cairo_move_to(self.cairo, at.x, at.y);
            pango_cairo_show_layout(self.cairo, self.layout);
        }
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        // SAFETY: nothing uses them after this.
        unsafe {
            pango_font_description_free(self.font);
            g_object_unref(self.layout);
            cairo_destroy(self.cairo);
        }
    }
}

/// The text without its last signs. An emoji or an accent that is made of several characters is one sign.
pub fn without_last_signs(text: &str, signs: usize) -> &str {
    // Enough for what is taken away, so that a long text costs nothing
    let start = text.char_indices().rev().nth(signs * 16 + 32).map_or(0, |(at, _)| at);
    let end = &text[start..];
    let characters: Vec<usize> = end.char_indices().map(|(at, _)| at).collect();
    let mut marks: Vec<c_uint> = vec![0; characters.len() + 1];
    // SAFETY: there is one mark per character and one for the end, as Pango wants it. The text goes with its length.
    unsafe {
        pango_get_log_attrs(end.as_ptr().cast(), end.len() as c_int, -1, pango_language_get_default(), marks.as_mut_ptr(), marks.len() as c_int);
    }
    // Bit 4: the cursor can be here.
    let starts = characters.iter().zip(&marks).rev().filter(|(_, mark)| *mark >> 4 & 1 == 1);
    match signs {
        0 => text,
        _ => &text[..start + starts.map(|(at, _)| *at).nth(signs - 1).unwrap_or(0)],
    }
}

unsafe extern "C" {
    fn cairo_image_surface_create_for_data(pixels: *mut u8, format: c_int, width: c_int, height: c_int, stride: c_int) -> *mut c_void;
    fn cairo_surface_destroy(surface: *mut c_void);
    fn cairo_create(surface: *mut c_void) -> Cairo;
    fn cairo_destroy(cairo: Cairo);
    fn cairo_save(cairo: Cairo);
    fn cairo_restore(cairo: Cairo);
    fn cairo_scale(cairo: Cairo, x: f64, y: f64);
    fn cairo_rectangle(cairo: Cairo, x: f64, y: f64, width: f64, height: f64);
    fn cairo_clip(cairo: Cairo);
    fn cairo_set_operator(cairo: Cairo, operator: c_int);
    fn cairo_paint(cairo: Cairo);
    fn cairo_new_sub_path(cairo: Cairo);
    fn cairo_close_path(cairo: Cairo);
    fn cairo_move_to(cairo: Cairo, x: f64, y: f64);
    fn cairo_line_to(cairo: Cairo, x: f64, y: f64);
    fn cairo_arc(cairo: Cairo, x: f64, y: f64, radius: f64, from: f64, to: f64);
    fn cairo_set_source_rgba(cairo: Cairo, r: f64, g: f64, b: f64, a: f64);
    fn cairo_set_source(cairo: Cairo, pattern: *mut c_void);
    fn cairo_fill(cairo: Cairo);
    fn cairo_stroke(cairo: Cairo);
    fn cairo_set_line_width(cairo: Cairo, width: f64);
    fn cairo_set_line_cap(cairo: Cairo, cap: c_int);
    fn cairo_set_line_join(cairo: Cairo, join: c_int);
    fn cairo_pattern_create_linear(x0: f64, y0: f64, x1: f64, y1: f64) -> *mut c_void;
    fn cairo_pattern_add_color_stop_rgba(pattern: *mut c_void, at: f64, r: f64, g: f64, b: f64, a: f64);
    fn cairo_pattern_destroy(pattern: *mut c_void);
    fn pango_cairo_create_layout(cairo: Cairo) -> *mut c_void;
    fn pango_cairo_update_layout(cairo: Cairo, layout: *mut c_void);
    fn pango_cairo_show_layout(cairo: Cairo, layout: *mut c_void);
    fn pango_font_description_from_string(name: *const c_char) -> *mut c_void;
    fn pango_font_description_set_absolute_size(font: *mut c_void, size: f64);
    fn pango_font_description_set_weight(font: *mut c_void, weight: c_int);
    fn pango_font_description_set_style(font: *mut c_void, style: c_int);
    fn pango_font_description_free(font: *mut c_void);
    fn pango_layout_set_font_description(layout: *mut c_void, font: *const c_void);
    fn pango_layout_set_text(layout: *mut c_void, text: *const c_char, size: c_int);
    fn pango_layout_set_width(layout: *mut c_void, width: c_int);
    fn pango_layout_set_height(layout: *mut c_void, height: c_int);
    fn pango_layout_set_ellipsize(layout: *mut c_void, how: c_int);
    fn pango_layout_set_alignment(layout: *mut c_void, how: c_int);
    fn pango_layout_set_wrap(layout: *mut c_void, how: c_int);
    fn pango_layout_get_size(layout: *mut c_void, width: *mut c_int, height: *mut c_int);
    fn pango_language_get_default() -> *mut c_void;
    fn pango_get_log_attrs(text: *const c_char, size: c_int, level: c_int, language: *mut c_void, marks: *mut c_uint, count: c_int);
    fn g_object_unref(object: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_whole_signs_away() {
        for (text, signs, left) in [
            ("hello", 1, "hell"), ("hello", 9, ""), ("", 1, ""), ("a", 0, "a"), ("ab👍🏽", 1, "ab"), ("ab👨‍👩‍👧", 1, "ab"), ("ab👨‍👩‍👧", 2, "a"),
            ("caf\u{65}\u{301}", 1, "caf"), ("x❤️", 1, "x"), ("x🇪🇸🇫🇷", 1, "x🇪🇸"), ("a\nb", 2, "a"),
        ] {
            assert_eq!(without_last_signs(text, signs), left, "{text:?} {signs}");
        }
        let long = "word ".repeat(1000);
        assert_eq!(without_last_signs(&long, 3).len(), long.len() - 3);
    }

    fn part(x: f64, color: Color) -> Part {
        let area = rect(x, 0.0, 10.0, 10.0);
        Part { area, shapes: vec![Shape::solid(area, 0.0, color)] }
    }

    #[test]
    fn draws_only_what_changed() {
        let (red, blue) = (Color([1.0, 0.0, 0.0, 1.0]), Color([0.0, 0.0, 1.0, 1.0]));
        let old = [part(0.0, red), part(10.0, red)];
        assert!(changes(&old, &old).is_empty());
        assert_eq!(changes(&old, &[part(0.0, red), part(10.0, blue)]), [old[1].area, old[1].area]);
        assert_eq!(changes(&old, &old[..1]), [old[1].area]);

        let mut pixels = vec![9_u8; 20 * 10 * 4];
        // SAFETY: the memory has this size, and lives longer than the pen.
        let pen = unsafe { Pen::new(pixels.as_mut_ptr(), 20, 10, 1.0) };
        pen.draw(&[part(0.0, red), part(10.0, blue)], &[old[1].area], 1.0);
        drop(pen);
        assert_eq!((&pixels[..4], &pixels[9 * 4..11 * 4], &pixels[796..]), (&[9; 4][..], &[9, 9, 9, 9, 255, 0, 0, 255][..], &[255, 0, 0, 255][..]));
    }

    #[test]
    fn a_growing_trail_costs_little() {
        let trail = |count: usize| {
            let points: Vec<Point> = (0..count).map(|i| point(i as f64 * 10.0, 50.0)).collect();
            let end = points[count.saturating_sub(BRIGHT_POINTS)..].to_vec();
            let line = |points, width| Shape::Line { points, width, color: Color::WHITE };
            Part { area: rect(0.0, 0.0, 1000.0, 100.0), shapes: vec![line(points, 5.0), line(end, 6.0)] }
        };
        assert_eq!(changes(&[trail(50)], &[trail(51)]), [rect(286.0, 46.0, 218.0, 8.0)]);
        assert_eq!(changes(&[trail(50)], &[trail(10)]).len(), 2);
    }

    #[test]
    fn writes_text() {
        let mut pixels = vec![0_u8; 100 * 40 * 4];
        // SAFETY: as above
        let pen = unsafe { Pen::new(pixels.as_mut_ptr(), 100, 40, 1.0) };
        let area = rect(0.0, 0.0, 100.0, 40.0);
        pen.draw(&[Part { area, shapes: vec![Shape::Text(Text::new("H", area, 30.0, Color::WHITE))] }], &[area], 1.0);
        drop(pen);
        let lit = |x: usize| (0..40).filter(|y| pixels[(y * 100 + x) * 4 + 3] > 128).count();
        assert!((38..62).any(|x| lit(x) > 15) && (0..30).chain(70..100).all(|x| lit(x) == 0));
    }
}
