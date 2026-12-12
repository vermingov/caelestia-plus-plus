//! The words to what is playing, timed to it.
//!
//! Looked for where the QML shell looked, in the order it looked: a `.lrc`
//! beside the person's music, then LRCLIB, then NetEase, unless the settings
//! say to ask one of them only. What is found on the web is kept under the
//! cache directory, because a song is played more than once and its words do
//! not change. All of it is slow and none of it is sure, so it is asked for
//! away from the thread that draws, and a song with no words found is a song
//! with no words.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{paths, web};

/// One line, and how far into the track it is sung, in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: i64,
    pub text: String,
}

/// What is being looked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// In seconds, where the player says.
    pub length: i64,
}

/// Where to look, as `services.lyricsBackend` names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    #[default]
    Anywhere,
    Local,
    Lrclib,
    NetEase,
}

impl From {
    pub fn named(name: &str) -> From {
        match name.to_lowercase().as_str() {
            "local" => From::Local,
            "lrclib" => From::Lrclib,
            "netease" => From::NetEase,
            _ => From::Anywhere,
        }
    }
}

/// `[01:23.45]` and `[01:23]` and `[1:23.456]`, as milliseconds. Nothing for
/// a tag that is not a time: `[ar: somebody]` is a fact about the file.
fn stamp(tag: &str) -> Option<i64> {
    let (minutes, seconds) = tag.split_once(':')?;
    let minutes: i64 = minutes.trim().parse().ok()?;
    let seconds: f64 = seconds.trim().parse().ok()?;
    Some(minutes * 60_000 + (seconds * 1000.).round() as i64)
}

/// An LRC file as its lines, in the order they are sung. A line may carry
/// several times, for a chorus written once; one that carries none is not a
/// lyric. Lines with nothing in them are kept: they are the gaps between
/// verses, and what is showing during one is nothing.
pub fn parse(lrc: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut times = Vec::new();
    for raw in lrc.lines() {
        let mut rest = raw.trim();
        while let Some(tagged) = rest.strip_prefix('[') {
            let Some((tag, after)) = tagged.split_once(']') else { break };
            let Some(at) = stamp(tag) else { break };
            times.push(at);
            rest = after.trim_start();
        }
        lines.extend(times.drain(..).map(|at| Line { at, text: rest.to_string() }));
    }
    lines.sort_by_key(|line| line.at);
    lines
}

/// Which line is being sung at `position` milliseconds: the last one that
/// has started. Input is in chronological order, as returned by parse.
pub fn current(lines: &[Line], position: i64) -> Option<usize> {
    lines.partition_point(|line| line.at <= position).checked_sub(1)
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Players can join several artists in one field. Match a credited name,
/// not a substring like "Queen" in "Queens of the Stone Age".
fn by_artist(credit: &str, artist: &str) -> bool {
    artist.is_empty() || artist.split(", ").any(|name| credit.split(", ").any(|part| same_name(name, part)))
}

/// A `.lrc` under `dir` whose name has the artist and the title in it.
fn beside_the_music(dir: &Path, title: &str, artist: &str, depth: usize) -> Option<PathBuf> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let directory = match entry.file_type() {
            Ok(kind) if !kind.is_symlink() => kind.is_dir(),
            _ => entry.path().is_dir(),
        };
        if directory {
            if depth > 0 {
                folders.push(entry.path());
            }
            continue;
        }
        let name = entry.file_name();
        if !Path::new(&name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lrc")) {
            continue;
        }
        let name = name.to_string_lossy().to_lowercase();
        if name.contains(title) && name.contains(artist) {
            return Some(entry.path());
        }
    }
    // A collection is folders of folders, and not endlessly so.
    folders.iter().find_map(|folder| beside_the_music(folder, title, artist, depth - 1))
}

fn local(track: &Track, dir: &Path) -> Option<Vec<Line>> {
    let file = beside_the_music(dir, &track.title.to_lowercase(), &track.artist.to_lowercase(), 4)?;
    Some(parse(&std::fs::read_to_string(file).ok()?)).filter(|lines| !lines.is_empty())
}

fn lrclib(track: &Track) -> Option<String> {
    let named = format!("track_name={}&artist_name={}", web::encoded(&track.title), web::encoded(&track.artist));
    let mut exactly = format!("https://lrclib.net/api/get?{named}");
    if !track.album.is_empty() {
        exactly += &format!("&album_name={}", web::encoded(&track.album));
    }
    if track.length > 0 {
        exactly += &format!("&duration={}", track.length);
    }
    let synced = |song: &Value| song.get("syncedLyrics")?.as_str().filter(|lrc| !lrc.is_empty()).map(str::to_string);

    web::json(&exactly, None).as_ref().and_then(synced).or_else(|| {
        // Asked for exactly, a song that is there under a slightly different
        // album or length is not found. Asked for loosely, it is.
        let found = web::json(&format!("https://lrclib.net/api/search?{named}"), None)?;
        found.as_array()?.iter().find_map(|song| {
            let title = song.get("trackName").or_else(|| song.get("name"))?.as_str()?;
            let artist = song.get("artistName").and_then(Value::as_str).unwrap_or_default();
            if same_name(title, &track.title) && by_artist(artist, &track.artist) {
                synced(song)
            } else {
                None
            }
        })
    })
}

fn netease(track: &Track) -> Option<String> {
    // It answers nothing that does not look as if it came from its own pages.
    const SITE: &str = "https://music.163.com/";
    let query = web::encoded(&format!("{} {}", track.title, track.artist));
    let found = web::json(&format!("https://music.163.com/api/search/get?s={query}&type=1&limit=5"), Some(SITE))?;
    let songs = found.get("result")?.get("songs")?.as_array()?;
    let id = songs.iter().find_map(|song| {
        if !same_name(song.get("name")?.as_str()?, &track.title) {
            return None;
        }
        let mut artists = song.get("artists")?.as_array()?.iter().filter_map(|artist| artist.get("name")?.as_str());
        if !artists.any(|artist| by_artist(artist, &track.artist)) {
            return None;
        }
        song.get("id")?.as_i64()
    })?;
    let lyric = web::json(&format!("https://music.163.com/api/song/lyric?id={id}&lv=1"), Some(SITE))?;
    lyric.get("lrc")?.get("lyric")?.as_str().map(str::to_string)
}

fn kept_at(track: &Track) -> PathBuf {
    let key = format!("{}\n{}", track.artist.to_lowercase(), track.title.to_lowercase());
    paths::cache_dir(paths::home()).join(format!("lyrics/{:016x}.lrc", paths::cache_key(key.as_bytes())))
}

/// The words to `track`, from `from`, or nothing. `music` is where the
/// person keeps `.lrc` files of their own.
pub fn find(track: &Track, from: From, music: &Path) -> Option<Vec<Line>> {
    if track.title.is_empty() {
        return None;
    }
    if matches!(from, From::Anywhere | From::Local)
        && let Some(lines) = local(track, music)
    {
        return Some(lines);
    }
    if from == From::Local {
        return None;
    }

    cached(&kept_at(track), || match from {
        From::Lrclib => lrclib(track),
        From::NetEase => netease(track),
        _ => lrclib(track).or_else(|| netease(track)),
    })
}

/// The providers cannot distinguish an outage from a missing song here.
/// Cache only timed words and retry old empty or unusable entries.
fn cached(kept: &Path, fetch: impl FnOnce() -> Option<String>) -> Option<Vec<Line>> {
    let timed = |lrc: &str| {
        let lines = parse(lrc);
        lines.iter().any(|line| !line.text.is_empty()).then_some(lines)
    };
    if let Ok(lrc) = std::fs::read_to_string(kept)
        && let Some(lines) = timed(&lrc)
    {
        return Some(lines);
    }
    let lrc = fetch()?;
    let lines = timed(&lrc)?;
    let _ = paths::write_atomic(kept, lrc);
    Some(lines)
}

/// Where `.lrc` files are kept when the config does not say.
pub fn default_folder() -> PathBuf {
    paths::home().join("Music/Lyrics")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_lrc_file_is_read_in_the_order_it_is_sung() {
        let lrc = "[ar: Somebody]\n[ti: A song]\n[00:12.50] First line\n[01:02.00][00:40.10] The chorus\n[00:30] \n[bad] not a lyric\nNeither is this\n";
        let lines = parse(lrc);
        let said: Vec<(i64, &str)> = lines.iter().map(|line| (line.at, line.text.as_str())).collect();
        assert_eq!(said, [(12_500, "First line"), (30_000, ""), (40_100, "The chorus"), (62_000, "The chorus")]);
    }

    #[test]
    fn the_line_being_sung_is_the_last_one_that_has_started() {
        let lines = parse("[00:10.00] one\n[00:20.00] two\n[00:30.00] three\n");
        assert_eq!(current(&lines, 0), None, "nothing is sung before the first line");
        assert_eq!(current(&lines, 10_000), Some(0));
        assert_eq!(current(&lines, 29_999), Some(1));
        assert_eq!(current(&lines, 600_000), Some(2));
    }

    #[test]
    fn the_last_simultaneous_line_wins_even_after_seeking_back() {
        let lines = parse("[01:01] later\n[00:30] first\n[00:30] second");
        assert_eq!(current(&lines, 61_000), Some(2));
        assert_eq!(current(&lines, 30_000), Some(1));
        assert_eq!(current(&lines, 29_999), None);
        assert_eq!(current(&[], 50_000), None);
    }

    #[test]
    fn a_backend_is_known_by_the_name_the_settings_write() {
        assert_eq!(From::named("LRCLIB"), From::Lrclib);
        assert_eq!(From::named("NetEase"), From::NetEase);
        assert_eq!(From::named("Local"), From::Local);
        assert_eq!(From::named("Auto"), From::Anywhere);
        assert_eq!(From::named(""), From::Anywhere);
    }

    #[test]
    fn a_file_beside_the_music_is_found_by_what_it_is_called() {
        let dir = std::env::temp_dir().join(format!("cae-lyrics-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Albums/First")).unwrap();
        std::fs::write(dir.join("Albums/First/Somebody - A Song.lrc"), "[00:01.00] la\n").unwrap();
        std::fs::write(dir.join("Albums/First/notes.txt"), "A Song by Somebody").unwrap();

        let track = Track { title: "a song".into(), artist: "somebody".into(), ..Track::default() };
        assert_eq!(local(&track, &dir), Some(vec![Line { at: 1000, text: "la".into() }]));
        let other = Track { title: "another".into(), artist: "somebody".into(), ..Track::default() };
        assert_eq!(local(&other, &dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_search_follows_directory_links_and_honours_the_depth_limit() {
        let root = std::env::temp_dir().join(format!("cae-lyrics-depth-{}", std::process::id()));
        let library = root.join("library");
        let target = root.join("actual");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::create_dir_all(target.join("2/3/4/5")).unwrap();
        std::os::unix::fs::symlink(&target, library.join("album")).unwrap();
        std::fs::write(target.join("2/3/4/5/Title.lrc"), "[00:01] too deep").unwrap();
        let track = Track { title: "title".into(), ..Track::default() };
        assert_eq!(local(&track, &library), None);
        std::fs::write(target.join("2/3/4/Title.LRC"), "[00:02] just right").unwrap();
        assert_eq!(local(&track, &library).unwrap()[0].text, "just right");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_lookups_and_old_empty_files_do_not_hide_the_next_result() {
        let dir = std::env::temp_dir().join(format!("cae-lyrics-recovery-{}", std::process::id()));
        let path = dir.join("song.lrc");
        assert_eq!(cached(&path, || None), None);
        assert_eq!(cached(&path, || Some("untimed text".into())), None);
        assert!(!path.exists());
        for old in ["", "untimed text", "[00:02]"] {
            paths::write_atomic(&path, old).unwrap();
            let found = cached(&path, || Some("[00:01] line".into())).unwrap();
            assert_eq!(found[0].text, "line");
            assert_eq!(cached(&path, || panic!("already cached")), Some(found));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loose_search_checks_whole_artist_names() {
        assert!(by_artist("Singer", "Band, SINGER"));
        assert!(by_artist("Band, Singer", "singer"));
        assert!(!by_artist("Queens of the Stone Age", "Queen"));
        assert!(!same_name("One More Time", "One"));
    }

    #[test]
    fn the_same_song_is_the_same_cache_file_however_it_is_capitalised() {
        let a = Track { title: "A Song".into(), artist: "Somebody".into(), ..Track::default() };
        let b = Track { title: "a song".into(), artist: "SOMEBODY".into(), album: "Whatever".into(), length: 200 };
        assert_eq!(kept_at(&a), kept_at(&b));
    }
}

/// Run by hand, with `--ignored --nocapture`: whether the two services still
/// answer the way this reads them.
#[cfg(test)]
mod probe {
    use super::*;

    #[test]
    #[ignore = "diagnostic: asks LRCLIB and NetEase for the words to a well-known song"]
    fn a_well_known_song() {
        let track = Track { title: "Bohemian Rhapsody".into(), artist: "Queen".into(), ..Track::default() };
        for (name, found) in [("lrclib", lrclib(&track)), ("netease", netease(&track))] {
            let lines = found.map(|lrc| parse(&lrc)).unwrap_or_default();
            println!("{name}: {} lines; first: {:?}", lines.len(), lines.iter().find(|line| !line.text.is_empty()));
        }
    }
}
