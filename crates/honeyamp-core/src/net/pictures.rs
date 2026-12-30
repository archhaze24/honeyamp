//! Artist pictures for the tiles of the artists view: the thread that finds them
//! ([`super::wikimedia`]) and the cache that keeps them.
//!
//! The interface wishes for the artists whose tiles are on screen, nearest first; every
//! wish replaces the one before, so artists scrolled past are not looked up before those
//! in view. A picture found is cropped to a square (centred across, from the upper part of
//! a portrait, where faces are), scaled to [`SIDE`] pixels and kept as a JPEG in
//! `artist-pictures/` in the cache folder, named by the artist's stable key, with a small
//! JSON file that says when it was looked up. A picture is looked up again after
//! [`REFRESH_AFTER`] (the old one shows meanwhile), an artist without one after
//! [`RETRY_NOTHING`], and one whose lookup got no answer after a quarter of an hour.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use honeyamp_library::{ArtistKey, Mbid};
use image::{DynamicImage, GenericImageView as _};
use serde::{Deserialize, Serialize};

use super::wikimedia::{self, Lookup};
use super::{Gate, LookupKey, NetworkSwitch, file_stem, unix_now, write_atomically};

/// The side of a picture as kept, in pixels: a large tile on a high-density display.
pub(crate) const SIDE: u32 = 512;

/// The folder of the cache, below the cache folder.
pub(crate) const CACHE_FOLDER: &str = "artist-pictures";

/// How long a picture stands before it is looked up again.
const REFRESH_AFTER: Duration = Duration::from_secs(180 * 24 * 60 * 60);

/// How long "no picture" stands.
pub(crate) const RETRY_NOTHING: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long after a lookup that got no answer the artist is looked up again.
const RETRY_FAILED: Duration = Duration::from_secs(15 * 60);

/// Where along a portrait's height the square is taken, from 0 (the top) to 1 (the
/// bottom): a little above the middle, where faces are.
const PORTRAIT_FOCUS: f32 = 0.25;

/// The form of the files; another version reads as nothing cached.
const VERSION: u32 = 1;

/// An artist whose tile is on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistWish {
    /// The artist: its MusicBrainz ID, when the key is one, finds the picture; else the
    /// name does.
    pub artist: ArtistKey,
    /// The name, as shown.
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    version: u32,
    /// When it was looked up, in seconds since the Unix epoch.
    fetched_at: u64,
    /// Whether a picture was found.
    found: bool,
    /// The MusicBrainz ID the picture was found by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mbid: Option<String>,
}

/// The pictures kept on disk.
#[derive(Clone, Debug)]
pub(crate) struct PictureCache {
    dir: PathBuf,
}

/// What the cache holds for an artist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// A picture, and whether it is due to be looked up again.
    Picture { path: PathBuf, due: bool },
    /// No picture, and whether that is due to be looked up again.
    Nothing { due: bool },
}

impl PictureCache {
    pub(crate) fn new(cache_dir: &Path) -> PictureCache {
        PictureCache { dir: cache_dir.join(CACHE_FOLDER) }
    }

    fn paths(&self, artist: &ArtistKey) -> (PathBuf, PathBuf) {
        let stem = file_stem(&artist.0);
        (self.dir.join(format!("{stem}.jpg")), self.dir.join(format!("{stem}.json")))
    }

    pub(crate) fn kept(&self, artist: &ArtistKey, now: u64) -> Option<Kept> {
        let (picture, meta) = self.paths(artist);
        let meta: Meta = serde_json::from_slice(&std::fs::read(meta).ok()?).ok()?;
        if meta.version != VERSION {
            return None;
        }
        let age = now.saturating_sub(meta.fetched_at);
        if meta.found {
            picture.is_file().then_some(Kept::Picture { path: picture, due: age >= REFRESH_AFTER.as_secs() })
        } else {
            Some(Kept::Nothing { due: age >= RETRY_NOTHING.as_secs() })
        }
    }

    /// Bulk builds leave existing pictures alone and respect the expiry of a miss.
    pub(crate) fn missing(&self, artist: &ArtistKey, now: u64) -> bool {
        matches!(self.kept(artist, now), None | Some(Kept::Nothing { due: true }))
    }

    /// Looks up a picture and keeps the answer, without replacing an existing picture
    /// with a miss. Shared by the viewport finder and the cache builder.
    pub(crate) fn fetch(
        &self,
        gate: &Gate,
        enabled: &NetworkSwitch,
        wish: &ArtistWish,
        refresh_picture: bool,
    ) -> Result<(Option<PathBuf>, bool), super::HttpError> {
        let gate = gate.for_picture(enabled);
        let _lookup = gate.claim(LookupKey::Picture(wish.artist))?;
        if !refresh_picture {
            match self.kept(&wish.artist, unix_now()) {
                Some(Kept::Picture { path, .. }) => return Ok((Some(path), true)),
                Some(Kept::Nothing { due: false }) => return Ok((None, true)),
                Some(Kept::Nothing { due: true }) | None => {}
            }
        }
        let picture = match wikimedia::lookup(&gate, wish.artist.0.mbid(), &wish.name)? {
            Lookup::Picture { bytes, mbid } => {
                let jpeg =
                    square_jpeg(&bytes).ok_or_else(|| super::HttpError::Transport("invalid artist picture".into()))?;
                Some((jpeg, mbid))
            }
            Lookup::Nothing => None,
        };
        // Separate gates can share a cache directory. Keep the image and metadata
        // together and never replace an existing picture with a miss.
        static KEEP: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _keep = KEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !gate.pictures_allowed() {
            return Err(super::HttpError::Offline);
        }
        let now = unix_now();
        if let Some(Kept::Picture { path, .. }) = self.kept(&wish.artist, now)
            && (!refresh_picture || picture.is_none())
        {
            return Ok((Some(path), true));
        }
        let result = match picture {
            Some((jpeg, mbid)) => self.keep_picture(&wish.artist, &jpeg, mbid, now).map(Some),
            None => self.keep_nothing(&wish.artist, now).map(|()| None),
        };
        result.map(|path| (path, false)).map_err(|error| super::HttpError::Transport(error.to_string()))
    }

    pub(crate) fn keep_picture(
        &self,
        artist: &ArtistKey,
        jpeg: &[u8],
        mbid: Mbid,
        now: u64,
    ) -> std::io::Result<PathBuf> {
        let (picture, meta) = self.paths(artist);
        write_atomically(&picture, jpeg)?;
        let meta_bytes =
            serde_json::to_vec(&Meta { version: VERSION, fetched_at: now, found: true, mbid: Some(mbid.to_string()) })
                .map_err(std::io::Error::other)?;
        write_atomically(&meta, &meta_bytes)?;
        Ok(picture)
    }

    pub(crate) fn keep_nothing(&self, artist: &ArtistKey, now: u64) -> std::io::Result<()> {
        let (picture, meta) = self.paths(artist);
        let _ = std::fs::remove_file(picture);
        let bytes = serde_json::to_vec(&Meta { version: VERSION, fetched_at: now, found: false, mbid: None })
            .map_err(std::io::Error::other)?;
        write_atomically(&meta, &bytes)
    }
}

/// A picture made square: cropped (centred across, from the upper part of a portrait)
/// and scaled down to at most [`SIDE`] pixels, as JPEG. `None` when the bytes are no
/// picture this build reads (JPEG and PNG).
pub(crate) fn square_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let square = square(&image);
    let side = square.width().min(SIDE);
    let scaled = if square.width() > side {
        square.resize_exact(side, side, image::imageops::FilterType::CatmullRom)
    } else {
        square
    };
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    scaled.to_rgb8().write_with_encoder(encoder).ok()?;
    Some(out)
}

fn square(image: &DynamicImage) -> DynamicImage {
    let (width, height) = image.dimensions();
    if height > width {
        let top = ((height - width) as f32 * PORTRAIT_FOCUS).round() as u32;
        image.crop_imm(0, top, width, width)
    } else {
        image.crop_imm((width - height) / 2, 0, height, height)
    }
}

/// A picture of the cache, decoded: straight RGBA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes of straight RGBA.
    pub rgba: Vec<u8>,
}

/// Decodes a picture from the cache, as [`Update::ArtistPicture`](crate::player::Update::ArtistPicture)
/// names it. Slow enough to belong off the interface's thread.
pub fn load_picture(path: &Path) -> Option<Picture> {
    let image = image::open(path).ok()?.to_rgba8();
    Some(Picture { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

/// Decodes and scales an artist picture to a thumbnail's physical pixel size.
pub fn load_picture_thumbnail(path: &Path, side: u32) -> Option<Picture> {
    let image = image::open(path).ok()?.resize_exact(side, side, image::imageops::FilterType::CatmullRom).to_rgba8();
    Some(Picture { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

/// Looks up an artist's existing picture on disk without making a network request.
pub fn cached_picture(cache_dir: &Path, artist: ArtistKey) -> Option<PathBuf> {
    match PictureCache::new(cache_dir).kept(&artist, unix_now())? {
        Kept::Picture { path, .. } => Some(path),
        Kept::Nothing { .. } => None,
    }
}

/// The thread that looks for pictures, as the player holds it.
pub(crate) struct PictureFinder {
    sender: mpsc::Sender<Wishes>,
    /// Whether pictures are wanted at all (the `artist-pictures` setting).
    enabled: NetworkSwitch,
}

enum Wishes {
    Grid(Vec<ArtistWish>),
    Search(Vec<ArtistWish>),
}

impl PictureFinder {
    /// Starts the thread. `found` gets each artist wished for and its picture: the path
    /// of the picture in the cache, or `None` when there is none to be had. While
    /// `enabled` is off nothing is looked up or answered, and wishes are dropped.
    pub(crate) fn start(
        gate: Gate,
        cache_dir: &Path,
        enabled: NetworkSwitch,
        found: impl Fn(ArtistKey, Option<PathBuf>, bool) + Send + 'static,
    ) -> std::io::Result<PictureFinder> {
        let (sender, receiver) = mpsc::channel();
        let cache = PictureCache::new(cache_dir);
        let wanted = enabled.clone();
        // Not joined: quitting does not wait for a lookup.
        std::thread::Builder::new()
            .name("ha-artist-net".into())
            .spawn(move || find_loop(&gate, &cache, &wanted, &receiver, &found))?;
        Ok(PictureFinder { sender, enabled })
    }

    /// The artists on screen now, nearest first: they replace the wishes before.
    pub(crate) fn wish(&self, wishes: Vec<ArtistWish>) {
        // The thread ends only with the player.
        let _ = self.sender.send(Wishes::Grid(if self.enabled.is_on() { wishes } else { Vec::new() }));
    }

    /// The popup and the grid replace their own wishes independently.
    pub(crate) fn wish_search(&self, wishes: Vec<ArtistWish>) {
        let _ = self.sender.send(Wishes::Search(if self.enabled.is_on() { wishes } else { Vec::new() }));
    }
}

fn find_loop(
    gate: &Gate,
    cache: &PictureCache,
    enabled: &NetworkSwitch,
    receiver: &Receiver<Wishes>,
    found: &dyn Fn(ArtistKey, Option<PathBuf>, bool),
) {
    let mut grid = VecDeque::new();
    let mut search = VecDeque::new();
    let mut failed: HashMap<ArtistKey, Instant> = HashMap::new();
    loop {
        let idle = grid.is_empty() && search.is_empty();
        let mut replace = |wishes| match wishes {
            Wishes::Grid(wishes) => grid = wishes.into(),
            Wishes::Search(wishes) => search = wishes.into(),
        };
        if idle {
            match receiver.recv() {
                Ok(wishes) => replace(wishes),
                Err(_) => return,
            }
        }
        // Only the newest wishes count.
        loop {
            match receiver.try_recv() {
                Ok(wishes) => replace(wishes),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        // Switched off since they were wished for: nothing is looked up or answered.
        if !enabled.is_on() {
            grid.clear();
            search.clear();
            continue;
        }
        let Some(wish) = search.pop_front().or_else(|| grid.pop_front()) else { continue };
        let now = unix_now();
        let (refresh, shown) = match cache.kept(&wish.artist, now) {
            Some(Kept::Picture { path, due }) => {
                found(wish.artist, Some(path), true);
                (due, true)
            }
            Some(Kept::Nothing { due: false }) => {
                found(wish.artist, None, true);
                (false, false)
            }
            Some(Kept::Nothing { due: true }) | None => (true, false),
        };
        if !refresh
            || !gate.pictures_allowed()
            || failed.get(&wish.artist).is_some_and(|at| at.elapsed() < RETRY_FAILED)
        {
            continue;
        }
        // A picture shown already is replaced quietly: the new one shows from the next start.
        match cache.fetch(gate, enabled, &wish, shown) {
            Ok((path, cached)) if !shown => found(wish.artist, path, cached),
            Ok(_) | Err(super::HttpError::Offline) => {}
            Err(_) => {
                failed.insert(wish.artist, Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::net::NetworkSwitch;
    use crate::net::fixture::Fixtures;

    fn png(width: u32, height: u32) -> Vec<u8> {
        // The top half white, the bottom half black: where the crop is taken shows.
        let image = image::RgbImage::from_fn(width, height, |_, y| {
            if y < height / 2 { image::Rgb([255, 255, 255]) } else { image::Rgb([0, 0, 0]) }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(image).write_to(&mut out, image::ImageFormat::Png).expect("encoded");
        out.into_inner()
    }

    #[test]
    fn pictures_are_squared_from_the_upper_part_of_a_portrait() {
        let jpeg = square_jpeg(&png(600, 1600)).expect("a picture");
        let image = image::load_from_memory(&jpeg).expect("decodes").to_rgb8();
        assert_eq!(image.dimensions(), (SIDE, SIDE));
        // The square starts a quarter of the way down the spare height (250 px), so it
        // ends at 850 px: past the middle (800 px), its bottom rows are black.
        assert!(image.get_pixel(SIDE / 2, 10).0[0] > 200, "white at the top");
        assert!(image.get_pixel(SIDE / 2, SIDE - 5).0[0] < 50, "black at the bottom");
        let wide = image::load_from_memory(&square_jpeg(&png(300, 200)).expect("a picture")).expect("decodes");
        assert_eq!(wide.dimensions(), (200, 200), "small pictures are not scaled up");
        assert_eq!(square_jpeg(b"not a picture"), None);
    }

    #[test]
    fn popup_thumbnails_are_scaled_to_the_requested_pixel_size() {
        let dir = tempfile::tempdir().expect("cache directory");
        let path = dir.path().join("artist.png");
        std::fs::write(&path, png(256, 256)).expect("fixture");
        let picture = load_picture_thumbnail(&path, 64).expect("decoded thumbnail");
        assert_eq!((picture.width, picture.height, picture.rgba.len()), (64, 64, 64 * 64 * 4));
    }

    #[test]
    fn the_cache_tells_what_it_holds_and_when_it_is_due() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = PictureCache::new(dir.path());
        let artist = ArtistKey::from_name("The Tin Foxes");
        assert_eq!(cache.kept(&artist, 1_000), None);
        cache.keep_nothing(&artist, 1_000).expect("kept");
        assert_eq!(cache.kept(&artist, 1_000), Some(Kept::Nothing { due: false }));
        assert_eq!(cache.kept(&artist, 1_000 + RETRY_NOTHING.as_secs()), Some(Kept::Nothing { due: true }));
        let mbid = Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("id");
        let path = cache.keep_picture(&artist, b"jpeg", mbid, 2_000).expect("kept");
        assert_eq!(cache.kept(&artist, 2_000), Some(Kept::Picture { path, due: false }));
    }

    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    fn picture_replies(body: Vec<u8>) -> Arc<Fixtures> {
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=query",
            200,
            r#"{"query":{"search":[{"title":"Q7"}]}}"#,
        );
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=wbgetclaims",
            200,
            r#"{"claims":{"P18":[{"mainsnak":{"datavalue":{"value":"Foxes.png"}},"rank":"normal"}]}}"#,
        );
        fixtures.answer("https://commons.wikimedia.org/", 200, body);
        fixtures
    }

    #[test]
    fn only_a_valid_empty_search_stops_the_next_bulk_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PictureCache::new(dir.path());
        let enabled = NetworkSwitch::new(true);
        let artist = ArtistKey::from_name("The Tin Foxes");
        let wish = ArtistWish { artist, name: "The Tin Foxes".into() };
        let fetch = |body: &'static str| {
            let fixtures = Arc::new(Fixtures::default());
            fixtures.answer("https://musicbrainz.org/", 200, body);
            let gate = Gate::unspaced(fixtures, NetworkSwitch::new(true));
            cache.fetch(&gate, &enabled, &wish, false)
        };
        assert!(fetch(r#"{"error":"temporarily unavailable"}"#).is_err());
        assert!(cache.missing(&artist, unix_now()));
        assert_eq!(fetch(r#"{"artists":[]}"#), Ok((None, false)));
        assert!(!cache.missing(&artist, unix_now()));
    }

    #[test]
    fn invalid_downloads_stay_retryable_and_do_not_replace_a_good_picture() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = PictureCache::new(dir.path());
        let enabled = NetworkSwitch::new(true);
        let artist = ArtistKey::from_mbid(Mbid::parse(ID).unwrap());
        let wish = ArtistWish { artist, name: "The Tin Foxes".into() };
        let fetch = |body, refresh| {
            let gate = Gate::unspaced(picture_replies(body), NetworkSwitch::new(true));
            cache.fetch(&gate, &enabled, &wish, refresh)
        };
        let broken = b"<html>Busy</html>".to_vec();
        assert!(fetch(broken.clone(), false).is_err());
        assert_eq!(cache.kept(&artist, unix_now()), None);
        let path = fetch(png(120, 80), false).unwrap().0.unwrap();
        let picture = std::fs::read(&path).unwrap();
        assert!(fetch(broken, true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), picture);
        assert_eq!(cached_picture(dir.path(), artist), Some(path));
    }

    #[test]
    fn the_finder_answers_from_the_cache_and_asks_for_the_rest() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fixtures = picture_replies(png(800, 600));
        fixtures.answer("https://musicbrainz.org/", 200, r#"{"artists":[]}"#);
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(fixtures.clone(), switch.clone());
        let (sender, answers) = mpsc::channel();
        let finder = PictureFinder::start(gate, dir.path(), NetworkSwitch::new(true), move |artist, path, cached| {
            let _ = sender.send((artist, path, cached));
        })
        .expect("started");
        let tagged = ArtistKey::from_mbid(Mbid::parse(ID).expect("id"));
        // Not on MusicBrainz by this name: the search answers nothing.
        let untagged = ArtistKey::from_name("Nobody Knows");
        finder.wish(vec![
            ArtistWish { artist: tagged, name: "The Tin Foxes".into() },
            ArtistWish { artist: untagged, name: "Nobody Knows".into() },
        ]);
        let first = answers.recv_timeout(Duration::from_secs(5)).expect("an answer");
        assert_eq!(first.0, tagged);
        assert!(!first.2);
        let path = first.1.expect("a picture");
        assert!(path.is_file());
        assert_eq!(load_picture(&path).map(|p| (p.width, p.height)), Some((512, 512)));
        let second = answers.recv_timeout(Duration::from_secs(5)).expect("an answer");
        assert_eq!(second, (untagged, None, false));
        // Wished again with the network off: the cache answers, nothing is asked.
        switch.set(false);
        let asked = fixtures.asked().len();
        finder.wish(vec![ArtistWish { artist: tagged, name: "The Tin Foxes".into() }]);
        assert_eq!(cached_picture(dir.path(), tagged), Some(path.clone()));
        assert_eq!(cached_picture(dir.path(), untagged), None);
        assert_eq!(answers.recv_timeout(Duration::from_secs(5)).expect("an answer"), (tagged, Some(path), true));
        assert_eq!(fixtures.asked().len(), asked);
    }

    #[test]
    fn the_finder_ignores_wishes_while_pictures_are_off() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let enabled = NetworkSwitch::new(false);
        let (sender, answers) = mpsc::channel();
        let finder = PictureFinder::start(gate, dir.path(), enabled.clone(), move |artist, path, cached| {
            let _ = sender.send((artist, path, cached));
        })
        .expect("started");
        let cached = ArtistKey::from_name("Cached Artist");
        let unknown = ArtistKey::from_name("Unknown Artist");
        let mbid = Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("id");
        let path = PictureCache::new(dir.path()).keep_picture(&cached, b"jpeg", mbid, unix_now()).expect("kept");
        let wishes = vec![
            ArtistWish { artist: cached, name: "Cached Artist".into() },
            ArtistWish { artist: unknown, name: "Unknown Artist".into() },
        ];
        finder.wish(wishes.clone());
        finder.wish_search(wishes.clone());
        assert!(answers.recv_timeout(Duration::from_millis(300)).is_err(), "nothing is answered");
        assert!(fixtures.asked().is_empty(), "nothing is looked up");
        // Switched on again, a new wish is answered as usual.
        enabled.set(true);
        finder.wish(wishes[..1].to_vec());
        assert_eq!(answers.recv_timeout(Duration::from_secs(5)).expect("an answer"), (cached, Some(path), true));
        assert!(fixtures.asked().is_empty());
    }

    #[test]
    fn turning_pictures_off_abandons_a_lookup_in_progress() {
        use crate::net::{Http, HttpError, HttpResponse};

        struct SwitchingHttp {
            fixtures: Arc<Fixtures>,
            enabled: NetworkSwitch,
        }

        impl Http for SwitchingHttp {
            fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
                let result = self.fixtures.get(url);
                self.enabled.set(false);
                self.enabled.set(true);
                result
            }
        }

        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=query",
            200,
            r#"{"query":{"search":[{"title":"Q7"}]}}"#,
        );
        let enabled = NetworkSwitch::new(true);
        let http = Arc::new(SwitchingHttp { fixtures: fixtures.clone(), enabled: enabled.clone() });
        let gate = Gate::unspaced(http, NetworkSwitch::new(true));
        let dir = tempfile::tempdir().expect("cache directory");
        let cache = PictureCache::new(dir.path());
        let id = Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("id");
        let wish = ArtistWish { artist: ArtistKey::from_mbid(id), name: "Artist".into() };

        assert_eq!(cache.fetch(&gate, &enabled, &wish, false), Err(HttpError::Offline));
        assert_eq!(fixtures.asked().len(), 1);
        assert_eq!(cache.kept(&wish.artist, unix_now()), None);
        assert!(gate.is_on());
    }
}
