//! Commands shared by every launcher host.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub fn socket_path() -> PathBuf {
    crate::commands::path("caelestia-launcher.sock")
}

/// Asks a running launcher to toggle. False when there is nothing
/// listening, which is how the caller knows it has to start one.
/// One command, newline-terminated.
///
/// The newline is what lets a client hold the connection open and send
/// again — which the shell does, because spawning this binary to write
/// eight bytes costs forty milliseconds of dynamic linking that the
/// person pressing the key can feel.
pub fn send_control(word: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    write_command(&mut stream, word).is_ok()
}

fn write_command(mut stream: impl std::io::Write, word: &str) -> std::io::Result<()> {
    writeln!(stream, "{}", word.trim_end_matches(['\r', '\n']))
}

/// True when a launcher is already listening. Only a socket nothing
/// answers on is safe to clear: deleting a live one leaves two launchers
/// running, each holding its own webview.
pub fn already_running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}

/// The command-line client and the shell can both open with a query.
#[derive(Debug, PartialEq)]
pub enum Control {
    Show(String),
    Hide,
    Toggle(String),
}

impl Control {
    pub fn parse(line: &str) -> Self {
        let (verb, query) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match verb.trim() {
            "show" => Self::Show(query.to_owned()),
            "hide" => Self::Hide,
            _ => Self::Toggle(query.to_owned()),
        }
    }
}

pub fn listen(mut receive: impl FnMut(Control) + Send + 'static) -> std::io::Result<()> {
    crate::commands::listen(&socket_path(), move |line| receive(Control::parse(line)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_mode_queries_survive_framing() {
        for command in ["show >wallpaper ", "show >calc  1 + 2 ", "toggle \tsearch "] {
            let mut wire = Vec::new();
            write_command(&mut wire, &format!("{command}\r\n")).unwrap();
            assert_eq!(wire, format!("{command}\n").as_bytes());
        }
    }

    #[test]
    fn launcher_modes_keep_spaces_and_unknown_commands_still_toggle() {
        assert_eq!(Control::parse("show >wallpaper "), Control::Show(">wallpaper ".into()));
        assert_eq!(Control::parse("hide unused"), Control::Hide);
        assert_eq!(Control::parse("toggle  a b"), Control::Toggle(" a b".into()));
        assert_eq!(Control::parse("unknown"), Control::Toggle(String::new()));
    }
}
