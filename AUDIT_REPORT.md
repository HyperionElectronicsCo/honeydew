# Android plugin bridge audit notes

This file supersedes the earlier speculative audit. The Android bridge is no longer absent: the current tree contains an AIDL interface, a bound worker service, a separate `:plugin_worker` process, a bounded control protocol, shared-memory audio rings, a remote plugin adapter, Android staging, linked built-in plugin resolution and Android ARM64 CI fixtures.

## Verified implementation locations

- Service and descriptor handoff: `android/app/src/main/aidl/dev/daijro/honeydew/IPluginWorker.aidl`, `android/app/src/main/java/dev/daijro/honeydew/PluginWorkerService.java`, `HoneydewActivity.java`, `AndroidManifest.xml`.
- Protocol and transport: `src/plugins/ipc.rs`, `android_transport.rs`, `worker_host.rs`, `worker.rs`, `remote.rs`.
- Linked built-ins: `src/plugins/builtin.rs`; the worker resolves the `honeydew-builtin://` identity directly through the linked CLAP entry table.
- Discovery and staging: `src/plugins/scan.rs`.
- Generic Android editor: `src/ui/rack/plugin_card.rs`; Android worker plugins do not attach native desktop editor windows.
- CI: `.github/workflows/ci.yml`; desktop plugin tests include `tests/plugins.rs` and built-in regressions include `tests/lemon_plugins.rs`.

## Corrections to previous suggestions

- Do not add another AIDL/service implementation: one already exists.
- Do not describe the audio IPC as missing: the host uses shared-memory rings and a nonblocking socket notification. Binder is used for descriptor/control handoff, not per-block sample transfer.
- Do not set a VST3 platform-type string to `IPlugView`. That is an interface name, not a generic Android native-window handle. Native VST3 editor embedding is not implemented on Android; use Honeydew's parameter bridge editor.
- Do not assume `catch_unwind` catches native faults. The worker process is the native crash-containment boundary.
- Do not claim desktop VST3 binaries are converted by renaming or patching their bundle. Android plugins must be built for ARM64/Bionic or ported from source.

## Remaining high-priority gaps

The current remote transport is stereo-only, reports no sidechain, and does not support dynamic CLAP audio ports. A missing instrument output block becomes silence; effects pass dry audio. Worker death is detected, but automatic restart/state recovery is not implemented. Scanning still loads candidate modules in the app process. Physical-device validation is still required for Citrus fresh-install playback, ANTiDotE/OBCT behavior, sample-rate negotiation, audio continuity, Binder descriptor handoff and Android API-level storage/linker behavior.

See [docs/ANDROID_PLUGIN_ACCEPTANCE.md](docs/ANDROID_PLUGIN_ACCEPTANCE.md) for the detailed test matrix and required vertical slice.
