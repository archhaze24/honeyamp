//! One worker for speculative streams and cached peaks of the paused entry.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, RecvTimeoutError, Sender},
};
use std::time::Duration;

use super::Input;
use crate::config::NetworkConfig;
use crate::net::{
    Gate,
    playback::{Remote, preload_delay},
};
use crate::queue::{EntryId, Queue, Repeat};

#[derive(Clone)]
pub(super) struct Job {
    item: Arc<Remote>,
    wave: Option<EntryId>,
    cached_only: bool,
}

impl PartialEq for Job {
    fn eq(&self, other: &Self) -> bool {
        self.wave == other.wave
            && self.cached_only == other.cached_only
            && self.item.offline_only() == other.item.offline_only()
            && same(&self.item, &other.item)
    }
}

fn same(a: &Remote, b: &Remote) -> bool {
    a.provider == b.provider && a.digest == b.digest && a.session == b.session && a.id == b.id
}

pub(super) fn plan(
    queue: &Queue,
    repeat: Repeat,
    deferred: bool,
    network: &NetworkConfig,
    enabled: impl Fn(&Remote) -> bool,
) -> Vec<Job> {
    let Some(current) = queue.current_index() else { return Vec::new() };
    let playing = queue.current().and_then(|track| track.remote.as_ref());
    let mut jobs: Vec<Job> = Vec::new();
    if network.data_saver && (!deferred || !network.stream_analysis) {
        return jobs;
    }
    let ahead = if network.data_saver { 0 } else { 3 };
    for index in std::iter::once(current).chain(queue.successors(repeat).take(ahead)) {
        let Some(item) = queue.track(index).and_then(|track| track.remote.as_ref()) else { continue };
        if item.offline_only()
            || item.sequential
            || item.buffered
            || !enabled(item)
            || (!deferred && playing.is_some_and(|p| same(p, item)))
            || jobs.iter().any(|job| same(&job.item, item))
        {
            continue;
        }
        let wave = if index == current && network.stream_analysis { queue.entry_id(index) } else { None };
        jobs.push(Job { item: item.clone(), wave, cached_only: false });
    }
    jobs
}

struct Batch {
    jobs: Vec<Job>,
    gate: Gate,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Worker {
    sender: Option<Sender<Batch>>,
    jobs: Vec<Job>,
    cancel: Arc<AtomicBool>,
}

impl Worker {
    pub(super) fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.jobs.clear();
    }

    pub(super) fn schedule(
        &mut self,
        mut jobs: Vec<Job>,
        waveform: Option<(Arc<Remote>, EntryId)>,
        gate: Option<Gate>,
        input: &Sender<Input>,
    ) {
        let gate = if jobs.is_empty() { gate } else { gate.and_then(Gate::for_preload) };
        // Normal stream analysis checks the saved waveform first. Otherwise
        // try just the local lookup without replacing any audio preloads.
        if let Some((item, entry)) = waveform
            && !jobs.iter().any(|job| job.wave == Some(entry))
        {
            jobs.insert(0, Job { item, wave: Some(entry), cached_only: true });
        }
        if self.jobs == jobs {
            return;
        }
        self.cancel();
        let Some(gate) = gate.filter(|_| !jobs.is_empty()) else { return };
        if self.sender.is_none() {
            let (tx, rx) = mpsc::channel();
            let input = input.clone();
            if std::thread::Builder::new().name("ha-preload".into()).spawn(move || run(rx, input)).is_err() {
                return;
            }
            self.sender = Some(tx);
        }
        self.cancel = Arc::default();
        self.jobs = jobs.clone();
        let batch = Batch { jobs, gate, cancel: self.cancel.clone() };
        let _ = self.sender.as_ref().unwrap().send(batch);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run(rx: Receiver<Batch>, input: Sender<Input>) {
    let Ok(mut batch) = rx.recv() else { return };
    'batch: loop {
        'jobs: for job in &batch.jobs {
            if job.cached_only {
                if !batch.cancel.load(Ordering::Acquire)
                    && let Some(entry) = job.wave
                    && let Some(wave) = job.item.source(Some(batch.gate.clone())).saved_waveform(entry)
                {
                    let _ = input.send(Input::Preloaded(batch.cancel.clone(), Arc::new(wave)));
                }
                continue;
            }
            // Debounce skips and leave time for playback to open or seek first.
            loop {
                if batch.cancel.load(Ordering::Acquire) || !batch.gate.is_on() {
                    break 'jobs;
                }
                let delay = Duration::from_millis(500).max(preload_delay());
                match rx.recv_timeout(delay) {
                    Ok(next) => {
                        batch = next;
                        continue 'batch;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) if preload_delay().is_zero() => break,
                    Err(RecvTimeoutError::Timeout) => (),
                }
            }
            if batch.cancel.load(Ordering::Acquire) || !batch.gate.is_on() {
                break;
            }
            let source = job.item.source(Some(batch.gate.clone()));
            if let Some(wave) = source.preload(batch.cancel.clone(), job.wave) {
                let _ = input.send(Input::Preloaded(batch.cancel.clone(), Arc::new(wave)));
            }
        }
        let Ok(next) = rx.recv() else { return };
        batch = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Shuffle;

    #[test]
    fn buffered_tracks_do_not_start_a_speculative_get() {
        let tracks = ["a", "b"].map(|id| {
            let metadata = serde_json::from_value(serde_json::json!({
                "artist":"Sky","album":"Blue","title":"Day","extension":"mp3","duration_ms":10000,
                "buffered":true
            }))
            .unwrap();
            Arc::new(Remote::from_metadata("music".into(), [1; 32], id.into(), metadata)).queued()
        });
        let mut queue = Queue::new();
        queue.play_album(tracks.into(), Some(0)).unwrap();
        for data_saver in [false, true] {
            for deferred in [false, true] {
                let settings = NetworkConfig { data_saver, ..Default::default() };
                assert!(plan(&queue, Repeat::Off, deferred, &settings, |_| true).is_empty());
            }
        }
    }

    #[test]
    fn offline_queue_neither_preloads_nor_moves_to_a_new_account() {
        let metadata = serde_json::from_value(serde_json::json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
        }))
        .unwrap();
        let track = Remote::from_metadata("music".into(), [1; 32], "a".into(), metadata).in_session(3).for_offline();
        let restored: Remote = serde_json::from_value(serde_json::to_value(&track).unwrap()).unwrap();
        assert!(restored.offline_only());
        let mut queue = Queue::new();
        queue.play_album(vec![Arc::new(restored).queued()], Some(0)).unwrap();
        assert!(plan(&queue, Repeat::Off, true, &NetworkConfig::default(), |_| true).is_empty());
        let grant = crate::player::StreamGrant::new([1; 32], 4);
        assert!(!queue.upgrade_streams(&[("music".into(), grant.clone())].into()));
        let item = queue.current().unwrap().remote.as_ref().unwrap();
        assert_eq!(item.session, Some(3));
        assert!(!grant.allows(item));
    }

    #[test]
    fn preload_follows_shuffle_and_repeat_and_skips_duplicate_or_denied_items() {
        let tracks = ["a", "b", "c", "b", "d", "e"].map(|id| {
            let metadata = serde_json::from_value(serde_json::json!({
                "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
            }))
            .unwrap();
            Arc::new(Remote::from_metadata("music".into(), [1; 32], id.into(), metadata)).queued()
        });
        let mut queue = Queue::new();
        queue.play_album(tracks.into(), Some(0)).unwrap();
        let ids = |jobs: Vec<Job>| jobs.into_iter().map(|job| job.item.id.clone()).collect::<Vec<_>>();
        let mut network = NetworkConfig::default();
        assert_eq!(ids(plan(&queue, Repeat::Off, false, &network, |_| true)), ["b", "c"]);
        assert!(plan(&queue, Repeat::One, false, &network, |_| true).is_empty());
        let mut saved = queue.snapshot();
        saved.shuffle = Shuffle::Tracks;
        saved.order = vec![0, 5, 4, 2, 1, 3];
        let queue = Queue::from_snapshot(saved, fastrand::Rng::new()).unwrap();
        let jobs = plan(&queue, Repeat::Off, true, &network, |item| item.id != "d");
        assert_eq!(jobs[0].wave, queue.entry_id(0));
        assert!(jobs[1..].iter().all(|job| job.wave.is_none()));
        assert_eq!(ids(jobs), ["a", "e", "c"]);
        network.stream_analysis = false;
        let jobs = plan(&queue, Repeat::Off, true, &network, |_| true);
        assert!(jobs.iter().all(|job| job.wave.is_none()));
        assert_eq!(ids(jobs), ["a", "e", "d", "c"]);
    }
}
