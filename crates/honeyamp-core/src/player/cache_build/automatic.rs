//! Automatic builds share the manual builder. The player owns the next pass.
//! While a build runs, more scans only extend that pass.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use honeyamp_library::{AlbumId, AlbumKey, ScanOutcome};

use crate::catalog::Catalog;
use crate::net::Gate;

const QUIET: Duration = Duration::from_secs(2);
const LARGE: usize = 100;

/// Album positions can change several times before the last scan in a burst.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    Albums(HashSet<AlbumKey>),
}

impl Scope {
    pub(crate) fn changed(outcome: &ScanOutcome) -> Self {
        if outcome.previous.roots != outcome.library.roots {
            return Self::All;
        }
        let changes = &outcome.changes;
        // The library diff includes albums with any changed track. A removed
        // copy may also expose an existing copy in a different root.
        let keys = changes
            .albums_added
            .iter()
            .chain(changes.albums_changed.iter().map(|(_, new)| new))
            .filter_map(|&id| outcome.library.album(id))
            .chain(changes.albums_removed.iter().filter_map(|&id| outcome.previous.album(id)))
            .map(|album| album.key)
            .collect();
        Self::Albums(keys)
    }

    fn albums(&self, catalog: &Catalog) -> Vec<AlbumId> {
        let mut albums = match self {
            Self::All => catalog.albums().to_vec(),
            Self::Albums(keys) => {
                let mut ids = keys.iter().filter_map(|&key| catalog.album(key)).collect::<Vec<_>>();
                ids.sort_unstable();
                ids
            }
        };
        albums.retain(|&id| {
            catalog
                .library()
                .album(id)
                .is_some_and(|album| catalog.available_roots().get(album.root as usize).copied().unwrap_or(true))
        });
        albums
    }
}

#[derive(Default)]
pub(crate) struct Settings {
    pub(crate) enabled: bool,
    pub(crate) on_battery: bool,
    pub(crate) data_saver: bool,
}

#[derive(Default, Clone, Copy)]
struct Access {
    local: bool,
    lyrics: bool,
    pictures: bool,
}

#[derive(Default)]
pub(crate) struct Schedule {
    pub(crate) settings: Settings,
    pub(crate) scanning: bool,
    ready: bool,
    access: Access,
    stopped: bool,
    pub(crate) waiting_for_power: bool,
    pending: Option<Scope>,
    due: Option<Instant>,
}

impl Schedule {
    pub(crate) fn refresh(
        &mut self,
        setup_complete: bool,
        gate: Option<&Gate>,
        show_pictures: bool,
        running: Option<&Plan>,
        now: Instant,
    ) {
        let local = self.settings.enabled && setup_complete;
        let online = gate.filter(|_| local && !self.settings.data_saver);
        let old = self.access;
        self.access = Access {
            local,
            lyrics: online.is_some_and(Gate::lyrics_allowed),
            pictures: show_pictures && online.is_some_and(Gate::pictures_allowed),
        };
        if !local {
            self.stop();
            if let Some(plan) = running {
                plan.cancel();
            }
            return;
        }
        if let Some(plan) = running {
            plan.power_changed(self.settings.on_battery);
            if self.settings.data_saver {
                plan.stop_network.store(true, Ordering::Release);
            }
        }
        let reduced = (old.lyrics && !self.access.lyrics) || (old.pictures && !self.access.pictures);
        if !self.settings.on_battery || reduced {
            self.waiting_for_power = false;
        }
        if !old.local {
            self.stopped = false;
        }
        let gained = (self.access.lyrics && !old.lyrics) || (self.access.pictures && !old.pictures);
        if self.ready && !self.stopped && (!old.local || gained) {
            self.queue(Scope::All, now);
        }
    }

    /// The first completed scan also recovers unfinished work from an earlier
    /// session. Later identical scans do not wake the builder.
    pub(crate) fn scanned(&mut self, changed: Scope, now: Instant) {
        self.scanning = false;
        let first = !self.ready;
        self.ready = true;
        if !self.access.local
            || (first && self.stopped)
            || (!first && matches!(&changed, Scope::Albums(keys) if keys.is_empty()))
        {
            return;
        }
        self.stopped = false;
        self.queue(if first { Scope::All } else { changed }, now);
    }

    fn queue(&mut self, scope: Scope, now: Instant) {
        match (&mut self.pending, scope) {
            (Some(Scope::All), _) => {}
            (Some(Scope::Albums(keys)), Scope::Albums(more)) => keys.extend(more),
            (_, scope) => self.pending = Some(scope),
        }
        self.due = Some(now + QUIET);
    }

    /// A stop also cancels a debounced or battery-deferred pass. Power and
    /// permission changes alone cannot undo a listener's stop.
    pub(crate) fn stop(&mut self) {
        self.clear_pending();
        self.stopped = true;
    }

    /// A full manual pass covers work that was still waiting for its turn.
    pub(crate) fn clear_pending(&mut self) {
        self.pending = None;
        self.due = None;
        self.waiting_for_power = false;
    }

    pub(crate) fn due(&self) -> Option<Instant> {
        self.due.filter(|_| !self.waiting_for_power && !self.scanning)
    }

    pub(crate) fn take(&mut self, now: Instant) -> Option<Arc<Plan>> {
        if now < self.due()? {
            return None;
        }
        self.due = None;
        Some(Arc::new(Plan {
            scope: self.pending.take()?,
            access: self.access,
            power: Mutex::new(Power { on_battery: self.settings.on_battery, ..Default::default() }),
            stop: Arc::default(),
            stop_network: Arc::default(),
        }))
    }

    pub(crate) fn finished(&mut self, plan: &Plan, now: Instant) {
        if !self.stopped && self.access.local && plan.power.lock().unwrap_or_else(PoisonError::into_inner).paused {
            self.waiting_for_power = self.settings.on_battery;
            self.queue(plan.scope.clone(), now);
        }
    }
}

/// The survey and power events can finish in either order. The first side
/// to see both conditions cancels the build, including any active decode.
#[derive(Default)]
struct Power {
    on_battery: bool,
    large: bool,
    paused: bool,
}

pub(crate) struct Plan {
    scope: Scope,
    access: Access,
    power: Mutex<Power>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) stop_network: Arc<AtomicBool>,
}

impl Plan {
    pub(super) fn albums(&self, catalog: &Catalog) -> Vec<AlbumId> {
        self.scope.albums(catalog)
    }

    pub(super) fn lyrics(&self) -> bool {
        self.access.lyrics
    }

    pub(super) fn pictures(&self) -> bool {
        self.access.pictures
    }

    pub(super) fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
        self.stop_network.store(true, Ordering::Release);
    }

    fn power_changed(&self, on_battery: bool) {
        let mut power = self.power.lock().unwrap_or_else(PoisonError::into_inner);
        power.on_battery = on_battery;
        if power.large && on_battery {
            power.paused = true;
            self.cancel();
        }
    }

    pub(super) fn surveyed(&self, missing: usize) {
        let mut power = self.power.lock().unwrap_or_else(PoisonError::into_inner);
        power.large = missing >= LARGE;
        if power.large && power.on_battery {
            power.paused = true;
            self.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{NetworkPermissions, NetworkSwitch, fixture::Fixtures};
    use crate::testlib::{self, AlbumSpec};

    fn enabled(now: Instant) -> Schedule {
        let mut schedule = Schedule::default();
        schedule.settings.enabled = true;
        schedule.refresh(true, None, true, None, now);
        schedule
    }

    #[test]
    fn setup_and_first_scan_are_both_required_in_either_order() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.scanned(Scope::All, now);
        schedule.refresh(true, None, true, None, now);
        assert_eq!(schedule.due(), None);
        schedule.settings.enabled = true;
        schedule.refresh(false, None, true, None, now);
        assert_eq!(schedule.due(), None);
        schedule.refresh(true, None, true, None, now);
        assert_eq!(schedule.take(now + QUIET).unwrap().scope, Scope::All);

        let mut schedule = enabled(now);
        assert_eq!(schedule.due(), None);
        schedule.scanned(Scope::Albums(HashSet::new()), now);
        assert_eq!(schedule.take(now + QUIET).unwrap().scope, Scope::All);
        schedule.scanned(Scope::Albums(HashSet::new()), now);
        assert_eq!(schedule.due(), None);
    }

    #[test]
    fn scan_bursts_coalesce_by_album_and_resolve_against_the_latest_catalog() {
        let now = Instant::now();
        let mut schedule = enabled(now);
        schedule.scanned(Scope::All, now);
        let _ = schedule.take(now + QUIET).unwrap();
        let catalog = testlib::library(&[
            AlbumSpec::new("One", "First", 2024),
            AlbumSpec::new("Two", "Second", 2025),
            AlbumSpec::new("Three", "Third", 2026),
        ]);
        let keys = &catalog.library().albums;
        let now = now + QUIET;
        schedule.scanned(Scope::Albums(HashSet::from([keys[0].key])), now);
        schedule.scanned(Scope::Albums(HashSet::from([keys[2].key])), now + QUIET / 2);
        assert!(schedule.take(now + QUIET).is_none());
        let plan = schedule.take(now + QUIET * 2).unwrap();
        assert_eq!(plan.albums(&catalog), [AlbumId(0), AlbumId(2)]);
        let away = Catalog::with_available_roots(catalog.library().clone(), Arc::from([false]));
        assert!(plan.albums(&away).is_empty());
    }

    #[test]
    fn large_build_waits_for_power_before_or_during_work_and_stop_forgets_it() {
        for already_on_battery in [true, false] {
            let now = Instant::now();
            let mut schedule = enabled(now);
            schedule.settings.on_battery = already_on_battery;
            schedule.scanned(Scope::All, now);
            let plan = schedule.take(now + QUIET).unwrap();
            plan.surveyed(LARGE);
            assert_eq!(plan.stop.load(Ordering::Acquire), already_on_battery);
            schedule.settings.on_battery = true;
            schedule.refresh(true, None, true, Some(&plan), now);
            assert!(plan.stop.load(Ordering::Acquire));
            assert!(plan.stop_network.load(Ordering::Acquire));
            schedule.finished(&plan, now);
            assert_eq!(schedule.due(), None);
            schedule.settings.on_battery = false;
            schedule.refresh(true, None, true, None, now);
            let resumed = schedule.take(now + QUIET).unwrap();
            assert!(!resumed.stop.load(Ordering::Acquire));
            resumed.surveyed(LARGE);
            schedule.settings.on_battery = true;
            schedule.refresh(true, None, true, Some(&resumed), now);
            schedule.stop();
            schedule.finished(&resumed, now);
            schedule.settings.on_battery = false;
            schedule.refresh(true, None, true, None, now);
            assert_eq!(schedule.due(), None);
        }
    }

    #[test]
    fn saver_interrupts_only_network_jobs_and_grants_wake_the_queue_once() {
        let now = Instant::now();
        let permissions = NetworkPermissions::new(true, false);
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(true))
            .with_permissions(permissions.clone());
        let mut schedule = enabled(now);
        schedule.settings.on_battery = true;
        schedule.refresh(true, Some(&gate), true, None, now);
        schedule.scanned(Scope::All, now);
        let plan = schedule.take(now + QUIET).unwrap();
        plan.surveyed(LARGE - 1);
        assert!(plan.lyrics() && !plan.pictures());
        schedule.settings.data_saver = true;
        schedule.refresh(true, Some(&gate), true, Some(&plan), now);
        assert!(plan.stop_network.load(Ordering::Acquire));
        assert!(!plan.stop.load(Ordering::Acquire));
        schedule.finished(&plan, now);
        assert_eq!(schedule.due(), None);
        permissions.set(true, true);
        schedule.refresh(true, Some(&gate), true, None, now);
        assert_eq!(schedule.due(), None);
        schedule.settings.data_saver = false;
        schedule.refresh(true, Some(&gate), false, None, now);
        assert!(!schedule.take(now + QUIET).unwrap().pictures());
        schedule.refresh(true, Some(&gate), true, None, now);
        let plan = schedule.take(now + QUIET).unwrap();
        assert!(plan.lyrics() && plan.pictures());
        schedule.refresh(true, Some(&gate), true, Some(&plan), now);
        assert_eq!(schedule.due(), None);
        schedule.settings.enabled = false;
        schedule.refresh(true, Some(&gate), true, Some(&plan), now);
        assert!(plan.stop.load(Ordering::Acquire));
    }
}
