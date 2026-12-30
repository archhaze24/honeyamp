//! Decoder-side tempo and pitch adjustment for interleaved stereo.
//!
//! First resample by the pitch ratio. Linked playback needs just that step. For independent
//! controls, overlap and add matching pieces of the result to correct the duration. Both stages
//! keep their place across track boundaries, including when a checkpoint is restored.

mod pitch;
mod wsola;

#[cfg(test)]
mod tests;

use crate::PlaybackSpeed;
use pitch::Pitch;
use wsola::Wsola;

type Frame = [f32; 2];

/// Limit scratch space even when a decoder hands us a very large packet.
const BLOCK: usize = 1024;

#[derive(Clone, Default)]
struct History {
    frames: Vec<Frame>,
    first: u64,
}

impl History {
    fn end(&self) -> u64 {
        self.first + self.frames.len() as u64
    }

    fn discard_before(&mut self, frame: u64) {
        // Amortize the move when a stream delivers a few frames at a time.
        let count = frame.saturating_sub(self.first);
        if count >= BLOCK as u64 {
            self.frames.drain(..count as usize);
            self.first = frame;
        }
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.first = 0;
    }
}

/// Cloning a session captures the input still needed by both stages and their exact phase.
#[derive(Clone)]
pub(crate) struct Stretch {
    speed: PlaybackSpeed,
    frames_in: u64,
    left: Option<f32>,
    pitch: Option<Pitch>,
    tempo: Option<Wsola>,
    scratch: Vec<f32>,
}

impl Stretch {
    pub(crate) fn new(sample_rate: u32, speed: PlaybackSpeed) -> Self {
        debug_assert!(speed.validate().is_ok());
        let tempo = speed.tempo_factor();
        let linked = speed == PlaybackSpeed::linked(speed.tempo);
        let pitch = if linked { tempo } else { (f64::from(speed.pitch_semitones) / 12.0).exp2() };
        Self {
            speed,
            frames_in: 0,
            left: None,
            pitch: (pitch != 1.0).then(|| Pitch::new(pitch)),
            tempo: (tempo != pitch).then(|| Wsola::new(sample_rate, tempo, pitch)),
            scratch: Vec::new(),
        }
    }

    /// Total input frames in the session, including frames still in the lookahead.
    pub(crate) fn frames_in(&self) -> u64 {
        self.frames_in
    }

    /// Append the audio that can be emitted without knowing the end of the session.
    /// Report the pitched frames and their offset before tempo correction
    /// moves any of them to align overlapping grains.
    pub(crate) fn process(&mut self, mut input: &[f32], out: &mut Vec<f32>, mut remember: impl FnMut(u64, &[f32])) {
        if let Some((&right, rest)) = input.split_first()
            && let Some(left) = self.left.take()
        {
            self.feed(&[[left, right]], false, out, &mut remember);
            input = rest;
        }
        let (frames, rest) = input.as_chunks::<2>();
        for block in frames.chunks(BLOCK) {
            self.feed(block, false, out, &mut remember);
        }
        if let Some(&left) = rest.first() {
            self.left = Some(left);
        }
    }

    /// Append the exact remaining duration and start a fresh session at the same speed.
    pub(crate) fn finish(&mut self, out: &mut Vec<f32>, mut remember: impl FnMut(u64, &[f32])) {
        self.feed(&[], true, out, &mut remember);
        self.frames_in = 0;
        self.left = None;
    }

    fn feed(&mut self, input: &[Frame], finish: bool, out: &mut Vec<f32>, remember: &mut impl FnMut(u64, &[f32])) {
        self.frames_in += input.len() as u64;
        let target = self.speed.output_frames(self.frames_in);
        match (&mut self.pitch, &mut self.tempo) {
            (None, None) => out.extend_from_slice(input.as_flattened()),
            (Some(pitch), None) => pitch.process(input, target, finish, out),
            (None, Some(tempo)) => {
                remember(tempo.input_end(), input.as_flattened());
                tempo.process(input, target, finish, out);
            }
            (Some(pitch), Some(tempo)) => {
                let intermediate = (self.frames_in as f64 / pitch.ratio).ceil() as u64;
                pitch.process(input, intermediate, finish, &mut self.scratch);
                remember(tempo.input_end(), &self.scratch);
                tempo.process(self.scratch.as_chunks::<2>().0, target, finish, out);
                self.scratch.clear();
            }
        }
    }
}
