# Honeydew Universal Plugin Bridge (HUPB)

HUPB is the Android ARM64 plugin compatibility subsystem. It is deliberately split into
inspection, format hosting, native ABI adaptation and source-based rebuilding.

## Current first-stage implementation

- `src/plugins/bridge.rs` identifies CLAP, VST2, VST3 and Android-native candidates.
- ELF machine inspection detects AArch64, ARM32, x86_64 and x86 without loading executable code.
- Android private plugin directories are derived from the app's private files directory:
  `plugins/clap`, `plugins/vst3` and `plugins/native`.
- Android scanning preflights CLAP and HUPB Native ELF files, and inspects the actual module inside Android VST3 bundles for an ELF64 AArch64 header before loading.
- A conservative source conversion planner emits the Android NDK build/validation steps.
- The module does not execute untrusted plugin binaries during inspection.

## Runtime contract and safety boundary

A generic Android `.so` is not automatically a plugin. HUPB native plugins implement the versioned ABI and are built for `aarch64-linux-android`. Honeydew also builds its existing VST3 host core for Android ARM64 and loads bundles containing Android-built VST3 modules.

The inspector labels matching files as *candidates*, not as proven loadable plugins. Playback instances are now created in the separate Android `:plugin_worker` process through the AIDL service and bounded shared-memory transport. This is process crash containment, not a security sandbox; up to four plugin worker threads currently share the process. Android scanning still loads candidate modules on an app-process background thread, so scan-time native crashes are not isolated. The worker currently supports stereo main I/O only; sidechain and dynamic/multichannel buses remain unsupported. Editors are separate: Android does not attach desktop X11/Win32/Cocoa windows. VST3/CLAP parameters remain editable through Honeydew's generic rack controls.

## VST2/VST3 conversion

Desktop VST binaries cannot be converted by renaming or wrapping them. The experimental Android VST3 host expects `Contents/aarch64-android/YourPlugin.so`; the module and all dependencies must be built for Android ARM64 with the NDK. This supports source-ported plugins and vendor Android builds, not desktop binaries. Steinberg does not list Android as an officially supported SDK platform, so this is a custom host-platform port.

## Build target

- Rust target: `aarch64-linux-android`
- Native ABI: Android NDK, ARM64
- Plugin search root: app-private files directory supplied by Android application context
- Preferred portable plugin format: CLAP
- Experimental VST3 bundle module: `Contents/aarch64-android/YourPlugin.so`
- VST3 plugin folder: app-private `files/plugins/vst3/`

## Native Android ABI

HUPB now has a versioned C ABI v1 contract in `include/hupb_plugin.h`, with the
normative rules in [HUPB_NATIVE_ABI.md](HUPB_NATIVE_ABI.md). It defines plugin discovery,
instrument/effect metadata, stereo float processing, note events, normalized parameters,
lifecycle and opaque state. The header is a developer contract; the Android Rust loader/adapter, experimental VST3 host path and separate playback worker are implemented. Device playback validation, worker recovery, scan-time crash isolation and broader audio-bus support remain outstanding.
