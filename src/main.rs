//! KeyboardPOP — a touch keyboard for Wayland with key popups and swipe typing

use keyboardpop::app::{App, personal_file, settings, typing_log_file};
use keyboardpop::dictionary::Dictionary;
use keyboardpop::personal::Personal;
use keyboardpop::system::{catch_stop_signals, user};
use keyboardpop::typinglog::{self, Random};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use std::{env, fs};

const USAGE: &str = "Usage: keyboardpop [command]

Commands:
  toggle   Show the keyboard, or hide it if it's showing (the default)
  show     Show the keyboard
  hide     Hide the keyboard
  quit     Stop the running keyboard
  float    Float the keyboard as a card you can drag around
  micro    Float it as a much smaller card, mainly for gliding
  dock     Dock the keyboard across the bottom of the screen
  split    The same, with a half for each thumb at the sides
  style omarchy|classic  Colors from the Omarchy theme (default), or KeyboardPOP's dark grey
  import <file>  Merge a SafePop/PressPop personal dictionary backup
  export <file>  Save the personal dictionary as a backup
  typing-log on|off|clear  Keep a private log of how you type on this computer (off
           by default); with nothing after it, says whether it is on
  export-swipes <file>  Save your glided words (dictionary words only, shuffled) to
           a file you can look over and share; nothing is sent anywhere
";

/// `physical-key` is sent by the Hyprland config when a key is pressed while the keyboard shows, so a hardware keyboard
/// puts it away.
const COMMANDS: [&str; 14] =
    ["toggle", "show", "hide", "quit", "import", "export", "physical-key", "float", "micro", "dock", "split", "style", "typing-log", "export-swipes"];

fn failed(text: &str) -> ExitCode {
    eprintln!("keyboardpop {text}");
    ExitCode::FAILURE
}

/// The keyboard that is running listens here.
fn socket_file() -> PathBuf {
    env::temp_dir().join(format!("keyboardpop-{}", user()))
}

/// Tells the running keyboard what to do. False when there is none.
fn tell(command: &str) -> bool {
    let Ok(mut socket) = UnixStream::connect(socket_file()) else { return false };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = socket.set_write_timeout(Some(Duration::from_millis(300)));
    if socket.write_all(format!("{command}\n").as_bytes()).is_ok() {
        // It ends the connection when it is done.
        let _ = socket.read(&mut [0; 16]);
    }
    true
}

fn import(file: &str) -> ExitCode {
    let Ok(text) = fs::read_to_string(file) else { return failed(&format!("import: can't read {file}")) };
    let mut personal = Personal::open(personal_file());
    let added = personal.import(&text);
    personal.flush();
    println!("Imported {added} words");
    ExitCode::SUCCESS
}

fn export(file: &str) -> ExitCode {
    match fs::write(file, Personal::open(personal_file()).export()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => failed(&format!("export: can't write {file}")),
    }
}

/// Whether there is a typing log, and what is in it
fn show_typing_log() -> ExitCode {
    let path = typing_log_file();
    let (tapped, glided) = typinglog::counts(&typinglog::lines(&path));
    let on = if settings().on("typingLog") { "on" } else { "off" };
    println!("The typing log is {on}. It holds {tapped} tapped and {glided} glided words, in {} on this computer.", path.display());
    ExitCode::SUCCESS
}

fn export_swipes(file: &str) -> ExitCode {
    let dictionary = Dictionary::new();
    let known = |word: &str| dictionary.is_word(word) && dictionary.special_casing(word).is_none();
    let rows = typinglog::swipe_export(&typinglog::lines(&typing_log_file()), known, &Dictionary::export_skip_names(), Random::new().next());
    if fs::write(file, typinglog::export_text(&rows)).is_err() {
        return failed(&format!("export-swipes: can't write {file}"));
    }
    println!("Saved {} glided words to {file}. Look it over before you share it; nothing was sent anywhere.", rows.len());
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let words: Vec<String> = env::args_os().skip(1).map(|word| word.to_string_lossy().into_owned()).collect();
    let command = words.first().map_or("toggle", String::as_str);
    let argument = words.get(1).map_or("", String::as_str);
    if command == "--help" || command == "-h" {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if !COMMANDS.contains(&command) {
        eprint!("{USAGE}");
        return ExitCode::FAILURE;
    }
    match (command, argument) {
        // Sent on every key, so it does nothing when no keyboard is running.
        ("physical-key", _) => {
            tell(command);
            return ExitCode::SUCCESS;
        }
        ("import" | "export" | "export-swipes", "") => return failed(&format!("{command}: a file is needed")),
        ("import", file) => return import(file),
        ("export", file) => return export(file),
        ("export-swipes", file) => return export_swipes(file),
        ("typing-log", "") => return show_typing_log(),
        ("typing-log", "clear") => {
            let _ = fs::remove_file(typing_log_file());
            println!("The typing log is cleared.");
            return ExitCode::SUCCESS;
        }
        // Saved here too, so it holds even before the keyboard first starts.
        ("typing-log", "on" | "off") => settings().set("typingLog", if argument == "on" { "true" } else { "false" }),
        ("typing-log", _) => return failed("typing-log: on, off or clear"),
        ("style", "omarchy" | "classic") => {}
        ("style", _) => return failed("style: omarchy or classic"),
        _ => {}
    }

    // One keyboard at a time: a second start (the app launcher, a key binding) tells the running one what to do.
    let request = format!("{command} {argument}");
    if tell(request.trim_end()) || command == "quit" {
        return ExitCode::SUCCESS;
    }
    // ("hide" goes on to start the keyboard hidden, which is how it waits at login for a text field.)
    let socket = socket_file();
    let _ = fs::remove_file(&socket);
    let server = match UnixListener::bind(&socket).and_then(|server| server.set_nonblocking(true).map(|()| server)) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("keyboardpop: can't listen on {}: {error}", socket.display());
            return ExitCode::FAILURE;
        }
    };
    let Some(mut app) = App::new(server) else {
        eprintln!("keyboardpop: there is no Wayland desktop");
        let _ = fs::remove_file(&socket);
        return ExitCode::FAILURE;
    };
    catch_stop_signals();
    app.run(if command == "toggle" { "show" } else { request.trim_end() });
    let _ = fs::remove_file(&socket);
    ExitCode::SUCCESS
}
