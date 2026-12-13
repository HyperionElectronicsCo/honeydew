//! Bounded, versioned wire protocol shared by the Android plugin worker and host.
//!
//! The control plane uses length-prefixed frames capped at 64 KiB. Audio packets have a fixed
//! header, a monotonically increasing sequence number and at most 2048 stereo frames. Decoders
//! validate all dimensions before allocating or reading payload samples.

use std::fmt;
use std::mem::size_of;

pub const MAGIC: [u8; 4] = *b"HPI1";
pub const AUDIO_MAGIC: [u8; 4] = *b"HPA1";
pub const VERSION: u16 = 1;
pub const HEADER_BYTES: usize = 32;
pub const AUDIO_HEADER_BYTES: usize = 20;
pub const MAX_CONTROL_BYTES: usize = 64 * 1024;
pub const MAX_AUDIO_FRAMES: usize = 2048;
pub const AUDIO_CHANNELS: usize = 2;
pub const MAX_AUDIO_BYTES: usize = MAX_AUDIO_FRAMES * AUDIO_CHANNELS * size_of::<f32>();
pub const MAX_PACKET_BYTES: usize = HEADER_BYTES + MAX_CONTROL_BYTES;
pub const MAX_AUDIO_PACKET_BYTES: usize = AUDIO_HEADER_BYTES + MAX_AUDIO_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Opcode {
    Hello = 1,
    HelloAck = 2,
    Load = 3,
    Unload = 4,
    SetParameter = 5,
    SaveState = 6,
    RestoreState = 7,
    Process = 8,
    Stop = 9,
    Error = 10,
    NoteOn = 11,
    NoteOff = 12,
}

impl TryFrom<u16> for Opcode {
    type Error = ProtocolError;

    fn try_from(value: u16) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Hello),
            2 => Ok(Self::HelloAck),
            3 => Ok(Self::Load),
            4 => Ok(Self::Unload),
            5 => Ok(Self::SetParameter),
            6 => Ok(Self::SaveState),
            7 => Ok(Self::RestoreState),
            8 => Ok(Self::Process),
            9 => Ok(Self::Stop),
            10 => Ok(Self::Error),
            11 => Ok(Self::NoteOn),
            12 => Ok(Self::NoteOff),
            _ => Err(ProtocolError::UnknownOpcode(value)),
        }
    }
}

/// Fixed-width parameter update payload: little-endian parameter id followed by normalized f64 value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParameterCommand {
    pub id: u32,
    pub value: f64,
}

impl ParameterCommand {
    pub const BYTES: usize = 12;

    pub fn encode(self) -> Result<[u8; Self::BYTES], ProtocolError> {
        if !self.value.is_finite() || !(0.0..=1.0).contains(&self.value) {
            return Err(ProtocolError::LengthMismatch {
                declared: Self::BYTES,
                actual: 0,
            });
        }
        let mut bytes = [0; Self::BYTES];
        bytes[..4].copy_from_slice(&self.id.to_le_bytes());
        bytes[4..].copy_from_slice(&self.value.to_le_bytes());
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != Self::BYTES {
            return Err(ProtocolError::LengthMismatch {
                declared: Self::BYTES,
                actual: bytes.len(),
            });
        }
        let command = Self {
            id: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            value: f64::from_le_bytes(bytes[4..].try_into().unwrap()),
        };
        if !command.value.is_finite() || !(0.0..=1.0).contains(&command.value) {
            return Err(ProtocolError::ReservedBits);
        }
        Ok(command)
    }
}

/// Metadata returned during the worker handshake. It is control-plane data, never used in audio callbacks.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkerPluginInfo {
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// 1 = instrument, 2 = effect.
    pub kind: u8,
    pub latency: u32,
    pub sidechain: bool,
    pub params: Vec<WorkerParameterInfo>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkerParameterInfo {
    pub id: u32,
    pub name: String,
    pub unit: String,
    pub group: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub value: f64,
    pub steps: u32,
    pub automatable: bool,
    pub read_only: bool,
    pub hidden: bool,
    pub bypass: bool,
    pub enumerated: bool,
}

/// Fixed-width note event payload. NoteOn is 9 bytes; NoteOff is the first 5 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteCommand {
    pub offset: u32,
    pub key: u8,
    pub velocity: f32,
}

impl NoteCommand {
    pub const NOTE_OFF_BYTES: usize = 5;
    pub const NOTE_ON_BYTES: usize = 9;

    pub fn encode_note_on(self) -> Result<[u8; Self::NOTE_ON_BYTES], ProtocolError> {
        if self.key > 127 || !self.velocity.is_finite() || !(0.0..=1.0).contains(&self.velocity) {
            return Err(ProtocolError::ReservedBits);
        }
        let mut bytes = [0; Self::NOTE_ON_BYTES];
        bytes[..4].copy_from_slice(&self.offset.to_le_bytes());
        bytes[4] = self.key;
        bytes[5..].copy_from_slice(&self.velocity.to_le_bytes());
        Ok(bytes)
    }

    pub fn decode_note_on(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != Self::NOTE_ON_BYTES {
            return Err(ProtocolError::LengthMismatch {
                declared: Self::NOTE_ON_BYTES,
                actual: bytes.len(),
            });
        }
        let command = Self {
            offset: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            key: bytes[4],
            velocity: f32::from_le_bytes(bytes[5..].try_into().unwrap()),
        };
        if command.key > 127
            || !command.velocity.is_finite()
            || !(0.0..=1.0).contains(&command.velocity)
        {
            return Err(ProtocolError::ReservedBits);
        }
        Ok(command)
    }

    pub fn encode_note_off(self) -> Result<[u8; Self::NOTE_OFF_BYTES], ProtocolError> {
        if self.key > 127 {
            return Err(ProtocolError::ReservedBits);
        }
        let mut bytes = [0; Self::NOTE_OFF_BYTES];
        bytes[..4].copy_from_slice(&self.offset.to_le_bytes());
        bytes[4] = self.key;
        Ok(bytes)
    }

    pub fn decode_note_off(bytes: &[u8]) -> Result<(u32, u8), ProtocolError> {
        if bytes.len() != Self::NOTE_OFF_BYTES {
            return Err(ProtocolError::LengthMismatch {
                declared: Self::NOTE_OFF_BYTES,
                actual: bytes.len(),
            });
        }
        let offset = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let key = bytes[4];
        if key > 127 {
            return Err(ProtocolError::ReservedBits);
        }
        Ok((offset, key))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub opcode: Opcode,
    pub flags: u16,
    pub request_id: u64,
    pub sequence: u64,
    pub payload_len: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProtocolError {
    Truncated,
    BadMagic,
    ReservedBits,
    UnsupportedVersion(u16),
    UnknownOpcode(u16),
    PayloadTooLarge { actual: usize, limit: usize },
    LengthMismatch { declared: usize, actual: usize },
    InvalidAudioFrames(usize),
    InvalidAudioChannels(usize),
    SequenceMismatch { expected: u64, actual: u64 },
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ProtocolError {}

impl Header {
    pub fn encode(self) -> [u8; HEADER_BYTES] {
        let mut out = [0; HEADER_BYTES];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..6].copy_from_slice(&VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&(self.opcode as u16).to_le_bytes());
        out[8..10].copy_from_slice(&self.flags.to_le_bytes());
        out[12..20].copy_from_slice(&self.request_id.to_le_bytes());
        out[20..28].copy_from_slice(&self.sequence.to_le_bytes());
        out[28..32].copy_from_slice(&self.payload_len.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < HEADER_BYTES {
            return Err(ProtocolError::Truncated);
        }
        if bytes[0..4] != MAGIC {
            return Err(ProtocolError::BadMagic);
        }
        let version = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
        if version != VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        if bytes[10] != 0 || bytes[11] != 0 {
            return Err(ProtocolError::ReservedBits);
        }
        let opcode = Opcode::try_from(u16::from_le_bytes(bytes[6..8].try_into().unwrap()))?;
        Ok(Self {
            opcode,
            flags: u16::from_le_bytes(bytes[8..10].try_into().unwrap()),
            request_id: u64::from_le_bytes(bytes[12..20].try_into().unwrap()),
            sequence: u64::from_le_bytes(bytes[20..28].try_into().unwrap()),
            payload_len: u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlFrame {
    pub header: Header,
    pub payload: Vec<u8>,
}

impl ControlFrame {
    pub fn new(
        opcode: Opcode,
        request_id: u64,
        sequence: u64,
        payload: Vec<u8>,
    ) -> Result<Self, ProtocolError> {
        if payload.len() > MAX_CONTROL_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                actual: payload.len(),
                limit: MAX_CONTROL_BYTES,
            });
        }
        Ok(Self {
            header: Header {
                opcode,
                flags: 0,
                request_id,
                sequence,
                payload_len: payload.len() as u32,
            },
            payload,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.payload.len() > MAX_CONTROL_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                actual: self.payload.len(),
                limit: MAX_CONTROL_BYTES,
            });
        }
        if self.header.payload_len as usize != self.payload.len() {
            return Err(ProtocolError::LengthMismatch {
                declared: self.header.payload_len as usize,
                actual: self.payload.len(),
            });
        }
        let mut out = Vec::with_capacity(HEADER_BYTES + self.payload.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let header = Header::decode(bytes)?;
        let len = header.payload_len as usize;
        if len > MAX_CONTROL_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                actual: len,
                limit: MAX_CONTROL_BYTES,
            });
        }
        let actual = bytes.len().saturating_sub(HEADER_BYTES);
        if actual != len {
            return Err(ProtocolError::LengthMismatch {
                declared: len,
                actual,
            });
        }
        Ok(Self {
            header,
            payload: bytes[HEADER_BYTES..].to_vec(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioHeader {
    pub sequence: u64,
    pub frames: u16,
    pub channels: u8,
}

impl AudioHeader {
    pub fn validate(self) -> Result<usize, ProtocolError> {
        let frames = usize::from(self.frames);
        let channels = usize::from(self.channels);
        if frames == 0 || frames > MAX_AUDIO_FRAMES {
            return Err(ProtocolError::InvalidAudioFrames(frames));
        }
        if channels != AUDIO_CHANNELS {
            return Err(ProtocolError::InvalidAudioChannels(channels));
        }
        Ok(frames * channels)
    }
}

pub fn encode_audio(header: AudioHeader, samples: &[f32]) -> Result<Vec<u8>, ProtocolError> {
    let count = header.validate()?;
    if samples.len() != count {
        return Err(ProtocolError::LengthMismatch {
            declared: count,
            actual: samples.len(),
        });
    }
    let mut out = Vec::with_capacity(AUDIO_HEADER_BYTES + std::mem::size_of_val(samples));
    out.extend_from_slice(&AUDIO_MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&header.frames.to_le_bytes());
    out.push(header.channels);
    out.extend_from_slice(&[0; 3]);
    out.extend_from_slice(&header.sequence.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&(if sample.is_finite() { *sample } else { 0.0 }).to_le_bytes());
    }
    debug_assert!(out.len() <= MAX_AUDIO_PACKET_BYTES);
    Ok(out)
}

pub fn decode_audio(
    bytes: &[u8],
    expected_sequence: u64,
) -> Result<(AudioHeader, Vec<f32>), ProtocolError> {
    if bytes.len() < AUDIO_HEADER_BYTES {
        return Err(ProtocolError::Truncated);
    }
    if bytes[0..4] != AUDIO_MAGIC {
        return Err(ProtocolError::BadMagic);
    }
    let version = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
    if version != VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    if bytes[9..12] != [0; 3] {
        return Err(ProtocolError::ReservedBits);
    }
    let header = AudioHeader {
        frames: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
        channels: bytes[8],
        sequence: u64::from_le_bytes(bytes[12..20].try_into().unwrap()),
    };
    if header.sequence != expected_sequence {
        return Err(ProtocolError::SequenceMismatch {
            expected: expected_sequence,
            actual: header.sequence,
        });
    }
    let count = header.validate()?;
    let expected = AUDIO_HEADER_BYTES + count * size_of::<f32>();
    if bytes.len() != expected {
        return Err(ProtocolError::LengthMismatch {
            declared: expected,
            actual: bytes.len(),
        });
    }
    let samples = bytes[AUDIO_HEADER_BYTES..]
        .chunks_exact(size_of::<f32>())
        .map(|chunk| {
            let sample = f32::from_le_bytes(chunk.try_into().unwrap());
            if sample.is_finite() { sample } else { 0.0 }
        })
        .collect();
    Ok((header, samples))
}

/// Three-slot, fixed-capacity SPSC audio transport suitable for mapping the same shared-memory region in both
/// processes. Create one ring in each direction. The producer never waits: a full ring returns `RingFull`.
///
/// The slot state is the ownership barrier: FREE -> WRITING -> READY -> READING -> FREE. Audio samples are
/// touched only by the process that owns the slot. Atomics use Acquire/Release ordering across the shared mapping.
pub const AUDIO_RING_SLOTS: usize = 3;
pub const AUDIO_RING_MAGIC: [u8; 4] = *b"HAR1";
pub const AUDIO_RING_VERSION: u32 = 1;
pub const MAX_AUDIO_SAMPLES: usize = MAX_AUDIO_FRAMES * AUDIO_CHANNELS;

const SLOT_FREE: u32 = 0;
const SLOT_WRITING: u32 = 1;
const SLOT_READY: u32 = 2;
const SLOT_READING: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingError {
    RingFull,
    InvalidBlock(ProtocolErrorTag),
    OutputTooSmall { required: usize, actual: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolErrorTag {
    Frames,
    Channels,
    SampleCount,
}

#[repr(C, align(64))]
pub struct AudioSlot {
    state: std::sync::atomic::AtomicU32,
    frames: std::sync::atomic::AtomicU32,
    sample_count: std::sync::atomic::AtomicU32,
    _reserved: std::sync::atomic::AtomicU32,
    sequence: std::sync::atomic::AtomicU64,
    samples: std::cell::UnsafeCell<[f32; MAX_AUDIO_SAMPLES]>,
}

// SAFETY: a slot's sample array is accessed only after its atomic state has been exclusively claimed by
// the producer (WRITING) or consumer (READING). State publication uses Release/Acquire ordering.
unsafe impl Sync for AudioSlot {}

impl AudioSlot {
    const fn new() -> Self {
        Self {
            state: std::sync::atomic::AtomicU32::new(SLOT_FREE),
            frames: std::sync::atomic::AtomicU32::new(0),
            sample_count: std::sync::atomic::AtomicU32::new(0),
            _reserved: std::sync::atomic::AtomicU32::new(0),
            sequence: std::sync::atomic::AtomicU64::new(0),
            samples: std::cell::UnsafeCell::new([0.0; MAX_AUDIO_SAMPLES]),
        }
    }
}

/// Fixed-layout shared-memory region. Its layout is part of the Android worker ABI v1; do not reorder fields.
/// Both processes map the same region read/write. It contains no pointers, heap references or variable-sized data.
#[repr(C, align(64))]
pub struct SharedAudioRing {
    magic: [u8; 4],
    version: u32,
    slots: [AudioSlot; AUDIO_RING_SLOTS],
}

impl SharedAudioRing {
    pub const fn new() -> Self {
        Self {
            magic: AUDIO_RING_MAGIC,
            version: AUDIO_RING_VERSION,
            slots: [AudioSlot::new(), AudioSlot::new(), AudioSlot::new()],
        }
    }

    pub fn is_valid(&self) -> bool {
        self.magic == AUDIO_RING_MAGIC && self.version == AUDIO_RING_VERSION
    }

    /// Push one interleaved stereo block without blocking or allocating.
    pub fn push(&self, header: AudioHeader, samples: &[f32]) -> Result<(), RingError> {
        let count = header.validate().map_err(|error| match error {
            ProtocolError::InvalidAudioFrames(_) => {
                RingError::InvalidBlock(ProtocolErrorTag::Frames)
            }
            ProtocolError::InvalidAudioChannels(_) => {
                RingError::InvalidBlock(ProtocolErrorTag::Channels)
            }
            _ => RingError::InvalidBlock(ProtocolErrorTag::SampleCount),
        })?;
        if samples.len() != count {
            return Err(RingError::InvalidBlock(ProtocolErrorTag::SampleCount));
        }
        for slot in &self.slots {
            if slot
                .state
                .compare_exchange(
                    SLOT_FREE,
                    SLOT_WRITING,
                    std::sync::atomic::Ordering::Acquire,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
            {
                // SAFETY: this producer owns the slot while its state is SLOT_WRITING.
                unsafe {
                    let destination = &mut *slot.samples.get();
                    for (out, input) in destination[..count].iter_mut().zip(samples) {
                        *out = if input.is_finite() { *input } else { 0.0 };
                    }
                }
                slot.frames.store(
                    u32::from(header.frames),
                    std::sync::atomic::Ordering::Relaxed,
                );
                slot.sample_count
                    .store(count as u32, std::sync::atomic::Ordering::Relaxed);
                slot.sequence
                    .store(header.sequence, std::sync::atomic::Ordering::Relaxed);
                slot.state
                    .store(SLOT_READY, std::sync::atomic::Ordering::Release);
                return Ok(());
            }
        }
        Err(RingError::RingFull)
    }

    /// Pop exactly `expected_sequence` into caller-owned storage. Returns None when that block is not ready.
    /// Stale blocks are discarded; a future block is left queued so a late expected block can still arrive.
    pub fn pop(
        &self,
        expected_sequence: u64,
        output: &mut [f32],
    ) -> Result<Option<AudioHeader>, RingError> {
        for slot in &self.slots {
            if slot.state.load(std::sync::atomic::Ordering::Acquire) != SLOT_READY {
                continue;
            }
            let sequence = slot.sequence.load(std::sync::atomic::Ordering::Relaxed);
            if sequence > expected_sequence {
                continue;
            }
            if slot
                .state
                .compare_exchange(
                    SLOT_READY,
                    SLOT_READING,
                    std::sync::atomic::Ordering::Acquire,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_err()
            {
                continue;
            }
            if sequence < expected_sequence {
                slot.state
                    .store(SLOT_FREE, std::sync::atomic::Ordering::Release);
                continue;
            }
            let frames = slot.frames.load(std::sync::atomic::Ordering::Relaxed) as usize;
            let count = slot.sample_count.load(std::sync::atomic::Ordering::Relaxed) as usize;
            if frames == 0 || frames > MAX_AUDIO_FRAMES || count != frames * AUDIO_CHANNELS {
                slot.state
                    .store(SLOT_FREE, std::sync::atomic::Ordering::Release);
                return Err(RingError::InvalidBlock(ProtocolErrorTag::SampleCount));
            }
            if output.len() < count {
                slot.state
                    .store(SLOT_READY, std::sync::atomic::Ordering::Release);
                return Err(RingError::OutputTooSmall {
                    required: count,
                    actual: output.len(),
                });
            }
            // SAFETY: this consumer owns the slot while its state is SLOT_READING.
            unsafe {
                output[..count].copy_from_slice(&(&*slot.samples.get())[..count]);
            }
            slot.state
                .store(SLOT_FREE, std::sync::atomic::Ordering::Release);
            return Ok(Some(AudioHeader {
                sequence,
                frames: frames as u16,
                channels: AUDIO_CHANNELS as u8,
            }));
        }
        Ok(None)
    }
}

/// Required mapping length for one shared audio ring, including alignment padding.
pub const fn shared_audio_ring_bytes() -> usize {
    size_of::<SharedAudioRing>()
}

impl Default for SharedAudioRing {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_control_payloads_are_fixed_width_and_validated() {
        let parameter = ParameterCommand {
            id: 0x1234,
            value: 0.625,
        };
        assert_eq!(
            ParameterCommand::decode(&parameter.encode().unwrap()).unwrap(),
            parameter
        );
        assert!(ParameterCommand::decode(&[0; 11]).is_err());

        let note = NoteCommand {
            offset: 64,
            key: 60,
            velocity: 0.75,
        };
        assert_eq!(
            NoteCommand::decode_note_on(&note.encode_note_on().unwrap()).unwrap(),
            note
        );
        let off = note.encode_note_off().unwrap();
        assert_eq!(NoteCommand::decode_note_off(&off).unwrap(), (64, 60));
        assert!(NoteCommand::decode_note_off(&[0; 4]).is_err());
        assert!(NoteCommand { key: 128, ..note }.encode_note_on().is_err());
        assert!(
            ParameterCommand {
                value: f64::NAN,
                ..parameter
            }
            .encode()
            .is_err()
        );
    }

    #[test]
    fn worker_metadata_round_trips_through_the_bounded_control_encoding() {
        let metadata = WorkerPluginInfo {
            name: "Example Instrument".into(),
            vendor: "Example Vendor".into(),
            version: "1.0".into(),
            kind: 1,
            latency: 32,
            sidechain: false,
            params: vec![WorkerParameterInfo {
                id: 7,
                name: "Gain".into(),
                unit: "dB".into(),
                group: "Output".into(),
                min: -60.0,
                max: 12.0,
                default: 0.5,
                value: 0.75,
                steps: 0,
                automatable: true,
                read_only: false,
                hidden: false,
                bypass: false,
                enumerated: false,
            }],
        };
        let payload = serde_json::to_vec(&metadata).unwrap();
        assert!(payload.len() <= MAX_CONTROL_BYTES);
        assert_eq!(
            serde_json::from_slice::<WorkerPluginInfo>(&payload).unwrap(),
            metadata
        );
    }

    #[test]
    fn control_frame_round_trips_and_is_bounded() {
        let frame = ControlFrame::new(Opcode::Load, 42, 7, b"clap:test".to_vec()).unwrap();
        assert_eq!(
            ControlFrame::decode(&frame.encode().unwrap()).unwrap(),
            frame
        );
        assert!(matches!(
            ControlFrame::new(Opcode::Load, 1, 1, vec![0; MAX_CONTROL_BYTES + 1]),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_bad_header_and_declared_lengths() {
        let mut frame = ControlFrame::new(Opcode::Hello, 1, 0, vec![])
            .unwrap()
            .encode()
            .unwrap();
        frame[0] = b'X';
        assert_eq!(ControlFrame::decode(&frame), Err(ProtocolError::BadMagic));
        let mut frame = ControlFrame::new(Opcode::Hello, 1, 0, vec![])
            .unwrap()
            .encode()
            .unwrap();
        frame[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            ControlFrame::decode(&frame),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn audio_round_trip_checks_sequence_and_dimensions() {
        let header = AudioHeader {
            sequence: 9,
            frames: 2,
            channels: 2,
        };
        let bytes = encode_audio(header, &[0.25, -0.25, f32::NAN, f32::INFINITY]).unwrap();
        let (decoded, samples) = decode_audio(&bytes, 9).unwrap();
        assert_eq!(decoded, header);
        assert_eq!(samples, vec![0.25, -0.25, 0.0, 0.0]);
        assert!(matches!(
            decode_audio(&bytes, 10),
            Err(ProtocolError::SequenceMismatch { .. })
        ));
    }

    #[test]
    fn shared_audio_ring_is_bounded_and_nonblocking() {
        let ring = SharedAudioRing::new();
        assert!(ring.is_valid());
        let header = AudioHeader {
            sequence: 1,
            frames: 2,
            channels: 2,
        };
        ring.push(header, &[0.1, 0.2, 0.3, 0.4]).unwrap();
        let mut output = [0.0; 4];
        assert_eq!(ring.pop(1, &mut output).unwrap(), Some(header));
        assert_eq!(output, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(ring.pop(2, &mut output).unwrap(), None);
        assert_eq!(ring.push(header, &[0.0; 4]), Ok(()));
        assert_eq!(ring.push(header, &[0.0; 4]), Ok(()));
        assert_eq!(ring.push(header, &[0.0; 4]), Ok(()));
        assert_eq!(ring.push(header, &[0.0; 4]), Err(RingError::RingFull));
    }

    #[test]
    fn audio_rejects_oversized_or_wrong_channel_blocks() {
        assert!(matches!(
            (AudioHeader {
                sequence: 0,
                frames: (MAX_AUDIO_FRAMES + 1) as u16,
                channels: 2
            })
            .validate(),
            Err(ProtocolError::InvalidAudioFrames(_))
        ));
        assert!(matches!(
            (AudioHeader {
                sequence: 0,
                frames: 32,
                channels: 1
            })
            .validate(),
            Err(ProtocolError::InvalidAudioChannels(_))
        ));
    }
}
