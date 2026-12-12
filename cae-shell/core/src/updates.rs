//! Whether a newer Caelestia++ has been published.
//!
//! Releases, not commits: the checkout only ever moves to a tag somebody
//! published on purpose. Read with git rather than from a web API, so there
//! is no rate limit and no token. Moving the checkout is the updater's job,
//! `cae`, which also rebuilds what the release needs and asks for root once
//! if it needs that; this only looks.

use crate::about::git;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The newest release there is. Empty when nothing has been published.
    pub release: String,
    /// How many commits the checkout is behind it, which is none when it is
    /// on it or ahead of it.
    pub behind: usize,
    /// What those commits are, newest first, by their subject lines.
    pub changes: Vec<String>,
}

/// Polls and System Check need the count, never the full list of subjects.
pub fn summary() -> Result<Found, String> {
    git(&["fetch", "--quiet", "--tags", "--prune", "--prune-tags", "origin"]).ok_or("Could not reach the update server")?;
    let tags = git(&["tag", "--list", "v*", "--sort=-v:refname"]).ok_or("Could not read the release tags")?;
    let Some(release) = tags.lines().next() else { return Ok(Found::default()) };
    let range = format!("HEAD..{release}^{{commit}}");
    let behind = git(&["rev-list", "--count", &range])
        .and_then(|count| count.parse().ok())
        .ok_or("Could not compare the checkout with the latest release")?;
    Ok(Found { release: release.to_string(), behind, changes: Vec::new() })
}

/// Only the Updates page displays the individual changes.
pub fn check() -> Result<Found, String> {
    let mut found = summary()?;
    if found.behind > 0 {
        let range = format!("HEAD..{}^{{commit}}", found.release);
        found.changes = git(&["log", "--format=%s", &range]).unwrap_or_default().lines().map(str::to_string).collect();
    }
    Ok(found)
}
