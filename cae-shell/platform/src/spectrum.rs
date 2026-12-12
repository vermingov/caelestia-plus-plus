//! The audio visualiser's numbers.
//!
//! One passive sink monitor and one analyser feed every visible bar.
//! Measure 28 logarithmic frequency bands at the audio window rate. The
//! front end chooses how many columns to draw from those measurements.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::{ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::children;

/// Power of two, and the only one that matters: 1024 samples at 44.1kHz is a
/// 23ms window, which is short enough to feel immediate and long enough to
/// resolve the bass.
const WINDOW: usize = 1024;
const RATE: f32 = 44_100.0;

/// Frequency samples, independent of the width and style of each output.
pub const BARS: usize = 28;
pub type Bands = [u8; BARS];

/// Anything below this is silence as far as the visualiser is concerned, and
/// silence is what lets it stop working entirely.
const FLOOR: f32 = 0.0016;

/// Default repaint ceiling. A held note can cost much less.
const DEFAULT_FPS: u8 = 15;

/// Rises fast, falls slowly: a spectrum that decays at the rate it attacks
/// reads as flickering rather than as sound.
///
/// Not too fast, though. At 0.45 a bar was most of the way to a new level in
/// one frame, which is not reacting to the music so much as following the
/// analyser's own noise — every window of a real signal differs from the last
/// whether or not anything audible changed, and at that rate all of it shows.
const ATTACK: f32 = 0.26;
const DECAY: f32 = 0.10;

/// The quietest a band's own reference may fall to.
///
/// Without a floor, a band with nothing in it divides by nothing and silence
/// comes out as a full-height bar of hiss.
const LEAST: f32 = 0.34;

/// How fast a band's reference follows what it is hearing. Up within a bar
/// of music, down over several seconds, so a loud passage does not
/// permanently flatten the quiet one after it.
const LOUDER: f32 = 0.08;
const QUIETER: f32 = 0.004;

/// How much of each bar is its neighbours.
///
/// The envelope above smooths each bar through time and leaves it deaf to the
/// ones beside it, so a band whose peak lands a bin to the left of another's
/// jumps while its neighbour does not, and the row reads as a picket fence
/// rattling rather than a shape moving. A little of each side turns the
/// same numbers into a curve. Little: at much more than this a kick drum
/// lifts the whole row and the thing stops meaning anything.
const NEIGHBOURS: f32 = 0.22;

/// How long the recorder may write nothing before whatever was playing is
/// taken to have stopped. Its buffers are 20ms apart, so this is several
/// missing in a row rather than one arriving late.
const STALL: Duration = Duration::from_millis(120);

/// How long one window lasts. Once the recorder has stalled, silence is fed
/// to the analyser at this pace, so the bars fall exactly as fast as they
/// would have if the silence had been recorded.
const WINDOW_TIME: Duration = Duration::from_micros(WINDOW as u64 * 1_000_000 / RATE as u64);

mod analyser;

use analyser::Analyser;

/// The analyser, mailbox and renderer all use the same fixed-size frame.
fn quantise(bars: [f32; BARS]) -> Bands {
    bars.map(|level| (level.clamp(0.0, 1.0) * 255.0) as u8)
}

/// The recorder, ready to start.
fn recorder() -> Command {
    let mut command = Command::new("pw-record");
    command
        .args([
            // Raw, or pw-record writes a container header first and every
            // sample after it is read four bytes out of phase.
            "--raw",
            // `stream.capture.sink` is how PipeWire spells "monitor what is
            // coming out of the default sink", and leaving the target to the
            // session manager is what makes it *stay* the default sink: the
            // stream is moved when the default changes. Naming a target here
            // pins it instead — and `--target` takes a serial, not the id
            // `wpctl` prints, so a pinned one that stopped matching fell back
            // to the default source and the bars drew the microphone.
            //
            // Passive, so the capture alone never keeps the sink running.
            // With nothing playing the sink suspends, the recorder writes
            // nothing, and this thread sleeps in `poll` instead of analysing
            // forty-three windows of silence a second, all day.
            "--properties={ stream.capture.sink=true node.passive=true node.name=caelestia-visualiser }",
            "--rate=44100",
            "--channels=1",
            "--format=f32",
            "--latency=20ms",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // An orphaned recorder stays on the sink's monitor for good.
    children::bind_to_parent(&mut command);
    command
}

/// Whether anything on screen would show the bars.
///
/// While nothing would — the bar is under a fullscreen film, the session is
/// locked, the visualiser is switched off — the recorder is not running at
/// all: no capture on the sink for PipeWire to feed, no windows to analyse,
/// and no frames for a bar nobody can see to draw.
#[derive(Clone)]
pub struct Wanted(Arc<Want>);

struct Want {
    on: AtomicBool,
    fps: AtomicU8,
    /// Written to when `on` changes, so a thread asleep on the recorder's
    /// pipe hears of it without waiting for the next sound.
    bell: UnixStream,
    heard: UnixStream,
}

impl Wanted {
    pub fn new(on: bool) -> Wanted {
        let (bell, heard) = UnixStream::pair().expect("a socket pair can be made");
        let _ = heard.set_nonblocking(true);
        // Rung from the thread that draws, which must never wait on it: a
        // bell that is full has been rung already.
        let _ = bell.set_nonblocking(true);
        Wanted(Arc::new(Want { on: AtomicBool::new(on), fps: AtomicU8::new(DEFAULT_FPS), bell, heard }))
    }

    pub fn set(&self, on: bool) {
        if self.0.on.swap(on, Ordering::SeqCst) != on {
            let _ = (&self.0.bell).write(&[1]);
        }
    }

    /// Changing pace leaves the capture stream and envelope intact.
    pub fn set_fps(&self, fps: u8) {
        self.0.fps.store(fps.clamp(1, 30), Ordering::Relaxed);
    }

    fn is(&self) -> bool {
        self.0.on.load(Ordering::SeqCst)
    }

    /// Sleeps until the bars are wanted.
    fn wait(&self) {
        while !self.is() {
            children::readable(&self.0.heard, None);
            self.hush();
        }
    }

    fn hush(&self) {
        let mut rung = [0; 16];
        while (&self.0.heard).read(&mut rung).is_ok_and(|read| read > 0) {}
    }
}

/// What came of waiting for the next window.
enum Next {
    Window,
    /// Nothing arrived in time: whatever was playing has stopped.
    Stalled,
    /// Nothing on screen would show it any more.
    Unwanted,
    /// The recorder is gone.
    Closed,
}

/// The recorder's output, a window at a time.
///
/// The capture is passive, so when the music stops the samples simply stop
/// coming, often part-way through a window. A plain `read_exact` would sit on
/// that half window until the next song, with the bars frozen wherever the
/// last one left them.
struct Windows {
    stdout: ChildStdout,
    raw: Vec<u8>,
    filled: usize,
}

impl Windows {
    fn new(stdout: ChildStdout) -> Windows {
        Windows { stdout, raw: vec![0; WINDOW * 4], filled: 0 }
    }

    /// Waits for the rest of the current window, giving up once the recorder
    /// has written nothing for `patience`. Without one it waits for as long
    /// as it takes. What had already arrived is kept for the next call.
    fn next(&mut self, patience: Option<Duration>, wanted: &Wanted) -> Next {
        while self.filled < self.raw.len() {
            match either(&self.stdout, &wanted.0.heard, patience) {
                Ready::Neither => return Next::Stalled,
                Ready::Bell => {
                    wanted.hush();
                    if !wanted.is() {
                        return Next::Unwanted;
                    }
                    continue;
                }
                Ready::Pipe => {}
            }
            match self.stdout.read(&mut self.raw[self.filled..]) {
                Ok(0) => return Next::Closed,
                Ok(count) => self.filled += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Next::Closed,
            }
        }
        self.filled = 0;
        Next::Window
    }

    /// The window `next` last completed, as samples.
    fn decode(&self, samples: &mut [f32]) {
        for (sample, bytes) in samples.iter_mut().zip(self.raw.as_chunks::<4>().0) {
            *sample = f32::from_le_bytes(*bytes);
        }
    }
}

/// Which of the two has something to read.
enum Ready {
    Pipe,
    Bell,
    Neither,
}

/// Waits up to `patience` (for good, given none) for the recorder's pipe or
/// the bell. The bell first: a recorder with sound to give is never idle
/// long enough to hear it otherwise.
fn either(pipe: &impl AsRawFd, bell: &impl AsRawFd, patience: Option<Duration>) -> Ready {
    let timeout = patience.map_or(-1, |wait| wait.as_millis() as libc::c_int);
    let listen = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut both = [listen(pipe.as_raw_fd()), listen(bell.as_raw_fd())];
    // SAFETY: two initialised `pollfd`s, which outlive the call.
    if unsafe { libc::poll(both.as_mut_ptr(), 2, timeout) } <= 0 {
        return Ready::Neither;
    }
    if both[1].revents != 0 {
        Ready::Bell
    } else {
        Ready::Pipe
    }
}

/// How long to wait for the next window before treating it as silence.
fn patience(showing: bool, stalled: bool) -> Option<Duration> {
    match (showing, stalled) {
        // With the bars down there is nothing left to animate, so nothing to
        // wake up for until sound comes back.
        (false, _) => None,
        (true, false) => Some(STALL),
        (true, true) => Some(WINDOW_TIME),
    }
}

/// Decides, window by window, what the front end is told.
struct Feed {
    analyser: Analyser,
    /// Whether the bars are up, which is whether anything on screen can move.
    showing: bool,
    /// The last frame handed over.
    shown: Bands,
    fps: u8,
    next_frame: Option<Instant>,
}

impl Feed {
    fn new() -> Feed {
        Feed { analyser: Analyser::new(), showing: false, shown: [0; BARS], fps: DEFAULT_FPS, next_frame: None }
    }

    /// The frame this window is worth, if it is worth one: the bars, and
    /// whether they are live.
    fn window(&mut self, samples: &[f32]) -> Option<(Bands, bool)> {
        // A branchless threshold test lets the compiler check several
        // samples at once, including on long runs of silence.
        let audible = samples.iter().fold(false, |heard, sample| heard | (sample.abs() >= FLOOR));

        // Silence with the bars already down. Something else can keep the
        // sink running with nothing audible on it, and there is no reason to
        // transform a window that cannot change the picture.
        if !audible && !self.showing {
            return None;
        }

        let bars = if audible { self.analyser.frame(samples) } else { self.analyser.release() };
        if !audible && bars.iter().all(|level| *level < 0.01) {
            // One last frame to put the bars down, then nothing until
            // something plays again.
            self.showing = false;
            self.shown = [0; BARS];
            self.next_frame = None;
            return Some((self.shown, false));
        }
        self.showing = true;

        // Keep a steady cadence even when the audio windows and requested
        // refresh rate don't divide evenly. Never queue catch-up repaints.
        let now = Instant::now();
        if self.next_frame.is_some_and(|due| now < due) {
            return None;
        }
        let interval = Duration::from_secs_f64(1. / f64::from(self.fps));
        let next = self.next_frame.unwrap_or(now) + interval;
        self.next_frame = Some(if next <= now { now + interval } else { next });

        // A held note quantises to the bytes it had a frame ago, and a frame
        // that draws the same picture is a whole-surface repaint for nothing.
        let frame = quantise(bars);
        if frame == self.shown {
            return None;
        }
        self.shown = frame;
        Some((frame, true))
    }
}

/// Records the default sink's monitor and calls `on_frame` with each frame of
/// bars, for as long as they are `wanted`, until the process ends.
///
/// Blocks; meant for its own thread. Silence is not sent: once the bars have
/// drained to nothing, nothing is emitted until sound returns, so a quiet
/// desktop costs one sleeping process and no repaints at all. And while the
/// bars are not wanted there is not even the process.
pub fn watch(wanted: &Wanted, mut on_frame: impl FnMut(Bands, bool)) {
    loop {
        wanted.wait();
        let Ok(mut recorder) = recorder().spawn() else {
            eprintln!("caelestia-bar: pw-record is not available, so no visualiser");
            return;
        };
        let Some(stdout) = recorder.stdout.take() else { return };

        let mut windows = Windows::new(stdout);
        let mut feed = Feed::new();
        let mut samples = vec![0.0f32; WINDOW];
        let mut stalled = false;

        let ended = loop {
            match windows.next(patience(feed.showing, stalled), wanted) {
                Next::Window => {
                    stalled = false;
                    windows.decode(&mut samples);
                }
                // The bars are still up and the music is gone: silence, at
                // the pace it would have been recorded, until they are down.
                Next::Stalled => {
                    stalled = true;
                    samples.fill(0.0);
                }
                ended @ (Next::Unwanted | Next::Closed) => break ended,
            }

            feed.fps = wanted.0.fps.load(Ordering::Relaxed);
            if let Some((bars, live)) = feed.window(&samples) {
                on_frame(bars, live);
            }
        };

        // Down, so that whatever shows them next starts from nothing rather
        // than from the chord that was playing when they went.
        if feed.showing {
            on_frame([0; BARS], false);
        }
        let _ = recorder.kill();
        let _ = recorder.wait();
        // The recorder follows the default sink by itself, so it only exits
        // by itself when PipeWire does; that is a reconnect, not a failure.
        if matches!(ended, Next::Closed) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use analyser::tone;

    #[test]
    fn a_sample_at_the_floor_counts_at_either_end_of_the_window() {
        for index in [0, WINDOW - 1] {
            let mut feed = Feed::new();
            let mut samples = [0.; WINDOW];
            samples[index] = -FLOOR;
            feed.window(&samples);
            assert!(feed.showing);
        }
    }

    #[test]
    fn subfloor_hum_cannot_keep_a_surface_awake() {
        let mut feed = Feed::new();
        let tone = tone();
        assert!(feed.window(&tone).unwrap().1);
        for _ in 0..80 {
            feed.window(&[FLOOR * 0.95; WINDOW]);
        }
        assert!(!feed.showing);
        assert!(feed.window(&tone).unwrap().1);
    }

    /// When the music stops the bars have to come down, and the front end has
    /// to be told so exactly once: a second "down" is a repaint for nothing,
    /// and none at all leaves the last chord on the bar until the next song.
    #[test]
    fn the_bars_are_put_down_once() {
        let mut feed = Feed::new();
        assert!(matches!(feed.window(&tone()), Some((_, true))), "sound was not shown");

        let silence = vec![0.0; WINDOW];
        let downs: Vec<Bands> = (0..400)
            .filter_map(|_| feed.window(&silence))
            .filter(|(_, live)| !live)
            .map(|(bars, _)| bars)
            .collect();

        assert_eq!(downs.len(), 1, "the bars were put down {} times", downs.len());
        assert!(downs[0].iter().all(|level| *level == 0));
    }

    #[test]
    fn silence_on_a_quiet_bar_says_nothing() {
        let mut feed = Feed::new();
        let silence = vec![0.0; WINDOW];
        assert!((0..100).all(|_| feed.window(&silence).is_none()));
    }

    #[test]
    fn a_frame_that_draws_the_same_picture_is_not_sent() {
        let mut feed = Feed::new();
        let tone = tone();
        // Long enough for the smoothing to stop moving.
        for _ in 0..400 {
            feed.window(&tone);
        }

        // The rate limit is about time, not about content: lift it, so what
        // is left is only whether the frame differs. The first of these may
        // or may not be sent, depending on how long the loop above took.
        feed.next_frame = None;
        feed.window(&tone);
        feed.next_frame = None;
        assert!(feed.window(&tone).is_none(), "an identical frame was sent again");
    }
}
