//! Windows media session watcher for now-playing on the closed island.

pub mod session;
pub mod timeline;

/// What the closed island shows while audio plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSnapshot {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Encoded thumbnail (PNG/JPEG), present when the track has art.
    pub art: Option<std::sync::Arc<Vec<u8>>>,
}
