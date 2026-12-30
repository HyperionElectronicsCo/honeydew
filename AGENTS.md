# Project: Honeydew (Rust DAW) — Android VST3 & CLAP Plugin Bridge

## Repository Layout
- Plugin hosts & bridge: `vendor/lemon-studio/` (`os-host`, `os-vst3`, `os-vst2`, `os-clap`), `src/plugins/`
- Audio engine & Android targets: `crates/audio/`, `src/`, `android/`

## Verification Commands
- Fast Rust syntax/type check: `cargo check --lib`

## Strict Architecture & Safety Rules
1. **Real-Time Audio Safety**: NEVER allocate heap memory (`Vec`, `String`, `Box`), lock a `Mutex`/`RwLock`, perform file I/O, or make JNI calls inside `crates/audio/` or plugin `process()` callbacks.
2. **ARM `c_char` & C-FFI ABI Integrity**: On `aarch64-linux-android`, `std::ffi::c_char` is unsigned (`u8`), whereas x86_64 desktop is signed (`i8`). Verify all `c_char` / `i8` pointer casts, `#[repr(C)]` structs, and keep `CString` allocations alive for the plugin's lifetime.
3. **Android `dlopen` & W^X Compliance**: On Android 10+ (API 29+), `.so` plugin binaries cannot be `dlopen`ed from writable storage (`/sdcard/` or `/data/data/.../files`). Ensure plugins load from `nativeLibraryDir` or an executable-permitted path and log `dlerror()` on failure.
4. **Plugin Lifecycle Order**:
   - CLAP: `entry.init(path)` -> `factory.create_plugin()` -> `plugin.init()` -> `plugin.activate(...)` -> `plugin.start_processing()`.
   - VST3: `initialize()` -> `setupProcessing()` -> `setActive(true)` -> `setProcessing(true)`.
5. **UI / Editor Fallback**: Ensure `src/plugins/window.rs` falls back cleanly to Honeydew's parameter sliders when desktop X11/Win32/Cocoa editor views are unavailable on Android.
