//! reading and writing JSON.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// None when it is not valid JSON.
    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = Parser { rest: text, depth: 0 };
        let value = parser.value()?;
        parser.rest.trim_start().is_empty().then_some(value)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    /// The text at this key, or "" when there is none
    pub fn text(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Json::Text(text)) => text,
            _ => "",
        }
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        match self.get(key) {
            Some(Json::Number(number)) => Some(*number),
            _ => None,
        }
    }

    /// The true or false at this key; `otherwise` when there is none
    pub fn flag(&self, key: &str, otherwise: bool) -> bool {
        match self.get(key) {
            Some(Json::Bool(flag)) => *flag,
            _ => otherwise,
        }
    }

    /// Changes the value at this key, or adds it at the end.
    pub fn set(&mut self, key: &str, value: Json) {
        if let Json::Object(entries) = self {
            match entries.iter_mut().find(|(name, _)| name == key) {
                Some(entry) => entry.1 = value,
                None => entries.push((key.to_string(), value)),
            }
        }
    }

    /// Text for a file that people read too: every entry on a line of its own
    pub fn pretty(&self) -> String {
        fn write(value: &Json, indent: &str, out: &mut String) {
            let deeper = format!("{indent}  ");
            let (open, close, count) = match value {
                Json::List(items) => ('[', ']', items.len()),
                Json::Object(entries) => ('{', '}', entries.len()),
                _ => (' ', ' ', 0),
            };
            if count == 0 {
                return out.push_str(&value.to_string());
            }
            out.push(open);
            for i in 0..count {
                out.push_str(&format!("{}\n{deeper}", if i > 0 { "," } else { "" }));
                match value {
                    Json::List(items) => write(&items[i], &deeper, out),
                    Json::Object(entries) => {
                        out.push_str(&format!("{}: ", quoted(&entries[i].0)));
                        write(&entries[i].1, &deeper, out);
                    }
                    _ => {}
                }
            }
            out.push_str(&format!("\n{indent}{close}"));
        }
        let mut out = String::new();
        write(self, "", &mut out);
        out + "\n"
    }

    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(items) => items,
            _ => &[],
        }
    }
}

impl std::fmt::Display for Json {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(flag) => write!(f, "{flag}"),
            Json::Number(number) if number.is_finite() => write!(f, "{number}"),
            Json::Number(_) => f.write_str("null"),
            Json::Text(text) => f.write_str(&quoted(text)),
            Json::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    write!(f, "{}{item}", if i > 0 { "," } else { "" })?;
                }
                f.write_str("]")
            }
            Json::Object(entries) => {
                f.write_str("{")?;
                for (i, (key, value)) in entries.iter().enumerate() {
                    write!(f, "{}{}:{value}", if i > 0 { "," } else { "" }, quoted(key))?;
                }
                f.write_str("}")
            }
        }
    }
}

impl From<&str> for Json {
    fn from(text: &str) -> Json {
        Json::Text(text.to_string())
    }
}

impl From<bool> for Json {
    fn from(on: bool) -> Json {
        Json::Bool(on)
    }
}

impl From<f64> for Json {
    fn from(number: f64) -> Json {
        Json::Number(number)
    }
}

/// An object with these entries
pub fn object<const N: usize>(entries: [(&str, Json); N]) -> Json {
    Json::Object(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

/// The text as JSON writes it, with its quotes
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct Parser<'a> {
    rest: &'a str,
    depth: usize,
}

impl Parser<'_> {
    fn skip(&mut self, token: &str) -> Option<()> {
        self.rest = self.rest.trim_start().strip_prefix(token)?;
        Some(())
    }

    fn value(&mut self) -> Option<Json> {
        self.rest = self.rest.trim_start();
        match self.rest.chars().next()? {
            'n' => self.skip("null").map(|()| Json::Null),
            't' => self.skip("true").map(|()| Json::Bool(true)),
            'f' => self.skip("false").map(|()| Json::Bool(false)),
            '"' => self.string().map(Json::Text),
            open @ ('[' | '{') => {
                // Every level uses some of the stack.
                self.depth += 1;
                if self.depth > 100 {
                    return None;
                }
                let value = if open == '[' { self.items() } else { self.entries() };
                self.depth -= 1;
                value
            }
            _ => {
                let end = self.rest.find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'));
                let (number, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
                self.rest = rest;
                number.parse().ok().map(Json::Number)
            }
        }
    }

    fn items(&mut self) -> Option<Json> {
        self.skip("[")?;
        let mut items = Vec::new();
        if self.skip("]").is_some() {
            return Some(Json::List(items));
        }
        loop {
            items.push(self.value()?);
            if self.skip(",").is_none() {
                return self.skip("]").map(|()| Json::List(items));
            }
        }
    }

    fn entries(&mut self) -> Option<Json> {
        self.skip("{")?;
        let mut entries = Vec::new();
        if self.skip("}").is_some() {
            return Some(Json::Object(entries));
        }
        loop {
            let key = self.string()?;
            self.skip(":")?;
            entries.push((key, self.value()?));
            if self.skip(",").is_none() {
                return self.skip("}").map(|()| Json::Object(entries));
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.skip("\"")?;
        let mut out = String::new();
        loop {
            let mut chars = self.rest.chars();
            let c = chars.next()?;
            self.rest = chars.as_str();
            match c {
                '"' => return Some(out),
                '\\' => {
                    let c = chars.next()?;
                    self.rest = chars.as_str();
                    out.push(match c {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'u' => self.escaped()?,
                        c => c,
                    });
                }
                c => out.push(c),
            }
        }
    }

    /// The character after \u; one outside the first 65536 takes two of them.
    fn escaped(&mut self) -> Option<char> {
        let first = self.hex()?;
        if !(0xd800..0xdc00).contains(&first) {
            return Some(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        let Some(rest) = self.rest.strip_prefix("\\u") else { return Some(char::REPLACEMENT_CHARACTER) };
        self.rest = rest;
        let second = self.hex()?.wrapping_sub(0xdc00);
        let code = if second < 0x400 { 0x10000 + ((first - 0xd800) << 10) + second } else { 0xfffd };
        Some(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn hex(&mut self) -> Option<u32> {
        let digits = self.rest.get(..4)?;
        self.rest = &self.rest[4..];
        u32::from_str_radix(digits, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        let text = r#"{"a":[1,-2.5,true,null],"b":{"c":"q\"\\\n é 日 \u0001"},"d":[],"e":{}}"#;
        let value = Json::parse(text).unwrap();
        assert_eq!(value.to_string(), text);
        assert_eq!(value.get("b").unwrap().text("c"), "q\"\\\n é 日 \u{1}");
    }

    #[test]
    fn changes_and_writes_for_people() {
        let mut value = Json::parse(r#"{"a":1,"b":[{"c":"d"},[]]}"#).unwrap();
        value.set("a", 2.0.into());
        value.set("e", "f".into());
        let text = value.pretty();
        assert_eq!(text, "{\n  \"a\": 2,\n  \"b\": [\n    {\n      \"c\": \"d\"\n    },\n    []\n  ],\n  \"e\": \"f\"\n}\n");
        assert_eq!(Json::parse(&text), Some(value));
    }

    #[test]
    fn reads_escapes_and_spaces() {
        assert_eq!(Json::parse(r#" "\ud83c\udf99 \u00e9\/" "#), Some("🎙 é/".into()));
        assert_eq!(Json::parse(" [ 1 , 2 ] ").unwrap().list().len(), 2);
    }

    #[test]
    fn refuses_broken_text() {
        let deep = "[".repeat(5000);
        for bad in ["", "{", "[1,]", "{\"a\"}", "\"x", "tru", "1 2", "\"\\u12", "\"\\u日本\"", "nan", deep.as_str()] {
            assert_eq!(Json::parse(bad), None, "{bad:.20}");
        }
    }
}
