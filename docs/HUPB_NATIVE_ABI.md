# HUPB Native Android Plugin ABI v1

This document defines the first stable C ABI for third-party native Android plugins.
The matching public header is [`include/hupb_plugin.h`](../include/hupb_plugin.h).

## Target and packaging

- ABI: Android ARM64 / `arm64-v8a` (`aarch64-linux-android`).
- Binary: an ELF shared object built with the Android NDK.
- Entry point: exported C symbol `hupb_plugin_query`.
- Host ABI version: `1`.
- Install location: `Android/data/dev.daijro.honeydew/files/plugins/native/` (app-specific external storage, accessible over USB on supported file managers); Honeydew also scans its internal app-private `files/plugins/native/` folder.
- A filename suffix or ELF machine field alone never establishes plugin compatibility.

A plugin package must include its shared object and any non-system dependencies in a package layout that the host can validate. HUPB must reject desktop ELF files, wrong architectures, missing entry points, incompatible ABI versions, malformed structure sizes and missing required callbacks before offering the plugin.

## ABI rules

1. Compile the exported entry point with C linkage and default symbol visibility.
2. The query function must check `host_abi` and return non-zero only when it supports that version.
3. Set every structure's `struct_size` and `abi_version`. The host must check the minimum known size before reading optional fields.
4. Strings are UTF-8, NUL-terminated and remain valid until the shared library is unloaded.
5. Audio is planar stereo float. Instrument output is generated into the output buffers; effects receive stereo input and write stereo output.
6. Parameter values are normalized to `0.0..=1.0`. Parameter IDs remain stable across plugin versions.
7. Audio processing must not allocate, perform file/network I/O, block on locks, or call UI APIs.
8. The host owns the instance lifecycle and calls `deactivate` before `destroy`.
9. Plugins must tolerate repeated activate/deactivate cycles and sample-rate changes.
10. State is opaque to the host. A plugin must bound-check all state input and output.

## Process contract

The host supplies a frame count no greater than the maximum block size passed to `create` / `activate`. Note and parameter events are ordered by frame offset; parameter automation is delivered sample-accurately with normalized values. Note events use MIDI key, velocity and channel ranges. Effects process the supplied input; instruments may ignore input. A non-zero process result indicates success. On failure, the host silences an instrument or passes the input through an effect. The optional `is_active` callback reports whether an instrument has voices or a tail that still needs rendering.

## Isolated worker process

Android includes a dedicated `PluginWorkerService` in the `:plugin_worker` process. It accepts a bounded control socket and two ABI-v1 shared audio-ring descriptors, loads one HUPB Native plugin in that process, handles note, parameter and state control frames, and processes audio blocks from the rings. A fatal native plugin fault is contained to the worker process. The worker-side runtime is present; the app-side supervisor, engine-facing remote `Plugin` adapter, non-blocking event handoff and device crash/restart tests remain in progress.

## Security and reliability

A shared library executes native code during load and query. The ABI is not a sandbox. The Android implementation validates ELF architecture and the HUPB query table before offering a native plugin, and performs loading on the plugin-scan worker thread rather than the real-time audio callback. The worker service separates plugin callbacks from the UI/audio process, but full engine-side supervision and recovery are not yet connected. A plugin can still hang its worker indefinitely; worker restart policy and physical crash tests remain outstanding. The service uses the same app UID (a separate process, not an Android isolated-UID sandbox), and HUPB is not a security sandbox.

## Current implementation status

The Android Rust loader/adapter is wired into Honeydew's plugin library, scanner and engine-facing instrument/effect interfaces. Honeydew creates and scans its USB-accessible app-specific external plugin folder so users can copy ARM64 `.so` modules over USB without root. The app-private `plugins/vst3` directory accepts Android-built VST3 bundles. It validates the HUPB entry point and ABI table, caches parameter IDs, supports lifecycle, stereo processing, notes, parameters and state, and uses the host's module guard interface. Android native code is still in-process and is not sandboxed; plugin crashes or memory corruption can still terminate the app. VST3 hosting uses the existing VST3 host core with a custom `aarch64-android` bundle layout; desktop VST3 binaries are not compatible. Android editor windows are not embedded; generic rack controls expose VST3 parameters. Native HUPB and VST3 code still run in-process. The worker-side process and transport runtime are present. The app-side engine adapter, supervisor/restart integration, native Android editor surface and physical-device playback/crash validation remain outstanding.

## SDK example

A minimal Android ARM64 sine-instrument example is in [\`examples/hupb-native\`](../examples/hupb-native/README.md). It exercises the declared metadata, lifecycle, stereo audio, note, parameter and state callbacks. It is a developer example for the Android runtime adapter.

## VST3 relationship

VST3 is a separate C++ ABI and is not binary-compatible with HUPB Native. The official Steinberg VST3 SDK platform table currently lists Windows, macOS, iOS and Linux, but not Android. An Android host therefore needs a custom Android platform port of the VST3 hosting layer and its dependencies, plus compatible ARM64 plugin binaries; this is not provided by the current SDK build configuration. A VST3-to-HUPB port requires plugin source code and a separately maintained adapter, and cannot load an ordinary desktop VST3 binary. Renaming or wrapping a desktop VST3 binary is not conversion. HUPB must preserve the original format identity and report the actual build/runtime result.
