# Android plugin worker IPC v1

This document specifies the bounded transport primitives in `src/plugins/ipc.rs`. They are not yet connected to Android's service lifecycle or to the rack audio callback; native plugins still run in the app process until that integration and crash test are complete.

## Control frames

Control frames are little-endian and begin with a 32-byte header:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 4 | Magic `HPI1` |
| 4 | 2 | Protocol version (1) |
| 6 | 2 | Opcode |
| 8 | 2 | Flags (v1 sends zero) |
| 10 | 2 | Reserved (must be zero) |
| 12 | 8 | Request ID |
| 20 | 8 | Audio/control sequence |
| 28 | 4 | Payload byte length |

The payload is limited to 65,536 bytes. Receivers reject unknown opcodes, unsupported versions, non-zero reserved bytes, oversized payloads and any declared/actual length mismatch before copying payload bytes.

| Opcode | Name | Purpose |
|---:|---|---|
| 1 | Hello | Host protocol/capability handshake |
| 2 | HelloAck | Worker handshake response |
| 3 | Load | Load a plugin instance |
| 4 | Unload | Destroy an instance |
| 5 | SetParameter | Set one normalized parameter |
| 6 | SaveState | Request bounded plugin state |
| 7 | RestoreState | Restore bounded plugin state |
| 8 | Process | Signal an audio block/transport update |
| 9 | Stop | Graceful worker shutdown |
| 10 | Error | Bounded error response |

Payloads are UTF-8 JSON objects in v1. Implementations must validate required fields, string lengths, numeric ranges and plugin paths independently; a valid frame is not authorization to load an arbitrary path. State blobs count toward the same 64 KiB cap. Larger state must use a future negotiated chunked transfer, not an unbounded Binder transaction.

## Audio packet

The audio packet codec uses a 20-byte header followed by interleaved stereo IEEE-754 f32 samples:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 4 | Magic `HPA1` |
| 4 | 2 | Protocol version (1) |
| 6 | 2 | Frames (1–2048) |
| 8 | 1 | Channels (must be 2) |
| 9 | 3 | Reserved (must be zero) |
| 12 | 8 | Sequence number |
| 20 | variable | `frames × 2` little-endian f32 samples |

Non-finite samples are converted to silence. Receivers require the expected sequence number and exact packet length. Maximum audio payload is 16,384 bytes; maximum packet is 16,404 bytes.

## Shared-memory audio ring

`SharedAudioRing` is a fixed-layout `repr(C)` region with three fixed-size slots. Obtain its exact mapping size from `shared_audio_ring_bytes()`; do not duplicate the Rust struct layout in Java or hard-code a size. The region contains no pointers or heap-owned data and is intended to be mapped read/write by both processes. Create one ring in each direction (host-to-worker and worker-to-host).

Each slot follows the atomic ownership sequence:

`FREE → WRITING → READY → READING → FREE`

The producer claims a free slot with compare/exchange and never waits. If all slots are occupied, `push` returns `RingFull`; it never blocks the audio callback. The consumer claims only the expected sequence, drops stale blocks, leaves future blocks queued and copies into caller-owned storage. All sample access is protected by slot ownership and Acquire/Release publication. The maximum block is 2048 stereo frames and all slot storage is preallocated.

## Required host behaviour when the process is connected

- Audio callbacks must never perform Binder calls, allocate, wait for the worker or wait for a lock held by plugin code.
- A missing response at the block deadline is a missed block: instruments emit silence and effects pass the dry input through.
- A worker death invalidates all instances owned by that worker. Do not reuse stale handles or ring contents after restart.
- Restart must negotiate protocol version/capabilities, reload plugin instances and restore only bounded state.
- Sequence gaps, malformed packets, invalid dimensions and worker timeouts increment diagnostics and must not cause out-of-bounds reads/writes.
- Plugin code must execute only in the worker process once integration is complete. The worker must not be marked ready until the service has mapped and validated both rings and completed the handshake.

## Security boundary

The worker process is a crash-containment boundary, not a security sandbox. It shares the app UID unless Android platform policy is deliberately changed; a malicious native plugin may still access app-readable data or invoke APIs available to that UID. The separate process is intended to contain ordinary native crashes, aborts and hangs without taking down the UI/audio host process.
