//! Loading, timing and drawing the lyrics of one track.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use cae_core::{config, lyrics, media};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, Pixels, ScrollHandle, SharedString, Task, Window,
    div, point, prelude::*, px,
};

use super::{Media, quiet};
use super::super::pane::HEIGHT;
use crate::ease::{Curve, Tween};
use crate::theme;
use crate::ui::{rsx, visible_items};

/// How tall a line of the words is, which is what lets the one being sung be
/// kept in the middle by arithmetic.
const LINE: Pixels = px(34.);
const FOLLOW: Duration = Duration::from_millis(420);

fn lyric_window(count: usize, scroll: &Tween) -> (Pixels, Range<usize>, bool) {
    // Keep four previous lines above the active one. While both ends of a
    // transition are in the first five lines, the list stays still.
    let lead = 4.;
    let (line, done) = scroll.sample();
    let offset = LINE * -(line - lead).max(0.);
    let moving = !done && (line > lead || scroll.target() > lead);
    // The full pane height covers the viewport and its padding. Keep the
    // original offset so the six blank lines below the last lyric can scroll.
    let (_, rows) = visible_items(count, LINE, HEIGHT, offset, None);
    (offset, rows, moving)
}

/// A scroll animation redraws the same lines for many frames. Keep only
/// the current window of text, and drop it with the track.
#[derive(Default)]
struct Labels {
    rows: Range<usize>,
    text: Vec<SharedString>,
}

impl Labels {
    fn prepare(&mut self, lines: &[lyrics::Line], rows: Range<usize>) {
        // A long seek can pass a different set of rows every frame.
        // Materialise shared text only on the second draw of a range.
        if self.rows != rows {
            self.rows = rows;
            self.text.clear();
        } else if self.text.is_empty() {
            self.text.extend(lines[rows].iter().map(|line| SharedString::from(&line.text)));
        }
    }

    fn label(&self, index: usize, line: &lyrics::Line) -> SharedString {
        self.text.get(index - self.rows.start).cloned().unwrap_or_else(|| SharedString::from(&line.text))
    }
}

pub(super) struct Lyrics {
    lines: Option<Vec<lyrics::Line>>,
    loading: Option<Task<()>>,
    next_line: Option<Task<()>>,
    sung: Option<usize>,
    scrolled: Tween,
    list: ScrollHandle,
    labels: Labels,
}

impl Lyrics {
    pub(super) fn new() -> Self {
        Self {
            lines: None,
            loading: None,
            next_line: None,
            sung: None,
            scrolled: Tween::still(0.),
            list: ScrollHandle::new(),
            labels: Labels::default(),
        }
    }

    pub(super) fn missing(&self) -> bool {
        self.loading.is_none() && self.lines.is_none()
    }

    pub(super) fn pause(&mut self) {
        self.next_line = None;
    }

    /// Replacing the track drops its task and discards late answers.
    pub(super) fn load(now: &media::NowPlaying, cx: &mut Context<Media>) -> Self {
        let asked = lyrics::Track {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
            length: now.length / 1_000_000,
        };
        let read = move || {
            let shell = config::read(config::File::Shell);
            let said = |path: &str| config::lookup(&shell, path).and_then(serde_json::Value::as_str).unwrap_or_default();
            let folder = match said("paths.lyricsDir") {
                "" => lyrics::default_folder(),
                path => PathBuf::from(path),
            };
            lyrics::find(&asked, lyrics::From::named(said("services.lyricsBackend")), &folder)
        };
        let loading = crate::ui::read_after(cx, Duration::ZERO, read, |page, lines| {
            page.lyrics.loading = None;
            page.lyrics.lines = lines;
            page.visible
        });
        Self { loading: Some(loading), ..Self::new() }
    }

    pub(super) fn view(&mut self, position: i64, ticking: bool, window: &mut Window, cx: &mut Context<Media>) -> AnyElement {
        self.next_line = None;
        let Some(lines) = &self.lines else {
            return if self.loading.is_some() {
                quiet("lyrics", "Looking for the words")
            } else {
                quiet("music_off", "No words found for this one")
            };
        };
        let sung = lyrics::current(lines, position / 1000);
        if sung != self.sung {
            self.sung = sung;
            self.scrolled.go(sung.unwrap_or(0) as f32, FOLLOW, Curve::Settle);
        }
        let (offset, visible, moving) = lyric_window(lines.len(), &self.scrolled);
        self.list.set_offset(point(px(0.), offset));

        // Only the line transition needs a repaint every frame. Between
        // lines, wake when the displayed second or the lyric changes.
        if moving {
            window.request_animation_frame();
        } else if ticking {
            let delay = next_change(lines, self.sung, position);
            self.next_line = Some(cx.spawn(async move |page, cx| {
                cx.background_executor().timer(delay).await;
                let _ = page.update(cx, |_, cx| cx.notify());
            }));
        }

        self.labels.prepare(lines, visible.clone());
        let words = rsx! {
            <div id="words" class="flex flex-col flex-1 min-h-[0px] px-[28px] py-[14px] overflow-y-scroll" track_scroll={&self.list}>
                <div class="flex-none" h={LINE * visible.start as f32} />
                {for index in visible.clone() {
                    <div
                        key={index}
                        class="flex flex-none items-center truncate"
                        h={LINE}
                        text_size={px(if Some(index) == sung { 17. } else { 14. })}
                        font_weight={if Some(index) == sung { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }}
                        text_color={match sung {
                            Some(sung) if index == sung => theme::accent(),
                            Some(sung) if index < sung => theme::text_faint(),
                            _ => theme::text_dim(),
                        }}
                    >
                        {self.labels.label(index, &lines[index])}
                    </div>
                }}
                // Room under the last line for it to be sung in the same
                // place the others were.
                <div class="flex-none" h={LINE * (lines.len() - visible.end + 6) as f32} />
            </div>
        };
        words.into_any_element()
    }
}

fn next_change(lines: &[lyrics::Line], sung: Option<usize>, position: i64) -> Duration {
    let second = 1_000_000 - position.rem_euclid(1_000_000);
    let next = lines.get(sung.map_or(0, |index| index + 1));
    let until = next.map(|line| line.at.saturating_mul(1000).saturating_sub(position)).unwrap_or(second);
    Duration::from_micros(until.clamp(1_000, second.max(1_000)) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_follows_forward_and_reverse_seeks_even_with_equal_window_sizes() {
        let lines: Vec<_> = (0..100).map(|at| lyrics::Line { at, text: format!("Sang {at} 🎵") }).collect();
        let mut labels = Labels::default();
        for range in [0..0, 0..15, 1..16, 83..98, 89..100, 0..11] {
            for expected in [0, range.len(), range.len()] {
                labels.prepare(&lines, range.clone());
                assert_eq!(labels.text.len(), expected);
                for index in range.clone() {
                    assert_eq!(labels.label(index, &lines[index]).as_str(), lines[index].text);
                }
            }
        }
    }

    #[test]
    fn lyrics_keep_their_offset_and_indices_through_seeks() {
        assert_eq!(lyric_window(0, &Tween::still(0.)), (px(0.), 0..0, false));
        let mut scroll = Tween::still(0.);
        scroll.go(4., FOLLOW, Curve::Settle);
        assert_eq!(lyric_window(5, &scroll), (px(0.), 0..5, false));
        scroll.jump(499.);
        let (offset, rows, _) = lyric_window(500, &scroll);
        assert_eq!(offset, LINE * -495.);
        assert_eq!(rows.end, 500);
        assert!(rows.contains(&495) && rows.len() <= 17);
        scroll.go(0., Duration::from_secs(60), Curve::Settle);
        assert!(lyric_window(500, &scroll).2);
        scroll.jump(100.5);
        let (offset, rows, _) = lyric_window(500, &scroll);
        assert_eq!(offset, LINE * -96.5);
        assert!(rows.contains(&96) && rows.contains(&107) && rows.len() <= 17);
    }

    #[test]
    fn wake_at_the_next_lyric_or_clock_tick() {
        let lines = [lyrics::Line { at: 350, text: String::new() }, lyrics::Line { at: 3100, text: String::new() }];
        assert_eq!(next_change(&lines, None, 100_000), Duration::from_millis(250));
        assert_eq!(next_change(&lines, Some(0), 400_000), Duration::from_millis(600));
        assert_eq!(next_change(&lines, Some(0), 3_040_000), Duration::from_millis(60));
        assert_eq!(next_change(&lines, Some(1), 3_500_000), Duration::from_millis(500));
    }
}
