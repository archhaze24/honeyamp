//! The Ogg Opus identification header.

/// The fields of the `OpusHead` identification header that a player needs (RFC 7845, 5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusHead {
    /// Channel count.
    pub channels: u8,
    /// Frames at 48 kHz to drop from the start of the decoded stream.
    pub pre_skip: u16,
    /// Sample rate of the encoder's input. Informational only: decoding is always at 48 kHz.
    pub input_sample_rate: u32,
    /// Q7.8 dB gain that a player must always apply.
    pub output_gain_q8: i16,
}

impl OpusHead {
    /// Parse the header packet. Returns `None` when `buf` is not an `OpusHead` packet.
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < 19 || &buf[..8] != b"OpusHead" {
            return None;
        }
        Some(Self {
            channels: buf[9],
            pre_skip: u16::from_le_bytes([buf[10], buf[11]]),
            input_sample_rate: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            output_gain_q8: i16::from_le_bytes([buf[16], buf[17]]),
        })
    }

    /// The output gain in dB.
    pub fn output_gain_db(&self) -> f64 {
        f64::from(self.output_gain_q8) / 256.0
    }

    /// The output gain as a linear factor. Exactly 1.0 when the header states no gain.
    pub fn output_gain_linear(&self) -> f32 {
        if self.output_gain_q8 == 0 { 1.0 } else { 10f64.powf(self.output_gain_db() / 20.0) as f32 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_identification_header() {
        let mut head = Vec::new();
        head.extend_from_slice(b"OpusHead");
        head.push(1); // version
        head.push(2); // channels
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&44_100u32.to_le_bytes());
        head.extend_from_slice(&(-1664i16).to_le_bytes());
        head.push(0); // mapping family
        let parsed = OpusHead::parse(&head).unwrap();
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.pre_skip, 312);
        assert_eq!(parsed.input_sample_rate, 44_100);
        assert_eq!(parsed.output_gain_q8, -1664);
        assert_eq!(parsed.output_gain_db(), -6.5);
        assert!((f64::from(parsed.output_gain_linear()) - 10f64.powf(-6.5 / 20.0)).abs() < 1e-7);
    }

    #[test]
    fn rejects_other_packets() {
        assert_eq!(OpusHead::parse(b"OpusTags and then some more bytes"), None);
        assert_eq!(OpusHead::parse(b"OpusHead"), None);
        assert_eq!(OpusHead::parse(&[]), None);
    }

    #[test]
    fn zero_gain_is_exactly_unity() {
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 2, 0, 0, 0x80, 0xbb, 0, 0, 0, 0, 0]);
        assert_eq!(OpusHead::parse(&head).unwrap().output_gain_linear(), 1.0);
    }
}
