use std::io::Cursor;

use image::{DynamicImage, ImageFormat, ImageReader};
use rusqlite::{OptionalExtension, params};

use super::{Playlist, PlaylistError, Playlists, read};

pub const MAX_PLAYLIST_COVER_BYTES: usize = 8 * 1024 * 1024;
const MAX_SOURCE_SIDE: u32 = 4096;
const STORED_SIDE: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverLayer {
    User,
    Provider,
}

fn layer(user_selected: bool) -> CoverLayer {
    if user_selected { CoverLayer::User } else { CoverLayer::Provider }
}

fn decode(bytes: &[u8], side: u32) -> Option<DynamicImage> {
    if bytes.len() > MAX_PLAYLIST_COVER_BYTES || side == 0 {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png) {
        return None;
    }
    let (width, height) = reader.into_dimensions().ok()?;
    if width.min(height) == 0 || width.max(height) > MAX_SOURCE_SIDE {
        return None;
    }
    let image = image::load_from_memory_with_format(bytes, format).ok()?;
    // Older saved covers can still be rectangular. Crop before scaling so
    // the short edge retains its resolution even for wide panoramas.
    let edge = width.min(height);
    let square =
        if width == height { image } else { image.crop_imm((width - edge) / 2, (height - edge) / 2, edge, edge) };
    Some(if edge > side { square.thumbnail(side, side) } else { square })
}

/// Centre-crop to a square without upscaling. Returns width, height and straight RGBA pixels.
pub fn decode_playlist_cover(bytes: &[u8], side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let pixels = decode(bytes, side)?.to_rgba8();
    Some((pixels.width(), pixels.height(), pixels.into_raw()))
}

fn normalize(bytes: &[u8]) -> Result<Vec<u8>, PlaylistError> {
    let image = decode(bytes, STORED_SIDE).ok_or(PlaylistError::InvalidCover)?;
    let mut out = Cursor::new(Vec::new());
    image.to_rgba8().write_to(&mut out, ImageFormat::Png).map_err(|_| PlaylistError::InvalidCover)?;
    Ok(out.into_inner())
}

impl Playlists<'_> {
    /// Discover overrides without loading any image data.
    pub fn cover_layers(&self) -> Result<Vec<(i64, CoverLayer)>, PlaylistError> {
        let conn = self.conn.as_deref().ok_or(PlaylistError::Disabled)?;
        let mut statement = conn.prepare(
            "SELECT playlist_id, MAX(user_selected) FROM playlist_covers JOIN playlists ON playlist_id = id
             WHERE library IS ?1 GROUP BY playlist_id ORDER BY playlist_id",
        )?;
        Ok(statement
            .query_map([self.library], |row| Ok((row.get(0)?, layer(row.get(1)?))))?
            .collect::<Result<_, _>>()?)
    }

    /// A user choice hides the cached provider image until the choice is cleared.
    pub fn cover(&self, id: i64) -> Result<Option<(CoverLayer, Vec<u8>)>, PlaylistError> {
        let conn = self.conn.as_deref().ok_or(PlaylistError::Disabled)?;
        conn.query_row(
            "SELECT user_selected, image FROM playlists LEFT JOIN playlist_covers ON playlist_id = id
             WHERE id = ?1 AND library IS ?2 ORDER BY user_selected DESC LIMIT 1",
            params![id, self.library],
            |row| match row.get::<_, Option<bool>>(0)? {
                Some(user) => Ok(Some((layer(user), row.get(1)?))),
                None => Ok(None),
            },
        )
        .optional()?
        .ok_or(PlaylistError::NotFound)
    }

    /// Replace or clear one layer. Decode before acquiring the database write lock.
    pub fn set_cover(
        &mut self,
        id: i64,
        revision: i64,
        layer: CoverLayer,
        data: Option<&[u8]>,
    ) -> Result<Playlist, PlaylistError> {
        self.connection()?;
        let image = data.map(normalize).transpose()?;
        let library = self.library;
        let tx = self.begin(id, revision)?;
        let user = layer == CoverLayer::User;
        let changed = match image {
            Some(bytes) => tx.execute(
                "INSERT INTO playlist_covers(playlist_id, user_selected, image) VALUES (?1, ?2, ?3)
                 ON CONFLICT(playlist_id, user_selected) DO UPDATE SET image = excluded.image
                 WHERE image != excluded.image",
                params![id, user, bytes],
            )?,
            None => tx.execute(
                "DELETE FROM playlist_covers WHERE playlist_id = ?1 AND user_selected = ?2",
                params![id, user],
            )?,
        };
        if changed != 0 {
            tx.execute("UPDATE playlists SET revision = revision + 1 WHERE id = ?1", [id])?;
        }
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{APPLICATION_ID, MIGRATIONS, UserStore};
    use CoverLayer::{Provider, User};

    fn picture(width: u32, format: ImageFormat) -> Vec<u8> {
        let pixels = image::RgbImage::from_fn(width, 2, |_, _| image::Rgb([35, 40, 45]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(pixels).write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn rectangular_covers_keep_the_centre_in_both_orientations() {
        for (width, height) in [(4, 8), (8, 4), (4, 4)] {
            let pixels = image::RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, 0]));
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(pixels).write_to(&mut out, ImageFormat::Png).unwrap();
            let (w, h, rgba) = decode_playlist_cover(out.get_ref(), 16).unwrap();
            assert_eq!((w, h), (4, 4));
            for (i, &pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
                let x = (width - w) / 2 + i as u32 % w;
                let y = (height - h) / 2 + i as u32 / w;
                assert_eq!(pixel, [x as u8, y as u8, 0, 255]);
            }
        }
    }

    #[test]
    fn old_mixed_lists_stay_local_and_provider_lists_are_isolated_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let raw = rusqlite::Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..10] {
            raw.execute_batch(migration).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 10).unwrap();
        raw.execute_batch(
            "INSERT INTO playlists(id, name, revision) VALUES (9, 'Mix', 4);
             INSERT INTO playlist_entries(id, playlist_id, position, provider, track_key) VALUES
                (11, 9, 0, 'local', '42'),
                (12, 9, 1, NULL, 'h:1234567890abcdef1234567890abcdef');",
        )
        .unwrap();
        let png = picture(2, ImageFormat::Png);
        raw.execute("INSERT INTO playlist_covers VALUES (9, 1, ?1)", [&png]).unwrap();
        drop(raw);

        let mut store = UserStore::open(&path).unwrap();
        let mut local = store.playlists(true);
        let old = local.get(9).unwrap();
        assert_eq!(old.summary.revision, 4);
        assert_eq!(old.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [11, 12]);
        assert_eq!(local.cover(9).unwrap(), Some((User, png.clone())));
        let mut saved = Vec::new();
        for source in ["local", "other"] {
            let mut lists = store.playlists_for(true, Some(source));
            assert!(lists.list().unwrap().is_empty());
            assert!(lists.cover_layers().unwrap().is_empty());
            assert!(matches!(lists.get(9), Err(PlaylistError::NotFound)));
            assert!(matches!(lists.cover(9), Err(PlaylistError::NotFound)));
            assert!(matches!(lists.set_cover(9, 4, User, None), Err(PlaylistError::NotFound)));
            assert!(matches!(lists.delete(9, 4), Err(PlaylistError::NotFound)));
            let track = super::super::PlaylistTrack::Provider { provider: source.into(), id: "42".into() };
            let id = lists.create_with_tracks("Mix", &[track]).unwrap().summary.id;
            saved.push((source, lists.set_cover(id, 1, Provider, Some(&png)).unwrap()));
        }
        drop(store);

        let mut store = UserStore::open(&path).unwrap();
        for (source, playlist) in saved {
            assert!(matches!(store.playlists_for(false, Some(source)).list(), Err(PlaylistError::Disabled)));
            let mut lists = store.playlists_for(true, Some(source));
            let id = playlist.summary.id;
            assert_eq!(lists.get(id).unwrap(), playlist);
            assert_eq!(lists.list().unwrap(), [playlist.summary]);
            assert_eq!(lists.cover_layers().unwrap(), [(id, Provider)]);
        }
        assert_eq!(store.playlists(true).get(9).unwrap(), old);
        assert_eq!(store.playlists(true).list().unwrap(), [old.summary]);
    }

    #[test]
    fn upgrade_reopen_fallback_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let raw = rusqlite::Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..9] {
            raw.execute_batch(migration).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 9).unwrap();
        raw.execute("INSERT INTO playlists(name) VALUES ('Mix')", []).unwrap();
        let id = raw.last_insert_rowid();
        drop(raw);

        let mut store = UserStore::open(&path).unwrap();
        let mut lists = store.playlists(true);
        assert_eq!(lists.cover(id).unwrap(), None);
        let custom = picture(4, ImageFormat::Png);
        let remote = picture(2048, ImageFormat::Jpeg);
        lists.set_cover(id, 1, User, Some(&custom)).unwrap();
        lists.set_cover(id, 2, Provider, Some(&remote)).unwrap();
        assert_eq!(lists.set_cover(id, 3, User, Some(&custom)).unwrap().summary.revision, 3);
        drop(store);

        let mut store = UserStore::open(&path).unwrap();
        let mut lists = store.playlists(true);
        assert_eq!(lists.cover_layers().unwrap(), [(id, User)]);
        let (source, bytes) = lists.cover(id).unwrap().unwrap();
        assert_eq!(source, User);
        assert_eq!(decode_playlist_cover(&bytes, 2), Some((2, 2, [35, 40, 45, 255].repeat(4))));
        lists.set_cover(id, 3, User, None).unwrap();
        assert_eq!(lists.cover_layers().unwrap(), [(id, Provider)]);
        let (source, bytes) = lists.cover(id).unwrap().unwrap();
        assert_eq!(source, Provider);
        let (width, height, _) = decode_playlist_cover(&bytes, 4096).unwrap();
        assert_eq!((width, height), (2, 2));
        lists.set_cover(id, 4, Provider, None).unwrap();
        assert_eq!(lists.cover(id).unwrap(), None);
        assert!(lists.cover_layers().unwrap().is_empty());
        lists.set_cover(id, 5, User, Some(&custom)).unwrap();
        lists.set_cover(id, 6, Provider, Some(&remote)).unwrap();
        lists.delete(id, 7).unwrap();
        assert!(lists.cover_layers().unwrap().is_empty());
        assert!(matches!(lists.cover(id), Err(PlaylistError::NotFound)));
    }

    #[test]
    fn rejected_writes_preserve_artwork_and_revision() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut lists = store.playlists(true);
        let id = lists.create("Mix").unwrap().summary.id;
        let saved = lists.set_cover(id, 1, User, Some(&picture(2, ImageFormat::Png))).unwrap();
        let before = lists.cover(id).unwrap();
        assert!(matches!(lists.set_cover(id, 1, User, None), Err(PlaylistError::Stale)));
        for invalid in [vec![1, 2], vec![0; MAX_PLAYLIST_COVER_BYTES + 1], picture(4097, ImageFormat::Png)] {
            assert!(matches!(lists.set_cover(id, 2, User, Some(&invalid)), Err(PlaylistError::InvalidCover)));
        }
        assert_eq!(lists.get(id).unwrap(), saved);
        assert_eq!(lists.cover(id).unwrap(), before);
        let mut disabled = store.playlists(false);
        assert!(matches!(disabled.set_cover(id, 2, User, None), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.cover(id), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.cover_layers(), Err(PlaylistError::Disabled)));
    }
}
