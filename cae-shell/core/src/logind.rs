//! What the login manager says about this session.
//!
//! Three things matter to a shell: somebody has asked for the screen to be
//! locked (`loginctl lock-session`, which is also what a lid or a key can be
//! wired to), somebody has asked for it to be unlocked, and the machine is
//! about to sleep. The third is why a locked machine does not wake up
//! showing what was on the screen before it slept.
//!
//! The unlock signal is also the way back in when something has gone wrong
//! with the lock screen itself: from a terminal, on another seat or over
//! ssh, `loginctl unlock-session` reaches here.

use std::time::Duration;

use async_io::Timer;
use futures_lite::{StreamExt, future::or};
use zbus::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

const MANAGER: (&str, &str, &str) =
    ("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager");
const SESSION: &str = "org.freedesktop.login1.Session";

/// What the manager said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Lock,
    Unlock,
    /// The machine is going to sleep, and has not yet.
    Sleeping,
}

/// Drive both subscriptions on the calling worker. A slow or missing
/// session must not block sleep notifications.
pub fn watch(heard: impl Fn(Said)) {
    zbus::block_on(async {
        let mut pause = 1;
        loop {
            let _ = connected(&heard, &mut pause).await;
            retry(&mut pause, "system bus").await;
        }
    });
}

async fn connected(heard: &impl Fn(Said), pause: &mut u64) -> zbus::Result<()> {
    let bus = zbus::connection::Builder::system()?.internal_executor(false).build().await?;
    // Dropping signal streams schedules cleanup, even after the socket has
    // closed. Drive those tasks until the last connection reference is gone.
    let executor = bus.executor().clone();
    let events = async {
        let result = listen(&bus, heard, pause).await;
        bus.graceful_shutdown().await;
        result
    };
    or(events, async {
        loop {
            executor.tick().await;
        }
    }).await
}

async fn listen(bus: &Connection, heard: &impl Fn(Said), pause: &mut u64) -> zbus::Result<()> {
    let manager = Proxy::new(bus, MANAGER.0, MANAGER.1, MANAGER.2).await?;
    let mut sleep = manager.receive_signal("PrepareForSleep").await?;
    let mut owners = manager.receive_owner_changed().await?;
    *pause = 1;

    let sleeping = async {
        while let Some(message) = sleep.next().await {
            if message.body().deserialize::<bool>().unwrap_or(false) {
                heard(Said::Sleeping);
            }
        }
    };
    let sessions = async {
        // A replacement login manager can give the session a different path.
        // Prefer the owner change over an event queued for the previous path.
        loop {
            let replaced = async { owners.next().await.is_some() };
            if !or(replaced, watch_session(bus, heard)).await {
                break;
            }
        }
    };
    or(sleeping, sessions).await;
    Ok(())
}

async fn watch_session(bus: &Connection, heard: &impl Fn(Said)) -> bool {
    let mut pause = 1;
    while !bus.is_closed() {
        // A single stream preserves the order of quick Lock/Unlock pairs.
        if let Some((_, path)) = this_session(bus).await
            && let Ok(proxy) = Proxy::new(bus, MANAGER.0, path, SESSION).await
            && let Ok(mut signals) = proxy.receive_all_signals().await
        {
            while let Some(message) = signals.next().await {
                pause = 1;
                match message.header().member().map(|name| name.as_str()) {
                    Some("Lock") => heard(Said::Lock),
                    Some("Unlock") => heard(Said::Unlock),
                    _ => {}
                }
            }
        }
        retry(&mut pause, "logind session").await;
    }
    false
}

async fn retry(pause: &mut u64, what: &str) {
    if *pause == 1 {
        eprintln!("cae: {what} unavailable, retrying");
    }
    Timer::after(Duration::from_secs(*pause)).await;
    *pause = (*pause * 2).min(30);
}

/// The id of the graphical session this shell draws for, which is what
/// `loginctl terminate-session` is to be told when logging out.
pub fn session_id() -> Option<String> {
    zbus::block_on(async {
        this_session(&Connection::system().await.ok()?).await.map(|(id, _)| id)
    })
}

/// The graphical session this shell draws for, by id and by path.
///
/// Started inside the session, the shell is handed its id, and logind knows
/// the session by its pid besides. Started by the user's service manager,
/// which is how `cae-shell.service` runs it, it is in no session at all: its
/// environment has no id, logind answers "does not belong to any known
/// session" for its pid, and the session it draws for is the one logind
/// keeps as the user's display.
async fn this_session(bus: &Connection) -> Option<(String, String)> {
    let manager = Proxy::new(bus, MANAGER.0, MANAGER.1, MANAGER.2).await.ok()?;

    // By the id the session hands every process in it, so that a machine
    // with two sessions open is not a machine where the wrong one is locked.
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && let Ok(path) = manager.call::<_, _, OwnedObjectPath>("GetSession", &id).await
    {
        return Some((id, path.to_string()));
    }
    if let Ok(path) = manager.call::<_, _, OwnedObjectPath>("GetSessionByPID", &std::process::id()).await
        && let Ok(session) = Proxy::new(bus, MANAGER.0, path.as_str(), SESSION).await
        && let Ok(id) = session.get_property::<String>("Id").await
    {
        return Some((id, path.to_string()));
    }
    // SAFETY: `getuid` cannot fail and touches nothing.
    let user = manager.call::<_, _, OwnedObjectPath>("GetUser", &(unsafe { libc::getuid() })).await.ok()?;
    let user = Proxy::new(bus, MANAGER.0, user.as_str(), "org.freedesktop.login1.User").await.ok()?;
    let (id, path) = user.get_property::<(String, OwnedObjectPath)>("Display").await.ok()?;
    (!id.is_empty()).then(|| (id, path.to_string()))
}
