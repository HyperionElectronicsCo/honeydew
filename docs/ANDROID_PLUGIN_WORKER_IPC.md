# Android plugin worker IPC v1

This document describes the transport implemented by `src/plugins/ipc.rs`, `android_transport.rs`, `worker_host.rs` and `worker.rs`, with Android service handoff in `PluginWorkerService.java`.

## Control plane

The app creates a Unix `SOCK_SEQPACKET` socket pair. AIDL transfers duplicated descriptors to the bound `:plugin_worker` service; Binder is used for startup/control handoff, not for audio blocks. Control frames are little-endian, versioned HPI1 frames with a 32-byte header and a 64 KiB payload cap. The worker supports Hello/HelloAck, SetParameter, NoteOn, NoteOff, SaveState, RestoreState and Stop. Unsupported commands return a bounded error.

The worker does not report ready until it has mapped both shared rings, loaded the requested plugin and activated it. Startup handshake has a bounded 45-second deadline. State blobs are limited to 64 KiB; larger state requires a future negotiated chunked protocol.

## Audio plane

Two Android shared-memory mappings carry fixed-layout SPSC rings. Each block contains up to 2048 frames of interleaved stereo float samples, a frame count, channel count and monotonically increasing sequence. Slot ownership uses atomics and push/pop are nonblocking. The audio callback sends a nonblocking Process notification over the socket; it never sends samples through Binder and does not wait for a worker response.

The remote adapter is asynchronous: it consumes the oldest available output sequence, then submits the next input block. If no instrument result is ready for that callback, the current implementation outputs silence; effects pass their dry input through. Ring-full events and control-send failures are bounded but do not yet have a complete user-visible telemetry/recovery path. Missed-block concealment and measured deadline/underrun reporting remain required work.

## Lifecycle and fault boundary

The worker service runs in the app's `:plugin_worker` process under the same UID. A native crash in a plugin does not normally terminate the main UI/audio process, but the worker process currently hosts up to four worker threads: a single native crash can stop all plugins in that process. This is process crash containment, not a security sandbox. Automatic restart, bounded backoff, state restoration, note cleanup and stale-ring reset are not implemented.

Android scanning still loads plugin candidates on an app-process background thread. Scan-time native crashes are therefore not isolated by the playback worker.

## Current transport limitations

- Main I/O is fixed to stereo. Sidechain metadata is sent, but the Android remote adapter currently reports no sidechain and does not transport a sidechain bus.
- Multi-channel layouts and CLAP dynamic audio-port reconfiguration are not represented in protocol v1.
- Native plugin GUI windows are not transported. Android uses Honeydew's generic parameter editor/OBCT rack surface; this is not the plugin's native GUI.
- Worker-side processing timing, callback deadlines, ring occupancy, underruns and overruns need systematic device profiling.
- The host initially uses a provisional 48 kHz rate before the audio stream reports its actual rate; device-rate changes must be validated at 44.1 and 48 kHz.

See [ANDROID_PLUGIN_ACCEPTANCE.md](ANDROID_PLUGIN_ACCEPTANCE.md) for the acceptance matrix and vertical-slice requirements.
