//! What the shell is told, and what it may ask for.
//!
//! One part of the desktop cannot be drawn from here: the lock screen. It is
//! an `ext-session-lock` surface, and while one is up the compositor shows
//! nothing else — no layer surface of the bar's can appear above it. So the
//! notifications on the lock screen are still the shell's to draw, and the
//! shell's keybinds (`sidebar`, `clearNotifs`) are still the shell's to hear.
//!
//! This is the line between the two: a Unix socket speaking the same contract
//! as the guards' — newline-delimited JSON one way, one command per line the
//! other. A client is sent the whole feed when it connects and again whenever
//! it changes.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{Feed, Notifs, reason};

pub fn socket_path() -> PathBuf {
    crate::commands::path("caelestia-notifs.sock")
}

// Every queued feed shares its notification bodies with the history.
// A subscriber that falls a whole burst behind must reconnect for a fresh
// snapshot. It cannot hold up the desktop or build an unbounded history.
const BACKLOG: usize = 32;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_COMMAND: usize = 4096;

struct Client {
    socket: Arc<UnixStream>,
    send: mpsc::SyncSender<Feed>,
}
type Clients = Arc<Mutex<Vec<Client>>>;

fn subscribe(notifs: &Notifs) -> Clients {
    let clients: Clients = Arc::default();
    let listening = clients.clone();
    notifs.on_change(move |feed| {
        if let Ok(mut clients) = listening.lock() {
            clients.retain(|client| {
                if client.send.try_send(feed.clone()).is_ok() {
                    return true;
                }
                let _ = client.socket.shutdown(Shutdown::Both);
                false
            });
        }
    });
    clients
}

pub(super) fn listen(notifs: Notifs) {
    let path = socket_path();
    let listener = match crate::commands::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("caelestia-bar: the shell cannot be told about notifications: {e}");
            return;
        }
    };

    let clients = subscribe(&notifs);
    let worker = std::thread::Builder::new().spawn(move || loop {
        match crate::commands::accept(&listener) {
            Ok(Some(stream)) => greet(&notifs, &clients, stream),
            Ok(None) => continue,
            Err(e) => {
                eprintln!("caelestia-bar: notification socket stopped: {e}");
                break;
            }
        }
    });
    if let Err(e) = worker {
        eprintln!("caelestia-bar: could not start the notification socket: {e}");
    }
}

fn greet(notifs: &Notifs, clients: &Clients, stream: UnixStream) {
    let clients = clients.clone();
    let notifs = notifs.clone();
    if let Err(error) = std::thread::Builder::new().spawn(move || {
        let _ = handle(&notifs, &clients, stream);
    }) {
        eprintln!("caelestia-bar: could not start a notification reader: {error}");
    }
}

fn handle(notifs: &Notifs, clients: &Clients, stream: UnixStream) -> io::Result<()> {
    // A keybind often writes a command and closes immediately. Drain its
    // input without building a history snapshot or starting a writer.
    if hung_up(&stream, 0)? {
        return read_commands(notifs, &stream);
    }
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let socket = Arc::new(stream);
    let writer = socket.clone();
    let (send, receive) = mpsc::sync_channel(BACKLOG);
    std::thread::Builder::new().spawn(move || {
        let _ = write_feeds(&writer, receive);
        let _ = writer.shutdown(Shutdown::Both);
    })?;

    // No update can slip between taking a snapshot and registering the client.
    {
        let Ok(_delivery) = notifs.inner.delivery.lock() else { return Ok(()) };
        let Ok(mut clients) = clients.lock() else { return Ok(()) };
        let _ = send.try_send(notifs.feed());
        clients.push(Client { socket: socket.clone(), send });
    }
    let result = read_commands(notifs, &socket);
    if let Ok(mut clients) = clients.lock() {
        clients.retain(|client| !Arc::ptr_eq(&client.socket, &socket));
    }
    result
}

/// A large write can time out after sending just its first part. Give
/// subsequent writes only the time left for this snapshot.
fn write_line(mut socket: &UnixStream, mut line: &[u8]) -> io::Result<()> {
    let start = Instant::now();
    let mut shortened = false;
    loop {
        match socket.write(line) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) if n == line.len() => break,
            Ok(n) => line = &line[n..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
        let remaining = WRITE_TIMEOUT.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_write_timeout(Some(remaining))?;
        shortened = true;
    }
    if shortened {
        socket.set_write_timeout(Some(WRITE_TIMEOUT))?;
    }
    Ok(())
}

fn write_feeds(socket: &UnixStream, feeds: mpsc::Receiver<Feed>) -> io::Result<()> {
    let mut line = Vec::new();
    for feed in feeds {
        line.clear();
        serde_json::to_writer(&mut line, &feed)?;
        line.push(b'\n');
        write_line(socket, &line)?;
        // A single large message should not set the idle memory cost.
        if line.capacity() > 256 * 1024 {
            line = Vec::new();
        }
    }
    Ok(())
}

fn read_commands(notifs: &Notifs, socket: &UnixStream) -> io::Result<()> {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    loop {
        line.clear();
        // Commands are a verb and at most one short argument.
        if reader.by_ref().take(MAX_COMMAND as u64 + 1).read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > MAX_COMMAND {
            return Ok(());
        }
        obey(notifs, line.trim());
    }

    // EOF can mean a read-only subscriber shut down its write half. Wait
    // for the actual hangup so it also gets reclaimed on a quiet desktop.
    hung_up(socket, -1).map(|_| ())
}

fn hung_up(socket: &UnixStream, timeout: i32) -> io::Result<bool> {
    let mut fd = libc::pollfd { fd: socket.as_raw_fd(), events: 0, revents: 0 };
    // SAFETY: fd is a single live pollfd and the socket is borrowed throughout.
    while unsafe { libc::poll(&mut fd, 1, timeout) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(fd.revents & libc::POLLHUP != 0)
}

/// One command from the shell.
///
/// `centre` opens on whichever output has the focus, because a keybind does
/// not say where it was pressed and that is where the person is looking.
fn obey(notifs: &Notifs, line: &str) {
    let (verb, argument) = line.split_once(' ').unwrap_or((line, ""));
    match (verb, argument.trim()) {
        ("clear", _) => notifs.clear(),
        ("close", id) => {
            if let Ok(id) = id.parse() {
                notifs.close(id, reason::DISMISSED);
            }
        }
        ("dnd", "on") => notifs.set_dnd(true),
        ("dnd", "off") => notifs.set_dnd(false),
        ("dnd", _) => notifs.toggle_dnd(),
        ("centre", "open") => notifs.set_centre(&focused_output()),
        ("centre", "close") => notifs.set_centre(""),
        ("centre", _) => notifs.toggle_centre(&focused_output()),
        _ => {}
    }
}

fn focused_output() -> String {
    crate::hypr::focused_monitor().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifs::{store::Store, Notification};

    fn server_with_two() -> (Notifs, u32) {
        let notifs = Notifs::with_store(Store::nowhere());
        notifs.accept(Notification { summary: "one".into(), ..Notification::default() }, 0);
        let second = notifs.accept(Notification { summary: "two".into(), ..Notification::default() }, 0);
        (notifs, second)
    }

    #[test]
    fn the_shell_can_close_one_and_clear_the_rest() {
        let (notifs, second) = server_with_two();

        obey(&notifs, &format!("close {second}"));
        let list = notifs.feed().list;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].summary, "one");

        obey(&notifs, "clear");
        assert!(notifs.feed().list.is_empty());
    }

    #[test]
    fn do_not_disturb_is_set_or_toggled() {
        let (notifs, _) = server_with_two();
        obey(&notifs, "dnd on");
        assert!(notifs.feed().dnd);
        obey(&notifs, "dnd on");
        assert!(notifs.feed().dnd, "asking for it twice turned it off");
        obey(&notifs, "dnd toggle");
        assert!(!notifs.feed().dnd);
    }

    #[test]
    fn nonsense_is_ignored() {
        let (notifs, _) = server_with_two();
        obey(&notifs, "close not-a-number");
        obey(&notifs, "");
        obey(&notifs, "launch the missiles");
        assert_eq!(notifs.feed().list.len(), 2);
    }

    fn wait_for_clients(clients: &Clients, remaining: usize) {
        let start = std::time::Instant::now();
        while clients.lock().unwrap().len() != remaining {
            assert!(start.elapsed() < WRITE_TIMEOUT * 2, "unexpected client count");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn next(reader: &mut BufReader<UnixStream>) -> serde_json::Value {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn read_only_subscribers_get_ordered_updates_and_retire_on_disconnect() {
        let notifs = Notifs::with_store(Store::nowhere());
        let clients = subscribe(&notifs);
        let (client, writer) = UnixStream::pair().unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        client.set_read_timeout(Some(WRITE_TIMEOUT)).unwrap();
        greet(&notifs, &clients, writer);
        wait_for_clients(&clients, 1);
        notifs.set_centre("one");
        notifs.set_centre("two");

        let mut reader = BufReader::new(client);
        for centre in ["", "one", "two"] {
            assert_eq!(next(&mut reader)["centre"], centre);
        }
        drop(reader);
        wait_for_clients(&clients, 0);
    }

    #[test]
    fn commands_work_even_when_the_sender_has_closed_before_the_greeting() {
        let notifs = Notifs::with_store(Store::nowhere());
        let clients = subscribe(&notifs);
        let (mut client, writer) = UnixStream::pair().unwrap();
        client.write_all(b"dnd on\n").unwrap();
        drop(client);
        assert!(hung_up(&writer, 0).unwrap());
        handle(&notifs, &clients, writer).unwrap();
        assert!(clients.lock().unwrap().is_empty());
        assert!(notifs.feed().dnd);
    }

    #[test]
    fn a_stalled_subscriber_cannot_block_the_greeting_or_other_subscribers() {
        let notifs = Notifs::with_store(Store::nowhere());
        let clients = subscribe(&notifs);
        let (paused, stalled) = UnixStream::pair().unwrap();
        // Fill the outgoing socket without depending on its kernel buffer size.
        stalled.set_nonblocking(true).unwrap();
        while (&stalled).write(&[0; 8192]).is_ok() {}
        stalled.set_nonblocking(false).unwrap();

        let (active, writer) = UnixStream::pair().unwrap();
        active.set_read_timeout(Some(WRITE_TIMEOUT / 2)).unwrap();
        let server = notifs.clone();
        let listening = clients.clone();
        std::thread::spawn(move || {
            greet(&server, &listening, stalled);
            greet(&server, &listening, writer);
            wait_for_clients(&listening, 2);
            server.set_centre("DP-1");
        });
        let mut reader = BufReader::new(active);
        assert_eq!(next(&mut reader)["centre"], "");
        assert_eq!(next(&mut reader)["centre"], "DP-1");
        drop(paused);
        drop(reader);
        wait_for_clients(&clients, 0);
    }

    #[test]
    fn a_full_queue_disconnects_only_the_slow_reader() {
        let notifs = Notifs::with_store(Store::nowhere());
        let clients = subscribe(&notifs);
        let (mut client, socket) = UnixStream::pair().unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        clients.lock().unwrap().push(Client { socket: Arc::new(socket), send });
        notifs.set_centre("one");
        notifs.set_centre("two");
        assert!(clients.lock().unwrap().is_empty());
        assert_eq!(receive.recv().unwrap().centre, "one");
        assert!(receive.recv().is_err());
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
        assert_eq!(notifs.feed().centre, "two");
    }

    #[test]
    fn an_unterminated_command_cannot_grow_forever_or_run_a_prefix() {
        let notifs = Notifs::with_store(Store::nowhere());
        let clients = subscribe(&notifs);
        let (mut client, writer) = UnixStream::pair().unwrap();
        client.write_all(b"dnd on").unwrap();
        client.write_all(&[b' '; MAX_COMMAND]).unwrap();
        handle(&notifs, &clients, writer).unwrap();
        assert!(clients.lock().unwrap().is_empty());
        assert!(!notifs.feed().dnd);
    }

    /// A client is told what there is the moment it connects, and again when
    /// that changes, over the same duplex socket.
    #[test]
    fn a_client_is_sent_the_feed_and_then_every_change() {
        let (notifs, _) = server_with_two();
        let clients = subscribe(&notifs);
        let (client, writer) = UnixStream::pair().unwrap();
        greet(&notifs, &clients, writer);

        client.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap()).lines();

        let first: serde_json::Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(first["list"].as_array().unwrap().len(), 2, "the greeting was not the whole feed");

        // A command sent down the same socket changes the state, and the
        // change comes straight back.
        writeln!(&client, "clear").unwrap();
        let second: serde_json::Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert!(second["list"].as_array().unwrap().is_empty());
    }
}
