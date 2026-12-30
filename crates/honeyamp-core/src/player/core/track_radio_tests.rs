use super::waveform_tests::Player;
use super::*;
use crate::net::playback::Remote;
use crate::player::StreamGrant;

const POSITION: Duration = Duration::from_secs(3);

fn station() -> (Player, EntryId, Remote) {
    let mut player = Player::new();
    let core = &mut player.core;
    core.network.set(true);
    core.gate = Some(Gate::new(Arc::new(crate::net::fixture::Fixtures::default()), core.network.clone()));
    core.playing_library = "music".into();
    core.engine_active = false;
    core.request(Request::StreamGrants(vec![("music".into(), StreamGrant::new([1; 32], 4))]));
    core.engine_active = true;
    core.queue.move_cursor_to(1);
    let anchor = core.shown_entry().unwrap();
    let seed = core.queue.current().unwrap().remote.clone().unwrap();
    core.heard(PendingStart {
        id: core.engine_id(anchor),
        stream: Some(Run::new(seed.clone(), core.engine_id(anchor), String::new())),
        length: None,
        since: Instant::now(),
        shown: None,
    });
    core.listening.as_mut().unwrap().listen.reached(POSITION);
    core.start_position = Some((anchor, POSITION));
    let mut first = (*seed).clone();
    first.id = "night".into();
    first.station_id = Some("wave".into());
    first.radio_cursor = Some("more".into());
    (player, anchor, first)
}

fn open(anchor: EntryId, first: Remote) -> Request {
    Request::TrackRadio { anchor, name: "Wave".into(), first: Arc::new(first) }
}

#[test]
fn track_radio_keeps_the_decoder_and_listen_and_refills_only_the_new_tail() {
    let (mut player, anchor, first) = station();
    let core = &mut player.core;
    let before = core.queue.snapshot();
    let id = core.current_engine_id();
    let source = core.streams.borrow()[&anchor].clone();
    let listen = core.listening.as_ref().unwrap().listen.id;
    core.request(open(anchor, first.clone()));
    let tail = core.queue.entry_id(1).unwrap();
    assert_ne!(tail, anchor);
    assert_eq!(core.engine_upcoming().map(|t| entry_of(&t.id)).collect::<Vec<_>>(), [tail]);
    let mut next = first;
    next.id = "dawn".into();
    let refill = |tail| Request::ContinueLibrary {
        provider: next.provider.clone(),
        digest: next.digest,
        tail,
        tracks: vec![Arc::new(next.clone())],
    };
    core.request(refill(anchor.0));
    assert_eq!(core.queue.len(), 2);
    core.request(refill(tail.0));
    let view = QueueView::new(&core.queue, &core.catalog, core.shown_index());
    assert_eq!(view.current, Some(anchor));
    assert_eq!(view.albums.len(), 1);
    assert_eq!(view.albums[0].title, "Wave");
    assert_eq!(view.albums[0].tracks.len(), 3);
    assert_eq!(core.current_engine_id(), id);
    assert!(Arc::ptr_eq(&core.streams.borrow()[&anchor], &source));
    assert_eq!(core.playback(), Playback::Playing);
    assert_eq!(core.position(), Some(POSITION));
    let listening = &core.listening.as_ref().unwrap().listen;
    assert_eq!((listening.id, listening.heard()), (listen, POSITION));
    core.request(Request::Command(Command::Undo));
    assert_eq!(core.queue.snapshot(), before);
    assert_eq!(core.current_engine_id(), id);
    assert_eq!(core.position(), Some(POSITION));
}

#[test]
fn track_radio_preserves_pause_and_a_skip_rejects_the_late_result() {
    let (mut player, anchor, first) = station();
    let core = &mut player.core;
    core.suspend_stream();
    core.request(open(anchor, first.clone()));
    assert_eq!(core.playback(), Playback::Paused);
    assert_eq!(core.deferred_start, Some((anchor, POSITION)));
    assert!(!core.engine_active);
    core.request(Request::Command(Command::Next));
    let tail = core.queue.entry_id(1).unwrap();
    assert_eq!(core.deferred_start, Some((tail, Duration::ZERO)));
    assert_eq!(core.playback(), Playback::Paused);
    let mut late = first;
    late.id = "late".into();
    core.request(open(anchor, late));
    assert_eq!(core.queue.entry_id(1), Some(tail));
    assert_eq!(core.shown_entry(), Some(tail));
    assert!(!core.engine_active);
}

#[test]
fn track_radio_does_not_cross_a_gapless_switch_to_another_copy() {
    let (mut player, anchor, first) = station();
    let core = &mut player.core;
    let duplicate = core.queue.current().unwrap().clone();
    let index = core.queue.insert_track(duplicate, Placement::Next);
    core.queue.move_cursor_to(index);
    let next = core.queue.entry_id(index).unwrap();
    core.pending_start = Some(PendingStart {
        id: core.engine_id(next),
        stream: None,
        length: None,
        since: Instant::now(),
        shown: Some(anchor),
    });
    let before = core.queue.snapshot();
    core.request(open(anchor, first.clone()));
    core.request(open(next, first));
    assert_eq!(core.queue.snapshot(), before);
    assert_eq!(core.shown_entry(), Some(anchor));
    assert!(core.undo.is_none());
}

#[test]
fn track_radio_ignores_stale_or_unapproved_replies_before_any_side_effect() {
    let (mut player, anchor, first) = station();
    let core = &mut player.core;
    core.pending_resume = Some(PendingResume {
        library: "other".into(),
        queue: core.queue.clone(),
        position: POSITION,
        original_len: core.queue.len(),
    });
    core.state_dirty = false;
    core.queue_dirty = false;
    let before = core.queue.snapshot();
    let mut wrong_provider = first.clone();
    wrong_provider.provider = "other".into();
    let mut wrong_build = first.clone();
    wrong_build.digest = [2; 32];
    let same = core.queue.current().unwrap().remote.clone().unwrap();
    for rejected in
        [wrong_provider, wrong_build, first.clone().in_session(5), first.clone().for_offline(), (*same).clone()]
    {
        core.request(open(anchor, rejected));
    }
    let request = open(anchor, first);
    core.external_session = Some(2);
    core.request(request.clone());
    core.external_session = None;
    core.network.set(false);
    core.request(request.clone());
    core.network.set(true);
    let grants = core.stream_grants.take();
    core.request(request.clone());
    core.stream_grants = grants;
    core.playing_library.clear();
    core.request(request.clone());
    core.playing_library = "music".into();
    core.queue.refresh_remote(1, Arc::new((*same).clone().for_offline()));
    core.request(request.clone());
    core.queue.refresh_remote(1, same);
    core.engine_active = false;
    core.request(request.clone());
    assert_eq!(core.queue.snapshot(), before);
    core.queue.clear();
    core.request(request);
    assert!(core.queue.is_empty());
    assert_eq!(core.playback(), Playback::Stopped);
    assert!(!core.state_dirty && !core.queue_dirty);
    assert!(core.pending_resume.is_some() && core.undo.is_none());
}
