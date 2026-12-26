# Android plugin worker process

## Process boundary

`PluginWorkerService` runs in the app's `:plugin_worker` process. The service is deliberately not declared with
`isolatedProcess`: it needs the app's plugin directories and native library namespace. It uses the same app UID, so this
is process-level crash containment, not a security sandbox. A fatal signal in a plugin terminates the worker process
rather than the NativeActivity process.

The service runs a bounded pool of up to four worker instances. Each instance has its own control socket and pair of
shared audio rings. The instances share the worker process: a fatal native fault can therefore terminate every plugin
currently hosted by that process, but it does not terminate the main app process.

## Service handoff

Each `WorkerSession` creates a Unix `SOCK_SEQPACKET` control socket pair and two Android shared-memory rings. The
service receives three duplicated `ParcelFileDescriptor` values, the plugin's app-accessible shared-object path, stable
HUPB plugin id and sample rate. The Java layer detaches the descriptors and transfers ownership to the native worker
entry point. The worker maps and validates both ABI-v1 rings, loads and activates the plugin in the service process,
then runs until Stop or control-socket closure.

## Control protocol

Every control message uses the bounded HPI1 frame from `plugins::ipc`. The worker supports Hello/HelloAck,
SetParameter, NoteOn, NoteOff, SaveState, RestoreState and Stop. Parameter and note events use fixed-width binary
payloads; they do not require JSON parsing. The HelloAck payload carries bounded plugin and parameter metadata for the
main-process adapter.

State blobs are currently limited to 64 KiB by the control frame limit. Oversized state requests are rejected rather
than terminating the worker. Parameter and note sends from the audio callback are non-blocking; a full control socket
can reject an event, so this transport still needs stress testing under dense automation and MIDI traffic.

## Audio transport

The host publishes interleaved stereo blocks to the input SPSC ring. The worker consumes the expected sequence, converts
to the plugin's planar stereo buffers, calls the instrument or effect processing interface, and publishes the result to
the output ring with the same sequence. The worker drains pending control events before consuming the next audio block.
It never waits for ring capacity: if the output ring is full, that block is dropped.

The remote engine adapter uses a one-block asynchronous pipeline. A missing instrument result becomes silence; a missing
effect result leaves the dry input unchanged. Blocks are limited to 2048 frames per ring entry and use preallocated
storage. Larger engine blocks are split into bounded chunks. The real-time engine does not issue blocking Binder calls
or wait for worker replies.

## Engine integration and remaining validation

Android CLAP, Android-built VST3 and HUPB Native plugin creation now select the remote `os_host::Plugin` adapter
and worker session. The worker uses the same format-aware loader as the scanner, but creates and runs each plugin in the
separate service process. VST2 remains unsupported on Android.

Android's Settings tab also accepts plugin folders on shared storage and SD cards. The folder picker requires All files
access; selected absolute paths are persisted in `pluginFolders` and recursively scanned beside the app-private plugin
locations. VST3 bundles are discovered as a single bundle and overlapping search roots are deduplicated.

Before loading, an external VST3/CLAP bundle or Native `.so` is copied intact into the app-private
`Honeydew/plugins/staged` directory. Android shared-storage mounts commonly use `noexec`, so loading the module
directly from a Downloads or SD-card path is not reliable. The staged copy preserves bundle resources and marks native
modules executable. A small marker lets the worker process recognise the staged path without needing an Activity/JNI
context of its own.

The initial Android scan still loads candidates in the main process on a background thread; process isolation applies
to instantiated playback plugins, not discovery. A plugin that crashes during scanning can still terminate the app.
The worker process contains faults after an instance has been launched.

The current Indigenous Orchestra Android VST3 source artifact is
[available from its build run](https://github.com/HyperionElectronicsCo/IndigenousOrchestra_OBCT/actions/runs/49137604049/artifacts/16685787781).
If the CI fixture step is skipped, download that outer ZIP, extract it, then extract
`IndigenousOrchestra_OBCT-Android-ARM64.zip` to obtain the `.vst3` bundle. For automatic CI download and publication,
configure the Honeydew Actions secret `OBCT_ARTIFACT_TOKEN` with a fine-grained token granting **Actions: Read** on
the `IndigenousOrchestra_OBCT` repository. The CI checks the bundle's
`Contents/aarch64-android` module, AArch64 ELF header, `GetPluginFactory` export and Android system-library
dependencies, then uploads a separate `indigenous-orchestra-android-vst3-test` artifact. Without the secret,
the fixture step warns and skips; it does not fail the APK build or claim the VST3 was tested.

For device testing, extract the test artifact into a shared-storage folder such as
`/storage/emulated/0/Download/VSTs/`, open **Settings → Third-party plugins → Add folder**, grant All files access,
and select that folder. Rescan, add Indigenous Orchestra from the Modules browser, inspect parameters, audition it,
then save and reopen the project. Capture any scan/load error and whether the worker remains alive.

The host detects a closed worker control socket and reports the plugin as stopped. Automatic worker restart, recovery of
sounding notes, robust retry/queueing for dropped control events, sidechain transport, large/chunked state transfer,
and physical-device crash/recovery/audio tests remain outstanding. A real Android VST3 bundle must still be installed,
scanned, instantiated, parameter-edited and auditioned on the target device to verify end-to-end compatibility. This is process fault containment, not proof of
real-time performance or a security boundary.
