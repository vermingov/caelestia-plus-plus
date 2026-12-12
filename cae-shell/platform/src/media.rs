//! What is playing, over MPRIS.
//!
//! Every player that cares to be controlled owns a bus name beginning
//! `org.mpris.MediaPlayer2.` and answers the same two interfaces on the same
//! object path. The bar wants one of them — whichever is actually playing,
//! falling back to whichever exists — and the four buttons that go with it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak, mpsc::SyncSender};
use std::time::Duration;

use serde::Serialize;
use zbus::blocking::{Connection, Proxy};
use zbus::names::BusName;
use zbus::zvariant::{ObjectPath, OwnedValue};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
type Properties = HashMap<String, OwnedValue>;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    /// The player's bus name, so a control knows who to talk to.
    pub bus: String,
    /// What the player calls itself: "Spotify", "Firefox".
    pub identity: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Where the cover is: a `file://` of the player's own, or an address on
    /// the web. Empty where the player gives none.
    pub art: String,
    /// How long the track is, in microseconds. Zero for a stream, which has
    /// no end to be some way towards.
    pub length: i64,
    /// The player's own name for the track, which seeking has to quote back
    /// at it so that a seek never lands in the next song.
    pub track: String,
    pub playing: bool,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_seek: bool,
}

impl NowPlaying {
    /// Streams without track metadata use the player name.
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.identity } else { &self.title }
    }
}

/// Share only the live transport. Each request still resolves the player
/// and reads current properties. Never replay a control after a disconnect.
fn connection() -> Option<Connection> {
    watcher().map(|watch| watch.bus.clone()).or_else(|| Connection::session().ok())
}

fn players(connection: &Connection) -> Vec<String> {
    let Ok(proxy) = Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return Vec::new();
    };
    proxy
        .call::<_, _, Vec<String>>("ListNames", &())
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name.starts_with(PREFIX))
        .collect()
}

fn properties(connection: &Connection, bus: &str, interface: &str) -> Properties {
    Proxy::new(connection, bus, PATH, PROPERTIES)
        .ok()
        .and_then(|proxy| proxy.call::<_, _, Properties>("GetAll", &(interface,)).ok())
        .unwrap_or_default()
}

fn text(properties: &mut Properties, key: &str) -> String {
    properties.remove(key).and_then(|value| String::try_from(value).ok()).unwrap_or_default()
}

/// A count of microseconds. The specification says signed; players that did
/// not read it send unsigned, and one or two send a double.
fn whole(properties: &Properties, key: &str) -> i64 {
    let Some(value) = properties.get(key) else { return 0 };
    i64::try_from(value)
        .ok()
        .or_else(|| u64::try_from(value).ok().map(|length| length as i64))
        .or_else(|| f64::try_from(value).ok().map(|length| length as i64))
        .unwrap_or(0)
}

fn flag(properties: &Properties, key: &str) -> bool {
    properties.get(key).and_then(|value| bool::try_from(value).ok()).unwrap_or(false)
}

fn playing(player: &Properties) -> bool {
    player.get("PlaybackStatus").and_then(|value| <&str>::try_from(value).ok()) == Some("Playing")
}

fn decode(bus: String, identity: String, mut player: Properties) -> NowPlaying {
    let mut metadata = player.remove("Metadata").and_then(|value| Properties::try_from(value).ok()).unwrap_or_default();
    let artist = metadata
        .remove("xesam:artist")
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .map(|names| names.join(", "))
        .unwrap_or_default();
    let track = metadata
        .get("mpris:trackid")
        .and_then(|value| <&ObjectPath>::try_from(value).ok())
        .map(|path| path.as_str().to_string())
        .unwrap_or_else(|| text(&mut metadata, "mpris:trackid"));

    NowPlaying {
        identity: if identity.is_empty() { bus.trim_start_matches(PREFIX).to_string() } else { identity },
        bus,
        title: text(&mut metadata, "xesam:title"),
        artist,
        album: text(&mut metadata, "xesam:album"),
        art: text(&mut metadata, "mpris:artUrl"),
        length: whole(&metadata, "mpris:length"),
        track,
        playing: playing(&player),
        can_go_next: flag(&player, "CanGoNext"),
        can_go_previous: flag(&player, "CanGoPrevious"),
        can_seek: flag(&player, "CanSeek"),
    }
}

fn candidates(connection: &Connection) -> impl Iterator<Item = (String, Properties)> + '_ {
    players(connection).into_iter().filter_map(|bus| {
        let player = properties(connection, &bus, PLAYER);
        (!player.is_empty()).then_some((bus, player))
    })
}

/// The bar wants the first playing candidate or the first available one.
/// Only query identity and unpack metadata for the candidate we will show.
fn preferred(candidates: impl Iterator<Item = (String, Properties)>) -> Option<(String, Properties)> {
    let mut fallback = None;
    for candidate in candidates {
        if playing(&candidate.1) {
            return Some(candidate);
        }
        fallback.get_or_insert(candidate);
    }
    fallback
}

fn describe(connection: &Connection, (bus, player): (String, Properties)) -> NowPlaying {
    let identity = text(&mut properties(connection, &bus, "org.mpris.MediaPlayer2"), "Identity");
    decode(bus, identity, player)
}

fn read(connection: &Connection) -> Option<NowPlaying> {
    preferred(candidates(connection)).map(|candidate| describe(connection, candidate))
}

/// Every player there is, the ones that are playing first: for somewhere
/// with room to choose between them.
pub fn all() -> Vec<NowPlaying> {
    let Some(connection) = connection() else { return Vec::new() };
    let mut players: Vec<_> = candidates(&connection).map(|candidate| describe(&connection, candidate)).collect();
    players.sort_by_key(|player| !player.playing);
    players
}

/// How far into its track a player is, in microseconds. Asked for rather
/// than watched: a player does not announce its position as it plays, only
/// when it jumps.
pub fn position(bus: &str) -> Option<i64> {
    // A fresh player proxy fetches all metadata before answering a property
    // read. Ask directly for just the position.
    let bus_connection = connection()?;
    let proxy = Proxy::new(&bus_connection, bus, PATH, PROPERTIES).ok()?;
    let position = proxy
        .call::<_, _, OwnedValue>("Get", &(PLAYER, "Position"))
        .ok()
        // Fall back to the original bulk read for a GetAll-only player or
        // a disconnected watch socket.
        .or_else(|| properties(&connection()?, bus, PLAYER).remove("Position"))?;
    i64::try_from(position).ok()
}

/// Moves a player to `position` microseconds into `track`, which is the
/// track it was showing when somebody chose where to go.
pub fn set_position(bus: &str, track: &str, position: i64) {
    let (Ok(bus), Ok(track)) = (BusName::try_from(bus), ObjectPath::try_from(track)) else { return };
    let Some(connection) = connection() else { return };
    if let Ok(proxy) = Proxy::new(&connection, bus, PATH, PLAYER) {
        let _ = proxy.call::<_, _, ()>("SetPosition", &(track, position));
    }
    nudge();
}

/// `control`, for one player in particular.
pub fn control_on(bus: &str, action: &str) {
    send(Some(bus), action);
}

fn send(selected: Option<&str>, action: &str) {
    if !["PlayPause", "Next", "Previous", "Stop"].contains(&action) {
        return;
    }
    let Some(connection) = connection() else { return };
    let destination = match selected {
        Some(bus) => BusName::try_from(bus),
        None => {
            let Some((bus, _)) = preferred(candidates(&connection)) else { return };
            BusName::try_from(bus)
        }
    };
    let Ok(bus) = destination else { return };
    if let Ok(proxy) = Proxy::new(&connection, bus, PATH, PLAYER) {
        let _ = proxy.call::<_, _, ()>(action, &());
        nudge();
    }
}

/// What is playing right now, for a caller that has just started listening.
pub fn now() -> Option<NowPlaying> {
    connection().and_then(|connection| read(&connection))
}

/// What players say when anything about them changes, and what the bus says
/// when one comes or goes.
const SAID: [&str; 2] = [
    "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2'",
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
];

/// The dashboard polls position separately. Skip only known changes that
/// cannot affect NowPlaying. Invalidation, new properties and broken signals
/// still trigger a fresh read, as do player arrivals and departures.
fn affects_track(message: zbus::Message) -> bool {
    use zbus::zvariant::Value;

    if message.header().path().is_none_or(|path| path.as_str() != PATH) {
        return true;
    }
    let Some(signal) = zbus::fdo::PropertiesChanged::from_message(message) else { return true };
    let Ok(args) = signal.args() else { return true };
    args.interface_name.as_str() != PLAYER
        || !args.invalidated_properties.is_empty()
        || args.changed_properties.is_empty()
        || args.changed_properties.iter().any(|(&key, value)| {
            !matches!((key, value), ("Volume" | "Rate", Value::F64(_)) | ("Position", Value::I64(_)))
        })
}

/// A new track is several things said at once — the metadata, then that it
/// is playing — and they are read as one.
const SETTLE: Duration = Duration::from_millis(80);

/// How long the players are trusted to say what changed before it is looked
/// at anyway. The specification has every player announce a new track or a
/// pause; one that does not is shown it this late at worst.
const LOOK_ANYWAY: Duration = Duration::from_secs(30);

/// Calls `on_change` whenever what is playing changes. Blocks; own thread.
///
/// Told by the players rather than asking them. Asking was a round of calls
/// every two seconds to every player there was — a browser woken to answer,
/// all day, whether anything was playing or not.
pub fn watch(mut on_change: impl FnMut(Option<NowPlaying>)) {
    let mut last = None;
    let mut publish = |playing: Option<NowPlaying>| {
        if last.as_ref() != Some(&playing) {
            last = Some(playing.clone());
            on_change(playing);
        }
    };
    crate::signals::follow_session(|bus, _| {
        follow(bus, &mut publish);
        publish(None);
    });
}

/// One listener owns its connection and wake channel until the bus closes.
fn follow(bus: Connection, mut publish: impl FnMut(Option<NowPlaying>)) {
    let (nudge, heard) = crate::signals::listen_if(&bus, &SAID, "mpris", affects_track).unzip();
    let watch = Arc::new(Watch { bus, nudge });
    if let Ok(mut slot) = WATCH.lock() {
        *slot = Arc::downgrade(&watch);
    }
    while !watch.bus.is_closed() {
        let playing = read(&watch.bus);
        if watch.bus.is_closed() {
            break;
        }
        publish(playing);
        crate::signals::wait(heard.as_ref(), LOOK_ANYWAY, SETTLE, Duration::from_secs(2));
    }
}

struct Watch {
    bus: Connection,
    nudge: Option<SyncSender<()>>,
}

static WATCH: Mutex<Weak<Watch>> = Mutex::new(Weak::new());

fn watcher() -> Option<Arc<Watch>> {
    WATCH.lock().ok()?.upgrade().filter(|watch| !watch.bus.is_closed())
}

/// Refresh after a control, even when the player emits no signal.
fn nudge() {
    if let Some(watch) = watcher()
        && let Some(nudge) = &watch.nudge
    {
        let _ = nudge.try_send(());
    }
}

/// One of "PlayPause", "Next", "Previous" or "Stop", sent to whichever player
/// the bar is currently showing.
pub fn control(action: &str) {
    send(None, action);
}

#[cfg(test)]
mod tests {
    use super::*;

    use zbus::zvariant::Value;

    fn string(value: &str) -> OwnedValue {
        OwnedValue::try_from(Value::from(value)).unwrap()
    }

    #[test]
    fn only_known_player_noise_skips_a_refresh() {
        let signal = || zbus::Message::signal(PATH, PROPERTIES, "PropertiesChanged").unwrap();
        let refresh = |interface: &str, changes: &[(&str, Value)], invalid: &[&str]| {
            let changed: HashMap<_, _> = changes.iter().map(|(key, value)| (*key, value)).collect();
            affects_track(signal().build(&(interface, changed, invalid)).unwrap())
        };
        let volume = || ("Volume", Value::F64(0.5));
        assert!(!refresh(PLAYER, &[volume(), ("Position", Value::I64(123)), ("Rate", Value::F64(1.0))], &[]));
        assert!(refresh(PLAYER, &[volume(), ("PlaybackStatus", Value::from("Paused"))], &[]));
        assert!(refresh(PLAYER, &[volume()], &["Metadata"]));
        assert!(refresh(PLAYER, &[("Volume", Value::Bool(false))], &[]));
        assert!(refresh(PLAYER, &[("NewProperty", Value::F64(1.0))], &[]));
        assert!(refresh(PLAYER, &[], &[]));
        assert!(refresh("org.mpris.MediaPlayer2", &[volume()], &[]));
        assert!(affects_track(signal().build(&()).unwrap()));
    }

    #[test]
    fn selection_is_stable_and_stops_at_the_first_playing_candidate() {
        let choices = |status: &str| ("first".into(), Properties::from([("PlaybackStatus".into(), string(status))]));
        let paused = choices("Paused");
        let later = ("second".into(), Properties::from([("PlaybackStatus".into(), string("Playing"))]));
        let mut candidates = [paused, later, choices("Playing")].into_iter();
        assert_eq!(preferred(&mut candidates).unwrap().0, "second");
        assert_eq!(candidates.len(), 1);
        let mut stopped = choices("Stopped");
        stopped.0 = "second".into();
        assert_eq!(preferred([choices("Paused"), stopped].into_iter()).unwrap().0, "first");
        assert!(preferred(std::iter::empty()).is_none());
    }

    #[test]
    fn metadata_accepts_both_track_id_encodings_and_nonstandard_lengths() {
        let id = "/track/42";
        let path = OwnedValue::try_from(Value::from(ObjectPath::try_from(id).unwrap())).unwrap();
        for (track, length) in [(path, OwnedValue::from(42u64)), (string(id), OwnedValue::from(42.5f64))] {
            let metadata = Properties::from([
                ("mpris:trackid".into(), track),
                ("mpris:length".into(), length),
                ("xesam:artist".into(), OwnedValue::try_from(Value::from(vec!["A", "B"])).unwrap()),
            ]);
            let player = Properties::from([
                ("Metadata".into(), metadata.into()),
                ("CanSeek".into(), true.into()),
            ]);
            let decoded = decode(format!("{PREFIX}demo"), String::new(), player);
            assert_eq!(decoded.identity, "demo");
            assert_eq!(decoded.artist, "A, B");
            assert_eq!(decoded.track, id);
            assert_eq!(decoded.length, 42);
            assert!(decoded.can_seek && !decoded.playing);
        }
    }

    #[test]
    fn only_mpris_names_count_as_players() {
        // The filter is the whole of the discovery, so it is worth pinning:
        // every player is under this prefix and nothing else is.
        assert!("org.mpris.MediaPlayer2.spotify".starts_with(PREFIX));
        assert!(!"org.freedesktop.Notifications".starts_with(PREFIX));
    }

    #[test]
    fn an_unknown_action_is_refused() {
        // `control` takes a string from the front end, and a bad one must not
        // become an arbitrary method call on somebody else's bus name.
        control("Quit");
        control("../../etc");
    }
}
