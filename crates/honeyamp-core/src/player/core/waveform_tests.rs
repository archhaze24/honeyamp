use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use super::*;
use crate::net::playback::Remote;
use crate::player::Waveform;
use honeyamp_audio::output::NullSink;

// Hold completed worker messages until after the queue changes. The engine cannot
// advance the test queue on its own, so even a cache hit exercises the same race.
pub(super) struct Player {
    pub(super) core: Core,
    inputs: Receiver<Input>,
    published: Receiver<Arc<Waveform>>,
    _dir: tempfile::TempDir,
}

impl Player {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.wav");
        let mut wav =
            b"RIFF\x64\x06\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x40\x06\0\0"
                .to_vec();
        wav.resize(44 + 1600, 0);
        std::fs::write(&path, wav).unwrap();
        let local = Track { remote: None, path, key: "local".into(), album_key: "album".into() };
        let metadata = serde_json::from_value(serde_json::json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
        }))
        .unwrap();
        let stream = Arc::new(Remote::from_metadata("music".into(), [1; 32], "day".into(), metadata)).queued();
        let (input, inputs) = mpsc::channel();
        let (waves, published) = mpsc::channel();
        let publish: Publish = Arc::new(move |update| {
            if let Update::Waveform(wave) = update {
                waves.send(wave).unwrap();
            }
        });
        let shared = Arc::new(search::SearchShared::new(Some(1)).unwrap());
        let search = search::SearchClient::start(shared, publish.clone()).unwrap();
        let cache_dir = dir.path().join("cache");
        let waveform_dir = cache_dir.join("waveforms");
        let user_store = dir.path().join("user.sqlite");
        let data = UserData::open(&user_store, &publish).unwrap();
        let setup = CoreSetup {
            versions: mpsc::channel().0,
            media_cache: crate::media_cache::MediaCache::new(&cache_dir, 0),
            profile: None,
            search: search.handle().clone(),
            config: Config::default(),
            config_file: None,
            user_store,
            restore_session: false,
            session_interval: Duration::from_secs(30),
            start_timeout: Duration::from_secs(10),
            position_updates: false,
            position: Arc::default(),
            engine: Engine::start(Default::default(), NullSink::new(48000), |_| {}).unwrap(),
            waveforms: WaveformWorker::start(waveform_dir.clone(), 8, Arc::default(), input.clone()).unwrap(),
            waveform_dir,
            waveform_buckets: 8,
            covers: CoverOptions::new(cache_dir.join("covers")),
            cache_dir,
            input,
            jobs: mpsc::channel().0,
            library_thread: LibraryThread {
                handle: std::thread::spawn(|| {}),
                done: mpsc::channel().1,
                stopping: Arc::default(),
            },
            publish,
            network: NetworkSwitch::new(false),
            artist_pictures: NetworkSwitch::new(false),
            gate: None,
        };
        let mut core = Core::new(setup, data);
        core.queue.play_album(vec![local, stream], Some(0)).unwrap();
        core.engine_active = true;
        Self { core, inputs, published, _dir: dir }
    }

    fn local_result(&mut self) -> (Arc<AtomicBool>, Arc<Waveform>) {
        let entry = self.core.shown_entry().unwrap();
        self.core.heard(PendingStart {
            id: self.core.engine_id(entry),
            stream: None,
            length: None,
            since: Instant::now(),
            shown: None,
        });
        let recv = || self.inputs.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(recv(), Input::Peak(_, _)));
        let Input::WaveformReady(cancel, wave) = recv() else { panic!("expected the local waveform") };
        assert_eq!(wave.entry, entry);
        (cancel, wave)
    }

    fn deliver(&mut self, messages: impl IntoIterator<Item = Input>) -> Vec<Arc<Waveform>> {
        for message in messages {
            self.core.input.send(message).unwrap();
        }
        self.core.input.send(Input::Shutdown).unwrap();
        self.core.run(&self.inputs);
        self.published.try_iter().collect()
    }
}

#[test]
fn a_gapless_stream_replaces_the_local_waveform_only_when_heard() {
    let mut player = Player::new();
    let (cancel, local) = player.local_result();
    let core = &mut player.core;
    let entry = core.queue.entry_id(1).unwrap();
    let remote = core.queue.track(1).unwrap().remote.clone().unwrap();
    core.request(Request::Stream(remote.clone(), None));
    assert_eq!(core.shown_entry(), Some(local.entry), "the offline request was refused");
    core.queue.move_cursor_to(1);
    core.pending_start = Some(PendingStart {
        id: core.engine_id(entry),
        stream: Some(Run::new(remote, core.engine_id(entry), String::new())),
        length: None,
        since: Instant::now(),
        shown: Some(local.entry),
    });
    assert_eq!(core.shown_entry(), Some(local.entry));
    assert!(!cancel.load(Ordering::Relaxed));
    core.switch_when_heard();
    assert_eq!(core.shown_entry(), Some(entry));
    assert!(cancel.load(Ordering::Relaxed));
    let stream = Arc::new(Waveform { entry, path: PathBuf::new(), ..(*local).clone() });
    let shown =
        player.deliver([Input::WaveformReady(Arc::default(), stream.clone()), Input::WaveformReady(cancel, local)]);
    assert_eq!(shown, [stream]);
}

#[test]
fn selecting_a_stream_cancels_the_file_before_the_decoder_opens() {
    let mut player = Player::new();
    let (cancel, _) = player.local_result();
    let core = &mut player.core;
    core.gate = Some(Gate::new(Arc::new(crate::net::fixture::Fixtures::default()), NetworkSwitch::new(true)));
    core.next(1);
    assert_eq!(core.awaiting_start, core.queue.entry_id(1));
    assert!(cancel.load(Ordering::Relaxed));
}

#[test]
fn a_deferred_skip_cancels_the_file_but_accepts_the_preloaded_stream() {
    let mut player = Player::new();
    let (cancel, local) = player.local_result();
    player.core.next(1);
    assert!(player.core.deferred_position().is_some());
    assert!(cancel.load(Ordering::Relaxed));
    let entry = player.core.shown_entry().unwrap();
    let stream = Arc::new(Waveform { entry, path: PathBuf::new(), ..(*local).clone() });
    let shown = player.deliver([Input::Preloaded(Arc::default(), stream.clone()), Input::WaveformReady(cancel, local)]);
    assert_eq!(shown, [stream]);
}

#[test]
fn stop_and_queue_end_cancel_local_analysis() {
    for stop in [true, false] {
        let mut player = Player::new();
        let (cancel, _) = player.local_result();
        let core = &mut player.core;
        if stop {
            core.command(Command::Stop, 1);
        } else {
            core.queue.remove(1..2).unwrap();
            core.queue_ended();
        }
        assert!(cancel.load(Ordering::Relaxed));
    }
}

#[test]
fn restarting_the_same_entry_discards_the_first_request_even_on_a_cache_hit() {
    let mut player = Player::new();
    let (old, first) = player.local_result();
    player.core.start_current(Duration::ZERO, true);
    assert!(old.load(Ordering::Relaxed), "cancel before waiting for TrackStarted");
    let (current, second) = player.local_result();
    let shown = player.deliver([Input::WaveformReady(current, second.clone()), Input::WaveformReady(old, first)]);
    assert_eq!(shown.len(), 1);
    assert!(Arc::ptr_eq(&shown[0], &second));
}

#[test]
fn only_the_current_queue_end_releases_a_stream_that_failed_to_start() {
    let mut player = Player::new();
    let core = &mut player.core;
    core.queue.move_cursor_to(1);
    let entry = core.shown_entry().unwrap();
    let source = core.queue.current().unwrap().remote.as_ref().unwrap().source(None);
    let retained = Arc::downgrade(&source);
    core.streams.get_mut().insert(entry, source);
    core.awaiting_start = Some(entry);
    core.queue_ended();
    assert!(retained.upgrade().is_some(), "an earlier run ended");
    core.engine_event(Event::TrackError {
        id: core.engine_id(entry),
        path: PathBuf::new(),
        error: honeyamp_audio::DecodeError::Malformed("bad header".into()),
    });
    core.queue_ended();
    assert!(retained.upgrade().is_none());
}
