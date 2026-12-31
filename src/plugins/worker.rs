//! Android plugin worker runtime. Runs only in the dedicated service process.
//!
//! The worker owns the third-party plugin instance. The app process exchanges bounded control frames and
//! fixed-size audio blocks through shared-memory rings; a native plugin fault therefore terminates this
//! process rather than the audio/UI process.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use os_host::{Format, Kind, Plugin};

use super::android_transport::SharedRingMapping;
use super::ipc::{
    AUDIO_CHANNELS, AudioHeader, ControlFrame, MAX_AUDIO_FRAMES, MAX_AUDIO_SAMPLES,
    MAX_PACKET_BYTES, NoteCommand, Opcode, ParameterCommand, WorkerParameterInfo, WorkerPluginInfo,
};
use super::scan;

fn send_frame(fd: i32, frame: ControlFrame) -> io::Result<()> {
    let bytes = frame
        .encode()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    // SOCK_SEQPACKET preserves one complete frame per send.
    let sent = unsafe { libc::send(fd, bytes.as_ptr().cast(), bytes.len(), libc::MSG_NOSIGNAL) };
    if sent < 0 {
        return Err(io::Error::last_os_error());
    }
    if sent as usize != bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "short control packet",
        ));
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

fn handle_control(fd: i32, bytes: &[u8], plugin: &mut dyn Plugin) -> io::Result<bool> {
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
        Opcode::Hello => {
            let info = plugin_info(plugin);
            let payload = serde_json::to_vec(&info)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            reply(fd, &frame, Opcode::HelloAck, payload)?;
        }
        Opcode::SetParameter => {
            let command = ParameterCommand::decode(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if !plugin.set_param(command.id, command.value) {
                reply(fd, &frame, Opcode::Error, b"unknown parameter id".to_vec())?;
            }
        }
        Opcode::NoteOn => {
            let command = NoteCommand::decode_note_on(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            plugin.note_on(command.offset, command.key, command.velocity);
        }
        Opcode::NoteOff => {
            let (offset, key) = NoteCommand::decode_note_off(&frame.payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            plugin.note_off(offset, key);
        }
        Opcode::SaveState => {
            let state = plugin.save_state().unwrap_or_default();
            if state.len() > super::ipc::MAX_CONTROL_BYTES {
                reply(
                    fd,
                    &frame,
                    Opcode::Error,
                    b"plugin state exceeds control packet limit".to_vec(),
                )?;
            } else {
                reply(fd, &frame, Opcode::SaveState, state)?;
            }
        }
        Opcode::RestoreState => {
            // Request id zero is a one-way state sync from a linked native editor in the
            // UI process. Don't enqueue a reply for every drag frame; regular project
            // restore requests use nonzero ids and retain their acknowledgement.
            if frame.header.request_id == 0 {
                let _ = plugin.load_state(&frame.payload);
            } else if plugin.load_state(&frame.payload) {
                reply(fd, &frame, Opcode::RestoreState, Vec::new())?;
            } else {
                reply(fd, &frame, Opcode::Error, b"plugin rejected state".to_vec())?;
            }
        }
        Opcode::Stop => {
            reply(fd, &frame, Opcode::Stop, Vec::new())?;
            return Ok(false);
        }
        // Process is a wake-up notification: the matching audio block is already
        // published in the shared input ring. It deliberately carries no reply.
        Opcode::Process => {}
        Opcode::Load | Opcode::HelloAck | Opcode::Unload | Opcode::Error => {
            reply(
                fd,
                &frame,
                Opcode::Error,
                b"unsupported worker command".to_vec(),
            )?;
        }
    }
    Ok(true)
}

fn bounded_text(mut value: String, max_bytes: usize) -> String {
    if value.len() > max_bytes {
        let mut end = max_bytes;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    value
}

fn plugin_info(plugin: &dyn Plugin) -> WorkerPluginInfo {
    const MAX_PARAMS: usize = 96;
    const MAX_NAME_BYTES: usize = 128;
    let descriptor = plugin.desc();
    let params = (0..plugin.param_count().min(MAX_PARAMS))
        .filter_map(|index| {
            let info = plugin.param_info(index)?;
            let default = if info.default.is_finite() {
                info.default.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let value = plugin
                .param_value(info.id)
                .filter(|value| value.is_finite())
                .unwrap_or(default)
                .clamp(0.0, 1.0);
            Some(WorkerParameterInfo {
                id: info.id,
                name: bounded_text(info.name, MAX_NAME_BYTES),
                unit: bounded_text(info.unit, 32),
                group: bounded_text(info.group, MAX_NAME_BYTES),
                min: if info.min.is_finite() { info.min } else { 0.0 },
                max: if info.max.is_finite() { info.max } else { 1.0 },
                default,
                value,
                steps: info.steps,
                automatable: info.automatable,
                read_only: info.read_only,
                hidden: info.hidden,
                bypass: info.bypass,
                enumerated: info.enumerated,
            })
        })
        .collect();
    WorkerPluginInfo {
        name: bounded_text(descriptor.name.clone(), 256),
        vendor: bounded_text(descriptor.vendor.clone(), 256),
        version: bounded_text(descriptor.version.clone(), 256),
        kind: match descriptor.kind {
            Kind::Instrument => 1,
            Kind::Effect => 2,
            Kind::Other => 0,
        },
        latency: plugin.latency(),
        sidechain: plugin.sidechain(),
        params,
    }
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
    plugin_format: &str,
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

    let format = Format::parse(plugin_format)
        .ok_or_else(|| format!("unsupported Android plugin format: {plugin_format}"))?;
    if !matches!(format, Format::Clap | Format::Vst3 | Format::Native) {
        return Err(format!(
            "Android worker does not support {}",
            format.as_str()
        ));
    }
    // Resolve and instantiate before the handshake. Report startup failures over the control
    // socket so the host gets the real loader/activation error instead of a vague early-HUP.
    let loaded = (|| -> Result<(std::sync::Arc<dyn os_host::Library>, os_host::Descriptor, os_host::SharedPlugin), String> {
        let (library, descriptor) = if let Some(identity) = plugin_path.strip_prefix("honeydew-builtin://") {
            let (source_format, source_id) = identity
                .split_once('/')
                .ok_or_else(|| "invalid linked built-in identity".to_string())?;
            if source_format != format.as_str() || source_id != plugin_id {
                return Err("linked built-in identity does not match worker request".into());
            }
            let builtin = super::builtin::find(source_format, source_id)
                .ok_or_else(|| format!("linked built-in {source_id} is not present in this APK"))?;
            (builtin.lib.clone(), builtin.desc.clone())
        } else {
            let library = scan::load_file(Path::new(plugin_path), format)?;
            let descriptor = library
                .plugins()
                .iter()
                .find(|descriptor| descriptor.id == plugin_id)
                .cloned()
                .ok_or_else(|| format!("plugin {plugin_id} is not in {}", plugin_path))?;
            (library, descriptor)
        };
        let shared = library.clone().create(plugin_id)?;
        {
            let mut plugin = shared.lock().map_err(|_| "plugin lock poisoned")?;
            if !plugin.activate(sample_rate) {
                return Err(format!("{} could not activate", descriptor.name));
            }
        }
        Ok((library, descriptor, shared))
    })();
    let (library, descriptor, shared) = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            let message =
                error.as_bytes()[..error.len().min(super::ipc::MAX_CONTROL_BYTES)].to_vec();
            if let Ok(frame) = ControlFrame::new(Opcode::Error, 1, 0, message) {
                let _ = send_frame(control_fd, frame);
            }
            return Err(error);
        }
    };
    let kind = descriptor.kind;

    let mut left = [0.0_f32; MAX_AUDIO_FRAMES];
    let mut right = [0.0_f32; MAX_AUDIO_FRAMES];
    let mut interleaved = [0.0_f32; MAX_AUDIO_SAMPLES];
    let mut packet = [0_u8; MAX_PACKET_BYTES];
    let mut input_sequence = 0_u64;
    let mut output_sequence = 0_u64;

    'worker: loop {
        let mut poll_fd = libc::pollfd {
            fd: control_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // Every published audio block has its own SOCK_SEQPACKET Process notification.
        // Wait for that notification instead of imposing a timer on the audio worker.
        let ready = unsafe { libc::poll(&mut poll_fd, 1, -1) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll control socket: {error}"));
        }
        if poll_fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            break;
        }
        if poll_fd.revents & libc::POLLIN == 0 {
            continue;
        }

        // Consume one packet per wake. In particular, each Process notification must
        // consume exactly one matching ring block; draining a burst and popping only
        // once loses the wakeups for the remaining blocks.
        let count = unsafe { libc::recv(control_fd, packet.as_mut_ptr().cast(), packet.len(), 0) };
        if count == 0 {
            break 'worker;
        }
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted
                || error.kind() == io::ErrorKind::WouldBlock
            {
                continue;
            }
            return Err(format!("read control socket: {error}"));
        }
        let packet = &packet[..count as usize];
        let process_audio =
            ControlFrame::decode(packet).is_ok_and(|frame| frame.header.opcode == Opcode::Process);
        let mut plugin = shared.lock().map_err(|_| "plugin lock poisoned")?;
        if !handle_control(control_fd, packet, &mut *plugin)
            .map_err(|e| format!("control command: {e}"))?
        {
            break 'worker;
        }
        drop(plugin);
        if !process_audio {
            continue;
        }

        let Some(header) = input
            .ring()
            .pop(input_sequence, &mut interleaved)
            .map_err(|e| format!("input audio ring: {e:?}"))?
        else {
            continue;
        };
        input_sequence = input_sequence.wrapping_add(1);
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
        // A full output ring drops this block without advancing the output sequence. The next
        // successful block therefore remains consumable by the host.
        if output
            .ring()
            .push(
                AudioHeader {
                    sequence: output_sequence,
                    frames: header.frames,
                    channels: header.channels,
                },
                &interleaved[..frames * AUDIO_CHANNELS],
            )
            .is_ok()
        {
            output_sequence = output_sequence.wrapping_add(1);
        }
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
    Ok(())
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
