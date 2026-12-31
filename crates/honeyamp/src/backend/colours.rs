//! Cover colours can arrive while a different tab or no window is visible.
//! Keep them by image identity until the next catalog includes them.

use std::collections::{HashMap, hash_map::Entry};

use honeyamp_core::{
    catalog::Catalog,
    library::{
        Cover, CoverKey, Rgb,
        covers::{CoverRequest, CoverSource},
    },
};
use honeyamp_ui::album_grid::{AlbumKey, CoverChange};

use super::keys::{KeyTable, grid_key};

#[derive(Default)]
pub(super) struct Colours {
    pending: HashMap<CoverKey, AlbumKey>,
    measured: HashMap<CoverKey, Rgb>,
    batch: Vec<(CoverKey, Rgb)>,
    retry: bool,
}

impl Colours {
    pub(super) fn get(&self, cover: &Cover) -> Option<Rgb> {
        cover.colour.or_else(|| self.measured.get(&cover.key).copied())
    }

    pub(super) fn prepare(&mut self, catalog: &Catalog, changed: bool) -> Vec<CoverRequest> {
        if !changed && !self.retry {
            return Vec::new();
        }
        self.retry = false;
        let library = catalog.library();
        let old = std::mem::take(&mut self.measured);
        let mut requests = Vec::new();
        for &id in catalog.albums() {
            let Some(album) = library.album(id) else { continue };
            let Some(cover) = album.cover.as_ref().filter(|cover| cover.colour.is_none()) else { continue };
            if let Some(&colour) = old.get(&cover.key) {
                self.measured.insert(cover.key, colour);
            } else if let Entry::Vacant(slot) = self.pending.entry(cover.key)
                && let Some(source) = CoverSource::of_album(library, id)
            {
                slot.insert(grid_key(&album.key));
                requests.push(CoverRequest::Prepare { source, need_colour: true });
            }
        }
        requests
    }

    // A thumbnail can finish before the background job for the same cover.
    pub(super) fn ready(&mut self, key: CoverKey, colour: Rgb) -> Option<AlbumKey> {
        let album = self.pending.remove(&key)?;
        self.measured.insert(key, colour);
        self.batch.push((key, colour));
        Some(album)
    }

    pub(super) fn failed(&mut self, key: CoverKey) {
        self.retry |= self.pending.remove(&key).is_some();
    }

    pub(super) fn needs_write(&self) -> bool {
        !self.batch.is_empty()
    }

    pub(super) fn take_batch(&mut self) -> Vec<(CoverKey, Rgb)> {
        std::mem::take(&mut self.batch)
    }
}

// The same release can have different artwork on a second drive.
pub(super) fn cover_change(
    catalog: &Catalog,
    table: &KeyTable,
    key: AlbumKey,
    previous: Option<CoverKey>,
) -> CoverChange {
    let library = catalog.library();
    let id = table.album(key);
    let next = id.and_then(|id| Some(library.album(id)?.cover.as_ref()?.key));
    if next == previous {
        CoverChange::Keep
    } else if id.and_then(|id| CoverSource::of_album(library, id)).is_some() {
        CoverChange::Reload
    } else {
        CoverChange::Remove
    }
}

#[cfg(test)]
mod tests {
    use super::super::convert;
    use super::*;
    use honeyamp_core::{
        browse::arrange,
        config::default_views,
        library::{Album, AlbumKey as LibraryKey, AlbumKind, Library},
    };
    use std::sync::Arc;

    fn two_copies() -> Library {
        let mut library = Library::default();
        library.roots = vec!["/one".into(), "/two".into()];
        library.albums = (0..2)
            .map(|root| Album {
                key: LibraryKey::from_names("Artist", "Album"),
                kind: AlbumKind::Album,
                title: "Album".into(),
                artist: "Artist".into(),
                artist_sort: None,
                artists: Vec::new(),
                date: None,
                original_date: None,
                year: None,
                genres: Vec::new(),
                disc_count: 1,
                duration_ms: 100,
                loudness: Default::default(),
                cover: Some(Cover {
                    key: CoverKey([root as u8; 16]),
                    embedded: false,
                    file_name: "cover.png".into(),
                    stamp: Default::default(),
                    colour: None,
                }),
                mbid: None,
                release_group_mbid: None,
                artist_mbids: Vec::new(),
                modified_ns: 0,
                root,
                dir: "record".into(),
                first_track: 0,
                track_count: 0,
            })
            .collect();
        library
    }

    #[test]
    fn changing_drives_can_replace_an_image_in_the_same_library() {
        let library = Arc::new(two_copies());
        let key = grid_key(&library.albums[0].key);
        let original = Catalog::new(library.clone());
        let alternate = Catalog::with_available_roots(library, Arc::from([false, true]));
        let previous = Some(CoverKey([0; 16]));
        assert_eq!(cover_change(&original, &KeyTable::new(&original).0, key, previous), CoverChange::Keep);
        assert_eq!(cover_change(&alternate, &KeyTable::new(&alternate).0, key, previous), CoverChange::Reload);
    }

    #[test]
    fn repeated_tiles_keep_one_caption_and_follow_the_available_copy() {
        let mut library = two_copies();
        library.albums[1].title = "Second copy".into();
        let library = Arc::new(library);
        let show = |available| {
            let catalog = Arc::new(Catalog::with_available_roots(library.clone(), available));
            let (keys, _) = KeyTable::new(&catalog);
            let view = arrange(catalog, &default_views()[0], &Default::default());
            let colours = Colours::default();
            let tiles = convert::tiles(&view, Default::default(), &colours, &keys, [0, 0].into_iter());
            assert_eq!(tiles.len(), 1);
            assert_eq!(tiles, convert::tiles(&view, Default::default(), &colours, &keys, 0..1));
            tiles[0].title.to_string()
        };
        assert_eq!(show(Arc::from([true, true])), "Album");
        assert_eq!(show(Arc::from([false, true])), "Second copy");
    }

    #[test]
    fn a_repeated_cover_uses_its_first_album_in_the_group() {
        let mut library = two_copies();
        library.albums[1].title = "Other".into();
        library.albums[1].key = LibraryKey::from_names("Artist", "Other");
        library.albums[1].cover = library.albums[0].cover.clone();
        let catalog = Arc::new(Catalog::new(Arc::new(library)));
        let (keys, _) = KeyTable::new(&catalog);
        let mut grouped = default_views().remove(0);
        grouped.group = honeyamp_core::config::GroupBy::Year;
        let view = arrange(catalog, &grouped, &Default::default());
        let group = &view.groups[0];
        assert_eq!(group.albums.len(), 2);
        let first = group.albums[0];
        assert_eq!(group.cover_albums, [first]);
        let tiles = convert::tiles(&view, Default::default(), &Colours::default(), &keys, 0..1);
        assert_eq!(tiles[0].collage, [grid_key(&view.catalog.library().album(first).unwrap().key)]);
        assert!(!tiles[0].missing_cover);
    }

    #[test]
    fn reopening_a_view_keeps_its_colour_until_the_catalog_has_it() {
        let catalog = Arc::new(Catalog::new(Arc::new(two_copies())));
        let key = CoverKey([0; 16]);
        let colour = Rgb { r: 17, g: 38, b: 200 };
        let mut colours = Colours::default();
        assert_eq!(colours.prepare(&catalog, true).len(), 1);
        assert!(colours.prepare(&catalog, false).is_empty());
        colours.failed(key);
        assert_eq!(colours.prepare(&catalog, false).len(), 1);
        assert_eq!(colours.ready(key, colour), Some(grid_key(&catalog.library().albums[0].key)));
        assert_eq!(colours.ready(key, colour), None);
        let view = arrange(catalog.clone(), &default_views()[0], &Default::default());
        let keys = KeyTable::new(&catalog).0;
        let reopen = |colours: &Colours| convert::tiles(&view, Default::default(), colours, &keys, 0..1)[0].colors;
        assert_eq!(reopen(&colours), convert::colors(Some(colour), 0));
        assert_eq!(colours.take_batch(), [(key, colour)]);
        assert!(colours.prepare(&catalog, false).is_empty());
        assert_eq!(reopen(&colours), convert::colors(Some(colour), 0));
        let mut updated = two_copies();
        updated.albums[0].cover.as_mut().unwrap().colour = Some(colour);
        assert!(colours.prepare(&Catalog::new(Arc::new(updated)), true).is_empty());
        assert!(colours.measured.is_empty());
    }
}
