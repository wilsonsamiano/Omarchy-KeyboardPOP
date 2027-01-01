//! What runs in a terminal. In a chat with an AI people write sentences, so typos are corrected like anywhere else; at
//! a prompt for commands every letter stays as it was typed.

use std::fs;

const CHATS: [&str; 14] =
    ["agy", "aider", "amp", "claude", "codex", "copilot", "crush", "cursor-agent", "gemini", "goose", "grok", "ollama", "opencode", "qwen"];
/// These run a program that is named after them.
const RUNNERS: [&str; 5] = ["bun", "deno", "node", "python", "python3"];

fn is_chat(command: &[&str]) -> bool {
    let name = |word: &str| word.rsplit('/').next().unwrap_or_default().to_string();
    let mut words = command.iter().map(|word| name(word));
    let first = words.next().unwrap_or_default();
    // Options of the runner come first.
    let first = if RUNNERS.contains(&first.as_str()) { words.find(|word| !word.starts_with('-')).unwrap_or_default() } else { first };
    CHATS.contains(&first.as_str())
}

/// The process group of a process, and the one that its terminal listens to
fn groups(stat: &str) -> Option<(i32, i32)> {
    // The name comes before these, in brackets, and can have anything in it.
    let mut numbers = stat.rsplit_once(')')?.1.split_whitespace().skip(2);
    Some((numbers.next()?.parse().ok()?, numbers.nth(2)?.parse().ok()?))
}

/// Ashlar Terminal has all its tabs in one process, so it writes down which shell is in sight: "its process, the shell".
fn shell_in_sight(written: &str, terminal: u32) -> Option<u32> {
    let mut numbers = written.split_whitespace().map_while(|number| number.parse().ok());
    (numbers.next()? == terminal).then(|| numbers.next())?
}

/// Somebody is writing to an AI in the terminal window of this process.
pub fn chats(terminal: u32) -> bool {
    let children = |process: u32| {
        let children = fs::read_to_string(format!("/proc/{process}/task/{process}/children")).unwrap_or_default();
        children.split_whitespace().filter_map(|child| child.parse().ok()).collect::<Vec<u32>>()
    };
    let written = std::env::var("XDG_RUNTIME_DIR").ok().and_then(|folder| fs::read_to_string(format!("{folder}/ashlar-terminal.front")).ok());
    let mut left = match written.and_then(|written| shell_in_sight(&written, terminal)) {
        Some(shell) => vec![shell],
        None => children(terminal),
    };
    // More is no longer what somebody types to.
    for _ in 0..64 {
        let Some(process) = left.pop() else { break };
        let listens = fs::read_to_string(format!("/proc/{process}/stat")).ok().and_then(|stat| groups(&stat)).is_some_and(|(own, listening)| own == listening);
        let command = fs::read_to_string(format!("/proc/{process}/cmdline")).unwrap_or_default();
        if listens && is_chat(&command.split('\0').collect::<Vec<_>>()) {
            return true;
        }
        left.extend(children(process));
    }
    false
}

/// The keyboard leaves the next word alone, going by the line before it: `/model`, `!ls`, `main.rs`, `--help`, `@file`.
pub fn is_code(before: &str) -> bool {
    let line = before.rsplit('\n').next().unwrap_or_default();
    line.starts_with(['/', '!']) || line.ends_with(['/', '\\', '.', '-', '_', '@', '$', '~', '#', '=', '`'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_chats_from_commands() {
        for chat in [&["claude"][..], &["/usr/bin/node", "--max-old-space-size=3900", "/home/me/bin/gemini"], &["node", "/x/codex", "-m"], &["/home/me/.local/bin/agy"]] {
            assert!(is_chat(chat), "{chat:?}");
        }
        for other in [&["bash"][..], &["vim", "claude"], &["/bin/bash", "-lc", "ashlar-agents signin claude; echo"], &["python3"], &[""], &["node", "server.js"]] {
            assert!(!is_chat(other), "{other:?}");
        }
        assert_eq!(groups("7224 (cla ) ude) S 7217 7198 7198 34816 7199 4194304"), Some((7198, 7199)));
        assert_eq!(groups("nothing"), None);
        assert!(!chats(std::process::id()));
    }

    #[test]
    fn looks_only_at_the_tab_in_sight() {
        assert_eq!((shell_in_sight("12 345\n", 12), shell_in_sight("12 345", 13)), (Some(345), None));
        assert_eq!((shell_in_sight("", 12), shell_in_sight("12", 12), shell_in_sight("12 x", 12)), (None, None, None));
    }

    #[test]
    fn leaves_commands_and_file_names_alone() {
        for code in ["/", "/model ", "ok\n/", "!ls ", "open main.", "use --", "in src/", "@"] {
            assert!(is_code(code), "{code}");
        }
        for text in ["", "I like ", "\u{fffc}", "and/or ", "done. ", "/model x\nI like "] {
            assert!(!is_code(text), "{text}");
        }
    }
}
