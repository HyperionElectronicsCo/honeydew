//! Android plugin worker runtime. Runs only in the dedicated service process.
//!
//! The worker owns the native plugin instance. The app process exchanges bounded control frames and
//! fixed-size audio blocks through shared-memory rings; a native plugin fault therefore terminates this
//! process rather than the audio/UI process.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::thread;
use std::time::Duration;

use os_engine::{HostedEffect, Instrument};
use os_host::{Kind, Library, Plugin};

use super::android_transport::SharedRingMapping;
use super::ipc::{
    AUDIO_CHANNELS, AudioHeader, ControlFrame, MAX_AUDIO_FRAMES, MAX_AUDIO_SAMPLES,
    MAX_PACKET_BYTES, Opcode,
};
use super::native::NativeLibrary;

#[derive(serde::Deserialize)]
struct ParameterCommand {
    id: u32,
    value: f64,
}

#[derive(serde::Deserialize)]
struct NoteCommand {
    offset: u32,
    key: u8,
    velocity: Option<f32>,
}

fn send_frame(fd: i32, frame: ControlFrame) -> io::Result<()> {
    let bytes = frame
        .encode()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    // SOCK_SEQPACKET preserves one complete frame per send.
    let sent = unsafe {
        libc::send(
            fd,
            bytes.as_ptr().cast(),
            bytes.len(),
            libc::MSG_NOSIGNAL,
        )
    };
    if sent < 0 {
        return Err(io::Error::last_os_error());
    }
    if sent as usize != bytes.len() {
        return Err(io::Error::new(io::ErrorKind::WriteZero, "short control packet"));
    }
    Ok(())
}

fn reply(fd: i32, request: &ControlFrame, opcode: Opcode, payload: Vec<u8>) -> io::Result<()> {
    let frame = ControlFrame::new(
        opcode,
        request.header.request_id,
        request.header.sequence,
        payload,
    )
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    send_frame(fd, frame)
}

fn handle_control(
    fd: i32,
    bytes: &[u8],
    plugin: &mut dyn Plugin,
) -> io::Result<bool> {
    let frame = match ControlFrame::decode(bytes) {
        Ok(frame) => frame,
        Err(error) => {
            let error = ControlFrame::new(Opcode::Error, 0, 0, error.to_string().into_bytes())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            send_frame(fd, error)?;
            return Ok(true);
        }
    };

    match frame.header.opcode {
        Opcode::Hello => reply(fd, &frame, Opcode::HelloAck, Vec::new())?,
        Opcode::SetParameter => {
            let command: ParameterCommand = serde_json::from_slice(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if !command.value.is_finite() || !(0.0..=1.0).contains(&command.value) {
                reply(fd, &frame, Opcode::Error, b"parameter value out of range".to_vec())?;
            } else if !plugin.set_param(command.id, command.value) {
                reply(fd, &frame, Opcode::Error, b"unknown parameter id".to_vec())?;
            } else {
                reply(fd, &frame, Opcode::SetParameter, Vec::new())?;
            }
        }
        Opcode::NoteOn => {
            let command: NoteCommand = serde_json::from_slice(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let velocity = command.velocity.unwrap_or(1.0);
            if command.key > 127 || !velocity.is_finite() {
                reply(fd, &frame, Opcode::Error, b"invalid note-on".to_vec())?;
            } else {
                plugin.note_on(command.offset, command.key, velocity.clamp(0.0, 1.0));
            }
        }
        Opcode::NoteOff => {
            let command: NoteCommand = serde_json::from_slice(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if command.key > 127 {
                reply(fd, &frame, Opcode::Error, b"invalid note-off".to_vec())?;
            } else {
                plugin.note_off(command.offset, command.key);
            }
        }
        Opcode::SaveState => {
            let state = plugin.save_state().unwrap_or_default();
            reply(fd, &frame, Opcode::SaveState, state)?;
        }
        Opcode::RestoreState => {
            if plugin.load_state(&frame.payload) {
                reply(fd, &frame, Opcode::RestoreState, Vec::new())?;
            } else {
                reply(fd, &frame, Opcode::Error, b"plugin rejected state".to_vec())?;
            }
        }
        Opcode::Stop => {
            reply(fd, &frame, Opcode::Stop, Vec::new())?;
            return Ok(false);
        }
        Opcode::Load | Opcode::HelloAck | Opcode::Process | Opcode::Unload | Opcode::Error => {
            reply(fd, &frame, Opcode::Error, b"unsupported worker command".to_vec())?;
        }
    }
    Ok(true)
}

/// Runs one plugin instance until the host closes the control socket or sends Stop.
///
/// The three descriptors are transferred to this process by the Android service binder. The caller
/// must pass a SOCK_SEQPACKET control socket and two initialized ABI-v1 shared audio rings.
pub fn run(
    control: OwnedFd,
    input: OwnedFd,
    output: OwnedFd,
    plugin_path: &str,
    plugin_id: &str,
    sample_rate: u32,
) -> Result<(), String> {
    if sample_rate == 0 {
        return Err("invalid plugin sample rate".into());
    }
    let input = unsafe { SharedRingMapping::from_owned_fd(input) }
        .map_err(|e| format!("map input audio ring: {e}"))?;
    let output = unsafe { SharedRingMapping::from_owned_fd(output) }
        .map_err(|e| format!("map output audio ring: {e}"))?;
    let control_fd = std::os::fd::AsRawFd::as_raw_fd(&control);

    let library = NativeLibrary::load(Path::new(plugin_path))?;
    let descriptor = library
        .plugins()
        .iter()
        .find(|descriptor| descriptor.id == plugin_id)
        .ok_or_else(|| format!("plugin {plugin_id} is not in {}", plugin_path))?;
    let kind = descriptor.kind;
    let shared = library.create(plugin_id)?;
    {
        let mut plugin = shared.lock().map_err(|_| "plugin lock poisoned")?;
        if !plugin.activate(sample_rate) {
            return Err(format!("{} could not activate", descriptor.name));
        }
    }

    let mut left = [0.0_f32; MAX_AUDIO_FRAMES];
    let mut right = [0.0_f32; MAX_AUDIO_FRAMES];
    let mut interleaved = [0.0_f32; MAX_AUDIO_SAMPLES];
    let mut packet = [0_u8; MAX_PACKET_BYTES];
    let mut sequence = 0_u64;

    loop {
        let mut poll_fd = libc::pollfd {
            fd: control_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // The worker keeps audio moving even when there is no control traffic.
        let ready = unsafe { libc::poll(&mut poll_fd, 1, 1) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(format!("poll control socket: {error}"));
            }
        } else if ready > 0 {
            if poll_fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                break;
            }
            if poll_fd.revents & libc::POLLIN != 0 {
                let count = unsafe {
                    libc::recv(
                        control_fd,
                        packet.as_mut_ptr().cast(),
                        packet.len(),
                        0,
                    )
                };
                if count == 0 {
                    break;
                }
                if count < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::WouldBlock
                        && error.kind() != io::ErrorKind::Interrupted
                    {
                        return Err(format!("read control socket: {error}"));
                    }
                } else {
                    let mut plugin = shared.lock().map_err(|_| "plugin lock poisoned")?;
                    if !handle_control(control_fd, &packet[..count as usize], &mut **plugin)
                        .map_err(|e| format!("control command: {e}"))?
                    {
                        break;
                    }
                }
            }
        }

        let Some(header) = input
            .ring()
            .pop(sequence, &mut interleaved)
            .map_err(|e| format!("input audio ring: {e:?}"))?
        else {
            continue;
        };
        let frames = usize::from(header.frames);
        for frame in 0..frames {
            left[frame] = interleaved[frame * AUDIO_CHANNELS];
            right[frame] = interleaved[frame * AUDIO_CHANNELS + 1];
        }
        {
            let mut plugin = shared.lock().map_err(|_| "plugin lock poisoned")?;
            match kind {
                Kind::Instrument => {
                    plugin.process(sample_rate, &mut left[..frames], &mut right[..frames]);
                }
                Kind::Effect => {
                    plugin.process_fx(sample_rate, &mut left[..frames], &mut right[..frames]);
                }
                Kind::Other => return Err("unsupported plugin kind".into()),
            }
        }
        for frame in 0..frames {
            interleaved[frame * AUDIO_CHANNELS] = finite(left[frame]);
            interleaved[frame * AUDIO_CHANNELS + 1] = finite(right[frame]);
        }
        // A full output ring drops this block rather than blocking the worker. The host detects the
        // missing sequence and applies its instrument-silence/effect-bypass fallback.
        let _ = output.ring().push(
            AudioHeader {
                sequence,
                frames: header.frames,
                channels: header.channels,
            },
            &interleaved[..frames * AUDIO_CHANNELS],
        );
        sequence = sequence.wrapping_add(1);
    }

    if let Ok(mut plugin) = shared.lock() {
        plugin.close_editor();
        let _ = plugin.save_state();
    }
    drop(shared);
    drop(library);
    drop(output);
    drop(input);
    drop(control);
    thread::sleep(Duration::from_millis(1));
    Ok(())
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
