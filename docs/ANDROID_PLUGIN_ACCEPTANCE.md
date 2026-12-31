# Android plugin hosting acceptance matrix

This document distinguishes code coverage from a successful on-device audio test. A successful ARM64 compile is not evidence that a third-party plugin loads or plays correctly on a phone.

## Implemented in the current Honeydew tree

- **Linked built-ins:** `src/plugins/builtin.rs` owns the linked CLAP entry table. `src/plugins/remote.rs` sends the `honeydew-builtin://` identity, and `src/plugins/worker.rs` resolves it through the linked table rather than trying to load an empty path. The built-in table test checks every built-in can instantiate, activate and process a block; `tests/lemon_plugins.rs` includes a Citrus sound regression test.
- **External plugin staging:** `src/plugins/scan.rs` discovers plugin bundles, preflights Android ELF architecture, copies bundle trees into app-private staging and applies executable permissions before load. The scanner tests cover recursive VST3 discovery and preserving nested bundle resources.
- **Worker IPC:** `android/app/src/main/aidl/dev/daijro/honeydew/IPluginWorker.aidl`, `PluginWorkerService.java`, `src/plugins/worker_host.rs`, `src/plugins/worker.rs` and `src/plugins/android_transport.rs` implement Binder descriptor handoff, a bounded SOCK_SEQPACKET control channel and two shared-memory audio rings. Binder is not called from the audio callback.
- **Crash containment:** plugin instances run in the separate `:plugin_worker` process. This is a crash-containment boundary, not a security sandbox. Up to four worker threads share that process, so one fatal native fault can terminate all plugins in that worker process. Android scanning still loads candidates in the app process on a background thread; scan-time native crashes are not isolated.
- **Parameters, MIDI and state:** the worker protocol supports parameter updates, note-on/off and bounded state save/restore. `tests/plugins.rs` covers desktop CLAP/VST3 instrument/effect rendering and project state persistence; `src/plugins/ipc.rs` tests protocol validation and shared-ring behavior.
- **Editor fallback:** Android worker plugins report no native editor window. `src/ui/rack/plugin_card.rs` supplies Honeydew parameter controls, including the OBCT-specific rack surface. This is a host-provided bridge editor, not the plugin's native GUI.
- **Build CI:** `.github/workflows/ci.yml` runs formatting, Clippy, workspace tests, a WebAssembly check, builds Android ARM64 APK variants, builds a HUPB sine fixture and attempts the OBCT Android CLAP/VST3 fixture. The fixture APK is CI-signed with a temporary key; local debug APKs use the Android debug key.

## Known gaps that still block acceptance

| Area | Current status | Required work / evidence |
|---|---|---|
| Fresh-install built-ins (especially Citrus) | Code path and desktop built-in tests exist; Android runtime not proven | Install a clean APK on a physical ARM64 device, instantiate Citrus and every linked built-in, play notes, and capture non-silent output plus diagnostics. |
| Worker startup / descriptor handoff | Implemented; device regressions have been reported | Add an Android instrumentation/smoke test that starts, handshakes, processes, stops and restarts a worker; retain logs for failed Binder delivery and early worker exit. |
| Audio continuity | Shared rings and bounded nonblocking sends exist; missed instrument output currently becomes silence, effects fall back to dry | Add a measured deadline/underrun test and a bounded concealment policy for one missed instrument block. Record callback duration, worker processing duration, queue depth, ring-full events and sequence gaps. Do not wait or allocate in the callback. |
| Sample-rate negotiation | Worker receives the rate passed by the host; host has a 48 kHz provisional start rate before the output stream reports its actual rate | Test at 44.1 and 48 kHz on devices; log requested, negotiated stream and worker rates; verify reactivation when the device rate changes. |
| Native plugin GUI | Not implemented for Android | Keep native X11/Win32/Cocoa/VSTGUI embedding disabled. Improve the generic bridge editor (parameter grouping, units, enum controls, parameter refresh) and test its controls. A host bridge editor is not native GUI rendering. |
| Sidechain | Metadata exists, but Android remote adapter currently reports `sidechain() == false` and transports stereo main I/O only | Extend protocol and ring layout with explicit sidechain buses and channel layouts; test a sidechain plugin such as the built-in Lemon Vocoder. |
| Multi-channel and dynamic CLAP I/O | Not represented by the current stereo worker transport | Extend the host abstraction and negotiated bus descriptors before claiming support. Test bus reconfiguration and reject unsupported layouts clearly. |
| Worker crash recovery | Worker death is detected and surfaced as stopped; automatic restart/state recovery is not implemented | Define bounded restart/backoff, state restore, note cleanup and stale-ring invalidation. Add a deliberately crashing native test plugin and verify the main app remains alive. |
| Scan-time crash isolation | Android scanning loads candidates in an app-process background thread | Move scan/probe loading into a disposable worker process or otherwise ensure a crashing plugin cannot terminate Honeydew. |
| Android storage/linker behavior | SAF/All-files folder selection and app-private staging exist | Validate Android API 30+ and 12/13/14 behavior on real devices, including revoked permissions, SD/USB storage, 16 KB page alignment, dependency resolution and `dlopen` errors. |
| VST3 Android compatibility | Experimental custom Android VST3 host and bundle layout exist | Verify the real ARM64/Bionic VST3 module and its dependencies on device. Desktop Linux/Windows/macOS VST3 binaries are not converted by renaming or bundle rearrangement. |
| End-to-end CI | Desktop plugin tests and Android ARM64 compile/artifacts exist; no Android device/emulator plugin playback test is currently required | Add an emulator/device smoke stage where practical. At minimum keep host tests, ARM64 compile, ELF/dependency checks, APK install check and test-plugin artifact upload. |

## Minimum vertical-slice acceptance

A tiny CLAP oscillator built for Android ARM64/Bionic must be discovered from a clean install, loaded in the worker, activated at the negotiated device rate, receive a note-on, produce finite non-zero samples for multiple consecutive blocks, save/restore a parameter/state value, unload cleanly and reload. The test must capture the worker handshake, sample rate, audio block sequence, callback/worker timing and underrun counters.

Only after that passes should acceptance expand to effects, sidechains, multi-channel/dynamic ports, Android VST3, external storage and GUI enhancements.

## Important implementation constraints

- Do not send audio buffers or per-block process calls through Binder. Keep the bounded shared-memory ring plus lightweight control notification design.
- Rust panic catching does not catch native SIGSEGV/SIGABRT. Process termination is the relevant native-crash containment mechanism.
- The worker shares the app UID and is not a security sandbox.
- SAF `content://` URIs are not native filesystem paths. Copy a selected plugin tree into app-private staging before `dlopen`.
- Android does not define a generic VST3 editor platform handle. Do not pass `IPlugView` as though it were a platform-type string; use the host's parameter bridge editor until a real Android surface integration exists.
