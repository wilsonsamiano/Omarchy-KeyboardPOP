//! ~/.config/keyboardpop/keyboardpop.conf, which has "name=value" lines below "[General]"

use crate::personal::replace_file;
use std::fs;
use std::path::PathBuf;

pub struct Settings {
    path: PathBuf,
}

/// A text that has more than plain characters is in quotes, with \" and \\ in it.
fn unquoted(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')) else { return value.to_string() };
    let (mut text, mut escaped) = (String::new(), false);
    for c in inner.chars() {
        escaped = c == '\\' && !escaped;
        if !escaped {
            text.push(c);
        }
    }
    text
}

fn quoted(value: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/:+ ".contains(c);
    if value.chars().all(plain) && value.trim() == value { value.to_string() } else { format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")) }
}

impl Settings {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn text(&self, name: &str) -> Option<String> {
        let file = fs::read_to_string(&self.path).ok()?;
        let general = file.lines().map(str::trim).skip_while(|line| *line != "[General]").skip(1).take_while(|line| !line.starts_with('['));
        general.filter_map(|line| line.split_once('=')).find(|line| line.0.trim_end() == name).map(|line| unquoted(line.1.trim_start()))
    }

    pub fn on(&self, name: &str) -> bool {
        self.text(name).is_some_and(|text| text == "true" || text == "1")
    }

    pub fn number(&self, name: &str) -> Option<i32> {
        self.text(name)?.parse().ok()
    }

    /// Saves it, and leaves everything else as it is.
    pub fn set(&self, name: &str, value: &str) {
        if self.text(name).as_deref() == Some(value) {
            return;
        }
        let file = fs::read_to_string(&self.path).unwrap_or_default();
        let mut lines: Vec<String> = file.lines().map(String::from).collect();
        let general = lines.iter().position(|line| line.trim() == "[General]").unwrap_or_else(|| {
            lines.insert(0, "[General]".into());
            0
        });
        let end = lines[general + 1..].iter().position(|line| line.trim_start().starts_with('[')).map_or(lines.len(), |at| general + 1 + at);
        let line = format!("{name}={}", quoted(value));
        match lines[general + 1..end].iter().position(|line| line.split_once('=').is_some_and(|line| line.0.trim() == name)) {
            Some(at) => lines[general + 1 + at] = line,
            None => {
                let last = lines[general..end].iter().rposition(|line| !line.trim().is_empty()).unwrap_or(0);
                lines.insert(general + last + 1, line);
            }
        }
        if let Err(error) = replace_file(&self.path, &(lines.join("\n") + "\n")) {
            eprintln!("keyboardpop: can't save {}: {error}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_changes_the_file() {
        let folder = std::env::temp_dir().join(format!("keyboardpop-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let settings = Settings::new(folder.join("keyboardpop.conf"));
        assert_eq!((settings.text("style"), settings.on("floating"), settings.number("floatLeft")), (None, false, None));
        settings.set("floating", "true");
        assert_eq!(fs::read_to_string(&settings.path).unwrap(), "[General]\nfloating=true\n");
        fs::write(&settings.path, "[General]\nfloatLeft=461\nmystery=\"a\\\"b\"\ntouchModel=\"v1;-0.5,0.9\"\n\n[Other]\nstyle=wrong\n").unwrap();
        assert_eq!((settings.text("style"), settings.number("floatLeft")), (None, Some(461)));
        assert_eq!((settings.text("mystery").unwrap(), settings.text("touchModel").unwrap()), ("a\"b".into(), "v1;-0.5,0.9".into()));
        settings.set("touchModel", "v1;1,2;a:\\");
        settings.set("style", "classic");
        assert_eq!(
            fs::read_to_string(&settings.path).unwrap(),
            "[General]\nfloatLeft=461\nmystery=\"a\\\"b\"\ntouchModel=\"v1;1,2;a:\\\\\"\nstyle=classic\n\n[Other]\nstyle=wrong\n"
        );
        assert_eq!(settings.text("touchModel").unwrap(), "v1;1,2;a:\\");
        let _ = fs::remove_dir_all(&folder);
    }
}
