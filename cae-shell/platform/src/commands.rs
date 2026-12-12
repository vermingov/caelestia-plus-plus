//! Line-oriented shell and launcher controls. One sleeping worker handles
//! short-lived keybinds and persistent clients on each socket.

use std::io::{self, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

pub fn path(name: &str) -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from).join(name)
}

/// Keep the returned file alive for as long as ownership is required.
pub fn try_lock(path: &Path) -> io::Result<Option<std::fs::File>> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    // SAFETY: this file owns the descriptor for the whole call.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(lock));
    }
    let error = io::Error::last_os_error();
    if error.kind() == ErrorKind::WouldBlock { Ok(None) } else { Err(error) }
}

/// Try a normal bind first. A stale socket needs a second check under
/// a lock so two hosts cannot both replace it during a simultaneous start.
pub(crate) fn bind(path: &Path) -> io::Result<UnixListener> {
    let busy = match UnixListener::bind(path) {
        Err(err) if err.kind() == ErrorKind::AddrInUse => err,
        result => return result,
    };
    let Some(_guard) = try_lock(&path.with_extension("lock"))? else { return Err(busy) };
    if !path.symlink_metadata()?.file_type().is_socket()
        || !UnixStream::connect(path).is_err_and(|e| e.kind() == ErrorKind::ConnectionRefused)
    {
        return Err(busy);
    }
    std::fs::remove_file(path)?;
    UnixListener::bind(path)
}

pub fn listen(path: &Path, receive: impl FnMut(&str) + Send + 'static) -> io::Result<()> {
    let listener = bind(path)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new().spawn(move || {
        if let Err(error) = serve(listener, receive) {
            eprintln!("cae: command socket stopped: {error}");
        }
    })?;
    Ok(())
}

/// One failed connection must not retire the desktop's listener. Back
/// off on resource pressure as the same socket can stay readable.
pub(crate) fn accept(listener: &UnixListener) -> io::Result<Option<UnixStream>> {
    match listener.accept() {
        Ok((stream, _)) => Ok(Some(stream)),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted
            | ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset) => Ok(None),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM)) => {
            std::thread::sleep(std::time::Duration::from_millis(50));
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn serve(listener: UnixListener, mut receive: impl FnMut(&str)) -> io::Result<()> {
    let mut peers = Vec::<Peer>::new();
    let mut sockets = Vec::new();
    let wait = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    loop {
        sockets.clear();
        sockets.push(wait(listener.as_raw_fd()));
        sockets.extend(peers.iter().map(|peer| wait(peer.stream.as_raw_fd())));
        // SAFETY: every descriptor is borrowed from a live socket, and
        // poll can only write the initialised entries of this vector.
        if unsafe { libc::poll(sockets.as_mut_ptr(), sockets.len() as _, -1) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }

        // At most one read per ready client so a long paste cannot starve
        // another client's keybind. Keep partial commands between polls.
        let mut ready = sockets[1..].iter();
        peers.retain_mut(|peer| {
            ready.next().unwrap().revents == 0 || peer.read(&mut receive).unwrap_or(false)
        });
        if sockets[0].revents & (libc::POLLNVAL | libc::POLLERR | libc::POLLHUP) != 0 {
            return Err(io::Error::other("command listener disconnected"));
        }
        if sockets[0].revents & libc::POLLIN != 0
            && let Some(stream) = accept(&listener)?
            && stream.set_nonblocking(true).is_ok()
        {
            peers.push(Peer { stream, pending: Vec::new() });
        }
    }
}

const MAX_LINE: usize = 128 * 1024;

struct Peer {
    stream: UnixStream,
    pending: Vec<u8>,
}

impl Peer {
    fn read(&mut self, receive: &mut impl FnMut(&str)) -> io::Result<bool> {
        let mut bytes = [0; 4096];
        let count = match self.stream.read(&mut bytes) {
            Ok(0) => {
                // A final command need not have a newline.
                if !self.pending.is_empty() {
                    receive(command(&self.pending)?);
                }
                return Ok(false);
            }
            Ok(count) => count,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => return Ok(true),
            Err(e) => return Err(e),
        };
        for part in bytes[..count].split_inclusive(|&byte| byte == b'\n') {
            let complete = part.ends_with(b"\n");
            let body = if complete { &part[..part.len() - 1] } else { part };
            if self.pending.is_empty() && complete {
                // A normal keybind fits in this read. Borrow it directly.
                receive(command(body.strip_suffix(b"\r").unwrap_or(body))?);
                continue;
            }

            // Allow one possible CR across a split CRLF terminator.
            if !body.is_empty() && self.pending.len() + body.len() > MAX_LINE + usize::from(body.ends_with(b"\r")) {
                return Err(ErrorKind::InvalidData.into());
            }
            self.pending.extend_from_slice(body);
            if complete {
                receive(command(self.pending.strip_suffix(b"\r").unwrap_or(&self.pending))?);
                self.pending = Vec::new();
            }
        }
        Ok(true)
    }
}

fn command(bytes: &[u8]) -> io::Result<&str> {
    if bytes.len() > MAX_LINE {
        return Err(ErrorKind::InvalidData.into());
    }
    std::str::from_utf8(bytes).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_a_stale_socket_is_replaced() {
        let dir = std::env::temp_dir().join(format!("cae-commands-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("s");
        let listener = bind(&path).unwrap();
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AddrInUse);
        drop(listener);
        let guard = try_lock(&path.with_extension("lock")).unwrap().unwrap();
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AddrInUse);
        drop(guard);
        drop(bind(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "keep").unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn split_characters_empty_lines_and_a_final_command_match_lines() {
        let (mut client, stream) = UnixStream::pair().unwrap();
        let mut peer = Peer { stream, pending: Vec::new() };
        let mut commands = Vec::new();
        let mut receive = |line: &str| commands.push(line.to_owned());
        for part in [b"show \xc3".as_slice(), b"\xa6\r", b"\n\nhide\ntoggle\r"] {
            client.write_all(part).unwrap();
            assert!(peer.read(&mut receive).unwrap());
        }
        drop(client);
        while peer.read(&mut receive).unwrap() {}
        assert_eq!(commands, ["show æ", "", "hide", "toggle\r"]);
    }

    #[test]
    fn overlong_partial_input_is_rejected_before_growing_the_buffer() {
        let (mut client, stream) = UnixStream::pair().unwrap();
        let mut peer = Peer { stream, pending: vec![b'a'; MAX_LINE] };
        client.write_all(b"b").unwrap();
        assert!(peer.read(&mut |_| panic!("incomplete command")).is_err());
        assert_eq!(peer.pending.len(), MAX_LINE);
    }

    #[test]
    fn delimiters_do_not_count_toward_the_limit_and_large_buffers_are_released() {
        for end in [b"\n".as_slice(), b"\r\n"] {
            let (mut client, stream) = UnixStream::pair().unwrap();
            let mut peer = Peer { stream, pending: vec![b'a'; MAX_LINE] };
            let mut seen = 0;
            for byte in end {
                client.write_all(&[*byte]).unwrap();
                assert!(peer.read(&mut |line| seen = line.len()).unwrap());
            }
            assert_eq!(seen, MAX_LINE);
            assert_eq!(peer.pending.capacity(), 0);
            peer.pending = vec![b'a'; MAX_LINE];
            client.write_all(b"b\n").unwrap();
            assert!(peer.read(&mut |_| panic!("overlong command")).is_err());
        }
    }
}
