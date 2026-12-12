//! The calculator mode, which is qalc with a timeout.
//!
//! The shell embeds libqalculate through its own plugin; there is no reason
//! to link it here when the binary is already on the machine and a single
//! evaluation costs a few milliseconds.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::children;

const PREVIEW_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_OUTPUT: usize = 64 * 1024;

/// Keep the terminal's argument boundaries and pass the expression as data,
/// even for quoted units like 5' 3" or a leading minus sign.
pub(super) fn interactive<'a>(terminal: &'a [String], expression: &'a str) -> Option<Vec<&'a str>> {
    let expression = expression.trim();
    if expression.is_empty() || expression.contains('\0') {
        return None;
    }
    let mut argv = Vec::with_capacity(terminal.len() + 4);
    argv.extend(terminal.iter().map(String::as_str));
    argv.extend(["qalc", "-i", "--", expression]);
    Some(argv)
}

/// Evaluates an expression, returning what to show and what to copy.
/// The two differ: the display carries the whole `1 + 1 = 2`, the clipboard
/// only wants `2`.
pub fn evaluate(expression: &str) -> Option<(String, String)> {
    let expression = expression.trim();
    if expression.is_empty() {
        return None;
    }

    let mut command = Command::new("qalc");
    command.args(["-t", "-s", "update_exchange_rates 0", "--", expression]);
    Some(match run(command, PREVIEW_TIMEOUT) {
        Ok(result) => {
            let display = format!("{expression} = {result}");
            // qalc can report an error on stdout even when it exits successfully.
            let answer = if result.contains("error: ") { String::new() } else { result };
            (display, answer)
        }
        Err(message) => (format!("error: {message}"), String::new()),
    })
}

fn run(mut command: Command, timeout: Duration) -> Result<String, &'static str> {
    children::bind_to_parent(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "could not start qalc")?;
    let output = preview(&mut child, timeout).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let result = String::from_utf8_lossy(&output);
    let result = result.trim();
    if result.is_empty() {
        return Err("calculator returned no answer");
    }
    Ok(result.to_owned())
}

/// A slow calculation must not tie up a worker, even if it writes a
/// partial result. Use one deadline for all chunks and process exit.
fn preview(child: &mut Child, timeout: Duration) -> Result<Vec<u8>, &'static str> {
    const TIMEOUT: &str = "calculation timed out";
    let start = Instant::now();
    let pipe = child.stdout.as_mut().ok_or("missing calculator output")?;
    let mut output = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let left = timeout.checked_sub(start.elapsed()).ok_or(TIMEOUT)?;
        if !children::readable(pipe, Some(left)) {
            return Err(TIMEOUT);
        }
        let count = pipe.read(&mut chunk).map_err(|_| "could not read calculator output")?;
        if count == 0 {
            break;
        }
        if output.len() + count > MAX_OUTPUT {
            return Err("result too large for a preview");
        }
        output.extend_from_slice(&chunk[..count]);
    }

    // EOF can arrive before qalc exits. A blocking wait here would lose
    // the deadline even though the read itself was bounded.
    loop {
        if let Some(status) = child.try_wait().map_err(|_| "could not wait for calculator")? {
            return if status.success() { Ok(output) } else { Err("calculation failed") };
        }
        if start.elapsed() >= timeout {
            return Err(TIMEOUT);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// qalc says so itself when it cannot make sense of something; the UI colours
/// those differently rather than pretending they are answers.
pub fn is_error(result: &str) -> bool {
    result.contains("error: ") || result.contains("warning: ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_preserves_terminal_arguments_and_quoted_units() {
        let terminal = ["foot", "--title", "Desktop calculator", "-e"].map(String::from);
        let expression = r#"5' 3" to cm"#;
        assert_eq!(
            interactive(&terminal, expression).unwrap(),
            ["foot", "--title", "Desktop calculator", "-e", "qalc", "-i", "--", expression]
        );
        assert!(interactive(&terminal, "  ").is_none());
    }

    #[test]
    fn preview_gives_up_on_a_silent_process() {
        let mut command = Command::new("sleep");
        command.arg("3");
        assert_eq!(run(command, Duration::from_millis(40)), Err("calculation timed out"));
    }

    #[test]
    fn empty_or_failed_previews_never_supply_clipboard_text() {
        for (script, message) in [
            ("printf '  '", "calculator returned no answer"),
            ("echo failed >&2; exit 1", "calculation failed"),
            ("printf 42; echo failed >&2; exit 1", "calculation failed"),
        ] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            assert_eq!(run(command, PREVIEW_TIMEOUT), Err(message));
        }
    }

    #[test]
    fn evaluates_arithmetic() {
        let (display, clipboard) = evaluate("2 + 2").expect("qalc answered");
        assert!(display.starts_with("2 + 2 = "), "{display}");
        assert_eq!(clipboard, "4");
    }

    #[test]
    fn handles_units_the_way_qalc_does() {
        let (_, clipboard) = evaluate("1 km to m").expect("qalc answered");
        assert!(clipboard.contains('m'), "{clipboard}");
    }

    #[test]
    fn an_empty_expression_has_no_answer() {
        assert!(evaluate("").is_none());
        assert!(evaluate("   ").is_none());
    }

    #[test]
    fn qalcs_own_complaints_are_recognised() {
        // qalc is forgiving — it reads `2 +* 2` as 4 — so what matters is
        // that when it does complain, the complaint is spotted rather than
        // shown as an answer.
        assert!(is_error("error: undefined symbol"));
        assert!(is_error("warning: assuming degrees"));
        assert!(!is_error("2 + 2 = 4"));
    }
}
