# Honeydew Universal Plugin Bridge (HUPB)

HUPB is the Android ARM64 plugin compatibility subsystem. It is deliberately split into
inspection, format hosting, native ABI adaptation and source-based rebuilding.

## Current first-stage implementation

- `src/plugins/bridge.rs` identifies CLAP, VST2, VST3 and Android-native candidates.
- ELF machine inspection detects AArch64, ARM32, x86_64 and x86 without loading executable code.
- Android private plugin directories are derived from the app's private files directory:
  `plugins/clap` and `plugins/native`.
- A conservative source conversion planner emits the Android NDK build/validation steps.
- The module does not execute untrusted plugin binaries during inspection.

## Runtime contract and safety boundary

A generic Android `.so` is not automatically a plugin. A native plugin must implement the
HUPB ABI contract and be compiled for `aarch64-linux-android`. CLAP is the preferred portable
native plugin format and Honeydew already vendors a CLAP host. A CLAP shared object must still
be built for Android ARM64 and pass Android linker/dependency validation.

The first-stage inspector labels matching files as *candidates*, not as proven loadable plugins.
Loading arbitrary third-party code in the main audio process is unsafe: the next runtime stage
must isolate scanning, validate symbols and dependencies, and fail closed on crashes/timeouts.
Editors are a separate capability; desktop X11/Win32/Cocoa plugin windows cannot be assumed to
work inside Android's NativeActivity.

## VST2/VST3 conversion

Desktop VST binaries cannot be converted by renaming or wrapping them. Source-based ports may
be possible when licensing permits and all dependencies can be rebuilt for Android ARM64.
Closed-source desktop binaries require an Android build from the vendor or a compatible runtime;
HUPB must report them as unsupported rather than imply compatibility.

## Build target

- Rust target: `aarch64-linux-android`
- Native ABI: Android NDK, ARM64
- Plugin search root: app-private files directory supplied by Android application context
- Preferred portable plugin format: CLAP

## Native Android ABI

HUPB now has a versioned C ABI v1 contract in `include/hupb_plugin.h`, with the
normative rules in [HUPB_NATIVE_ABI.md](HUPB_NATIVE_ABI.md). It defines plugin discovery,
instrument/effect metadata, stereo float processing, note events, normalized parameters,
lifecycle and opaque state. The header is a developer contract only at this stage:
the Android Rust loader/adapter is implemented; device playback validation and process isolation remain outstanding.
