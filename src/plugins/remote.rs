//! Main-process adapter for a plugin hosted by the Android worker service.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use os_engine::{HostedEffect, Instrument};
use os_host::{Descriptor, Kind, ParamInfo, Plugin, SharedPlugin};

use super::ipc::{AUDIO_CHANNELS, MAX_AUDIO_FRAMES, MAX_AUDIO_SAMPLES, WorkerPluginInfo};
use super::worker_host::WorkerSession;

/// Starts an Android CLAP, VST3 or HUPB Native plugin in the worker process and exposes it through Lemon's shared plugin interface.
pub fn start(
    descriptor: &Descriptor,
    state: Option<&[u8]>,
    sample_rate: u32,
) -> Result<SharedPlugin, String> {
    if descriptor.kind == Kind::Other {
        return Err("unsupported plugin kind".into());
    }
    // Linked plugins have no on-disk path. Send an explicit source marker so the worker
    // resolves them from the APK's linked CLAP entry table instead of trying to stage an empty path.
    let path = if super::builtin::find(descriptor.format.as_str(), &descriptor.id).is_some() {
        format!(
            "honeydew-builtin://{}/{}",
            descriptor.format.as_str(),
            descriptor.id
        )
    } else {
        let staged_path = super::scan::stage_android_plugin(&descriptor.path, descriptor.format)?;
        staged_path
            .to_str()
            .ok_or_else(|| "staged plugin path is not valid UTF-8".to_string())?
            .to_owned()
    };
    let session = WorkerSession::start(
        &path,
        &descriptor.id,
        descriptor.format.as_str(),
        sample_rate,
    )?;
    let metadata = session
        .metadata()
        .cloned()
        .ok_or_else(|| "worker did not return plugin metadata".to_string())?;
    let expected_kind = match descriptor.kind {
        Kind::Instrument => 1,
        Kind::Effect => 2,
        Kind::Other => 0,
    };
    if metadata.kind != expected_kind {
        return Err("worker plugin kind does not match the scanned descriptor".into());
    }
    let mut plugin = RemotePlugin::new(descriptor.clone(), session, metadata, sample_rate);
    if let Some(state) = state.filter(|state| !state.is_empty())
        && !plugin.load_state(state)
    {
        eprintln!(
            "plugins: {} did not take its saved worker state",
            descriptor.name
        );
    }
    if !plugin.activate(sample_rate) {
        return Err(format!(
            "{} could not start in the plugin worker",
            descriptor.name
        ));
    }
    let shared: SharedPlugin = Arc::new(Mutex::new(plugin));
    Ok(shared)
}

struct RemotePlugin {
    descriptor: Descriptor,
    session: WorkerSession,
    metadata: WorkerPluginInfo,
    values: HashMap<u32, f64>,
    input: Vec<f32>,
    output: Vec<f32>,
    last_good_output: Vec<f32>,
    last_good_frames: usize,
    consecutive_underruns: u32,
    underruns: u64,
    next_output_sequence: u64,
    sample_rate: u32,
    stopped: bool,
}

impl RemotePlugin {
    fn new(
        descriptor: Descriptor,
        session: WorkerSession,
        metadata: WorkerPluginInfo,
        sample_rate: u32,
    ) -> Self {
        let values = metadata
            .params
            .iter()
            .map(|param| (param.id, param.value))
            .collect();
        Self {
            descriptor,
            session,
            metadata,
            values,
            input: vec![0.0; MAX_AUDIO_SAMPLES],
            output: vec![0.0; MAX_AUDIO_SAMPLES],
            last_good_output: vec![0.0; MAX_AUDIO_SAMPLES],
            last_good_frames: 0,
            consecutive_underruns: 0,
            underruns: 0,
            next_output_sequence: 0,
            sample_rate,
            stopped: false,
        }
    }

    fn set_parameter_index(&mut self, index: u32, value: f64) {
        let Some(info) = self.metadata.params.get(index as usize) else {
            return;
        };
        if self.session.set_parameter(info.id, value) {
            self.values.insert(info.id, value);
        }
    }

    /// Uses bounded transport blocks and a nonblocking concealment policy for late instrument output.
    /// One missed block reuses the last good block at reduced gain; consecutive misses fade it down
    /// before silence. Effects always preserve dry input on a miss. No waiting or allocation occurs here.
    fn process_block(&mut self, left: &mut [f32], right: &mut [f32], effect: bool) {
        let frames = left.len().min(right.len());
        for (left_chunk, right_chunk) in left[..frames]
            .chunks_mut(MAX_AUDIO_FRAMES)
            .zip(right[..frames].chunks_mut(MAX_AUDIO_FRAMES))
        {
            self.process_chunk(left_chunk, right_chunk, effect);
        }
        if !effect {
            left[frames..].fill(0.0);
            right[frames..].fill(0.0);
        }
    }

    fn process_chunk(&mut self, left: &mut [f32], right: &mut [f32], effect: bool) {
        let frames = left.len();
        if frames == 0 {
            return;
        }
        if !self.session.is_alive() {
            if !effect {
                left.fill(0.0);
                right.fill(0.0);
            }
            return;
        }

        for frame in 0..frames {
            self.input[frame * AUDIO_CHANNELS] = if effect { finite(left[frame]) } else { 0.0 };
            self.input[frame * AUDIO_CHANNELS + 1] =
                if effect { finite(right[frame]) } else { 0.0 };
        }

        // Consume the oldest outstanding result, not merely the immediately preceding block.
        // A worker running in another Android process can miss a single callback deadline; advancing
        // the expected sequence on a miss would permanently discard that block and every later one.
        let mut rendered = false;
        if let Some(header) = self
            .session
            .receive_audio(self.next_output_sequence, &mut self.output)
        {
            self.next_output_sequence = self.next_output_sequence.wrapping_add(1);
            if usize::from(header.frames) == frames {
                for frame in 0..frames {
                    left[frame] = self.output[frame * AUDIO_CHANNELS];
                    right[frame] = self.output[frame * AUDIO_CHANNELS + 1];
                }
                self.last_good_output[..frames * AUDIO_CHANNELS]
                    .copy_from_slice(&self.output[..frames * AUDIO_CHANNELS]);
                self.last_good_frames = frames;
                self.consecutive_underruns = 0;
                rendered = true;
            }
        }

        let _ = self
            .session
            .submit_audio(frames, &self.input[..frames * AUDIO_CHANNELS]);

        if rendered {
            return;
        }
        self.underruns = self.underruns.saturating_add(1);
        self.consecutive_underruns = self.consecutive_underruns.saturating_add(1);
        if !effect {
            if self.last_good_frames == frames && self.consecutive_underruns <= 2 {
                let gain = if self.consecutive_underruns == 1 { 0.75 } else { 0.35 };
                for frame in 0..frames {
                    left[frame] = self.last_good_output[frame * AUDIO_CHANNELS] * gain;
                    right[frame] = self.last_good_output[frame * AUDIO_CHANNELS + 1] * gain;
                }
            } else {
                left.fill(0.0);
                right.fill(0.0);
            }
        }
        // Effects retain their dry input whenever the worker result is late or unavailable.
    }
}

impl Instrument for RemotePlugin {
    fn note_on(&mut self, offset: u32, key: u8, velocity: f32) {
        if !self
            .session
            .note_on(offset, key.min(127), velocity.clamp(0.0, 1.0))
        {
            self.stopped = !self.session.is_alive();
        }
    }

    fn note_off(&mut self, offset: u32, key: u8) {
        if !self.session.note_off(offset, key.min(127)) {
            self.stopped = !self.session.is_alive();
        }
    }

    fn process(&mut self, _rate: u32, left: &mut [f32], right: &mut [f32]) {
        self.process_block(left, right, false);
    }

    fn active(&self) -> bool {
        self.session.is_alive()
    }

    fn reset(&mut self) {
        for key in 0..=127 {
            let _ = self.session.note_off(0, key);
        }
    }

    fn param(&mut self, _offset: u32, index: u32, value: f64) {
        self.set_parameter_index(index, value);
    }
}

impl HostedEffect for RemotePlugin {
    fn process_fx(&mut self, _rate: u32, left: &mut [f32], right: &mut [f32]) {
        self.process_block(left, right, true);
    }

    fn param_fx(&mut self, _offset: u32, index: u32, value: f64) {
        self.set_parameter_index(index, value);
    }
}

impl Plugin for RemotePlugin {
    fn desc(&self) -> &Descriptor {
        &self.descriptor
    }

    fn activate(&mut self, rate: u32) -> bool {
        rate == self.sample_rate && self.session.is_alive()
    }

    fn idle(&mut self) {
        if !self.session.is_alive() {
            self.stopped = true;
        }
    }

    fn has_editor(&self) -> bool {
        false
    }

    fn editor_open(&self) -> bool {
        false
    }

    fn open_editor(&mut self, _parent: *mut c_void, _scale: f32) -> Result<(u32, u32), String> {
        Err("Android worker-hosted plugins do not expose native editor windows".into())
    }

    fn editor_size(&self) -> Option<(u32, u32)> {
        None
    }

    fn close_editor(&mut self) {}

    fn save_state(&self) -> Option<Vec<u8>> {
        self.session.save_state().ok()
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        self.session.restore_state(data).is_ok()
    }

    fn latency(&self) -> u32 {
        self.metadata.latency
    }

    fn sidechain(&self) -> bool {
        false
    }

    fn param_count(&self) -> usize {
        self.metadata.params.len()
    }

    fn param_info(&self, index: usize) -> Option<ParamInfo> {
        let info = self.metadata.params.get(index)?;
        Some(ParamInfo {
            id: info.id,
            name: info.name.clone(),
            unit: info.unit.clone(),
            group: info.group.clone(),
            min: info.min,
            max: info.max,
            default: info.default,
            steps: info.steps,
            automatable: info.automatable,
            read_only: info.read_only,
            hidden: info.hidden,
            bypass: info.bypass,
            enumerated: info.enumerated,
        })
    }

    fn param_value(&self, id: u32) -> Option<f64> {
        self.values.get(&id).copied()
    }

    fn set_param(&mut self, id: u32, value: f64) -> bool {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) || !self.values.contains_key(&id) {
            return false;
        }
        if !self.session.set_parameter(id, value) {
            return false;
        }
        self.values.insert(id, value);
        true
    }

    fn stopped(&self) -> Option<u32> {
        (self.stopped || !self.session.is_alive()).then_some(u32::MAX)
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
