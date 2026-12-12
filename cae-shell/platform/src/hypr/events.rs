//! Maintain one desktop snapshot while coalescing changes from the event socket.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{State, read_state, socket_dir, state};

/// A failed connect and a compositor accepting then closing a stream must
/// both wait before retrying. Expose the first failure so startup never
/// sleeps on the UI thread waiting for the event socket to come back.
fn event_streams(path: PathBuf, retry: Duration) -> impl Iterator<Item = Option<UnixStream>> {
    std::iter::once(())
        .chain(std::iter::repeat_with(move || std::thread::sleep(retry)))
        .map(move |()| UnixStream::connect(&path).ok())
}

fn connections() -> impl Iterator<Item = Option<UnixStream>> {
    socket_dir().into_iter().flat_map(|dir| event_streams(dir.join(".socket2.sock"), Duration::from_secs(2)))
}

/// Subscribe before reading the initial state. Any events received during
/// those queries are waiting on the same socket when the worker starts.
pub fn subscribe() -> (State, impl Iterator<Item = State>) {
    let mut streams = connections();
    let first = streams.next().flatten();
    let (initial, complete) = state::snapshot();
    // A missing connection or partial replies need a fresh worker read.
    let seed = (first.is_some() && complete).then(|| initial.clone());
    let sockets = first.into_iter().chain(streams.flatten());
    (initial, updates(sockets, seed))
}

/// The web bar owns no synchronous snapshot. Publish one on every connect.
pub fn watch(on_change: impl FnMut(State)) {
    updates(connections().flatten(), None).for_each(on_change);
}

fn updates(streams: impl Iterator<Item = UnixStream>, mut seed: Option<State>) -> impl Iterator<Item = State> {
    streams.flat_map(move |stream| {
        // Only the first socket can have a snapshot. Later connections
        // must account for changes made during the disconnect.
        let mut last = seed.take();
        let mut events = BufReader::new(stream);
        std::iter::from_fn(move || {
            if let Some(previous) = &mut last {
                if !refresh(&mut events, previous) {
                    return None;
                }
            } else {
                last = Some(read_state());
            }
            last.clone()
        })
    })
}

// Only the kind of read depends on the event name. The event payload
// varies between versions and is never the source of truth.
fn refresh(events: &mut BufReader<UnixStream>, last: &mut State) -> bool {
    const INTERESTING: &[&str] = &[
        "workspace",
        "focusedmon",
        "activewindow",
        // Usually rides along with a change of active window, but not while a
        // layer surface holds the keyboard: then it is all there is.
        "activespecial",
        "openwindow",
        "closewindow",
        "movewindow",
        // Moving a workspace between outputs can change which desktops
        // are exposed without changing the focused workspace.
        "moveworkspace",
        // Either takes a window off the desktop or lays it on.
        "changefloatingmode",
        "fullscreen",
        "createworkspace",
        "destroyworkspace",
        "urgent",
        "windowtitle",
        // An output coming or going means a bar has to be built or closed.
        "monitoradded",
        "monitorremoved",
        // The locks and the layout live in the same payload as the rest.
        "activelayout",
    ];

    while let Some(burst) = next_burst(events, INTERESTING) {
        match burst {
            Burst::Nothing => continue,
            Burst::Retitled => {
                // A background window can change its title repeatedly
                // without changing a pixel of the bar.
                if !state::refresh_title(last) {
                    continue;
                }
            }
            Burst::Moved => {
                let fresh = read_state();
                if fresh == *last {
                    continue;
                }
                *last = fresh;
            }
        }
        return true;
    }
    false
}

/// What a run of event lines can have changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Burst {
    Nothing,
    /// Only windows' titles.
    Retitled,
    /// Anything else the bar draws.
    Moved,
}

fn burst_of(line: &[u8], interesting: &[&str]) -> Burst {
    // Payloads can contain arbitrary title bytes. Only the ASCII event
    // prefix matters, including when a newer version appends a suffix.
    if line.starts_with(b"windowtitle") {
        Burst::Retitled
    } else if interesting.iter().any(|event| line.starts_with(event.as_bytes())) {
        Burst::Moved
    } else {
        Burst::Nothing
    }
}

/// How long the rest of a burst is waited for once its first line is in.
/// Hyprland says one action in several lines — a workspace switch is
/// `workspace`, `workspacev2`, `activewindow`, `activewindowv2` and more —
/// written one after another; each used to cost a full reading of the state.
const BURST: Duration = Duration::from_millis(1);
/// A continuous stream of titles must not hold back a workspace change.
const MAX_BURST: Duration = Duration::from_millis(16);

/// Reads one burst of event lines and says what it can have changed, or
/// nothing once the stream has ended.
fn next_burst(events: &mut BufReader<UnixStream>, interesting: &[&str]) -> Option<Burst> {
    // Only the first line may block. Keep enough bytes for every watched
    // name, even across reads, and discard the title without allocating it.
    let mut prefix = [0; 32];
    debug_assert!(interesting.iter().all(|name| name.len() <= prefix.len()));
    let mut len = 0;
    for byte in events.by_ref().bytes().take(prefix.len()) {
        let byte = byte.ok()?;
        prefix[len] = byte;
        len += 1;
        if matches!(byte, b'>' | b'\n') {
            break;
        }
    }
    if len == 0 {
        return None;
    }
    if prefix[len - 1] != b'\n' {
        events.skip_until(b'\n').ok()?;
    }
    let mut burst = burst_of(&prefix[..len], interesting);
    let start = Instant::now();
    while start.elapsed() < MAX_BURST {
        if events.buffer().is_empty() && !crate::children::readable(events.get_ref(), Some(BURST)) {
            break;
        }
        // Never block a completed change behind a split event. Leave its
        // prefix buffered for the next call's blocking read.
        let Ok(buffer) = events.fill_buf() else { break };
        let Some(end) = buffer.iter().position(|&b| b == b'\n') else { break };
        if burst != Burst::Moved {
            burst = burst.max(burst_of(&buffer[..end], interesting));
        }
        events.consume(end + 1);
    }
    Some(burst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const WATCHED: &[&str] = &["workspace", "activewindow", "windowtitle", "fullscreen"];

    #[test]
    fn invalid_title_bytes_do_not_mask_the_event_name() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        let mut events = BufReader::new(shell);
        hyprland.write_all(b"windowtitle>>win,\xff\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Retitled));
        hyprland.write_all(b"submap>>resize\nactivewindow>>app,\xff\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));
    }

    #[test]
    fn long_payloads_are_skipped_even_when_the_name_spans_reads() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        let mut events = BufReader::with_capacity(4, shell);
        hyprland.write_all(b"windowtitlev2>>win,").unwrap();
        hyprland.write_all(&[0xff; 16 * 1024]).unwrap();
        hyprland.write_all(b"\nworkspace>>3").unwrap();
        drop(hyprland);

        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Retitled));
        // The last line has no newline. EOF still completes that event.
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));
        assert_eq!(next_burst(&mut events, WATCHED), None);
    }

    #[test]
    fn a_split_event_does_not_hold_back_the_previous_change() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        shell.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut events = BufReader::new(shell);
        hyprland.write_all(b"windowtitle>>5\nworksp").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Retitled));
        hyprland.write_all(b"ace>>3\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));
    }

    #[test]
    fn a_seeded_socket_does_not_republish_the_initial_state() {
        let (first, socket) = UnixStream::pair().unwrap();
        drop(first);
        let mut updates = updates(std::iter::once(socket), Some(State::default()));
        assert!(updates.next().is_none());
    }

    #[test]
    fn a_closed_event_stream_waits_before_reconnecting() {
        use std::os::unix::net::UnixListener;

        let path = std::env::temp_dir().join(format!("cae-hypr-{}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let retry = Duration::from_millis(20);
        let mut streams = event_streams(path.clone(), retry).flatten();
        let mut first = BufReader::new(streams.next().unwrap());
        drop(listener.accept().unwrap());
        assert_eq!(next_burst(&mut first, WATCHED), None);
        let start = Instant::now();
        let _second = streams.next().unwrap();
        assert!(start.elapsed() >= retry);
        std::fs::remove_file(path).unwrap();
    }

    /// Everything written before the reader looks is one burst, and costs
    /// one reading of the state whatever it is made of.
    #[test]
    fn a_switch_of_workspace_is_read_once_not_once_a_line() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        hyprland
            .write_all(b"workspace>>2\nworkspacev2>>2,2\nactivewindow>>kitty,fish\nactivewindowv2>>55b0\n")
            .unwrap();
        let mut events = BufReader::new(shell);
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));

        drop(hyprland);
        assert_eq!(next_burst(&mut events, WATCHED), None, "the end of the stream is the end");
    }

    #[test]
    fn a_burst_of_titles_is_only_a_retitling() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        hyprland.write_all(b"windowtitle>>55b0\nwindowtitlev2>>55b0,working\n").unwrap();
        let mut events = BufReader::new(shell);
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Retitled));

        // A title that comes with anything else is read in full.
        hyprland.write_all(b"windowtitlev2>>55b0,done\nfullscreen>>1\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));

        hyprland.write_all(b"submap>>resize\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Nothing));
    }

    /// Lines that come apart in time are bursts of their own, so the second
    /// change is not waited for behind the first.
    #[test]
    fn lines_that_come_apart_are_bursts_of_their_own() {
        let (mut hyprland, shell) = UnixStream::pair().unwrap();
        let mut events = BufReader::new(shell);
        hyprland.write_all(b"windowtitle>>55b0\n").unwrap();
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Retitled));
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            hyprland.write_all(b"workspace>>3\n").unwrap();
        });
        assert_eq!(next_burst(&mut events, WATCHED), Some(Burst::Moved));
    }
}
