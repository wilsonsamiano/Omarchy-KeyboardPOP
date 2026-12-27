//! The language of the few texts on the keyboard, which is the one that Omarchy is set to

use crate::json::Json;
use std::fs;
use std::path::PathBuf;

pub const OPENS_BY_ITSELF: &str = "KeyboardPOP opens by itself when you tap a text field.";
pub const VIRTUAL_KEYBOARD: &str = "Typing into the focused window. Another input method (like fcitx5) is running, so KeyboardPOP can't open by itself on text fields.";
pub const CAN_NOT_TYPE: &str = "This compositor has no virtual keyboard support, so KeyboardPOP can't type.";
pub const SPACE: &str = "space";

const TEXTS: [(&str, &str); 6] = [
    ("de", include_str!("i18n/de.json")),
    ("es", include_str!("i18n/es.json")),
    ("fil", include_str!("i18n/fil.json")),
    ("fr", include_str!("i18n/fr.json")),
    ("pt", include_str!("i18n/pt.json")),
    ("pt-BR", include_str!("i18n/pt-BR.json")),
];

pub struct Language {
    file: PathBuf,
    code: String,
    /// The texts of the region first, then those of the language
    texts: Vec<Json>,
}

/// One code on the first line; anything else, or no file, is English.
fn code_in(text: &str) -> String {
    let code = text.lines().next().unwrap_or_default().trim();
    let (language, region) = code.split_once('-').unwrap_or((code, "XX"));
    let valid = (2..=3).contains(&language.len()) && language.bytes().all(|c| c.is_ascii_lowercase()) && region.len() == 2 && region.bytes().all(|c| c.is_ascii_alphabetic());
    if valid { code.to_string() } else { "en".into() }
}

impl Language {
    pub fn new(file: PathBuf) -> Self {
        let mut language = Self { file, code: "en".into(), texts: Vec::new() };
        language.look();
        language
    }

    /// Reads the setting again.
    pub fn look(&mut self) {
        let code = code_in(&fs::read_to_string(&self.file).unwrap_or_default());
        if code != self.code {
            let base = code.split('-').next().unwrap_or_default();
            let of = |code: &str| TEXTS.iter().find(|texts| texts.0 == code).and_then(|texts| Json::parse(texts.1));
            self.texts = [Some(code.as_str()), Some(base).filter(|base| *base != code)].into_iter().flatten().filter_map(of).collect();
            self.code = code;
        }
    }

    /// The text in this language, or in English where there is none
    pub fn say<'a>(&'a self, english: &'a str) -> &'a str {
        self.texts.iter().map(|texts| texts.text(english)).find(|text| !text.is_empty()).unwrap_or(english)
    }

    pub fn right_to_left(&self) -> bool {
        ["ar", "he", "fa", "ur"].contains(&self.code.split('-').next().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_is_in_every_language() {
        for (code, texts) in TEXTS {
            let texts = Json::parse(texts).unwrap();
            for english in [OPENS_BY_ITSELF, VIRTUAL_KEYBOARD, CAN_NOT_TYPE, SPACE] {
                // The one of a region only has what is different there.
                assert!(code.contains('-') || !texts.text(english).is_empty(), "{code}: {english}");
            }
        }
    }

    #[test]
    fn follows_the_file() {
        assert_eq!(["es\n", "pt-BR", "", "../x", "ES", "english"].map(code_in), ["es", "pt-BR", "en", "en", "en", "en"]);
        let file = std::env::temp_dir().join(format!("keyboardpop-language-{}", std::process::id()));
        let _ = fs::remove_file(&file);
        let mut language = Language::new(file.clone());
        assert_eq!(language.say(SPACE), "space");
        for (code, space) in [("es", "espacio"), ("pt-BR", "espaço"), ("ja", "space"), ("ar", "space")] {
            fs::write(&file, code).unwrap();
            language.look();
            assert_eq!(language.say(SPACE), space);
            assert_eq!(language.right_to_left(), code == "ar");
        }
        let _ = fs::remove_file(&file);
    }
}
