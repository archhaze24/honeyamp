//! Edits made in the window, in Settings and through the command dispatcher share one history.

use honeyamp_core::{
    audio::{PlaybackSpeed, dsp::DspProfiles},
    command::sound::SoundCommand,
    sound::{Preset, PresetScope, SoundLibrary, SoundSettings, built_in_presets},
};
use std::sync::Arc;

const MAX_HISTORY: usize = 96;

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    pub settings: SoundSettings,
    pub selected: usize,
    /// Repeating a speed effect restores both independent controls.
    before_effect: Option<(PlaybackSpeed, bool)>,
}

impl Snapshot {
    fn effect(&self) -> bool {
        self.settings.linked && matches!(self.settings.speed.tempo, 1.25 | 0.8)
    }

    fn toggle_effect(&mut self, rate: f32) {
        if self.settings.linked && self.settings.speed.tempo == rate {
            (self.settings.speed, self.settings.linked) = self.before_effect.take().unwrap_or_default();
        } else {
            if !self.effect() {
                self.before_effect = Some((self.settings.speed, self.settings.linked));
            }
            self.settings.linked = true;
            self.settings.speed = PlaybackSpeed::linked(rate);
        }
    }
}

pub(super) struct Session {
    pub library: Arc<SoundLibrary>,
    pub now: Snapshot,
    /// Pending key edits and comparison are audible but never written to disk.
    preview: Option<Snapshot>,
    pub comparing: bool,
    pub output: Option<String>,
    pub rate: u32,
    // Preserve the unassigned sound when the user binds the changes made since connecting.
    original: SoundSettings,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    dragging: bool,
    /// Ignore pointer events from a drag interrupted by a command or a new output.
    pub drag_epoch: u64,
}

impl Session {
    pub fn new(library: SoundLibrary) -> Self {
        let original = library.settings.clone();
        let now = Snapshot { settings: original.clone(), selected: 0, before_effect: None };
        Self {
            library: Arc::new(library),
            now,
            preview: None,
            comparing: false,
            original,
            output: None,
            rate: 48000,
            undo: Vec::new(),
            redo: Vec::new(),
            dragging: false,
            drag_epoch: 0,
        }
    }

    pub fn audible(&self) -> &Snapshot {
        self.preview.as_ref().unwrap_or(&self.now)
    }

    pub fn profiles(&self) -> DspProfiles {
        let mut profiles = self.library.dsp_profiles();
        let current =
            self.output.as_ref().and_then(|id| profiles.outputs.get_mut(id)).unwrap_or(&mut profiles.fallback);
        if let Some(preview) = &self.preview {
            current.settings = preview.settings.dsp();
            current.auto_preamp = preview.settings.eq().auto_preamp;
        }
        if self.comparing {
            current.settings.eq_enabled = false;
            current.settings.compressor.enabled = false;
        }
        profiles
    }

    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn begin(&mut self) {
        self.end_drag();
        self.preview = Some(self.now.clone());
    }

    pub fn adjust(&mut self, command: &SoundCommand) -> Result<(), &'static str> {
        self.adjust_with(|s| command.edit(&mut s.settings, &mut s.selected))
    }

    /// Apply both axes of a pointer gesture to the live edit in one step.
    pub fn adjust_with(
        &mut self,
        edit: impl FnOnce(&mut Snapshot) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let Some(draft) = &mut self.preview else { return Ok(()) };
        let mut next = draft.clone();
        edit(&mut next)?;
        next.settings.update_preamp(self.rate)?;
        *draft = next;
        Ok(())
    }

    pub fn take_preview(&mut self) -> Option<Snapshot> {
        self.preview.take()
    }

    pub fn clear_temporary(&mut self) -> bool {
        let comparing = std::mem::take(&mut self.comparing);
        self.preview.take().is_some() || comparing
    }

    pub fn assigned(&self) -> bool {
        self.library.assigned(self.output.as_deref())
    }

    pub fn connect(&mut self, output: Option<String>, rate: u32) {
        self.end_drag();
        self.clear_temporary();
        self.rate = if rate == 0 { 48000 } else { rate };
        if self.output != output {
            self.original = self.library.settings.clone();
            self.output = output;
            self.now.settings = self.library.for_output(self.output.as_deref());
            self.now.selected = 0;
            self.clear_history();
        }
        let _ = self.now.settings.update_preamp(self.rate);
    }

    pub fn current(&self) -> Option<String> {
        let settings = &self.now.settings;
        let matches = |p: &&Preset| {
            p.mode == settings.mode
                && p.eq.bands == settings.eq().bands
                && p.eq.auto_preamp == settings.eq().auto_preamp
                && (p.eq.auto_preamp || p.eq.preamp_db == settings.eq().preamp_db)
                && p.chain.is_none_or(|chain| {
                    chain.eq_enabled == settings.eq_enabled
                        && chain.mono == settings.mono
                        && chain.compressor == settings.compressor
                        && chain.speed == settings.speed
                        && chain.linked == settings.linked
                })
        };
        let builtin = built_in_presets();
        let mut candidates = self.library.presets.iter().rev().chain(&builtin);
        if let Some(name) = &settings.preset_name
            && candidates.clone().any(|p| p.name == *name && matches(&p))
        {
            return Some(name.clone());
        }
        candidates.find(matches).map(|p| p.name.clone())
    }

    pub(super) fn end_drag(&mut self) {
        self.dragging = false;
        self.drag_epoch = self.drag_epoch.wrapping_add(1);
    }

    fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    fn assign(&mut self, active: bool) -> Result<bool, &'static str> {
        let device = self.output.as_deref().ok_or_else(|| honeyamp_i18n::tr("sound-no-output-id"))?;
        if self.assigned() == active {
            return Ok(false);
        }
        if active {
            let library = Arc::make_mut(&mut self.library);
            library.assign(device, &self.now.settings)?;
            library.settings.clone_from(&self.original);
            library.remember(Some(device), &self.now.settings);
        } else {
            Arc::make_mut(&mut self.library).forget(device);
            self.now.settings = self.library.settings.clone();
            self.now.settings.update_preamp(self.rate)?;
            self.now.selected = 0;
        }
        self.end_drag();
        self.clear_history();
        Ok(true)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn apply(&mut self, preset: &Preset) -> Result<bool, &'static str> {
        self.edit(|s| {
            preset.apply(&mut s.settings)?;
            s.selected = 0;
            Ok(())
        })
    }

    pub fn save(&mut self, name: &str, scope: PresetScope) -> Result<String, &'static str> {
        self.end_drag();
        let library = Arc::make_mut(&mut self.library);
        let name = library.insert(Preset::capture(name, &self.now.settings, scope))?;
        self.now.settings.preset_name = Some(name.clone());
        library.remember(self.output.as_deref(), &self.now.settings);
        Ok(name)
    }

    pub fn command(&mut self, command: &SoundCommand) -> Result<bool, &'static str> {
        use SoundCommand::*;
        match command {
            Nightcore | Daycore => self.edit(|s| {
                s.toggle_effect(if matches!(command, Nightcore) { 1.25 } else { 0.8 });
                Ok(())
            }),
            Assign(enabled) => self.assign(*enabled),
            Preset(name) => self.apply(&self.library.named(name).ok_or_else(|| honeyamp_i18n::tr("sound-no-match"))?),
            Save(scope, name) => self.save(name, *scope).map(|_| true),
            Undo | Redo => {
                let (from, to) = if matches!(command, Undo) {
                    (&mut self.undo, &mut self.redo)
                } else {
                    (&mut self.redo, &mut self.undo)
                };
                let Some(mut prior) = from.pop() else { return Ok(false) };
                prior.settings.update_preamp(self.rate)?;
                to.push(std::mem::replace(&mut self.now, prior));
                self.end_drag();
                Arc::make_mut(&mut self.library).remember(self.output.as_deref(), &self.now.settings);
                Ok(true)
            }
            _ => self.edit(|s| command.edit(&mut s.settings, &mut s.selected)),
        }
    }

    pub fn edit(
        &mut self,
        action: impl FnOnce(&mut Snapshot) -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        self.end_drag();
        self.drag(false, action)
    }

    /// Keep a whole pointer gesture in one undo step. A selection does not change the audio.
    pub fn drag(
        &mut self,
        dragging: bool,
        action: impl FnOnce(&mut Snapshot) -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        let mut next = self.now.clone();
        action(&mut next)?;
        next.settings.validate()?;
        next.settings.update_preamp(self.rate)?;
        if !next.effect() {
            next.before_effect = None;
        }
        let changed = next.settings != self.now.settings;
        if changed {
            if !self.dragging {
                if self.undo.len() == MAX_HISTORY {
                    self.undo.remove(0);
                }
                self.undo.push(self.now.clone());
            }
            self.redo.clear();
            Arc::make_mut(&mut self.library).remember(self.output.as_deref(), &next.settings);
        }
        self.now = next;
        self.dragging = dragging && (changed || self.dragging);
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::sound::Parameter;

    fn command(session: &mut Session, text: &str) {
        let (name, args) = text.split_once(' ').unwrap_or((text, ""));
        session.command(&SoundCommand::parse(name, args).unwrap()).unwrap();
    }

    #[test]
    fn mono_toggles_the_current_mix_and_shares_history_with_dsp() {
        let mut s = Session::new(SoundLibrary::default());
        let original = s.now.settings.clone();
        command(&mut s, "mono");
        assert!(s.now.settings.mono);
        command(&mut s, "mono on");
        command(&mut s, "eq undo");
        assert_eq!(s.now.settings, original);
        command(&mut s, "eq redo");
        assert!(s.now.settings.mono);
        command(&mut s, "mono");
        assert_eq!(s.now.settings, original);
        command(&mut s, "dsp mono on");
        assert!(s.now.settings.mono);
        command(&mut s, "mono off");
        assert_eq!(s.now.settings, original);
    }

    #[test]
    fn resetting_the_active_bank_is_one_undo_step() {
        let mut s = Session::new(SoundLibrary::default());
        command(&mut s, "eq graphic 16");
        command(&mut s, "eq gain 4");
        command(&mut s, "eq parametric");
        command(&mut s, "eq add 6400");
        command(&mut s, "eq gain -3");
        command(&mut s, "eq preamp -8");
        command(&mut s, "dsp mono on");
        let before = s.now.clone();
        command(&mut s, "eq reset");
        assert_eq!(s.now.settings.parametric, SoundSettings::default().parametric);
        assert!(s.now.selected < s.now.settings.parametric.bands.len());
        assert_eq!(s.now.settings.graphic, before.settings.graphic);
        assert!(s.now.settings.mono);
        command(&mut s, "eq undo");
        assert_eq!(s.now.settings, before.settings);
        assert_eq!(s.now.selected, before.selected);

        command(&mut s, "eq graphic");
        command(&mut s, "eq reset");
        assert_eq!(s.now.settings.graphic.bands.len(), 16);
        assert!(s.now.settings.graphic.bands.iter().all(|band| band.gain_db == 0.));
        assert_eq!(s.now.settings.parametric, before.settings.parametric);
        command(&mut s, "eq undo");
        assert_eq!(s.now.settings.graphic, before.settings.graphic);
    }

    #[test]
    fn changing_effects_retains_the_original_speed_including_after_undo() {
        let mut s = Session::new(SoundLibrary::default());
        command(&mut s, "tempo 1.15");
        command(&mut s, "pitch -2");
        let before = s.now.settings.speed;
        command(&mut s, "speed nightcore");
        assert_eq!(s.now.settings.speed, PlaybackSpeed::linked(1.25));
        command(&mut s, "speed daycore");
        assert_eq!(s.now.settings.speed, PlaybackSpeed::linked(0.8));
        command(&mut s, "dsp mono on");
        command(&mut s, "speed daycore");
        assert_eq!(s.now.settings.speed, before);
        assert!(s.now.settings.mono && !s.now.settings.linked);
        command(&mut s, "eq undo");
        command(&mut s, "speed nightcore");
        command(&mut s, "speed nightcore");
        assert_eq!(s.now.settings.speed, before);
        command(&mut s, "rate 1.1");
        command(&mut s, "speed daycore");
        command(&mut s, "speed daycore");
        assert!(s.now.settings.linked);
        assert_eq!(s.now.settings.speed, PlaybackSpeed::linked(1.1));
    }

    #[test]
    fn a_keyboard_edit_and_a_pointer_move_share_one_audition_and_undo_step() {
        let mut s = Session::new(SoundLibrary::default());
        let before = s.now.settings.clone();
        s.begin();
        s.adjust(&Parameter::Q.set(2.).unwrap()).unwrap();
        s.adjust_with(|draft| {
            Parameter::Gain.set(3.).unwrap().edit(&mut draft.settings, &mut draft.selected)?;
            Parameter::Frequency.set(200.).unwrap().edit(&mut draft.settings, &mut draft.selected)
        })
        .unwrap();
        let band = s.audible().settings.eq().bands[0];
        assert_eq!((band.frequency_hz, band.gain_db, band.q), (200., 3., 2.));
        assert_eq!(s.now.settings, before);
        assert!(s.undo.is_empty());
        let edited = s.take_preview().unwrap();
        s.edit(|draft| {
            *draft = edited;
            Ok(())
        })
        .unwrap();
        assert_eq!(s.now.settings.eq().bands[0], band);
        command(&mut s, "eq undo");
        assert_eq!(s.now.settings, before);
        assert!(s.undo.is_empty());
    }

    #[test]
    fn audition_is_local_to_the_connected_output_and_leaves_history_and_storage_untouched() {
        let mut s = Session::new(SoundLibrary::default());
        s.connect(Some("headphones".into()), 48000);
        for line in ["eq on", "dsp mono on", "compressor on", "eq assign on", "eq gain 4", "eq undo"] {
            command(&mut s, line);
        }
        let saved = s.library.clone();
        s.begin();
        for gain in [1., 2., 3.] {
            s.adjust(&Parameter::Gain.set(gain).unwrap()).unwrap();
        }
        assert_eq!(s.profiles().outputs["headphones"].settings.bands[0].gain_db, 3.);
        assert_eq!(s.profiles().fallback.settings.bands[0].gain_db, 0.);
        assert!(Arc::ptr_eq(&saved, &s.library));
        s.comparing = true;
        let profiles = s.profiles();
        let out = &profiles.outputs["headphones"].settings;
        assert!(out.mono && !out.eq_enabled && !out.compressor.enabled);
        assert!(profiles.fallback.settings.compressor.enabled);
        assert!(s.clear_temporary());
        assert_eq!(s.profiles(), saved.dsp_profiles());
        assert!(s.can_redo());
        command(&mut s, "eq redo");
        assert_eq!(s.now.settings.eq().bands[0].gain_db, 4.);
    }

    #[test]
    fn choosing_between_equal_presets_survives_undo_and_a_restart() {
        let mut session = Session::new(SoundLibrary::default());
        command(&mut session, "eq preset Afterglow");
        command(&mut session, "eq save Radio");
        command(&mut session, "dsp save Night ride");
        assert_eq!(session.current().as_deref(), Some("Night ride"));
        let before = session.now.settings.dsp();
        command(&mut session, "eq preset Radio");
        assert_eq!(session.current().as_deref(), Some("Radio"));
        assert_eq!(session.now.settings.dsp(), before);
        command(&mut session, "eq undo");
        assert_eq!(session.current().as_deref(), Some("Night ride"));
        command(&mut session, "eq redo");
        let mut session = Session::new((*session.library).clone());
        assert_eq!(session.current().as_deref(), Some("Radio"));
        command(&mut session, "eq preset afterglow");
        assert_eq!(session.current().as_deref(), Some("Afterglow"));
        command(&mut session, "eq gain -2");
        assert_eq!(session.current(), None);
        command(&mut session, "eq undo");
        assert_eq!(session.current().as_deref(), Some("Afterglow"));
    }

    #[test]
    fn saved_names_follow_each_output_only_while_their_controls_match() {
        let mut session = Session::new(SoundLibrary::default());
        command(&mut session, "eq preset Afterglow");
        session.connect(Some("usb".into()), 44100);
        command(&mut session, "eq save Radio");
        command(&mut session, "eq assign on");
        command(&mut session, "dsp save Night ride");
        command(&mut session, "eq save Radio");
        assert_eq!(session.current().as_deref(), Some("Radio"));
        session.connect(None, 48000);
        assert_eq!(session.current().as_deref(), Some("Afterglow"));
        session.connect(Some("usb".into()), 96000);
        assert_eq!(session.current().as_deref(), Some("Radio"));
        command(&mut session, "eq preset Night ride");
        command(&mut session, "compressor on");
        assert_eq!(session.current().as_deref(), Some("Radio"));
        Arc::make_mut(&mut session.library).presets.clear();
        assert_eq!(session.current().as_deref(), Some("Afterglow"));
    }

    #[test]
    fn binding_never_applies_a_headphone_curve_to_the_speakers() {
        let mut session = Session::new(SoundLibrary::default());
        command(&mut session, "eq gain 2");
        session.connect(Some("headphones".into()), 44100);
        command(&mut session, "eq gain -6");
        command(&mut session, "rate 1.25");
        command(&mut session, "eq assign on");
        command(&mut session, "eq gain -7");
        session.connect(Some("speakers".into()), 48000);
        assert_eq!(session.now.settings.eq().bands[0].gain_db, 2.);
        assert_eq!(session.now.settings.speed.tempo, 1.25);
        assert!(!session.can_undo());
        session.connect(Some("headphones".into()), 48000);
        assert_eq!(session.now.settings.eq().bands[0].gain_db, -7.);
        command(&mut session, "eq assign off");
        assert_eq!(session.now.settings.eq().bands[0].gain_db, 2.);
        assert!(!session.assigned());
    }

    #[test]
    fn a_preset_or_device_change_ends_the_pointer_gesture_before_the_next_edit() {
        let mut session = Session::new(SoundLibrary::default());
        command(&mut session, "eq preset Afterglow");
        let start = session.now.settings.clone();
        let epoch = session.drag_epoch;
        for gain in [1., 3., 6.] {
            session.drag(true, |s| Parameter::Gain.set(gain).unwrap().edit(&mut s.settings, &mut s.selected)).unwrap();
        }
        assert_eq!(session.drag_epoch, epoch);
        let moved = session.now.settings.clone();
        command(&mut session, "eq preset Warm bass");
        assert_ne!(session.drag_epoch, epoch);
        assert!(!session.dragging);
        command(&mut session, "eq undo");
        assert_eq!(session.now.settings, moved);
        command(&mut session, "eq undo");
        assert_eq!(session.now.settings, start);
        session.drag(true, |s| Parameter::Gain.set(2.).unwrap().edit(&mut s.settings, &mut s.selected)).unwrap();
        let epoch = session.drag_epoch;
        session.connect(Some("usb".into()), 44100);
        assert_ne!(session.drag_epoch, epoch);
        assert!(!session.dragging);
        assert!(!session.can_undo());
    }

    #[test]
    fn a_pointer_drag_has_one_undo_and_invalid_edits_leave_it_intact() {
        let mut session = Session::new(SoundLibrary::default());
        let original = session.now.settings.clone();
        for level in 1..=8 {
            session
                .drag(level < 8, |s| Parameter::Gain.set(level as f32).unwrap().edit(&mut s.settings, &mut s.selected))
                .unwrap();
        }
        let edited = session.now.settings.clone();
        assert_ne!(original, edited);
        assert!(session.command(&SoundCommand::Select(99)).is_err());
        command(&mut session, "eq undo");
        assert_eq!(session.now.settings, original);
        assert!(!session.can_undo());
        command(&mut session, "eq redo");
        assert_eq!(session.now.settings, edited);
        command(&mut session, "eq undo");
        command(&mut session, "eq band 2");
        assert!(session.can_redo());
        command(&mut session, "pitch 1");
        assert!(!session.can_redo());
    }
}
