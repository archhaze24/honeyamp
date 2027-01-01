use super::{Action, Data, Model, Preset};
use honeyamp_core::sound::built_in_presets;
use honeyamp_i18n::tr;
use honeyamp_search::{MAX_QUERY_CHARS, fold};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    All,
    Mine,
    BuiltIn,
    AutoEq,
}

impl Filter {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Mine, Self::BuiltIn, Self::AutoEq];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => tr("sound-all"),
            Self::Mine => tr("sound-mine"),
            Self::BuiltIn => tr("sound-built-in"),
            Self::AutoEq => "AutoEq",
        }
    }

    fn includes(self, source: Self) -> bool {
        self == Self::All || self == source
    }
}

/// Keep measurement identities separate even when model names are identical.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Mine(usize),
    BuiltIn(usize),
    Model(usize),
}

pub(super) struct Results {
    pub mine: Vec<Preset>,
    pub built_in: Vec<Preset>,
    pub models: Vec<Model>,
    pub recognized: Vec<bool>,
    pub visible: Vec<Item>,
    pub selected: usize,
    pub filter: Filter,
    pub loading: bool,
    pub current: String,
    pub device: String,
    query: String,
    pub navigated: bool,
}

impl Results {
    pub fn new(query: &str) -> Self {
        let mut results = Self {
            mine: Vec::new(),
            built_in: built_in_presets(),
            models: Vec::new(),
            recognized: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            filter: Filter::All,
            loading: false,
            current: String::new(),
            device: String::new(),
            query: String::new(),
            navigated: false,
        };
        results.search(query);
        results
    }

    /// Keep a snapshot for the virtual list and key events between renders.
    /// Search only on an edit or a change to the collection or output.
    pub fn sync(&mut self, data: &Data<'_>) -> bool {
        data.current.clone_into(&mut self.current);
        let mine_changed = self.mine != data.library.presets;
        let loaded = self.loading && !data.loading;
        self.loading = data.loading;
        let models_changed = self.models.len() != data.models.len() || (loaded && self.models != data.models);
        let recognize = models_changed || self.device != data.device;
        if !mine_changed && !recognize {
            return false;
        }
        // A late catalogue can insert device matches above a row the user
        // chose. Keep that exact measurement or preset under Enter and Delete.
        let previous = self.selected;
        let choice = self.selected().and_then(|item| match item {
            Item::Mine(i) if mine_changed => {
                data.library.presets.iter().position(|p| p.name == self.mine[i].name).map(Item::Mine)
            }
            Item::Model(i) if models_changed => data.models.iter().position(|m| m == &self.models[i]).map(Item::Model),
            _ => Some(item),
        });
        if mine_changed {
            self.mine.clone_from(&data.library.presets);
        }
        if models_changed {
            data.models.clone_into(&mut self.models);
        }
        if recognize {
            data.device.clone_into(&mut self.device);
            self.recognized =
                self.models.iter().map(|m| !self.device.is_empty() && m.recognizes(&self.device)).collect();
        }
        self.refresh();
        if self.navigated {
            let at = choice.and_then(|item| self.visible.iter().position(|&i| i == item));
            self.select(at.unwrap_or(previous));
        }
        true
    }

    pub fn search(&mut self, query: &str) {
        self.navigated = false;
        self.query = query.trim().chars().take(MAX_QUERY_CHARS).collect();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.visible.clear();
        self.selected = 0;
        let query = fold(&self.query);
        let matches = |p: &Preset| {
            if query.is_empty() {
                return true;
            }
            let name = fold(&p.name).replace(' ', "");
            query.split_whitespace().all(|word| name.contains(word))
        };
        if self.filter.includes(Filter::AutoEq) {
            for (index, model) in self.models.iter().enumerate() {
                if self.recognized[index]
                    && (self.query.is_empty() || self.device == self.query || model.matches(&self.query))
                {
                    self.visible.push(Item::Model(index));
                }
            }
        }
        if self.filter.includes(Filter::Mine) {
            for (index, preset) in self.mine.iter().enumerate().rev() {
                if matches(preset) {
                    self.visible.push(Item::Mine(index));
                }
            }
        }
        if self.filter.includes(Filter::BuiltIn) {
            for (index, preset) in self.built_in.iter().enumerate() {
                if matches(preset) {
                    self.visible.push(Item::BuiltIn(index));
                }
            }
        }
        if self.filter.includes(Filter::AutoEq) {
            for (index, model) in self.models.iter().enumerate() {
                if !self.recognized[index] && (self.query.is_empty() || model.matches(&self.query)) {
                    self.visible.push(Item::Model(index));
                }
            }
        }
    }

    pub fn step(&mut self, down: bool) {
        let last = self.visible.len().saturating_sub(1);
        let next = match (down, self.selected) {
            (false, 0) => last,
            (false, i) => i - 1,
            (true, i) if i < last => i + 1,
            (true, _) => 0,
        };
        self.select(next);
    }

    pub fn select(&mut self, index: usize) {
        self.navigated = !self.visible.is_empty();
        self.selected = index.min(self.visible.len().saturating_sub(1));
    }

    pub fn selected(&self) -> Option<Item> {
        self.visible.get(self.selected).copied()
    }

    pub fn choose(&self) -> Action {
        match self.selected() {
            Some(Item::Mine(index)) => Action::Apply(self.mine[index].clone()),
            Some(Item::BuiltIn(index)) => Action::Apply(self.built_in[index].clone()),
            Some(Item::Model(index)) if !self.loading => Action::Download(self.models[index].clone()),
            _ => Action::Handled,
        }
    }

    pub fn delete(&self) -> Action {
        match self.selected() {
            Some(Item::Mine(index)) => Action::Delete(self.mine[index].name.clone()),
            _ => Action::Handled,
        }
    }

    pub fn can_fetch(&self) -> bool {
        self.models.is_empty() && !self.loading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::sound::{PresetScope, SoundLibrary};

    #[test]
    fn stepping_wraps_inside_the_filtered_results_and_never_activates() {
        let mut results = Results::new("");
        let last = results.visible.len() - 1;
        assert!(last > 0);
        results.step(false);
        assert_eq!(results.selected, last);
        results.step(true);
        assert_eq!(results.selected, 0);
        results.search("no such preset");
        results.step(true);
        results.step(false);
        assert!(results.selected().is_none());
        assert_eq!(results.selected, 0);
    }

    #[test]
    fn saved_presets_match_across_spacing_and_can_be_removed_only_in_their_own_list() {
        let mut library = SoundLibrary::default();
        let preset = Preset::capture("My Café HX-42", &library.settings, PresetScope::Chain);
        library.presets.push(preset.clone());
        let mut rows = Results::new("hx42 cafe");
        let data = Data { library: &library, models: &[], loading: false, device: "", current: "" };
        assert!(rows.sync(&data));
        assert!(!rows.sync(&data));
        assert_eq!(rows.visible, [Item::Mine(0)]);
        assert!(matches!(rows.choose(), Action::Apply(p) if p == preset));
        assert!(matches!(rows.delete(), Action::Delete(name) if name == preset.name));
        rows.filter = Filter::BuiltIn;
        rows.search("bass");
        assert!(matches!(rows.choose(), Action::Apply(_)));
        assert!(matches!(rows.delete(), Action::Handled));
        rows.filter = Filter::AutoEq;
        rows.search("");
        assert!(rows.can_fetch());
        assert!(matches!(rows.choose(), Action::Handled));
        rows.sync(&Data { loading: true, ..data });
        assert!(!rows.can_fetch());
    }

    #[test]
    fn device_matches_come_first_and_downloads_keep_the_selected_measurement() {
        use honeyamp_core::net::{Http, HttpError, HttpResponse};
        struct Index;
        impl Http for Index {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                let text = "- [Example HX-400+](./A/ear/HX-400+) by A\n\
                            - [Example HX-400](./B/ear/HX-400) by First\n\
                            - [Example HX-400](./C/ear/HX-400) by Second";
                Ok(HttpResponse { status: 200, body: text.as_bytes().to_vec() })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let models = honeyamp_core::sound::autoeq::catalogue(dir.path(), &Index, &|| true).unwrap();
        let library = SoundLibrary::default();
        let device = "Headphones (HX-400 Stereo)";
        let data = Data { library: &library, models: &models, loading: false, device, current: "" };
        let mut rows = Results::new("");
        rows.sync(&Data { models: &[], loading: true, ..data });
        rows.step(true);
        assert_eq!(rows.selected(), Some(Item::BuiltIn(1)));
        rows.sync(&data);
        assert_eq!(rows.selected(), Some(Item::BuiltIn(1)));
        rows.search("");
        assert_eq!(rows.selected(), Some(Item::Model(1)));
        rows.step(true);
        rows.sync(&Data { device: "", ..data });
        assert_eq!(rows.selected(), Some(Item::Model(2)));
        rows.sync(&data);
        assert_eq!(&rows.visible[..2], &[Item::Model(1), Item::Model(2)]);
        assert_eq!(rows.visible.last(), Some(&Item::Model(0)));
        rows.search(device);
        assert_eq!(rows.visible, [Item::Model(1), Item::Model(2)]);
        rows.search("hx400 second");
        assert!(matches!(rows.choose(), Action::Download(model) if model == models[2]));
        assert!(matches!(rows.delete(), Action::Handled));
        rows.sync(&Data { loading: true, ..data });
        assert!(matches!(rows.choose(), Action::Handled));
    }

    #[test]
    fn deleting_a_preset_keeps_the_choice_or_its_nearest_neighbor() {
        let mut library = SoundLibrary::default();
        for name in ["First", "Second", "Third", "Fourth"] {
            let mut preset = built_in_presets().remove(0);
            preset.name = name.to_string();
            library.presets.push(preset);
        }
        let mut rows = Results::new("");
        rows.filter = Filter::Mine;
        let sync = |rows: &mut Results, library: &SoundLibrary| {
            rows.sync(&Data { library, models: &[], loading: false, device: "", current: "" });
        };
        sync(&mut rows, &library);
        rows.select(1);
        library.presets.remove(0);
        sync(&mut rows, &library);
        assert!(matches!(rows.delete(), Action::Delete(name) if name == "Third"));
        library.presets.remove(1);
        sync(&mut rows, &library);
        assert!(matches!(rows.delete(), Action::Delete(name) if name == "Second"));
        library.presets.remove(0);
        sync(&mut rows, &library);
        assert!(matches!(rows.delete(), Action::Delete(name) if name == "Fourth"));
        library.presets.clear();
        sync(&mut rows, &library);
        assert!(matches!(rows.delete(), Action::Handled));
    }

    #[test]
    fn a_new_query_resets_the_cursor_and_empty_results_cannot_activate_a_stale_row() {
        let mut rows = Results::new("");
        rows.select(usize::MAX);
        assert_eq!(rows.selected, rows.visible.len() - 1);
        rows.search("no such preset");
        assert_eq!(rows.selected, 0);
        assert!(matches!(rows.choose(), Action::Handled));
        rows.search("Flat");
        assert!(matches!(rows.choose(), Action::Apply(p) if p.name == "Flat"));
    }
}
