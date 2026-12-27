//! Distinguish FLAC masters when names alone would join different recordings.
//! A MusicBrainz track ID still wins. Different codecs can share the named key.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ids::TrackKey;
use crate::model::{Album, Library, Track};

pub(crate) fn keyed_by_ids(albums: &[Album], track: &Track) -> bool {
    track.release_track_mbid.is_some()
        || (track.recording_mbid.is_some() && albums.get(track.album.index()).is_some_and(|album| album.mbid.is_some()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Samples {
    signature: [u8; 16],
    rate: u32,
    bits: Option<u8>,
    channels: u8,
    duration_ms: u32,
}

pub(crate) fn samples(track: &Track) -> Option<Samples> {
    Some(Samples {
        signature: track.flac_signature.filter(|signature| *signature != [0; 16])?,
        rate: track.audio.sample_rate,
        bits: track.audio.bit_depth,
        channels: track.audio.channels,
        duration_ms: track.duration_ms,
    })
}

/// The first master to own each disputed name. Keep only conflicts so a
/// library with no alternate masters needs no extra profile data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackVersions(Vec<(TrackKey, Samples)>);

impl TrackVersions {
    /// A snapshot can outlive an interrupted profile write or be rebuilt
    /// while the profile is locked. Prefer the profile for any disagreements.
    /// Returns true if the profile gained new entries.
    pub fn include_cached(&mut self, cached: &Self) -> bool {
        if self == cached {
            return false;
        }
        let before = self.0.len();
        let mut known: HashSet<_> = self.0.iter().map(|(key, _)| *key).collect();
        self.0.extend(cached.0.iter().copied().filter(|(key, _)| known.insert(*key)));
        before != self.0.len()
    }

    /// The original keeps its key even when a rename changes folder order.
    /// Returning true means the profile should remember a new conflict.
    pub(crate) fn assign(&mut self, previous: &Library, current: &mut Library) -> bool {
        let mut first: HashMap<_, _> = self.0.iter().copied().collect();
        let mut known: HashSet<_> = first.keys().copied().collect();
        let before = self.0.len();
        for track in &previous.tracks {
            if let Some(audio) = samples(track)
                && !keyed_by_ids(&previous.albums, track)
            {
                first.entry(track.key).or_insert(audio);
            }
        }
        for track in &mut current.tracks {
            let Some(audio) = samples(track) else { continue };
            if keyed_by_ids(&current.albums, track) {
                continue;
            }
            let original = *first.entry(track.key).or_insert(audio);
            if audio != original {
                if known.insert(track.key) {
                    self.0.push((track.key, original));
                }
                track.key =
                    track.key.for_master(audio.signature, audio.rate, audio.bits, audio.channels, audio.duration_ms);
            }
        }
        before != self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::tests::{build, record};
    use crate::ids::Mbid;
    use crate::model::Codec;

    fn copies(spec: &[(&str, u8)]) -> Library {
        build(
            spec.iter()
                .map(|&(dir, signature)| {
                    record(dir, "Lullaby.flac", |tags| {
                        tags.album = Some("Night".into());
                        tags.artist = Some("Juniper".into());
                        tags.audio.codec = Codec::Flac;
                        tags.flac_signature = Some([signature; 16]);
                    })
                })
                .collect(),
        )
    }

    #[test]
    fn conflicting_masters_keep_their_keys_when_the_folder_order_changes() {
        let mut versions = TrackVersions::default();
        let original = copies(&[("B", 1)]);
        let mut both = copies(&[("A", 2), ("B", 1)]);
        assert!(versions.assign(&original, &mut both));
        let primary = original.tracks[0].key;
        let alternate = both.tracks[0].key;
        assert_ne!(alternate, primary);
        assert_eq!(both.tracks[1].key, primary);
        let mut reordered = copies(&[("B", 1), ("C", 2), ("D", 2)]);
        assert!(!versions.assign(&both, &mut reordered));
        assert_eq!(reordered.tracks.iter().map(|t| t.key).collect::<Vec<_>>(), [primary, alternate, alternate]);

        let mut rebuilt = copies(&[("A", 2)]);
        assert!(!versions.assign(&Library::default(), &mut rebuilt));
        assert_eq!(rebuilt.tracks[0].key, alternate);
        let mut returned = copies(&[("B", 1)]);
        assert!(!versions.assign(&rebuilt, &mut returned));
        assert_eq!(returned.tracks[0].key, primary);
    }

    #[test]
    fn a_cached_decision_can_fill_a_gap_but_cannot_replace_the_original() {
        let mut profile = TrackVersions::default();
        let mut cached = TrackVersions::default();
        let mut first = copies(&[("A", 1), ("B", 2)]);
        let mut second = copies(&[("A", 2), ("B", 1)]);
        assert!(profile.assign(&Library::default(), &mut first));
        assert!(cached.assign(&Library::default(), &mut second));
        let mut recovered = TrackVersions::default();
        assert!(recovered.include_cached(&cached));
        assert_eq!(recovered, cached);
        assert!(!profile.include_cached(&cached));
        let mut rebuilt = copies(&[("A", 2), ("B", 1)]);
        assert!(!profile.assign(&Library::default(), &mut rebuilt));
        assert_eq!(first.tracks[0].key, rebuilt.tracks[1].key);
    }

    #[test]
    fn matching_copies_unknown_audio_and_explicit_ids_need_no_exceptions() {
        let mut versions = TrackVersions::default();
        let mut known = copies(&[("A", 1), ("B", 1), ("C", 0), ("D", 2)]);
        known.tracks[3].flac_signature = None;
        known.tracks[3].audio.codec = Codec::Opus;
        assert!(!versions.assign(&Library::default(), &mut known));
        assert!(known.tracks.iter().all(|t| t.key == known.tracks[0].key));
        let mut releases = copies(&[("A", 1), ("B", 2)]);
        let id = Mbid([1; 16]);
        for track in &mut releases.tracks {
            track.release_track_mbid = Some(id);
            track.key = TrackKey::from_mbid(id);
        }
        assert!(!versions.assign(&known, &mut releases));
        assert_eq!(releases.tracks[0].key, releases.tracks[1].key);
    }
}
