//! Main-process owner for one Android plugin worker and its shared audio transport.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::android_transport::SharedRingMapping;
use super::ipc::{
    AUDIO_CHANNELS, AudioHeader, ControlFrame, HEADER_BYTES, Header, MAX_AUDIO_FRAMES,
    MAX_AUDIO_PACKET_BYTES, MAX_AUDIO_SAMPLES, MAX_CONTROL_BYTES, MAX_PACKET_BYTES, NoteCommand,
    Opcode, ParameterCommand, WorkerPluginInfo,
};

/// A worker process and the two shared-memory rings connecting it to the audio host.
///
/// The service runs under the app UID in Android's `:plugin_worker` process. This is process
/// fault-containment, not a permission sandbox. The host owns all descriptors and mappings.
pub struct WorkerSession {
    control: OwnedFd,
    input: SharedRingMapping,
    output: SharedRingMapping,
    next_sequence: u64,
    pending_process_notifications: usize,
    request_id: AtomicU64,
    metadata: Option<WorkerPluginInfo>,
}

impl WorkerSession {
    /// Starts a worker and waits for its bounded protocol handshake.
    pub fn start(
        plugin_path: &str,
        plugin_id: &str,
        plugin_format: &str,
        sample_rate: u32,
    ) -> Result<Self, String> {
        if plugin_path.is_empty()
            || plugin_id.is_empty()
            || plugin_format.is_empty()
            || sample_rate == 0
        {
            return Err("invalid plugin worker configuration".into());
        }

        let input = SharedRingMapping::create("honeydew-plugin-input")
            .map_err(|e| format!("create input ring: {e}"))?;
        let output = SharedRingMapping::create("honeydew-plugin-output")
            .map_err(|e| format!("create output ring: {e}"))?;

        let mut sockets = [-1_i32; 2];
        // SOCK_SEQPACKET preserves one control frame per read; NONBLOCK keeps the render
        // thread from ever waiting on a full or failed control channel.
        let result = unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                0,
                sockets.as_mut_ptr(),
            )
        };
        if result != 0 {
            return Err(format!(
                "create worker socket pair: {}",
                io::Error::last_os_error()
            ));
        }
        // SAFETY: socketpair returned two distinct, owned descriptors.
        let control = unsafe { OwnedFd::from_raw_fd(sockets[0]) };
        let worker_control = unsafe { OwnedFd::from_raw_fd(sockets[1]) };
        let worker_input = input
            .duplicate_fd()
            .map_err(|e| format!("duplicate input ring: {e}"))?;
        let worker_output = output
            .duplicate_fd()
            .map_err(|e| format!("duplicate output ring: {e}"))?;

        crate::android::start_plugin_worker(
            worker_control.as_raw_fd(),
            worker_input.as_raw_fd(),
            worker_output.as_raw_fd(),
            plugin_path,
            plugin_id,
            plugin_format,
            sample_rate,
        )?;
        // Java's ParcelFileDescriptor.fromFd duplicates each descriptor before the JNI call returns.
        drop(worker_control);
        drop(worker_input);
        drop(worker_output);

        let mut session = Self {
            control,
            input,
            output,
            next_sequence: 0,
            pending_process_notifications: 0,
            request_id: AtomicU64::new(1),
            metadata: None,
        };
        let metadata = session.handshake()?;
        session.metadata = Some(metadata);
        Ok(session)
    }

    fn handshake(&mut self) -> Result<WorkerPluginInfo, String> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let hello = ControlFrame::new(Opcode::Hello, request_id, 0, Vec::new())
            .map_err(|e| format!("build worker handshake: {e}"))?;
        self.send(&hello)?;
        // Plugin discovery, dynamic loading and activation can take several seconds on Android ARM64.
        // Keep startup bounded, but do not mistake a slow first load for a dead worker.
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut packet = [0_u8; MAX_PACKET_BYTES];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("plugin worker handshake timed out".into());
            }
            let timeout = remaining.as_millis().min(i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: self.control.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("wait for plugin worker: {error}"));
            }
            if ready == 0 {
                continue;
            }
            if descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err("plugin worker exited before handshake".into());
            }
            let count = unsafe {
                libc::recv(
                    self.control.as_raw_fd(),
                    packet.as_mut_ptr().cast(),
                    packet.len(),
                    0,
                )
            };
            if count < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted
                {
                    continue;
                }
                return Err(format!("read plugin worker handshake: {error}"));
            }
            if count == 0 {
                return Err("plugin worker closed its control socket".into());
            }
            let response = ControlFrame::decode(&packet[..count as usize])
                .map_err(|e| format!("invalid worker handshake: {e}"))?;
            if response.header.opcode == Opcode::Error {
                return Err(String::from_utf8_lossy(&response.payload).into_owned());
            }
            if response.header.opcode != Opcode::HelloAck
                || response.header.request_id != request_id
            {
                return Err("plugin worker returned an unexpected handshake response".into());
            }
            let metadata = serde_json::from_slice(&response.payload)
                .map_err(|error| format!("invalid worker metadata: {error}"))?;
            return Ok(metadata);
        }
    }

    fn send(&self, frame: &ControlFrame) -> Result<(), String> {
        let bytes = frame
            .encode()
            .map_err(|e| format!("encode worker command: {e}"))?;
        let sent = unsafe {
            libc::send(
                self.control.as_raw_fd(),
                bytes.as_ptr().cast(),
                bytes.len(),
                libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
            )
        };
        if sent < 0 {
            return Err(format!(
                "send worker command: {}",
                io::Error::last_os_error()
            ));
        }
        if sent as usize != bytes.len() {
            return Err("short worker control packet".into());
        }
        Ok(())
    }

    fn request_reply(
        &self,
        opcode: Opcode,
        expected: Opcode,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        if payload.len() > MAX_CONTROL_BYTES {
            return Err(format!(
                "worker control payload exceeds {MAX_CONTROL_BYTES} bytes"
            ));
        }
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let frame = ControlFrame::new(opcode, request_id, self.next_sequence, payload)
            .map_err(|error| format!("build worker request: {error}"))?;
        self.send(&frame)?;

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut packet = [0_u8; MAX_PACKET_BYTES];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("plugin worker request timed out".into());
            }
            let timeout = remaining.as_millis().min(i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: self.control.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("wait for plugin worker response: {error}"));
            }
            if ready == 0 {
                continue;
            }
            if descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err("plugin worker exited while handling a request".into());
            }
            let count = unsafe {
                libc::recv(
                    self.control.as_raw_fd(),
                    packet.as_mut_ptr().cast(),
                    packet.len(),
                    0,
                )
            };
            if count < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted
                {
                    continue;
                }
                return Err(format!("read plugin worker response: {error}"));
            }
            if count == 0 {
                return Err("plugin worker closed its control socket".into());
            }
            let response = ControlFrame::decode(&packet[..count as usize])
                .map_err(|error| format!("invalid worker response: {error}"))?;
            if response.header.request_id != request_id {
                continue;
            }
            if response.header.opcode == Opcode::Error {
                return Err(String::from_utf8_lossy(&response.payload).into_owned());
            }
            if response.header.opcode != expected {
                return Err("plugin worker returned an unexpected response".into());
            }
            return Ok(response.payload);
        }
    }

    /// Requests a bounded plugin state snapshot on the control thread.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        self.request_reply(Opcode::SaveState, Opcode::SaveState, Vec::new())
    }

    /// Restores a plugin state blob, bounded by the control protocol's packet limit.
    pub fn restore_state(&self, state: &[u8]) -> Result<(), String> {
        if state.len() > MAX_CONTROL_BYTES {
            return Err(format!("plugin state exceeds {MAX_CONTROL_BYTES} bytes"));
        }
        self.request_reply(Opcode::RestoreState, Opcode::RestoreState, state.to_vec())
            .map(|_| ())
    }

    /// Sends a fixed-width parameter update without allocating or waiting for a reply.
    /// Queues a bounded state restore without waiting for the worker reply.
    ///
    /// Used by a main-process linked editor whose audio instance remains isolated in
    /// the worker. The worker applies the state on its control loop; no audio callback waits.
    pub fn restore_state_async(&self, state: &[u8]) -> Result<(), String> {
        if state.len() > MAX_CONTROL_BYTES {
            return Err(format!("plugin state exceeds {MAX_CONTROL_BYTES} bytes"));
        }
        // Request id zero marks a one-way editor state update; the worker deliberately
        // sends no response, so repeated knob drags cannot fill the control socket.
        let frame = ControlFrame::new(
            Opcode::RestoreState,
            0,
            self.next_sequence,
            state.to_vec(),
        )
        .map_err(|error| format!("build worker state update: {error}"))?;
        self.send(&frame)
    }

    pub fn set_parameter(&mut self, id: u32, value: f64) -> bool {
        self.flush_process_notifications();
        let Ok(payload) = (ParameterCommand { id, value }).encode() else {
            return false;
        };
        self.send_fixed(Opcode::SetParameter, &payload)
    }

    /// Queues a note-on event without allocating or waiting for a reply.
    pub fn note_on(&mut self, offset: u32, key: u8, velocity: f32) -> bool {
        self.flush_process_notifications();
        let Ok(payload) = (NoteCommand {
            offset,
            key,
            velocity,
        })
        .encode_note_on() else {
            return false;
        };
        self.send_fixed(Opcode::NoteOn, &payload)
    }

    /// Queues a note-off event without allocating or waiting for a reply.
    pub fn note_off(&mut self, offset: u32, key: u8) -> bool {
        self.flush_process_notifications();
        let Ok(payload) = (NoteCommand {
            offset,
            key,
            velocity: 0.0,
        })
        .encode_note_off() else {
            return false;
        };
        self.send_fixed(Opcode::NoteOff, &payload)
    }

    fn send_fixed<const N: usize>(&self, opcode: Opcode, payload: &[u8; N]) -> bool {
        let header = Header {
            opcode,
            flags: 0,
            request_id: 0,
            sequence: self.next_sequence,
            payload_len: N as u32,
        };
        let mut packet = [0_u8; HEADER_BYTES + ParameterCommand::BYTES];
        let packet_len = HEADER_BYTES + N;
        packet[..HEADER_BYTES].copy_from_slice(&header.encode());
        packet[HEADER_BYTES..packet_len].copy_from_slice(payload);
        let sent = unsafe {
            libc::send(
                self.control.as_raw_fd(),
                packet.as_ptr().cast(),
                packet_len,
                libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
            )
        };
        sent == packet_len as isize
    }

    /// Retries wake-ups for audio blocks already published to the input ring. The socket is
    /// nonblocking because this runs on the audio callback; retain the count on EAGAIN so a
    /// later callback can deliver every outstanding notification.
    fn flush_process_notifications(&mut self) {
        while self.pending_process_notifications > 0 {
            if !self.send_fixed(Opcode::Process, &[]) {
                break;
            }
            self.pending_process_notifications -= 1;
        }
    }

    /// Queues one stereo block without blocking or allocating. False means the ring was full.
    pub fn submit_audio(&mut self, frames: usize, samples: &[f32]) -> bool {
        if frames == 0 || frames > MAX_AUDIO_FRAMES || samples.len() != frames * AUDIO_CHANNELS {
            return false;
        }
        self.flush_process_notifications();
        let header = AudioHeader {
            sequence: self.next_sequence,
            frames: frames as u16,
            channels: AUDIO_CHANNELS as u8,
        };
        if self.input.ring().push(header, samples).is_ok() {
            self.next_sequence = self.next_sequence.wrapping_add(1);
            self.pending_process_notifications =
                self.pending_process_notifications.saturating_add(1);
            self.flush_process_notifications();
            true
        } else {
            false
        }
    }

    /// Reads the result for a sequence into caller-owned storage.
    pub fn receive_audio(&self, sequence: u64, samples: &mut [f32]) -> Option<AudioHeader> {
        self.output.ring().pop(sequence, samples).ok().flatten()
    }

    /// Plugin descriptor and parameter metadata returned by the worker handshake.
    pub fn metadata(&self) -> Option<&WorkerPluginInfo> {
        self.metadata.as_ref()
    }

    /// Whether the worker's control socket remains connected.
    pub fn is_alive(&self) -> bool {
        let mut descriptor = libc::pollfd {
            fd: self.control.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
        ready >= 0 && descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0
    }

    /// Requests orderly shutdown. Closing the session also closes the socket, so a worker
    /// that has already crashed is harmless here.
    pub fn stop(&mut self) {
        if let Ok(frame) = ControlFrame::new(
            Opcode::Stop,
            self.request_id.fetch_add(1, Ordering::Relaxed),
            self.next_sequence,
            Vec::new(),
        ) {
            let _ = self.send(&frame);
        }
    }

    pub fn audio_capacity_samples() -> usize {
        MAX_AUDIO_SAMPLES
    }

    pub fn max_packet_bytes() -> usize {
        MAX_AUDIO_PACKET_BYTES
    }
}

impl Drop for WorkerSession {
    fn drop(&mut self) {
        self.stop();
    }
}
