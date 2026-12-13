# Android HUPB worker process

## Process boundary

`PluginWorkerService` runs in the app's `:plugin_worker` process. The service is deliberately not declared with
`isolatedProcess`: it needs the app's plugin directories and native library namespace. It uses the same app UID, so this
is process-level crash containment, not a security sandbox. A fatal signal in a plugin terminates the worker process
rather than the NativeActivity process.

## Service handoff

The service is bound through Android's internal Binder interface. `WorkerBinder.start` takes ownership of three
`ParcelFileDescriptor` values:

- One endpoint of a Unix `SOCK_SEQPACKET` control socket pair.
- The host-to-worker shared audio ring.
- The worker-to-host shared audio ring.

It also receives the plugin's app-accessible shared-object path, stable HUPB plugin id and sample rate. The Java layer
detaches the descriptors and transfers their ownership to the native worker entry point. The worker maps and validates
both ABI-v1 rings, loads and activates the plugin in the service process, then runs until Stop or control-socket closure.

## Control protocol

Every control message uses the bounded HPI1 frame from `plugins::ipc`. The worker supports Hello/HelloAck,
SetParameter, NoteOn, NoteOff, SaveState, RestoreState and Stop. Parameter and note payloads are JSON and remain subject
to the 64 KiB frame limit. State blobs larger than that limit are not transported by this first worker revision.

## Audio transport

The host publishes interleaved stereo blocks to the input SPSC ring. The worker consumes the expected sequence, converts
to the plugin's planar stereo buffers, calls the instrument or effect processing interface, and publishes the result to
the output ring with the same sequence. The worker never waits for ring capacity: if the output ring is full, that block
is dropped. The future host adapter must treat a missing instrument block as silence and a missing effect block as
dry/bypass audio.

Each ring is single-producer/single-consumer. One mapping is used in each direction. Blocks are limited to 2048 frames
and use preallocated storage. The real-time engine must not issue blocking Binder calls or wait for worker replies.

## Integration still in progress

This commit adds the Android service, native worker entry point and worker-side plugin processing loop. The remaining
work is the app-side session owner (socket pair and ring creation/descriptor handoff), a remote `os_host::Plugin`
adapter used by the existing rack/engine, a non-blocking bounded event queue from the audio callback, worker death
detection/restart and device-level crash/recovery/audio tests. Until those pieces are connected, normal rack plugin
creation continues to use the existing in-process host and the service is not yet selected by the UI.
