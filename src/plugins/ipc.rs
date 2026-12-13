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
}

impl TryFrom<u16> for Opcode {
    type Error = ProtocolError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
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
            _ => Err(ProtocolError::UnknownOpcode(value)),
        }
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
    let mut out = Vec::with_capacity(AUDIO_HEADER_BYTES + samples.len() * size_of::<f32>());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_frame_round_trips_and_is_bounded() {
        let frame = ControlFrame::new(Opcode::Load, 42, 7, b"clap:test".to_vec()).unwrap();
        assert_eq!(ControlFrame::decode(&frame.encode().unwrap()).unwrap(), frame);
        assert!(matches!(
            ControlFrame::new(Opcode::Load, 1, 1, vec![0; MAX_CONTROL_BYTES + 1]),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_bad_header_and_declared_lengths() {
        let mut frame = ControlFrame::new(Opcode::Hello, 1, 0, vec![]).unwrap().encode().unwrap();
        frame[0] = b'X';
        assert_eq!(ControlFrame::decode(&frame), Err(ProtocolError::BadMagic));
        let mut frame = ControlFrame::new(Opcode::Hello, 1, 0, vec![]).unwrap().encode().unwrap();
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
