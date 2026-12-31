//! Plugins: Lemon Studio's own, built into the app on every platform ([`builtin`]), and third-party CLAP, VST3 and
//! HUPB Native plugins on Android ARM64, plus CLAP/VST3/VST2 on desktop. All formats use Lemon Studio's shared engine.
//!
//! Android scans CLAP, Android-built VST3 bundles (`Contents/aarch64-android/`), and HUPB Native modules in-process.
//! External plugin editor windows remain headless on Android; linked Lemon CLAP plugins use a separate UI-only linked
//! instance with the shared `os-plugkit::embed` renderer/input surface, while audio processing stays in the isolated worker.
//!
//! The web and iOS retain third-party plugin settings without hosting them.
//!
//! Windows plugins on Linux: yabridge and its fork vstbridge wrap them as native Linux VST2 and VST3 plugins in
//! `~/.vst/yabridge` and `~/.vst3/yabridge`, which the default search folders include ([`scan::default_folders`]), so
//! they load like any Linux plugin.

pub mod bridge;
#[cfg(target_os = "android")]
#[rustfmt::skip]
mod native;
#[cfg(target_os = "android")]
pub mod android_transport;
pub mod builtin;
mod engine;
pub mod ipc;
#[cfg(target_os = "android")]
mod remote;
#[cfg(target_os = "android")]
pub mod worker;
#[cfg(target_os = "android")]
pub mod worker_host;
pub(crate) use engine::{begin_callback, lock_stats};
mod host;
#[cfg(plugin_host)]
pub mod scan;
mod window;
pub use host::*;
pub mod files;

/// The settings store's key for the scan results.
pub const CACHE_KEY: &str = "honeydew.pluginCache";

/// What a plugin is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PluginKind {
    Instrument,
    Effect,
}

/// The editor and processing facts a rack card shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// The plugin has an editor, and this platform has editor windows.
    pub has_editor: bool,
    pub editor_open: bool,
    /// Processing latency in frames; the engine has no delay compensation, so it is shown, not compensated.
    pub latency: u32,
    /// The plugin crashed or stopped itself: it plays silence (an instrument) or passes the sound (an effect).
    pub stopped: Option<String>,
    /// Its editor could not be opened, and why: the card offers it no more.
    pub editor_failed: Option<String>,
}

/// A rack module's plugin as the app thread sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Live(Info),
    /// Not installed here, or it failed to start: the module keeps its state and saves it back.
    Missing(String),
}

/// An installed plugin the Modules browser offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Available {
    /// `format:id`.
    pub uid: String,
    pub name: String,
    pub vendor: String,
    /// "CLAP", "VST3", "VST2" or "Native".
    pub format: &'static str,
    pub kind: PluginKind,
}

/// A param change a plugin made itself (its editor), for the song: module param `param` (≥ 1) of the module with
/// instance id `instance_id` on the channel with id `channel_id`. `gesture`: 0 a press began, 1 a value, 2 the press
/// ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PluginMove {
    pub channel_id: i32,
    pub instance_id: i32,
    pub param: i32,
    pub value: f32,
    pub gesture: u8,
}
