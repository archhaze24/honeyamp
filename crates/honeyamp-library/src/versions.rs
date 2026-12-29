//! Distinguish FLAC masters when names alone would join different recordings.
//! A MusicBrainz track ID still wins. Different codecs can share the named key.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ids::{AlbumKey, Mbid, TrackKey};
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

impl Samples {
    pub(crate) fn master_key(self, name: TrackKey) -> TrackKey {
        name.for_master(self.signature, self.rate, self.bits, self.channels, self.duration_ms)
    }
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

/// A FLAC referenced by the listener's saved data. Keep only the evidence
/// needed to recognise a recording if both library indexes disappear.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedRecording {
    audio: Samples,
    album: AlbumKey,
    disc: u16,
    number: Option<u16>,
    recording: Option<Mbid>,
}

impl SavedRecording {
    /// Tracks identified by MusicBrainz or without an audio checksum keep
    /// the usual ID and cross-codec matching rules.
    pub fn from_track(library: &Library, track: &Track) -> Option<Self> {
        if keyed_by_ids(&library.albums, track) {
            return None;
        }
        Some(Self {
            audio: samples(track)?,
            album: library.album(track.album)?.key,
            disc: track.disc,
            number: track.number,
            recording: track.recording_mbid,
        })
    }

    /// Without the previous index a title correction must keep the same
    /// album, disc, track number and samples. Never merge two saved tracks.
    pub(crate) fn corrections(saved: &[(TrackKey, Self)], library: &Library) -> Vec<(TrackKey, TrackKey)> {
        if saved.is_empty() {
            return Vec::new();
        }
        let mut old = HashMap::new();
        let mut keys = HashSet::new();
        for &(key, recording) in saved {
            keys.insert(key);
            if recording.number.is_some_and(|number| number > 0) {
                old.entry(recording).and_modify(|candidate| *candidate = None).or_insert(Some(key));
            }
        }
        let mut matches = HashMap::new();
        for track in &library.tracks {
            let Some(recording) = Self::from_track(library, track) else { continue };
            if let Some(&Some(before)) = old.get(&recording) {
                matches.entry(before).and_modify(|candidate| *candidate = None).or_insert(Some(track.key));
            }
        }
        matches
            .into_iter()
            .filter_map(|(before, after)| {
                let after = after?;
                (!keys.contains(&after) && library.track_by_key(before).is_none()).then_some((before, after))
            })
            .collect()
    }
}

/// The first master to own each disputed name. Only conflicts need a
/// permanent reservation.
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
    pub(crate) fn assign(
        &mut self,
        previous: &Library,
        current: &mut Library,
        saved: &[(TrackKey, SavedRecording)],
    ) -> bool {
        // Keep the previous track alongside its samples until we see the
        // same master again. Only missing tracks need a copy of the evidence.
        let mut first: HashMap<_, _> = self.0.iter().map(|&(key, audio)| (key, (audio, None))).collect();
        let mut known: HashSet<_> = first.keys().copied().collect();
        let before = self.0.len();
        for &(key, recording) in saved {
            first.entry(key).or_insert((recording.audio, None));
        }
        current.missing_recordings.clone_from(&previous.missing_recordings);
        for (&key, recording) in &previous.missing_recordings {
            first.entry(key).or_insert((recording.audio, None));
        }
        for track in &previous.tracks {
            if let Some(audio) = samples(track)
                && !keyed_by_ids(&previous.albums, track)
            {
                first.entry(track.key).or_insert((audio, None)).1 = Some(track);
            }
        }
        for track in &mut current.tracks {
            let Some(audio) = samples(track) else { continue };
            if keyed_by_ids(&current.albums, track) {
                continue;
            }
            let (original, missing) = first.entry(track.key).or_insert((audio, None));
            if audio == *original {
                *missing = None;
            } else {
                if known.insert(track.key) {
                    self.0.push((track.key, *original));
                }
                track.key = audio.master_key(track.key);
                if let Some((_, missing)) = first.get_mut(&track.key) {
                    *missing = None;
                }
            }
            current.missing_recordings.remove(&track.key);
        }
        for (key, (_, track)) in first {
            if let Some(track) = track
                && let Some(recording) = SavedRecording::from_track(previous, track)
            {
                current.missing_recordings.insert(key, recording);
            }
        }
        before != self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::tests::{build, record};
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

    fn numbered(title: &str, signature: u8) -> Library {
        build(vec![record("Dusk", "One.flac", |tags| {
            tags.album = Some("Dusk".into());
            tags.artist = Some("Juniper".into());
            tags.title = Some(title.into());
            tags.track_number = Some(1);
            tags.audio.codec = Codec::Flac;
            tags.flac_signature = Some([signature; 16]);
        })])
    }

    #[test]
    fn a_different_master_cannot_take_a_missing_tracks_key_between_scans() {
        let mut versions = TrackVersions::default();
        let old = numbered("One", 1);
        let key = old.tracks[0].key;
        let mut gap = numbered("Other", 3);
        assert!(!versions.assign(&old, &mut gap, &[]));
        let mut later = Library::default();
        assert!(!versions.assign(&gap, &mut later, &[]));
        assert_eq!(versions, TrackVersions::default());

        let mut replacement = numbered("One", 2);
        assert!(versions.assign(&later, &mut replacement, &[]));
        assert_ne!(replacement.tracks[0].key, key);
        let mut returned = numbered("One", 1);
        assert!(!versions.assign(&replacement, &mut returned, &[]));
        assert_eq!(returned.tracks[0].key, key);
        assert!(!returned.missing_recordings().contains_key(&key));
    }

    #[test]
    fn a_missing_flac_can_be_saved_with_the_profile_even_if_an_opus_copy_remains() {
        let mut versions = TrackVersions::default();
        let old = numbered("One", 1);
        let key = old.tracks[0].key;
        let mut opus = numbered("One", 0);
        opus.tracks[0].flac_signature = None;
        opus.tracks[0].audio.codec = Codec::Opus;
        assert!(!versions.assign(&old, &mut opus, &[]));
        assert_eq!(opus.tracks[0].key, key);
        let saved = [(key, opus.missing_recordings()[&key])];
        assert_eq!(Some(saved[0].1), SavedRecording::from_track(&old, &old.tracks[0]));

        let bytes = postcard::to_stdvec(&opus).unwrap();
        let reopened: Library = postcard::from_bytes(&bytes).unwrap();
        assert!(reopened.missing_recordings().is_empty());
        let mut replacement = numbered("One", 2);
        assert!(TrackVersions::default().assign(&reopened, &mut replacement, &saved));
        assert_ne!(replacement.tracks[0].key, key);
    }

    #[test]
    fn repeated_removals_only_keep_evidence_for_absent_masters() {
        let mut versions = TrackVersions::default();
        let mut both = copies(&[("A", 1), ("B", 2)]);
        assert!(versions.assign(&Library::default(), &mut both, &[]));
        for _ in 0..3 {
            let mut gap = Library::default();
            assert!(!versions.assign(&both, &mut gap, &[]));
            assert_eq!(gap.missing_recordings().len(), 2);
            both = copies(&[("A", 1), ("B", 2)]);
            assert!(!versions.assign(&gap, &mut both, &[]));
            assert!(both.missing_recordings().is_empty());
        }
    }

    #[test]
    fn a_rebuild_recognises_the_saved_master_without_marking_every_track_as_disputed() {
        let before = numbered("One", 1);
        let key = before.tracks[0].key;
        let saved = [(key, SavedRecording::from_track(&before, &before.tracks[0]).unwrap())];
        let mut versions = TrackVersions::default();
        let mut original = numbered("One", 1);
        assert!(!versions.assign(&Library::default(), &mut original, &saved));
        assert_eq!(versions, TrackVersions::default());
        let mut other = numbered("One", 2);
        assert!(versions.assign(&Library::default(), &mut other, &saved));
        assert_ne!(other.tracks[0].key, key);
        assert!(SavedRecording::corrections(&saved, &other).is_empty());
        assert!(!versions.assign(&other, &mut original, &[]));
        assert_eq!(original.tracks[0].key, key);
    }

    #[test]
    fn a_cold_title_correction_requires_a_unique_saved_song_at_the_same_album_position() {
        let old = numbered("One", 1);
        let from = old.tracks[0].key;
        let saved = (from, SavedRecording::from_track(&old, &old.tracks[0]).unwrap());
        let new = numbered("Revised", 1);
        let to = new.tracks[0].key;
        assert_eq!(SavedRecording::corrections(&[saved], &new), [(from, to)]);
        assert!(SavedRecording::corrections(&[saved], &numbered("Revised", 2)).is_empty());
        assert!(SavedRecording::corrections(&[saved, (to, saved.1)], &new).is_empty());
        let mut different_slot = numbered("Revised", 1);
        different_slot.tracks[0].number = Some(2);
        assert!(SavedRecording::corrections(&[saved], &different_slot).is_empty());
        different_slot.tracks[0].number = None;
        assert!(SavedRecording::corrections(&[saved], &different_slot).is_empty());
        let mut duplicate = numbered("Revised", 1);
        duplicate.tracks.push(duplicate.tracks[0].clone());
        assert!(SavedRecording::corrections(&[saved], &duplicate).is_empty());
        let mut shared = numbered("Revised", 1);
        shared.tracks.push(old.tracks[0].clone());
        assert!(SavedRecording::corrections(&[saved], &shared).is_empty());
        let mut explicit = numbered("Revised", 1);
        explicit.tracks[0].release_track_mbid = Some(Mbid([1; 16]));
        assert!(SavedRecording::corrections(&[saved], &explicit).is_empty());
    }

    #[test]
    fn conflicting_masters_keep_their_keys_when_the_folder_order_changes() {
        let mut versions = TrackVersions::default();
        let original = copies(&[("B", 1)]);
        let mut both = copies(&[("A", 2), ("B", 1)]);
        assert!(versions.assign(&original, &mut both, &[]));
        let primary = original.tracks[0].key;
        let alternate = both.tracks[0].key;
        assert_ne!(alternate, primary);
        assert_eq!(both.tracks[1].key, primary);
        let mut reordered = copies(&[("B", 1), ("C", 2), ("D", 2)]);
        assert!(!versions.assign(&both, &mut reordered, &[]));
        assert_eq!(reordered.tracks.iter().map(|t| t.key).collect::<Vec<_>>(), [primary, alternate, alternate]);

        let mut rebuilt = copies(&[("A", 2)]);
        assert!(!versions.assign(&Library::default(), &mut rebuilt, &[]));
        assert_eq!(rebuilt.tracks[0].key, alternate);
        let mut returned = copies(&[("B", 1)]);
        assert!(!versions.assign(&rebuilt, &mut returned, &[]));
        assert_eq!(returned.tracks[0].key, primary);
    }

    #[test]
    fn a_cached_decision_can_fill_a_gap_but_cannot_replace_the_original() {
        let mut profile = TrackVersions::default();
        let mut cached = TrackVersions::default();
        let mut first = copies(&[("A", 1), ("B", 2)]);
        let mut second = copies(&[("A", 2), ("B", 1)]);
        assert!(profile.assign(&Library::default(), &mut first, &[]));
        assert!(cached.assign(&Library::default(), &mut second, &[]));
        let mut recovered = TrackVersions::default();
        assert!(recovered.include_cached(&cached));
        assert_eq!(recovered, cached);
        assert!(!profile.include_cached(&cached));
        let mut rebuilt = copies(&[("A", 2), ("B", 1)]);
        assert!(!profile.assign(&Library::default(), &mut rebuilt, &[]));
        assert_eq!(first.tracks[0].key, rebuilt.tracks[1].key);
    }

    #[test]
    fn matching_copies_unknown_audio_and_explicit_ids_need_no_exceptions() {
        let mut versions = TrackVersions::default();
        let mut known = copies(&[("A", 1), ("B", 1), ("C", 0), ("D", 2)]);
        known.tracks[3].flac_signature = None;
        known.tracks[3].audio.codec = Codec::Opus;
        assert!(!versions.assign(&Library::default(), &mut known, &[]));
        assert!(known.tracks.iter().all(|t| t.key == known.tracks[0].key));
        let mut releases = copies(&[("A", 1), ("B", 2)]);
        let id = Mbid([1; 16]);
        for track in &mut releases.tracks {
            track.release_track_mbid = Some(id);
            track.key = TrackKey::from_mbid(id);
        }
        assert!(!versions.assign(&known, &mut releases, &[]));
        assert_eq!(releases.tracks[0].key, releases.tracks[1].key);
    }
}
