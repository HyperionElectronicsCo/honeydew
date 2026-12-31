// Copyright (C) 2026 ItsAlphaNeon
// SPDX-License-Identifier: GPL-3.0-or-later
// This file is part of Lemon Studio: https://github.com/ItsAlphaNeon/Lemon-Studio
// Modified for Honeydew: Lemon Studio's plugin search and scanner (os-app `plugin_db.rs`, `plugin_scan.rs` and
// `plugins::load_file`), without its preferences, native plugins and built-in plugin list; the cache is kept in
// Honeydew's settings store, and the yabridge / vstbridge folders join the standard ones.

//! Finding plugin files and scanning them. On desktop, each file is loaded in a scanner process (this program run with
//! [`ARG`]), so that a plugin that crashes, hangs or opens a window while it loads cannot harm the app. Android scans
//! on a background thread and stages external modules into app-private storage before loading. The results are cached
//! by file size and modification time, so a file is scanned again only when it changes (or on a Rescan).

use std::collections::{HashMap, HashSet};
use std::io::Write;
#[cfg(not(target_os = "android"))]
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(not(target_os = "android"))]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
#[cfg(not(target_os = "android"))]
use std::time::{Duration, Instant};

use os_host::{Descriptor, Format, Kind, Library};
use serde::{Deserialize, Serialize};

/// The scanner's command-line switch: `honeydew-native --scan-plugin <format> <path>`.
pub const ARG: &str = "--scan-plugin";
/// The scanner's one line on standard output starts with this.
const TAG: &str = "HDSCAN ";
/// A scanner still running after this is ended (status `timed out`).
#[cfg(not(target_os = "android"))]
const TIMEOUT: Duration = Duration::from_secs(30);
/// Scanners running at the same time.
#[cfg(not(target_os = "android"))]
const WORKERS: usize = 4;
/// How deep below a search folder plugin files are looked for.
const MAX_DEPTH: u32 = 8;

#[cfg(target_os = "android")]
const STAGE_MARKER: &str = ".honeydew-plugin-stage";
#[cfg(target_os = "android")]
static STAGE_LOCK: Mutex<()> = Mutex::new(());
#[cfg(target_os = "android")]
static STAGE_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

/// The folders searched by default: the standard VST3, CLAP and VST2 folders of the platform, and on Linux the
/// folders yabridge (and its fork vstbridge) put their bridged Windows plugins in, `~/.vst3/yabridge`,
/// `~/.vst/yabridge` and `~/.clap/yabridge`. Each is searched for every format.
pub fn default_folders() -> Vec<PathBuf> {
    #[cfg(not(target_os = "android"))]
    let mut dirs = os_vst3::standard_dirs();
    #[cfg(target_os = "android")]
    let mut dirs = Vec::new();
    #[cfg(target_os = "android")]
    {
        if let Some(plugin_dir) = std::env::var_os("ANDROID_PLUGIN_DIR") {
            dirs.push(plugin_dir.into());
        } else {
            dirs.push(PathBuf::from("/storage/emulated/0/Honeydew/Plugins"));
        }
    }
    dirs.extend(os_clap::standard_dirs());
    #[cfg(not(target_os = "android"))]
    dirs.extend(os_vst2::standard_dirs());
    #[cfg(target_os = "linux")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for format in [".vst3", ".vst", ".clap"] {
            dirs.push(home.join(format).join("yabridge"));
        }
    }
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(path_key(d)));
    dirs
}

/// What scanning a file gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Error,
    Crashed,
    Timeout,
    /// Loaded, but no instrument or effect in it.
    Empty,
    /// A plugin this program cannot load, as its file tells without loading it (a 32-bit plugin).
    Unsupported,
}

/// A plugin a scanned file offers (a `Descriptor` without its format and path).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub kind: String,
}

impl Record {
    pub fn of(d: &Descriptor) -> Record {
        Record {
            id: d.id.clone(),
            name: d.name.clone(),
            vendor: d.vendor.clone(),
            version: d.version.clone(),
            features: d.features.clone(),
            kind: match d.kind {
                Kind::Instrument => "instrument",
                Kind::Effect => "effect",
                Kind::Other => "other",
            }
            .into(),
        }
    }

    pub fn kind(&self) -> Kind {
        match self.kind.as_str() {
            "instrument" => Kind::Instrument,
            "effect" => Kind::Effect,
            _ => Kind::Other,
        }
    }

    pub fn descriptor(&self, format: Format, path: &Path) -> Descriptor {
        Descriptor {
            format,
            id: self.id.clone(),
            name: self.name.clone(),
            vendor: self.vendor.clone(),
            version: self.version.clone(),
            features: self.features.clone(),
            kind: self.kind(),
            path: path.to_path_buf(),
        }
    }
}

/// One scanned file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileScan {
    pub path: String,
    pub format: String,
    #[serde(default)]
    pub size: u64,
    /// Seconds since 1970.
    #[serde(default)]
    pub modified: u64,
    pub status: Status,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub plugins: Vec<Record>,
}

/// The scan results, as the settings store keeps them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cache {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub files: Vec<FileScan>,
}

/// A path compared without case and trailing separators on Windows.
fn path_key(p: &Path) -> String {
    let mut s = p.to_string_lossy().into_owned();
    if cfg!(windows) {
        s = s.replace('/', "\\").to_lowercase();
    }
    while s.len() > 1 && (s.ends_with('\\') || s.ends_with('/')) && !s.ends_with(":\\") {
        s.pop();
    }
    s
}

/// A plugin file the search found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub format: Format,
}

/// The plugin files in `folders`: `.clap` files (bundles on macOS), `.vst3` bundles or files and VST2 plugins
/// (libraries that export a VST2 entry point, `.vst` bundles on macOS); a bundle is not searched inside. Each file once.
pub fn discover(folders: &[PathBuf]) -> Vec<Found> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut walked = HashSet::new();
    for dir in folders {
        walk(dir, 0, &mut walked, &mut seen, &mut out);
    }
    out
}

fn walk(
    dir: &Path,
    depth: u32,
    walked: &mut HashSet<PathBuf>,
    seen: &mut HashSet<String>,
    out: &mut Vec<Found>,
) {
    // A folder reached twice (links, nested search folders) is searched once.
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if depth > MAX_DEPTH || !walked.insert(canon) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort_by_key(|p| path_key(p));
    for p in entries {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
        let format = match ext.as_deref() {
            Some("clap") if os_clap::is_plugin(&p) => Some(Format::Clap),
            #[cfg(target_os = "android")]
            Some("so") if p.is_file() => Some(Format::Native),
            #[cfg(target_os = "android")]
            Some("vst3") if p.is_dir() || p.is_file() => Some(Format::Vst3),
            #[cfg(not(target_os = "android"))]
            Some("vst3") if p.is_dir() || p.is_file() => Some(Format::Vst3),
            #[cfg(not(target_os = "android"))]
            Some(x) if x == os_vst2::EXTENSION && os_vst2::is_plugin(&p) => Some(Format::Vst2),
            _ => None,
        };
        match format {
            Some(format) => {
                if seen.insert(path_key(&p)) {
                    out.push(Found { path: p, format });
                }
            }
            None if p.is_dir() => walk(&p, depth + 1, walked, seen, out),
            None => {}
        }
    }
}

/// A file's size and modification time: a bundle's module inside it (VST3; CLAP and VST2 on macOS), else the file.
fn stamp(path: &Path, format: Format) -> (u64, u64) {
    let module = match format {
        Format::Clap => os_clap::module_file(path),
        #[cfg(not(target_os = "android"))]
        Format::Vst3 => os_vst3::module_file(path),
        #[cfg(not(target_os = "android"))]
        Format::Vst2 => os_vst2::module_file(path),
        Format::Native => path.to_path_buf(),
        #[cfg(target_os = "android")]
        Format::Vst3 => os_vst3::module_file(path),
        #[cfg(target_os = "android")]
        _ => path.to_path_buf(),
    };
    let file = if module.exists() {
        module
    } else {
        path.to_path_buf()
    };
    let Ok(md) = std::fs::metadata(&file) else {
        return (0, 0);
    };
    let modified = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    (if md.is_dir() { 0 } else { md.len() }, modified)
}

/// What scanning one file gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Scanned {
    pub status: Status,
    pub error: String,
    pub plugins: Vec<Record>,
}

impl Scanned {
    fn ok(plugins: Vec<Record>) -> Scanned {
        Scanned {
            status: Status::Ok,
            error: String::new(),
            plugins,
        }
    }

    fn failed(status: Status, error: impl Into<String>) -> Scanned {
        Scanned {
            status,
            error: error.into(),
            plugins: Vec::new(),
        }
    }
}

/// Scans the files of `found` with up to [`WORKERS`] scanner processes of `scanner` at a time: new and changed files,
/// or all of them with `all` (Rescan); the others keep their result from `old`. Files no longer found drop out.
pub fn sweep(found: &[Found], old: &Cache, all: bool, scanner: &Path) -> Cache {
    let old_by: HashMap<(String, &str), &FileScan> = old
        .files
        .iter()
        .map(|f| ((path_key(Path::new(&f.path)), f.format.as_str()), f))
        .collect();
    let mut files: Vec<Option<FileScan>> = vec![None; found.len()];
    let mut todo = Vec::new();
    for (i, f) in found.iter().enumerate() {
        let (size, modified) = stamp(&f.path, f.format);
        match old_by.get(&(path_key(&f.path), f.format.as_str())) {
            Some(p) if !all && p.size == size && p.modified == modified => {
                files[i] = Some((*p).clone())
            }
            _ => todo.push((i, size, modified)),
        }
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(files);
    #[cfg(target_os = "android")]
    let workers = 1;
    #[cfg(not(target_os = "android"))]
    let workers = WORKERS;
    std::thread::scope(|sc| {
        for _ in 0..workers.min(todo.len()) {
            sc.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(i, size, modified)) = todo.get(k) else {
                        break;
                    };
                    let f = &found[i];
                    let r = scan_file(scanner, &f.path, f.format);
                    let usable = r.plugins.iter().any(|p| p.kind() != Kind::Other);
                    let status = if r.status == Status::Ok && !usable {
                        Status::Empty
                    } else {
                        r.status
                    };
                    let scan = FileScan {
                        path: f.path.to_string_lossy().into_owned(),
                        format: f.format.as_str().into(),
                        size,
                        modified,
                        status,
                        error: r.error,
                        plugins: r.plugins,
                    };
                    if let Ok(mut v) = results.lock() {
                        v[i] = Some(scan);
                    }
                }
            });
        }
    });
    Cache {
        version: 1,
        files: results
            .into_inner()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect(),
    }
}

/// Checks the actual Android VST3 bundle module before loading it. The bundle directory itself is not ELF.
#[cfg(target_os = "android")]
fn inspect_android_vst3(path: &Path) -> Result<(), String> {
    use std::io::Read as _;

    let module = os_vst3::module_file(path);
    let mut header = [0u8; 20];
    std::fs::File::open(&module)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| {
            format!(
                "{}: cannot read Android VST3 module {}: {error}",
                path.display(),
                module.display()
            )
        })?;
    match super::bridge::elf_abi(&header) {
        super::bridge::ElfAbi::Arm64 => Ok(()),
        abi => Err(format!(
            "{}: Android VST3 module must be an ELF64 AArch64 shared library (found {abi:?})",
            module.display()
        )),
    }
}

/// Scans one file after format/architecture preflight. Desktop builds load in a child scanner process; Android
/// currently scans and loads on an in-app worker thread without process isolation.
fn scan_file(scanner: &Path, path: &Path, format: Format) -> Scanned {
    #[cfg(target_os = "android")]
    {
        let _ = scanner;
        let preflight = match format {
            Format::Clap | Format::Native => {
                let expected = if format == Format::Clap {
                    super::bridge::Compatibility::AndroidArm64Candidate
                } else {
                    super::bridge::Compatibility::NativeArm64Candidate
                };
                match super::bridge::inspect(path) {
                    Ok(artifact) if artifact.compatibility == expected => Ok(()),
                    Ok(artifact) => Err((Status::Unsupported, artifact.explanation)),
                    Err(error) => Err((Status::Error, error.to_string())),
                }
            }
            Format::Vst3 => inspect_android_vst3(path)
                .map_err(|error| (Status::Unsupported, error)),
            Format::Vst2 => Err((
                Status::Unsupported,
                "Android does not support VST2 plugins; rebuild from source for CLAP, Android VST3 or HUPB Native".into(),
            )),
        };
        if let Err((status, error)) = preflight {
            return Scanned::failed(status, error);
        }
        return match load_file(path, format) {
            Ok(lib) => Scanned::ok(lib.plugins().iter().map(Record::of).collect()),
            Err(error) => Scanned::failed(Status::Error, error),
        };
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Some(why) = (format == Format::Vst2)
            .then(|| os_vst2::unsupported(path))
            .flatten()
        {
            return Scanned::failed(Status::Unsupported, why);
        }
        scan_in_child(scanner, path, format)
    }
}

/// Scans file `path` in a scanner process, the program `scanner`.
#[cfg(not(target_os = "android"))]
fn scan_in_child(scanner: &Path, path: &Path, format: Format) -> Scanned {
    let mut cmd = std::process::Command::new(scanner);
    cmd.arg(ARG)
        .arg(format.as_str())
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Scanned::failed(Status::Error, format!("the scanner did not start: {e}")),
    };
    let (tx, rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        // Plugins may print anything while they load: only the tagged line counts.
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(rest) = line.strip_prefix(TAG) {
                    let _ = tx.send(rest.to_string());
                    break;
                }
            }
        });
    }
    let line = match rx.recv_timeout(TIMEOUT) {
        Ok(l) => Some(l),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            let _ = child.wait();
            return Scanned::failed(
                Status::Timeout,
                format!("still loading after {} s", TIMEOUT.as_secs()),
            );
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
    };
    // The scanner ends itself after its line; one that does not is ended.
    let end = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                break child.wait().ok();
            }
        }
    };
    match line {
        Some(l) => parse(&l),
        None => {
            let code = status.and_then(|s| s.code()).map_or(0, |c| c as u32);
            Scanned::failed(
                Status::Crashed,
                format!(
                    "the scanner ended with {} while loading it",
                    os_host::guard::describe(code)
                ),
            )
        }
    }
}

/// The outcome of a scanner's line.
#[cfg(not(target_os = "android"))]
fn parse(line: &str) -> Scanned {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Scanned::failed(Status::Error, "the scanner's answer was unreadable");
    };
    if v["ok"].as_bool() == Some(true) {
        return Scanned::ok(
            serde_json::from_value::<Vec<Record>>(v["plugins"].clone()).unwrap_or_default(),
        );
    }
    let error = v["error"]
        .as_str()
        .unwrap_or("the plugin did not load")
        .to_string();
    let status = if v["crashed"].as_bool() == Some(true) {
        Status::Crashed
    } else {
        Status::Error
    };
    Scanned::failed(status, error)
}

/// Copies a plugin file or bundle while preserving its directory structure. Symlinks are rejected so
/// an external plugin cannot redirect the staging copy outside the selected bundle.
#[cfg(any(target_os = "android", test))]
fn copy_plugin_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "plugin bundle contains a symbolic link",
        ));
    }
    if metadata.is_dir() {
        std::fs::create_dir_all(destination)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_plugin_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else if metadata.is_file() {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, destination).map(|_| ())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "unsupported plugin bundle entry",
        ))
    }
}

#[cfg(target_os = "android")]
fn android_plugin_module(path: &Path, format: Format) -> Result<PathBuf, String> {
    match format {
        Format::Clap => Ok(os_clap::module_file(path)),
        Format::Vst3 => Ok(os_vst3::module_file(path)),
        Format::Native => Ok(path.to_path_buf()),
        _ => Err(format!("Android cannot stage {} plugins", format.as_str())),
    }
}

#[cfg(target_os = "android")]
fn make_android_plugin_code_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{}: cannot inspect staged plugin: {error}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "{}: plugin bundle contains a symbolic link",
            path.display()
        ));
    }
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path)
            .map_err(|error| format!("{}: cannot read staged bundle: {error}", path.display()))?
        {
            let entry = entry.map_err(|error| error.to_string())?;
            make_android_plugin_code_executable(&entry.path())?;
        }
    } else if metadata.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| matches!(extension, "so" | "clap"))
    {
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).map_err(|error| {
            format!(
                "{}: cannot set plugin module permissions: {error}",
                path.display()
            )
        })?;
    }
    Ok(())
}

/// Copies external Android plugins into Honeydew's private data directory before dlopen. The marker lets the
/// worker process recognise the staged path without needing an Activity/JNI context of its own.
#[cfg(target_os = "android")]
pub(super) fn stage_android_plugin(path: &Path, format: Format) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};

    let source = std::fs::canonicalize(path)
        .map_err(|error| format!("{}: cannot resolve plugin path: {error}", path.display()))?;
    let already_staged = source.ancestors().any(|ancestor| {
        std::fs::read_to_string(ancestor.join(STAGE_MARKER))
            .is_ok_and(|marker| marker == "Honeydew Android plugin stage v1")
    });
    if already_staged {
        make_android_plugin_code_executable(&source)?;
        return Ok(source);
    }

    let app_data = crate::ui::main_menu::app_data_dir()
        .ok_or_else(|| "Honeydew's internal plugin staging directory is unavailable".to_string())?;
    std::fs::create_dir_all(&app_data).map_err(|error| {
        format!(
            "{}: cannot create app data directory: {error}",
            app_data.display()
        )
    })?;
    let app_data = std::fs::canonicalize(&app_data).unwrap_or(app_data);
    let module = android_plugin_module(&source, format)?;
    let module_metadata = std::fs::metadata(&module)
        .map_err(|error| format!("{}: cannot read plugin module: {error}", module.display()))?;
    if !module_metadata.is_file() {
        return Err(format!("{}: plugin module is not a file", module.display()));
    }
    let modified = module_metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    format.as_str().hash(&mut hasher);
    module_metadata.len().hash(&mut hasher);
    modified.hash(&mut hasher);

    let staging_root = app_data.join("plugins").join("staged");
    let version_dir = staging_root.join(format!("{:016x}", hasher.finish()));
    let name = source
        .file_name()
        .ok_or_else(|| format!("{}: plugin path has no file name", source.display()))?;
    let target = version_dir.join(name);
    let _lock = STAGE_LOCK
        .lock()
        .map_err(|error| format!("plugin staging lock is poisoned: {error}"))?;
    if !target.exists() {
        std::fs::create_dir_all(&staging_root).map_err(|error| {
            format!(
                "{}: cannot create plugin staging folder: {error}",
                staging_root.display()
            )
        })?;
        if version_dir.exists() {
            std::fs::remove_dir_all(&version_dir).map_err(|error| {
                format!(
                    "{}: cannot replace stale staged plugin: {error}",
                    version_dir.display()
                )
            })?;
        }
        let temporary = staging_root.join(format!(
            ".stage-{}-{}",
            std::process::id(),
            STAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        if temporary.exists() {
            std::fs::remove_dir_all(&temporary).map_err(|error| {
                format!(
                    "{}: cannot clear temporary stage: {error}",
                    temporary.display()
                )
            })?;
        }
        std::fs::create_dir_all(&temporary).map_err(|error| {
            format!(
                "{}: cannot create temporary stage: {error}",
                temporary.display()
            )
        })?;
        std::fs::write(
            temporary.join(STAGE_MARKER),
            "Honeydew Android plugin stage v1",
        )
        .map_err(|error| format!("{}: cannot mark plugin stage: {error}", temporary.display()))?;
        if let Err(error) = copy_plugin_tree(&source, &temporary.join(name)) {
            let _ = std::fs::remove_dir_all(&temporary);
            return Err(format!(
                "{}: cannot stage plugin bundle: {error}",
                source.display()
            ));
        }
        if let Err(error) = std::fs::rename(&temporary, &version_dir) {
            if target.exists() {
                let _ = std::fs::remove_dir_all(&temporary);
            } else {
                let _ = std::fs::remove_dir_all(&temporary);
                return Err(format!(
                    "{}: cannot publish staged plugin: {error}",
                    target.display()
                ));
            }
        }
    }
    make_android_plugin_code_executable(&target)?;
    let staged_module = android_plugin_module(&target, format)?;
    if !staged_module.is_file() {
        return Err(format!(
            "{}: staged plugin module is missing",
            staged_module.display()
        ));
    }
    Ok(target)
}

/// Loads plugin file `path` of `format` under the crash guard.
pub fn load_file(path: &Path, format: Format) -> Result<Arc<dyn Library>, String> {
    #[cfg(target_os = "android")]
    let staged_path = stage_android_plugin(path, format)?;
    #[cfg(target_os = "android")]
    let path = staged_path.as_path();

    let load = || -> Result<Arc<dyn Library>, String> {
        match format {
            Format::Clap => os_clap::Library::load(path).map(|l| l as Arc<dyn Library>),
            #[cfg(not(target_os = "android"))]
            Format::Vst3 => os_vst3::Module::load(path).map(|l| l as Arc<dyn Library>),
            #[cfg(not(target_os = "android"))]
            Format::Vst2 => os_vst2::Module::load(path).map(|l| l as Arc<dyn Library>),
            #[cfg(target_os = "android")]
            Format::Native => {
                super::native::NativeLibrary::load(path).map(|library| library as Arc<dyn Library>)
            }
            #[cfg(target_os = "android")]
            Format::Vst3 => os_vst3::Module::load(path).map(|library| library as Arc<dyn Library>),
            #[cfg(not(target_os = "android"))]
            Format::Native => Err(format!(
                "{}: HUPB Native plugins are Android-only",
                path.display()
            )),
            #[cfg(target_os = "android")]
            _ => Err(format!(
                "{}: Android supports ARM64 CLAP, Android-built VST3 and HUPB Native ABI v1",
                path.display()
            )),
        }
    };
    os_host::guard::catch(load).unwrap_or_else(|c| {
        Err(format!(
            "{}: crashed while loading ({})",
            path.display(),
            os_host::guard::describe(c)
        ))
    })
}

/// The scanner process (`args` are the ones after [`ARG`]): loads one plugin file, prints its plugin list as one
/// tagged JSON line and ends at once, without unloading the plugin (its clean-up code never runs).
pub fn child_main(args: &[String]) -> ! {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows_sys::Win32::System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
        };
        // No error boxes (a missing DLL, a crash): the app reads the outcome from the exit code.
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
        // The same thread model as the app's UI thread, where plugins are loaded for use.
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    }
    let format = args.first().and_then(|f| Format::parse(f));
    let path = args.get(1).map(PathBuf::from);
    let out = match (format, path) {
        (Some(format), Some(path)) => match load_file(&path, format) {
            Ok(lib) => {
                let plugins: Vec<Record> = lib.plugins().iter().map(Record::of).collect();
                let out = serde_json::json!({ "ok": true, "plugins": plugins });
                // Dropping it would unload the plugin (on Windows), running the clean-up code this process skips.
                std::mem::forget(lib);
                out
            }
            Err(e) => {
                serde_json::json!({ "ok": false, "error": e, "crashed": os_host::guard::tripped() })
            }
        },
        _ => {
            serde_json::json!({ "ok": false, "error": format!("usage: {ARG} clap|vst3|vst2|native <path>") })
        }
    };
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{TAG}{out}");
    let _ = stdout.flush();
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT_TEST_DIR: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn discovers_vst3_bundles_recursively_in_multiple_added_folders_once() {
        let root = std::env::temp_dir().join(format!(
            "honeydew-plugin-scan-{}-{}",
            std::process::id(),
            NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let first = root.join("External/VSTs");
        let second = root.join("More plugins");
        let bundle = first.join("IndigenousOrchestra_OBCT.vst3");
        let other = second.join("AnotherTest.vst3");
        std::fs::create_dir_all(bundle.join("Contents/aarch64-android")).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        let found = discover(&[root.join("External"), first.clone(), second.clone()]);
        assert_eq!(
            found.iter().filter(|plugin| plugin.path == bundle).count(),
            1
        );
        assert_eq!(
            found.iter().filter(|plugin| plugin.path == other).count(),
            1
        );
        assert!(found.iter().all(|plugin| plugin.format == Format::Vst3));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_nested_clap_files_and_skips_non_plugins() {
        let root = std::env::temp_dir().join(format!(
            "honeydew-clap-scan-{}-{}",
            std::process::id(),
            NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let nested = root.join("External/Audio/CLAP");
        std::fs::create_dir_all(&nested).unwrap();
        let clap = nested.join("TestSynth.clap");
        let text = nested.join("readme.txt");
        let shared_object = nested.join("not-a-plugin.so");
        std::fs::write(&clap, b"fake clap module").unwrap();
        std::fs::write(&text, b"not a plugin").unwrap();
        std::fs::write(&shared_object, b"not a plugin").unwrap();

        let found = discover(std::slice::from_ref(&root));
        assert_eq!(found.len(), 1, "unexpected scan results: {found:?}");
        assert_eq!(found[0].path, clap);
        assert_eq!(found[0].format, Format::Clap);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copies_nested_vst3_bundle_without_flattening_its_contents() {
        let root = std::env::temp_dir().join(format!(
            "honeydew-plugin-copy-{}-{}",
            std::process::id(),
            NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let source = root.join("source/IndigenousOrchestra_OBCT.vst3");
        let module = source.join("Contents/aarch64-android/IndigenousOrchestra_OBCT.so");
        let resources = source.join("Contents/Resources/moduleinfo.json");
        std::fs::create_dir_all(module.parent().unwrap()).unwrap();
        std::fs::create_dir_all(resources.parent().unwrap()).unwrap();
        std::fs::write(&module, b"test android module").unwrap();
        std::fs::write(&resources, b"{}").unwrap();

        let target = root.join("staged/IndigenousOrchestra_OBCT.vst3");
        copy_plugin_tree(&source, &target).unwrap();
        assert_eq!(
            std::fs::read(target.join("Contents/aarch64-android/IndigenousOrchestra_OBCT.so"))
                .unwrap(),
            b"test android module"
        );
        assert_eq!(
            std::fs::read(target.join("Contents/Resources/moduleinfo.json")).unwrap(),
            b"{}"
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}
