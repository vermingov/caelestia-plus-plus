//! What is playing: its cover, where in it the player is, and the words to
//! it as they are sung.

mod lyrics;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cae_core::{config, media, paths, web};
use gpui::{
    AnyElement, AppContext, Context, FontWeight, IntoElement, ObjectFit, Render, SharedString, Task, Window,
    div, img, prelude::*, px,
};

use super::pane::Reach;
use self::lyrics::Lyrics;
use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::pictures::Pictures;
use crate::ui::slider::{Slide, slider};
use crate::ui::rsx;

/// Where a player said it was, and when it said so. Between sayings the
/// position is that, plus however long it has been playing since.
#[derive(Clone, Copy)]
struct Heard {
    position: i64,
    at: Instant,
}

/// Paused players can still seek. Suppress only repeated stationary readings.
fn position_changed(before: Option<i64>, position: Option<i64>, playing: bool) -> bool {
    before != position || (playing && position.is_some())
}

/// Players often send artwork after the title, or change playback status
/// without changing either. Only refresh the parts whose inputs changed.
#[derive(Debug, PartialEq)]
struct Changes {
    cover: bool,
    lyrics: bool,
    position: bool,
    seek_target: bool,
}

impl Changes {
    fn between(before: Option<&media::NowPlaying>, next: &media::NowPlaying) -> Self {
        let lyrics = before.is_none_or(|old| old.artist != next.artist || old.title != next.title);
        let seek_target = before.is_none_or(|old| old.bus != next.bus || old.track != next.track);
        Self {
            cover: before.is_none_or(|old| old.art != next.art),
            lyrics,
            position: lyrics || seek_target,
            seek_target,
        }
    }

    fn retry_missing(&mut self, cover_missing: bool, lyrics_missing: bool) {
        self.cover |= cover_missing;
        self.lyrics |= lyrics_missing;
    }
}

fn selected<'a>(players: &'a [media::NowPlaying], chosen: &str) -> Option<&'a media::NowPlaying> {
    players.iter().find(|player| player.bus == chosen).or_else(|| players.first())
}

pub struct Media {
    players: Vec<media::NowPlaying>,
    /// The player being shown, by its name on the bus. Whichever is playing,
    /// until somebody chooses.
    chosen: String,
    heard: Option<Heard>,
    artwork: Option<Task<()>>,
    cover: Option<PathBuf>,
    lyrics: Lyrics,
    seek: Slide,
    pictures: Pictures,
    visible: bool,
    every: Duration,
    looking: Option<Task<()>>,
    polling: Option<Task<()>>,
}

fn minutes(microseconds: i64) -> String {
    let seconds = (microseconds / 1_000_000).max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A cover as a file: a player's own file as it is, one on the web fetched
/// once into the cache.
fn cover_of(art: &str) -> Option<PathBuf> {
    let available = |path: &PathBuf| path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0);
    if art.starts_with("file:") {
        return paths::file_uri(art).filter(available);
    }
    if !art.starts_with("http://") && !art.starts_with("https://") {
        return None;
    }
    let cache = paths::cache_dir(std::env::var_os("HOME")?).join("covers");
    let name = paths::cache_key(art.as_bytes());
    let kept = cache.join(format!("{name:016x}"));
    if available(&kept) {
        return Some(kept);
    }
    web::download(art, &kept).then_some(kept)
}

impl Media {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Media {
        let shell = reach.feeds.shell(cx);
        let every = config::lookup(shell, "dashboard.mediaUpdateInterval").and_then(serde_json::Value::as_u64).unwrap_or(500);

        // The bar already hears when what is playing changes. The position is
        // asked for, because no player announces it.
        let tracks = cx.observe(&reach.feeds.media, |page: &mut Media, _, cx| page.look(cx));
        cx.on_release(move |_, _| drop(tracks)).detach();
        let mut page = Media {
            players: Vec::new(),
            chosen: String::new(),
            heard: None,
            artwork: None,
            cover: None,
            lyrics: Lyrics::new(),
            seek: Slide::default(),
            pictures: Pictures::new(cx),
            visible: true,
            every: Duration::from_millis(every.clamp(100, 5000)),
            looking: None,
            polling: None,
        };
        page.look(cx);
        page
    }

    fn shown(&self) -> Option<&media::NowPlaying> {
        selected(&self.players, &self.chosen)
    }

    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if visible {
            self.look(cx);
        } else {
            self.looking = None;
            self.polling = None;
            self.lyrics.pause();
        }
    }

    /// Reads the players again, and if the track has changed, finds its
    /// cover and its words.
    fn look(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        self.looking = Some(cx.spawn(async move |page, cx| {
            let players = cx.background_spawn(async { media::all() }).await;
            let _ = page.update(cx, |page: &mut Media, cx| {
                // A hidden page stopped polling. On return an unchanged
                // track can still have a missing cover or lyrics to recover.
                if page.players == players && (players.is_empty() || page.polling.is_some()) {
                    return;
                }
                let old = std::mem::replace(&mut page.players, players);
                let before = selected(&old, &page.chosen);
                let next = page.shown();
                let changes = next.map(|now| Changes::between(before, now));
                let repoll = page.polling.is_none() || changes.as_ref().is_none_or(|change| change.position)
                    || before.map(|p| p.playing) != next.map(|p| p.playing);
                page.follow_track(changes, cx);
                if repoll {
                    page.listen(cx);
                }
                cx.notify();
            });
        }));
    }

    fn follow_track(&mut self, changes: Option<Changes>, cx: &mut Context<Self>) {
        // Old writes can finish against their original track. A player
        // change must not replace its last seek or inherit its held thumb.
        if changes.as_ref().is_none_or(|change| change.seek_target) {
            self.seek = Slide::default();
        }
        let Some(mut changes) = changes else {
            self.lyrics = Lyrics::new();
            self.artwork = None;
            (self.cover, self.heard) = (None, None);
            return;
        };
        if changes.position || self.polling.is_none() {
            changes.retry_missing(self.cover.is_none() && self.artwork.is_none(), self.lyrics.missing());
        }
        if changes.position {
            self.heard = None;
        }
        // Keep independent tasks so local artwork can appear immediately
        // while a lyrics provider is still answering, and vice versa.
        if changes.cover {
            self.cover = None;
            self.artwork = self.shown().filter(|now| !now.art.is_empty()).map(|now| {
                let art = now.art.clone();
                crate::ui::read_after(cx, Duration::ZERO, move || cover_of(&art), |page, cover| {
                    page.artwork = None;
                    page.cover = cover;
                    page.visible && page.cover.is_some()
                })
            });
        }
        if changes.lyrics && let Some(now) = self.shown() {
            self.lyrics = Lyrics::load(now, cx);
        }
    }

    /// One sequential poller per visible player. Replacing it also discards
    /// any pending response from the previous player.
    fn listen(&mut self, cx: &mut Context<Self>) {
        self.polling = None;
        let Some(mut bus) = self.shown().map(|now| now.bus.clone()) else { return };
        let every = self.every;
        self.polling = Some(cx.spawn(async move |page, cx| {
            loop {
                let (position, name) = cx.background_spawn(async move { (media::position(&bus), bus) }).await;
                bus = name;
                let landed = page.update(cx, |page: &mut Media, cx| {
                    let before = page.heard.map(|heard| heard.position);
                    page.heard = position.map(|position| Heard { position, at: Instant::now() });
                    if position_changed(before, position, page.shown().is_some_and(|now| now.playing)) {
                        cx.notify();
                    }
                });
                if landed.is_err() {
                    break;
                }
                cx.background_executor().timer(every).await;
            }
        }));
    }

    /// Where the player is now, in microseconds.
    fn position(&self) -> i64 {
        let (Some(heard), Some(now)) = (self.heard, self.shown()) else { return 0 };
        let since = if now.playing { heard.at.elapsed().as_micros() as i64 } else { 0 };
        let position = heard.position + since;
        if now.length > 0 { position.min(now.length) } else { position }
    }

    fn control(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(bus) = self.shown().map(|now| now.bus.clone()) else { return };
        cx.spawn(async move |page, cx| {
            cx.background_spawn(async move { media::control_on(&bus, action) }).await;
            let _ = page.update(cx, |page: &mut Media, cx| page.look(cx));
        })
        .detach();
    }

    fn transport(&self, cx: &mut Context<Self>) -> gpui::Div {
        let now = self.shown();
        let (there, playing) = (now.is_some(), now.is_some_and(|now| now.playing));
        let (back, forward) = (now.is_some_and(|now| now.can_go_previous), now.is_some_and(|now| now.can_go_next));
        let press = |symbol: &'static str, id: &'static str, action: &'static str, live: bool, large: bool, cx: &mut Context<Self>| {
            rsx! {
                <div
                    id={id}
                    class="flex flex-none items-center justify-center rounded-full"
                    size={px(if large { 44. } else { 36. })}
                    text_color={if live { theme::text() } else { theme::text_faint() }}
                    when={(large, |button| button.bg(if live { theme::highlight() } else { theme::glass_tile() }))}
                    when={(large && live, |button| button.shadow(theme::glass_rim()).text_color(theme::accent()))}
                    when={(live, |button| button.cursor_pointer().hover(|style| style.bg(if large { theme::accent_tint(0.23) } else { theme::white(0.09) })))}
                    onClick={cx.listener(move |page, _, _, cx| if live { page.control(action, cx) })}
                >
                    {glyph(symbol, px(if large { 26. } else { 22. }))}
                </div>
            }
        };
        rsx! {
            <div class="flex flex-none items-center justify-center gap-[10px]">
                {press("skip_previous", "previous", "Previous", back, false, cx)}
                {press(if playing { "pause" } else { "play_arrow" }, "play", "PlayPause", there, true, cx)}
                {press("skip_next", "next", "Next", forward, false, cx)}
            </div>
        }
    }
}

fn quiet(symbol: &'static str, says: &'static str) -> AnyElement {
    rsx! {
        <div class="flex flex-col flex-1 items-center justify-center gap-[12px]" text_color={theme::text_dim()}>
            {glyph(symbol, px(30.))}
            <div text_size={px(14.)}>{says}</div>
        </div>
    }
    .into_any_element()
}

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pictures.keep_one(self.cover.as_ref(), window, cx);
        let Some(now) = self.shown() else {
            return quiet("music_note", "Nothing is playing");
        };
        let position = self.position();
        let playing = now.playing;
        let title = SharedString::from(now.display_title());
        let (artist, album, length) = (now.artist.as_str(), now.album.as_str(), now.length);
        let can_seek = now.can_seek && length > 0 && !now.track.is_empty();
        let by = match (artist, album) {
            ("", _) => SharedString::from(&now.album),
            (_, "") => SharedString::from(&now.artist),
            _ => format!("{artist} · {album}").into(),
        };

        let progress = if can_seek {
            let bus = SharedString::from(&now.bus);
            let track = SharedString::from(&now.track);
            let seek_to = move |seconds: i64| media::set_position(&bus, &track, seconds * 1_000_000);
            slider(&self.seek, position / 1_000_000, (0, length / 1_000_000), seek_to).into_any_element()
        } else {
            rsx! { <div class="flex-none h-[4px] my-[6px] rounded-full" bg={theme::white(0.07)} /> }.into_any_element()
        };
        let shown_at = self.seek.showing(position / 1_000_000) * 1_000_000;

        let others: Vec<AnyElement> = self
            .players
            .iter()
            .filter(|_| self.players.len() > 1)
            .enumerate()
            .map(|(index, player)| {
                let (bus, is_shown) = (player.bus.clone(), now.bus == player.bus);
                rsx! {
                    <div
                        id={("player", index)}
                        class="flex flex-none items-center h-[26px] px-[10px] cursor-pointer max-w-[120px]"
                        rounded={px(7.)}
                        text_size={px(12.)}
                        bg={if is_shown { theme::highlight() } else { theme::glass_tile() }}
                        text_color={if is_shown { theme::accent() } else { theme::text_dim() }}
                        when={(!is_shown, |button| button.hover(|style| style.bg(theme::white(0.08)).text_color(theme::text())))}
                        onClick={cx.listener(move |page, _, _, cx| {
                            let changes = selected(&page.players, &bus).map(|next| Changes::between(page.shown(), next));
                            page.chosen.clone_from(&bus);
                            page.follow_track(changes, cx);
                            page.listen(cx);
                            cx.notify();
                        })}
                    >
                        <div class="truncate">{SharedString::from(&player.identity)}</div>
                    </div>
                }
                .into_any_element()
            })
            .collect();

        let ticking = playing && self.heard.is_some() && (length <= 0 || position < length);
        let words = self.lyrics.view(position, ticking, window, cx);

        rsx! {
            <div class="flex size-full" image_cache={self.pictures.cache()}>
                <div class="flex flex-col flex-none justify-between w-[340px] h-full p-[24px]" rounded_bl={theme::RADIUS} bg={theme::glass_well()}>
                    <div class="flex items-center gap-[18px]">
                        <div class="flex flex-none items-center justify-center size-[112px]" rounded={px(12.)} bg={theme::glass_tile()} text_color={theme::text_dim()}>
                            {match &self.cover {
                                Some(cover) => rsx! { <img src={cover.clone()} class="flex-none size-full" rounded={px(12.)} object_fit={ObjectFit::Cover} /> }
                                    .into_any_element(),
                                None => glyph("music_note", px(30.)).into_any_element(),
                            }}
                        </div>
                        <div class="flex flex-col flex-1 gap-[5px] min-w-[0px]">
                            <div class="truncate" text_size={px(17.)} font_weight={FontWeight::MEDIUM}>{title}</div>
                            <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>{by}</div>
                        </div>
                    </div>
                    <div class="flex flex-col gap-[6px]">
                        {progress}
                        <div class="flex justify-between" text_size={px(12.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                            <div>{minutes(shown_at)}</div>
                            <div>{if length > 0 { minutes(length) } else { String::new() }}</div>
                        </div>
                    </div>
                    {self.transport(cx)}
                    <div class="flex flex-wrap justify-center gap-[4px] min-h-[22px]">{...others}</div>
                </div>
                <div class="flex flex-col flex-1 min-w-[0px] h-full">{words}</div>
            </div>
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_artwork_replaces_only_the_cover() {
        let old = media::NowPlaying { title: "Song".into(), artist: "Artist".into(), ..Default::default() };
        let mut next = old.clone();
        next.playing = true;
        assert_eq!(Changes::between(Some(&old), &next), Changes { cover: false, lyrics: false, position: false, seek_target: false });
        next.art = "file:///new.jpg".into();
        assert_eq!(Changes::between(Some(&old), &next), Changes { cover: true, lyrics: false, position: false, seek_target: false });
        next.bus = "player-2".into();
        assert_eq!(Changes::between(Some(&old), &next), Changes { cover: true, lyrics: false, position: true, seek_target: true });
        next.title = "Another".into();
        next.art.clear();
        assert_eq!(Changes::between(Some(&old), &next), Changes { cover: false, lyrics: true, position: true, seek_target: true });
    }

    #[test]
    fn only_a_different_player_or_track_changes_the_seek_target() {
        let old = media::NowPlaying { bus: "player".into(), track: "/1".into(), ..Default::default() };
        let mut next = old.clone();
        next.artist = "New credit".into();
        let change = Changes::between(Some(&old), &next);
        assert!(change.position && !change.seek_target);
        next.track = "/2".into();
        assert!(Changes::between(Some(&old), &next).seek_target);
        next.track.clone_from(&old.track);
        next.bus = "other".into();
        assert!(Changes::between(Some(&old), &next).seek_target);
    }

    #[test]
    fn reopening_retries_only_missing_results_without_resetting_position() {
        let song = media::NowPlaying::default();
        for (missing, lyrics) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut changes = Changes::between(Some(&song), &song);
            changes.retry_missing(missing, lyrics);
            assert_eq!(changes, Changes { cover: missing, lyrics, position: false, seek_target: false });
        }
    }

    #[test]
    fn paused_seeks_and_lost_position_still_redraw() {
        assert!(!position_changed(Some(42), Some(42), false));
        assert!(position_changed(Some(42), Some(43), false));
        assert!(position_changed(Some(42), Some(42), true));
        assert!(position_changed(Some(42), None, false));
        assert!(!position_changed(None, None, true));
    }

    #[test]
    fn a_position_is_said_as_minutes_and_seconds() {
        assert_eq!(minutes(0), "0:00");
        assert_eq!(minutes(65_000_000), "1:05");
        assert_eq!(minutes(3_599_999_999), "59:59");
        assert_eq!(minutes(-5), "0:00");
    }
}
