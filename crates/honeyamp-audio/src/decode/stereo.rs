//! Mapping of any supported channel layout to stereo.
//!
//! The engine's stream is always stereo. Mono is copied to both channels and stereo passes
//! through, both bit-exact. Layouts with more channels are mixed down with the coefficients of
//! ITU-R BS.775: centre and surround channels at -3 dB, the low-frequency channel dropped, and
//! the sum scaled so that a full-scale signal on every channel cannot clip.
//!
//! The order of the channels depends on the codec. FLAC (and WAVE) put the front channels
//! first and the centre third; Ogg codecs follow the Vorbis order (RFC 7845, section 5.1.1.2),
//! which puts the centre between the front channels and the low-frequency channel last:
//!
//! | Channels | FLAC, WAVE | Vorbis, Opus |
//! |---|---|---|
//! | 3 | L R C | L C R |
//! | 4 | FL FR BL BR | FL FR BL BR |
//! | 5 | FL FR FC BL BR | FL FC FR BL BR |
//! | 6 | FL FR FC LFE BL BR | FL FC FR BL BR LFE |
//! | 7 | FL FR FC LFE BC SL SR | FL FC FR SL SR BC LFE |
//! | 8 | FL FR FC LFE BL BR SL SR | FL FC FR SL SR BL BR LFE |
//!
//! MP3 has at most two channels. The Opus decoder used here accepts only one or two channels,
//! so files with more are refused when they are opened.

use crate::decode::Codec;
use crate::error::DecodeError;

/// -3 dB.
const HALF_POWER: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// How much of an input channel goes to the left and to the right output.
type Weight = [f32; 2];

const LEFT: Weight = [1.0, 0.0];
const RIGHT: Weight = [0.0, 1.0];
const CENTRE: Weight = [HALF_POWER, HALF_POWER];
const SURROUND_LEFT: Weight = [HALF_POWER, 0.0];
const SURROUND_RIGHT: Weight = [0.0, HALF_POWER];
const BACK_CENTRE: Weight = [0.5, 0.5];
const DROPPED: Weight = [0.0, 0.0];

/// Converts interleaved audio of a fixed channel count to interleaved stereo.
#[derive(Clone, Debug)]
pub struct StereoMapper {
    channels: usize,
    /// Empty for mono and stereo, which need no arithmetic.
    weights: Vec<Weight>,
}

impl StereoMapper {
    /// A mapper for `channels` input channels in the FLAC and WAVE order, or an error when the
    /// count has no defined layout.
    pub fn new(channels: usize) -> Result<Self, DecodeError> {
        let layout: &[Weight] = match channels {
            1 | 2 => &[],
            3 => &[LEFT, RIGHT, CENTRE],
            4 => &[LEFT, RIGHT, SURROUND_LEFT, SURROUND_RIGHT],
            5 => &[LEFT, RIGHT, CENTRE, SURROUND_LEFT, SURROUND_RIGHT],
            6 => &[LEFT, RIGHT, CENTRE, DROPPED, SURROUND_LEFT, SURROUND_RIGHT],
            7 => &[LEFT, RIGHT, CENTRE, DROPPED, BACK_CENTRE, SURROUND_LEFT, SURROUND_RIGHT],
            8 => &[LEFT, RIGHT, CENTRE, DROPPED, SURROUND_LEFT, SURROUND_RIGHT, SURROUND_LEFT, SURROUND_RIGHT],
            other => return Err(DecodeError::UnsupportedChannels(other)),
        };
        Ok(Self::with_layout(channels, layout))
    }

    /// A mapper for `channels` input channels in the order that `codec` uses.
    pub fn for_codec(codec: Codec, channels: usize) -> Result<Self, DecodeError> {
        match codec {
            Codec::Opus => Self::vorbis(channels),
            _ => Self::new(channels),
        }
    }

    /// A mapper for WAVE channel-mask order. WavPack uses this order for its decoded samples.
    pub(super) fn from_wave_mask(channels: usize, mask: u32) -> Result<Self, DecodeError> {
        if channels <= 2 {
            return Self::new(channels);
        }
        if channels > 8 || mask.count_ones() as usize != channels {
            return Err(DecodeError::UnsupportedChannels(channels));
        }
        const POSITIONS: &[Weight] = &[
            LEFT,
            RIGHT,
            CENTRE,
            DROPPED,
            SURROUND_LEFT,
            SURROUND_RIGHT,
            LEFT,
            RIGHT,
            BACK_CENTRE,
            SURROUND_LEFT,
            SURROUND_RIGHT,
        ];
        if mask >> POSITIONS.len() != 0 {
            return Err(DecodeError::Unsupported(format!("WavPack channel mask {mask:#x}")));
        }
        let layout: Vec<_> = POSITIONS
            .iter()
            .enumerate()
            .filter_map(|(bit, &weight)| (mask & (1 << bit) != 0).then_some(weight))
            .collect();
        Ok(Self::with_layout(channels, &layout))
    }

    /// A mapper for `channels` input channels in the Vorbis order.
    fn vorbis(channels: usize) -> Result<Self, DecodeError> {
        let layout: &[Weight] = match channels {
            1 | 2 => &[],
            3 => &[LEFT, CENTRE, RIGHT],
            4 => &[LEFT, RIGHT, SURROUND_LEFT, SURROUND_RIGHT],
            5 => &[LEFT, CENTRE, RIGHT, SURROUND_LEFT, SURROUND_RIGHT],
            6 => &[LEFT, CENTRE, RIGHT, SURROUND_LEFT, SURROUND_RIGHT, DROPPED],
            7 => &[LEFT, CENTRE, RIGHT, SURROUND_LEFT, SURROUND_RIGHT, BACK_CENTRE, DROPPED],
            8 => &[LEFT, CENTRE, RIGHT, SURROUND_LEFT, SURROUND_RIGHT, SURROUND_LEFT, SURROUND_RIGHT, DROPPED],
            other => return Err(DecodeError::UnsupportedChannels(other)),
        };
        Ok(Self::with_layout(channels, layout))
    }

    fn with_layout(channels: usize, layout: &[Weight]) -> Self {
        // Scale both outputs by the same factor: the larger of the two coefficient sums.
        let sum = |side: usize| layout.iter().map(|w| w[side]).sum::<f32>();
        let scale = sum(0).max(sum(1)).max(1.0);
        let weights = layout.iter().map(|w| [w[0] / scale, w[1] / scale]).collect();
        Self { channels, weights }
    }

    /// The number of input channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// True when the input already is stereo and can be used as it is.
    pub fn is_passthrough(&self) -> bool {
        self.channels == 2
    }

    /// Replace the contents of `out` with the stereo version of `input`.
    pub fn map(&self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        match self.channels {
            1 => out.extend(input.iter().flat_map(|&s| [s, s])),
            2 => out.extend_from_slice(input),
            _ => out.extend(input.chunks_exact(self.channels).flat_map(|frame| {
                let mut left = 0.0;
                let mut right = 0.0;
                for (sample, weight) in frame.iter().zip(&self.weights) {
                    left += sample * weight[0];
                    right += sample * weight[1];
                }
                [left, right]
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_and_stereo_are_exact() {
        let mono = StereoMapper::new(1).unwrap();
        let mut out = Vec::new();
        mono.map(&[0.25, -0.5], &mut out);
        assert_eq!(out, [0.25, 0.25, -0.5, -0.5]);

        let stereo = StereoMapper::new(2).unwrap();
        assert!(stereo.is_passthrough());
        stereo.map(&[0.1, 0.2, 0.3, 0.4], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn surround_keeps_sides_apart_and_cannot_clip() {
        let mapper = StereoMapper::new(6).unwrap();
        let mut out = Vec::new();
        // Full scale on every channel.
        mapper.map(&[1.0; 6], &mut out);
        assert!((out[0] - 1.0).abs() < 1e-6 && (out[1] - 1.0).abs() < 1e-6);
        // Front left only reaches the left output.
        mapper.map(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], &mut out);
        assert!(out[0] > 0.4 && out[1] == 0.0);
        // The centre reaches both sides equally, 3 dB below a front channel.
        mapper.map(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], &mut out);
        assert_eq!(out[0], out[1]);
        mapper.map(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], &mut out);
        let front = out[0];
        mapper.map(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], &mut out);
        assert!((out[0] / front - HALF_POWER).abs() < 1e-6);
        // The low-frequency channel is dropped.
        mapper.map(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], &mut out);
        assert_eq!(out, [0.0, 0.0]);
    }

    #[test]
    fn every_layout_up_to_eight_channels_is_defined() {
        for channels in 1..=8 {
            let mapper = StereoMapper::new(channels).unwrap();
            let mut out = Vec::new();
            mapper.map(&vec![1.0; channels * 3], &mut out);
            assert_eq!(out.len(), 6, "{channels} channels");
            assert!(out.iter().all(|s| *s <= 1.0 + 1e-6), "{channels} channels clip");
        }
        assert_eq!(StereoMapper::new(0).unwrap_err(), DecodeError::UnsupportedChannels(0));
        assert_eq!(StereoMapper::new(9).unwrap_err(), DecodeError::UnsupportedChannels(9));
    }

    /// The left and right output of a frame with full scale on channel `index` only.
    fn one_channel(mapper: &StereoMapper, index: usize) -> [f32; 2] {
        let mut frame = vec![0.0; mapper.channels()];
        frame[index] = 1.0;
        let mut out = Vec::new();
        mapper.map(&frame, &mut out);
        [out[0], out[1]]
    }

    #[test]
    fn ogg_codecs_use_the_vorbis_order() {
        for channels in 3..=8 {
            let flac = StereoMapper::for_codec(Codec::Flac, channels).unwrap();
            let opus = StereoMapper::for_codec(Codec::Opus, channels).unwrap();
            // The same layout, only in another order: every Vorbis channel has the FLAC
            // channel of the same name.
            let flac_index = |vorbis: usize| -> usize {
                match (channels, vorbis) {
                    (3 | 5..=8, 1) => 2,
                    (3 | 5..=8, 2) => 1,
                    (6, 3) => 4,
                    (6, 4) => 5,
                    (6, 5) => 3,
                    (7, 3) => 5,
                    (7, 4) => 6,
                    (7, 5) => 4,
                    (7, 6) => 3,
                    (8, 3) => 6,
                    (8, 4) => 7,
                    (8, 5) => 4,
                    (8, 6) => 5,
                    (8, 7) => 3,
                    (_, other) => other,
                }
            };
            for vorbis in 0..channels {
                assert_eq!(
                    one_channel(&opus, vorbis),
                    one_channel(&flac, flac_index(vorbis)),
                    "{channels} channels, Vorbis channel {vorbis}"
                );
            }
        }
        // 5.1 in the Vorbis order: the centre is second and the low-frequency channel last.
        let opus = StereoMapper::for_codec(Codec::Opus, 6).unwrap();
        let centre = one_channel(&opus, 1);
        assert!(centre[0] > 0.0 && centre[0] == centre[1]);
        assert_eq!(one_channel(&opus, 5), [0.0, 0.0]);
        assert_eq!(one_channel(&opus, 2)[0], 0.0);
        assert!(StereoMapper::for_codec(Codec::Mp3, 2).unwrap().is_passthrough());
    }
}
