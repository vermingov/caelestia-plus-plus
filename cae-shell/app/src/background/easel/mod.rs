//! What draws the desktop's background: a helix that turns, or a picture.
//!
//! GPUI draws rectangles, text and paths. The helix is a scene of a few
//! hundred lit shapes at the display's refresh rate, and a picture the size of a
//! screen is one it would keep a second copy of in memory for as long as it
//! was shown. So the background has a Wayland connection and a surface of
//! its own, under everything, and is drawn there on Vulkan directly. On a
//! thread of its own. Only a small thumbnail of the picture travels back to
//! the interface for the glass.
//!
//! It costs what it is seen to cost. A frame of the helix is drawn only
//! when the compositor has shown the last one and asked for another — which
//! it does at the screen's rate while the surface is on screen, and not at
//! all while the screen is off or the session is locked — and only for a
//! screen whose desktop is in view. A picture is drawn while it is taking
//! over from another and not again. The rest of the time, which is most of a
//! working day, the thread sleeps until somebody writes to it.

mod helix;
mod kit;
mod paint;

use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::channel::mpsc::Sender;
use wayland_client::protocol::wl_compositor;
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1;

use crate::card::{self, Painted};
use crate::desk::{self, Layer, Plan};
pub use helix::Colours;
use helix::Helix;
use paint::{Canvas, Painter};

/// The compositor's side of the background: a surface under everything on
/// every screen, each drawn on as a `Canvas`.
type Desk = desk::Desk<Canvas>;
type Sheet = desk::Sheet<Canvas>;

/// The most one frame may move the helix on. A frame that was late must not
/// make it jump.
const LONGEST_STEP: f64 = 0.25;

/// The name Quickshell's background went by, so that a compositor rule
/// written for that one holds for this one.
const NAMESPACE: &str = "caelestia-background";

/// How long one picture takes to take over from another.
const CHANGE: Duration = Duration::from_millis(700);

/// How long the background waits to start again after falling over, the
/// first time and at most. A card that was lost, as one can be across a
/// suspend, is there again a moment later; one that fails at once is not
/// asked again at the pace of a loop.
const AGAIN_FIRST: Duration = Duration::from_secs(1);
const AGAIN_LAST: Duration = Duration::from_secs(16);

/// How many times in a row it may fall over straight after starting before
/// it is left down: something that fails that often is not going to stop.
const QUICK_FALLS: u32 = 5;

/// How long a run has to have lasted for its fall to be one of its own
/// rather than the last one again.
const LASTED: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum Showing {
    Helix(Colours),
    Picture(PathBuf),
}

/// What it is told to be, by whoever started it.
#[derive(Clone, Debug, PartialEq)]
pub struct Wishes {
    pub showing: Showing,
    /// The outputs whose desktop can be seen, by name. The helix turns on
    /// those and holds still on the rest.
    pub seen: Vec<String>,
}

pub(super) type Thumbnail = (f32, Vec<u8>);

pub(super) enum Backdrop {
    Picture(Thumbnail),
    Clear,
}

struct Told {
    /// Shared rather than copied: the thread reads them for every frame.
    wishes: Arc<Wishes>,
    generation: u64,
    backdrop: Option<Backdrop>,
    changed: Sender<()>,
    stop: bool,
}

impl Told {
    fn publish(&mut self, backdrop: Backdrop) {
        if !self.stop {
            // Only the latest result needs to survive until the UI wakes.
            self.backdrop = Some(backdrop);
            let _ = self.changed.try_send(());
        }
    }
}

/// The background, for as long as this is kept.
pub struct Easel {
    told: Arc<Mutex<Told>>,
    wake: UnixStream,
}

impl Easel {
    pub fn start(wishes: Wishes, changed: Sender<()>) -> std::io::Result<Easel> {
        let (wake, woken) = UnixStream::pair()?;
        woken.set_nonblocking(true)?;
        let told = Arc::new(Mutex::new(Told { wishes: Arc::new(wishes), generation: 0, backdrop: None, changed, stop: false }));
        let heard = told.clone();
        std::thread::Builder::new().name("background".to_string()).spawn(move || keep_running(&heard, woken))?;
        Ok(Easel { told, wake })
    }

    pub fn wish(&self, wishes: Wishes) {
        self.tell(|told| {
            if wishes.showing != told.wishes.showing {
                told.generation = told.generation.wrapping_add(1);
                told.backdrop = None;
            }
            told.wishes = Arc::new(wishes);
        });
    }

    pub(super) fn take_backdrop(&self) -> Option<Backdrop> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner).backdrop.take()
    }

    fn tell(&self, change: impl FnOnce(&mut Told)) {
        change(&mut self.told.lock().unwrap_or_else(PoisonError::into_inner));
        // A thread that has stopped by itself is not listening, and that is
        // already known.
        let _ = (&self.wake).write(&[0]);
    }
}

impl Drop for Easel {
    fn drop(&mut self) {
        self.tell(|told| told.stop = true);
    }
}

/// How far into its turning the helix is. Counted a frame at a time and not
/// read off a clock: a desktop that comes back into view must find it where
/// it was left, not where it would have got to.
#[derive(Default)]
struct Turning {
    elapsed: f64,
    last_frame: Option<Instant>,
}

impl Turning {
    fn on(&mut self, now: Instant) -> f64 {
        let step = self.last_frame.map_or(0., |last| now.duration_since(last).as_secs_f64().min(LONGEST_STEP));
        self.last_frame = Some(now);
        self.elapsed += step;
        self.elapsed
    }

    fn rest(&mut self) {
        self.last_frame = None;
    }
}

/// Each output has its own frame callback. A resize or recolour may require
/// a still while the previous callback is pending or the desktop is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    Wait,
    Still,
    Animate,
}

fn next_frame(visible: bool, pending: bool, changed: bool) -> Frame {
    if visible && !pending {
        Frame::Animate
    } else if changed {
        Frame::Still
    } else {
        Frame::Wait
    }
}

/// `picture` cut to fill `size` exactly: scaled until it covers, and what
/// hangs over the edges taken off evenly.
fn cut(picture: &image::DynamicImage, (width, height): (u32, u32)) -> image::RgbaImage {
    picture.resize_to_fill(width, height, image::imageops::FilterType::CatmullRom).into_rgba8()
}

fn thumbnail(picture: &image::DynamicImage) -> Thumbnail {
    let aspect = picture.width() as f32 / picture.height().max(1) as f32;
    let rgba = picture.thumbnail_exact(gpui::GLASS_WIDTH, gpui::GLASS_HEIGHT).into_rgba8();
    (aspect, rgba.into_raw())
}

/// What the thread keeps between one frame and the next.
struct Work {
    display: NonNull<c_void>,
    queue: QueueHandle<Desk>,
    painter: Painter,
    helix: Helix,
    /// What was shown last time round, to know what is new this time.
    shown: Option<Showing>,
    backdrop: Option<Backdrop>,
    needs_thumbnail: bool,
    turning: Turning,
    /// When one picture began taking over from another, until it has.
    changing_since: Option<Instant>,
    /// When to look again without being asked: the end of a picture taking
    /// over from another, which nothing else would wake the thread for.
    again: Option<Instant>,
}

impl Work {
    fn show(&mut self, desk: &mut Desk, wishes: &Wishes) -> Result<(), String> {
        let new = self.shown.as_ref() != Some(&wishes.showing);
        let another_kind = self.shown.as_ref().map(std::mem::discriminant) != Some(std::mem::discriminant(&wishes.showing));
        if another_kind {
            self.turning.rest();
            // A picture was cut for the screen, and is not the helix's.
            desk.screens.iter_mut().filter_map(|screen| screen.sheet.as_mut()).for_each(|sheet| sheet.resized = true);
        }
        if new {
            self.shown = Some(wishes.showing.clone());
        }
        self.again = None;
        match &wishes.showing {
            Showing::Helix(colours) => self.show_helix(desk, wishes, colours, new),
            Showing::Picture(path) => self.show_picture(desk, path),
        }
    }

    /// A frame of the turning where the desktop can be seen and the
    /// compositor is ready for one, and a still wherever there is something
    /// new to show: a new size, or new colours.
    fn show_helix(&mut self, desk: &mut Desk, wishes: &Wishes, colours: &Colours, recoloured: bool) -> Result<(), String> {
        // Share a single pose across outputs ready together. A buffer
        // release or unrelated event alone never advances the animation.
        let mut time = None;
        let mut moving = false;
        for screen in &mut desk.screens {
            let Some(sheet) = screen.sheet.as_mut().filter(|sheet| sheet.size != (0, 0)) else { continue };
            let visible = wishes.seen.contains(&screen.name);
            moving |= visible;
            let resized = std::mem::take(&mut sheet.resized);
            let frame = next_frame(visible, sheet.asked, resized || recoloured);
            if frame == Frame::Wait {
                continue;
            }
            if resized {
                // Every pixel the screen has: the middle of the helix is in
                // focus, and sharp is what makes the rest read as blurred.
                let pixels = sheet.pixels(screen.scale);
                self.fit(sheet, pixels, &desk.compositor, desk.dmabuf.as_ref().filter(|_| desk.takes_plain))?;
            }
            let pose = if frame == Frame::Animate { *time.get_or_insert_with(|| self.turning.on(Instant::now())) } else { self.turning.elapsed };
            self.paint_helix(sheet, screen.global, pose, colours, frame == Frame::Animate);
        }
        if !moving {
            self.turning.rest();
        }
        Ok(())
    }

    fn paint_helix(&mut self, sheet: &mut Sheet, global: u32, time: f64, colours: &Colours, turning: bool) {
        let Some(canvas) = sheet.canvas.as_mut() else { return };
        let size = canvas.size();
        let (shapes, axis) = self.helix.frame(size, time, colours);
        let with_alpha = |[r, g, b]: [f32; 3]| [r, g, b, 1.];
        let scene = kit::Scene {
            size: [size.0 as f32, size.1 as f32],
            axis_origin: axis.origin,
            axis_direction: axis.direction,
            linearise: if self.painter.encodes() { 1. } else { 0. },
            spare: 0.,
            deep: with_alpha(colours.deep),
            primary: with_alpha(colours.primary),
            hot: with_alpha(colours.hot),
        };
        let (surface, queue) = (&sheet.surface, &self.queue);
        let asked = std::cell::Cell::new(false);
        let painted = self.painter.paint_helix(canvas, &scene, shapes, || {
            // Only while it turns: a still needs nothing after it.
            if turning {
                surface.frame(queue, global);
                asked.set(true);
            }
        });
        // If a mapped surface has no free buffer yet, let the compositor
        // pace the retry. A first frame still needs the timer to get mapped.
        if turning && painted == Painted::NotNow && !asked.get() && sheet.drawn.is_some() {
            sheet.ask(&self.queue, global);
            asked.set(true);
        }
        self.again = sooner(self.again, keep_track(sheet, painted, asked.get()));
    }

    /// The picture on every screen, cut for each, taking over from whatever
    /// was there before it. Drawn while that lasts, and then left alone.
    fn show_picture(&mut self, desk: &mut Desk, path: &Path) -> Result<(), String> {
        let mut redraw = false;
        for screen in &mut desk.screens {
            let Some(sheet) = screen.sheet.as_mut().filter(|sheet| sheet.size != (0, 0)) else { continue };
            if std::mem::take(&mut sheet.resized) {
                // Every pixel the screen has: a picture is sharp.
                let pixels = sheet.pixels(screen.scale);
                self.fit(sheet, pixels, &desk.compositor, desk.dmabuf.as_ref().filter(|_| desk.takes_plain))?;
                redraw = true;
            }
        }
        let hung = self.hang(desk, path);
        // Read after the hanging, which for a large photograph is most of a
        // second: the change is timed from when there is something to show.
        let now = Instant::now();
        if hung {
            self.changing_since = Some(now);
        }

        let done = self.changing_since.map_or(1., |since| now.duration_since(since).as_secs_f32() / CHANGE.as_secs_f32());
        if done >= 1. && self.changing_since.take().is_some() {
            for sheet in desk.sheets() {
                if let Some(canvas) = sheet.canvas.as_mut() {
                    self.painter.settle(canvas);
                }
            }
            redraw = true;
        }
        let changing = self.changing_since.is_some();
        if let Some(since) = self.changing_since {
            // Woken for the end of it whether or not the compositor asks for
            // frames in between: a screen that is not shown asks for none.
            self.again = Some(since + CHANGE);
        }
        if !redraw && !changing {
            return Ok(());
        }
        // Quick to leave and slow to arrive, as everything the shell fades is.
        let eased = 1. - (1. - done.clamp(0., 1.)).powi(3);
        for screen in &mut desk.screens {
            let Some(sheet) = screen.sheet.as_mut() else { continue };
            if changing && sheet.asked && !redraw {
                continue;
            }
            let Some(canvas) = sheet.canvas.as_mut() else { continue };
            let (surface, queue, global) = (&sheet.surface, &self.queue, screen.global);
            let asked = std::cell::Cell::new(false);
            let painted = self.painter.paint_picture(canvas, eased, || {
                if changing && !sheet.asked {
                    surface.frame(queue, global);
                    asked.set(true);
                }
            });
            self.again = sooner(self.again, keep_track(sheet, painted, asked.get()));
        }
        Ok(())
    }

    /// Hangs the picture at `path` on every screen that does not have it,
    /// and says whether that was any of them.
    fn hang(&mut self, desk: &mut Desk, path: &Path) -> bool {
        let mut without: Vec<&mut Canvas> =
            desk.sheets().filter_map(|sheet| sheet.canvas.as_mut()).filter(|canvas| canvas.hung_from.as_deref() != Some(path)).collect();
        if without.is_empty() {
            return false;
        }
        // Whatever comes of it: a picture that cannot be opened is not
        // opened again with every frame.
        without.iter_mut().for_each(|canvas| canvas.hung_from = Some(path.to_path_buf()));
        // Opened for as long as it takes to cut, and not kept: a photograph
        // opened up is a hundred megabytes.
        let picture = match image::open(path) {
            Ok(picture) => picture,
            Err(error) => {
                eprintln!("cae: the background: {}: {error}", path.display());
                self.backdrop = Some(Backdrop::Clear);
                self.needs_thumbnail = true;
                return false;
            }
        };
        if std::mem::take(&mut self.needs_thumbnail) {
            self.backdrop = Some(Backdrop::Picture(thumbnail(&picture)));
        }
        for canvas in without {
            let pixels = cut(&picture, canvas.size());
            self.painter.hang(canvas, &pixels);
        }
        true
    }

    /// Gives `sheet` something of `pixels` to draw on, its first if it has
    /// none, and has the compositor stretch it over the screen. Handed to the
    /// compositor directly where `dmabuf` is there to take it.
    fn fit(
        &mut self,
        sheet: &mut Sheet,
        pixels: (u32, u32),
        compositor: &wl_compositor::WlCompositor,
        dmabuf: Option<&zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    ) -> Result<(), String> {
        if sheet.canvas.is_none() {
            let surface = NonNull::new(sheet.surface.id().as_ptr().cast::<c_void>()).ok_or("a surface with no address")?;
            // SAFETY: the display is the thread's own connection, which
            // outlives everything made on it, and a sheet drops its canvas
            // before it destroys its surface.
            sheet.canvas = Some(unsafe { self.painter.canvas(self.display, surface) }?);
        }
        sheet.fill(compositor, &self.queue, false);
        // A callback already requested on this surface survives a resize.
        // Keep it pending so the new size doesn't start a second sequence.
        // Check the driver's swapchain override only when fitting a canvas.
        let dmabuf = dmabuf.filter(|_| std::env::var_os("CAE_BACKGROUND_SWAPCHAIN").is_none());
        let wayland = dmabuf.map(|dmabuf| card::Wayland { dmabuf, queue: &self.queue, surface: &sheet.surface });
        self.painter.size(sheet.canvas.as_mut().expect("just made"), pixels, wayland)
    }
}

/// Keeps track of a frame that was drawn, or has to be tried again, and
/// says when to look again where nothing else will wake the thread for it.
fn keep_track(sheet: &mut Sheet, painted: Painted, asked: bool) -> Option<Instant> {
    match painted {
        Painted::Shown => {
            sheet.drawn = Some(Instant::now());
            sheet.asked |= asked;
            None
        }
        // No image was free. A frame asked for and never sent would leave
        // the request waiting on a commit that never comes, so it goes bare,
        // and its answer is the next try. Without one, a timer: the compositor
        // may let go of an image without a word on the connection.
        Painted::NotNow if asked => {
            sheet.surface.commit();
            sheet.asked = true;
            None
        }
        Painted::NotNow => Some(Instant::now() + card::LOOK_AGAIN),
    }
}

/// The earlier of when to look again and `at`.
fn sooner(again: Option<Instant>, at: Option<Instant>) -> Option<Instant> {
    match (again, at) {
        (Some(again), Some(at)) => Some(again.min(at)),
        (again, at) => again.or(at),
    }
}

/// Runs the background until it is told to stop, and starts it again when
/// it falls over: a card lost across a suspend used to leave the desktop
/// bare until the shell itself was restarted.
fn keep_running(told: &Mutex<Told>, mut woken: UnixStream) {
    let (mut again, mut quick_falls) = (AGAIN_FIRST, 0);
    loop {
        let started = Instant::now();
        let Err(error) = run(told, &mut woken) else { return };
        told.lock().unwrap_or_else(PoisonError::into_inner).publish(Backdrop::Clear);
        eprintln!("cae: the background has stopped: {error}");
        if started.elapsed() >= LASTED {
            (again, quick_falls) = (AGAIN_FIRST, 0);
        }
        quick_falls += 1;
        if quick_falls > QUICK_FALLS {
            return eprintln!("cae: the background keeps falling over, and is left down");
        }
        if rest(told, &mut woken, again) {
            return;
        }
        again = (again * 2).min(AGAIN_LAST);
    }
}

/// Waits for `how_long`, or until told to stop, and says which.
fn rest(told: &Mutex<Told>, woken: &mut UnixStream, how_long: Duration) -> bool {
    let until = Instant::now() + how_long;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        cae_core::children::readable(woken, Some(left));
        let mut written = [0; 64];
        while woken.read(&mut written).is_ok_and(|read| read > 0) {}
        if told.lock().unwrap_or_else(PoisonError::into_inner).stop {
            return true;
        }
    }
    false
}

fn run(told: &Mutex<Told>, woken: &mut UnixStream) -> Result<(), String> {
    let connection = Connection::connect_to_env().map_err(|error| error.to_string())?;
    let plan = Plan { layer: Layer::Background, namespace: NAMESPACE, on: None, see_through: false };
    let (mut events, mut desk) = desk::open(&connection, plan)?;
    let mut work = Work {
        display: NonNull::new(connection.backend().display_ptr().cast::<c_void>()).ok_or("the connection has no display")?,
        queue: events.handle(),
        painter: Painter::new(desk.gpu)?,
        helix: Helix::default(),
        shown: None,
        backdrop: None,
        needs_thumbnail: true,
        turning: Turning::default(),
        changing_since: None,
        again: None,
    };

    let mut generation = 0;
    loop {
        events.dispatch_pending(&mut desk).map_err(|error| error.to_string())?;
        if work.painter.refused() {
            return Err("the graphics card refused it".to_string());
        }
        let (wishes, requested) = {
            let told = told.lock().unwrap_or_else(PoisonError::into_inner);
            if told.stop {
                return Ok(());
            }
            (told.wishes.clone(), told.generation)
        };
        if generation != requested {
            // Even A → B → A may have discarded A's previous thumbnail
            // while this thread was still working on the first request.
            generation = requested;
            work.needs_thumbnail = true;
            for canvas in desk.sheets().filter_map(|sheet| sheet.canvas.as_mut()) {
                canvas.hung_from = None;
            }
        }
        work.show(&mut desk, &wishes)?;
        if let Some(backdrop) = work.backdrop.take() {
            let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
            if told.generation == generation {
                told.publish(backdrop);
            }
        }
        desk::wait(&connection, &events, Some(woken), work.again)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_display_does_not_limit_a_faster_one_or_redraw_on_its_callbacks() {
        let start = Instant::now();
        let mut turning = Turning::default();
        for tick in 0..=240 {
            let now = start + Duration::from_secs_f64(tick as f64 / 240.);
            assert_eq!(next_frame(true, false, false), Frame::Animate);
            let slow = next_frame(true, tick % 4 != 0, false);
            assert_eq!(slow, if tick % 4 == 0 { Frame::Animate } else { Frame::Wait });
            let elapsed = turning.on(now);
            assert!((elapsed - tick as f64 / 240.).abs() < 1e-8);
        }
    }

    #[test]
    fn a_hidden_desktop_rests_and_resumes_without_a_jump() {
        let start = Instant::now();
        let mut turning = Turning::default();
        turning.on(start);
        let before = turning.on(start + Duration::from_millis(8));
        turning.rest();
        assert_eq!(turning.on(start + Duration::from_secs(60)), before);
        assert_eq!(next_frame(false, false, false), Frame::Wait);
        assert_eq!(next_frame(false, false, true), Frame::Still);
        assert_eq!(next_frame(true, true, true), Frame::Still);
        assert_eq!(next_frame(true, false, true), Frame::Animate);
    }

    #[test]
    fn the_glass_uses_the_uncropped_picture_and_its_original_aspect() {
        let (aspect, bytes) = thumbnail(&image::DynamicImage::new_rgb8(8, 16));
        assert_eq!(aspect, 0.5);
        assert_eq!(bytes.len(), (gpui::GLASS_WIDTH * gpui::GLASS_HEIGHT * 4) as usize);
        assert_eq!(&bytes[..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn the_sooner_of_two_is_kept_and_nothing_is_no_time() {
        let now = Instant::now();
        let later = now + Duration::from_millis(5);
        assert_eq!(sooner(Some(later), Some(now)), Some(now));
        assert_eq!(sooner(None, Some(later)), Some(later));
        assert_eq!(sooner(Some(now), None), Some(now));
        assert_eq!(sooner(None, None), None);
    }
}
