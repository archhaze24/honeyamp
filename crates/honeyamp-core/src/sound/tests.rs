use super::*;
use FilterKind::*;

#[test]
fn preset_names_use_one_limit_for_the_editor_and_file_exchange() {
    let mut preset = built_in_presets()[0].clone();
    let name = "音".repeat(128);
    for (name, valid) in [
        (name.as_str(), true),
        (&format!("{name}a"), false),
        ("  ", false),
        ("one\ntwo", false),
        ("Café e\u{301}", true),
    ] {
        assert_eq!(Preset::valid_name(name), valid);
        preset.name = name.to_owned();
        if valid {
            preset.validate().unwrap();
        } else {
            assert_eq!(preset.validate(), Err(honeyamp_i18n::tr("sound-name-error")));
        }
    }
}

#[test]
fn fresh_settings_have_five_parametric_filters_and_manual_preamp_in_both_modes() {
    let settings = SoundSettings::default();
    assert_eq!(settings.mode, EqMode::Parametric);
    let frequencies: Vec<_> = settings.eq().bands.iter().map(|b| b.frequency_hz).collect();
    assert_eq!(frequencies, [80., 250., 1000., 4000., 10000.]);
    assert_eq!(settings.graphic.bands, graphic_bands(10));
    for bank in [&settings.parametric, &settings.graphic] {
        assert!(!bank.auto_preamp);
        assert_eq!(bank.preamp_db, 0.);
    }
    assert_eq!(serde_json::from_str::<SoundSettings>("{}").unwrap(), settings);
    assert!(settings.dsp().prepare(48_000).unwrap().is_bypassed());
}

#[test]
fn switching_equalizers_keeps_each_curve_and_preamp() {
    let mut settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
    settings.graphic.auto_preamp = true;
    settings.eq_mut().bands[1].gain_db = 4.0;
    settings.update_preamp(48_000).unwrap();
    assert!(settings.eq().preamp_db <= -4.0);
    let graphic = settings.dsp();

    settings.mode = EqMode::Parametric;
    assert_eq!(settings.eq().preamp_db, 0.0);
    settings.eq_mut().bands[0].kind = LowCut;
    assert!(!settings.eq().auto_preamp);
    settings.eq_mut().preamp_db = -3.0;
    settings.update_preamp(48_000).unwrap();
    let parametric = settings.dsp();
    assert_eq!(parametric.preamp_db, -3.0);
    settings.mode = EqMode::Graphic;
    assert_eq!(settings.dsp(), graphic);
    settings.mode = EqMode::Parametric;
    assert_eq!(settings.dsp(), parametric);
    settings.eq_enabled = true;
    settings.flatten();
    assert!(settings.dsp().prepare(48_000).unwrap().is_bypassed());
    assert_eq!(settings.graphic.bands, graphic.bands);
}

#[test]
fn automatic_headroom_follows_the_output_rate_even_during_bypass() {
    let mut settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
    settings.graphic.auto_preamp = true;
    settings.eq_mut().bands.last_mut().unwrap().gain_db = 6.0;
    settings.update_preamp(48_000).unwrap();
    let headroom = settings.eq().preamp_db;
    assert!(headroom <= -6.0);
    assert!(settings.update_preamp(0).is_err());
    assert_eq!(settings.eq().preamp_db, headroom);
    settings.update_preamp(32_000).unwrap();
    assert_eq!(settings.eq().preamp_db, 0.0);
    settings.update_preamp(48_000).unwrap();
    assert_eq!(settings.eq().preamp_db, headroom);
    assert!(!settings.eq_enabled);
}

#[test]
fn band_edits_check_limits_before_changing_either_bank() {
    let mut settings = SoundSettings::default();
    settings.graphic.bands[0].gain_db = 3.0;
    settings.resize_graphic(3).unwrap();
    assert_eq!(settings.graphic.bands[0].gain_db, 3.0);
    settings.resize_graphic(32).unwrap();
    assert!(settings.resize_graphic(2).is_err());
    assert!(settings.resize_graphic(33).is_err());
    assert_eq!(settings.graphic.bands.len(), 32);
    settings.parametric.bands.truncate(1);
    assert!(settings.remove_band(0).is_err());
    assert!(settings.add_band(Band { q: f32::NAN, ..Band::default() }).is_err());
    for _ in 1..32 {
        settings.add_band(Band::default()).unwrap();
    }
    assert!(settings.add_band(Band::default()).is_err());
    assert!(settings.remove_band(32).is_err());
    settings.remove_band(31).unwrap();
    assert_eq!(settings.parametric.bands.len(), 31);
    settings.validate().unwrap();
}

#[test]
fn validation_covers_inactive_banks_disabled_controls_and_linked_rates() {
    let mut settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
    settings.parametric.bands[0].enabled = false;
    settings.parametric.bands[0].frequency_hz = f32::NAN;
    assert!(settings.validate().is_err());
    settings.parametric.bands.clear();
    assert!(settings.validate().is_err());
    settings.add_band(Band::default()).unwrap();
    settings.graphic.bands[0].frequency_hz = 400.0;
    assert!(settings.validate().is_err());
    settings.graphic.bands = graphic_bands(7);
    settings.compressor.attack_ms = f32::INFINITY;
    assert!(settings.validate().is_err());
    settings.compressor = Compressor::default();
    settings.speed.pitch_semitones = 2.0;
    settings.validate().unwrap();
    settings.linked = true;
    assert!(settings.validate().is_err());
    settings.speed.tempo = 2.0_f32.powf(2.0 / 12.0);
    settings.validate().unwrap();
}

#[test]
fn speed_is_opt_in_for_restarts_and_reset_leaves_other_controls_alone() {
    let mut settings = SoundSettings {
        speed: PlaybackSpeed::linked(1.25),
        linked: true,
        compressor: Compressor { enabled: true, ..Compressor::default() },
        ..SoundSettings::default()
    };
    assert!(!settings.dsp().prepare(48_000).unwrap().is_bypassed());
    assert!(!settings.eq_enabled);
    let restarted = settings.for_restart();
    assert_eq!(restarted.speed, PlaybackSpeed::default());
    assert!(!restarted.linked);
    assert_eq!(restarted.dsp(), settings.dsp());
    assert_eq!(settings.speed.tempo, 1.25);
    settings.remember_speed = true;
    let json = serde_json::to_string(&settings.for_restart()).unwrap();
    assert_eq!(serde_json::from_str::<SoundSettings>(&json).unwrap(), settings);
}

#[test]
fn preset_scope_survives_json_and_preserves_the_other_equalizer_and_preferences() {
    let mut source = SoundSettings {
        mode: EqMode::Graphic,
        mono: true,
        speed: PlaybackSpeed::linked(1.25),
        linked: true,
        compressor: Compressor { enabled: true, ..Compressor::default() },
        ..SoundSettings::default()
    };
    source.graphic.auto_preamp = true;
    source.graphic.bands[3].gain_db = -2.0;
    for scope in [PresetScope::Eq, PresetScope::Chain] {
        let preset = Preset::capture("Бас", &source, scope);
        let saved = Preset::from_json(&preset.to_json().unwrap()).unwrap();
        assert_eq!(saved, preset);
        let mut target = SoundSettings {
            mode: EqMode::Parametric,
            speed: PlaybackSpeed { tempo: 0.8, pitch_semitones: -2.0 },
            remember_speed: true,
            ..SoundSettings::default()
        };
        target.parametric.bands[0].gain_db = -1.0;
        let old = target.clone();
        saved.apply(&mut target).unwrap();
        assert_eq!(target.mode, EqMode::Graphic);
        assert_eq!(target.graphic, source.graphic);
        assert_eq!(target.parametric, old.parametric);
        assert!(target.remember_speed);
        let chain = if scope == PresetScope::Eq { &old } else { &source };
        assert_eq!(target.eq_enabled, scope == PresetScope::Eq);
        assert_eq!(target.mono, chain.mono);
        assert_eq!(target.compressor, chain.compressor);
        assert_eq!(target.speed, chain.speed);
        assert_eq!(target.linked, chain.linked);
    }
}

#[test]
fn mono_follows_full_presets_and_survives_output_changes_and_restarts() {
    let mut library = SoundLibrary::default();
    let mut settings = SoundSettings::default();
    library.assign("desk", &settings).unwrap();
    settings.mono = true;
    library.remember(Some("desk"), &settings);
    let path = tempfile::tempdir().unwrap();
    let file = path.path().join("sound.json");
    library.save(&file).unwrap();
    let library = SoundLibrary::load(&file).unwrap();
    assert!(library.for_output(Some("desk")).mono);
    assert!(library.for_output(None).mono);
    assert!(library.dsp_profiles().outputs["desk"].settings.mono);
    assert!(library.dsp_profiles().fallback.settings.mono);
    let mut preset = serde_json::to_value(Preset::capture("Old", &settings, PresetScope::Chain)).unwrap();
    preset["chain"].as_object_mut().unwrap().remove("mono");
    let old = Preset::from_json(&preset.to_string()).unwrap();
    old.apply(&mut settings).unwrap();
    assert!(!settings.mono);
}

#[test]
fn json_errors_identify_the_setting_and_limits_even_when_disabled() {
    let settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
    let mut preset = Preset::capture("Sample", &settings, PresetScope::Chain);
    let error = |preset: &Preset| Preset::from_json(&serde_json::to_string(preset).unwrap()).unwrap_err();
    preset.chain.as_mut().unwrap().compressor.attack_ms = 250.0;
    let message = error(&preset);
    assert!(
        message.contains("chain.compressor.attack_ms") && message.contains("0.1") && message.contains("200"),
        "{message}"
    );
    preset.chain.as_mut().unwrap().compressor.attack_ms = 30.0;
    let chain = preset.chain.as_mut().unwrap();
    chain.linked = true;
    chain.speed.tempo = 2.0;
    assert!(error(&preset).contains("chain.speed.pitch_semitones = 12"));
    preset.chain = None;
    preset.eq.bands[1].q = 6.0;
    assert_eq!(error(&preset), honeyamp_i18n::tr("sound-file-graphic"));
    preset.eq.bands[1].gain_db = -20.0;
    let message = error(&preset);
    assert!(message.contains("eq.bands[1].gain_db") && message.contains("-12"), "{message}");
    preset.eq.bands.clear();
    assert!(error(&preset).contains("eq.bands"));
    preset.name.clear();
    assert_eq!(error(&preset), honeyamp_i18n::tr("sound-name-error"));
}

#[test]
fn invalid_presets_cannot_partially_replace_a_chain() {
    let mut settings = SoundSettings::default();
    let mut preset = Preset::capture("Night", &settings, PresetScope::Chain);
    assert!(preset.to_apo().is_err());
    let json = preset.to_json().unwrap();
    assert!(Preset::from_json(&json.replace("Night", "  ")).is_err());
    assert!(Preset::from_json(&json.replace("\"tempo\": 1.0", "\"tempo\": 4.0")).is_err());
    assert!(Preset::from_json(&json.replace("\"tempo\"", "\"extra\": 1, \"tempo\"")).is_err());
    preset.eq.bands[0].gain_db = -4.0;
    preset.chain.as_mut().unwrap().compressor.ratio = 0.0;
    assert!(preset.apply(&mut settings).is_err());
    assert_eq!(settings, SoundSettings::default());
    assert!(preset.to_json().is_err());
}

#[test]
fn built_ins_have_valid_headroom_and_independent_copies() {
    let mut presets = built_in_presets();
    assert!(presets.iter().any(|p| p.mode == EqMode::Graphic));
    assert!(presets.iter().any(|p| p.mode == EqMode::Parametric));
    for preset in &presets {
        let mut settings = SoundSettings::default();
        preset.apply(&mut settings).unwrap();
        assert!(!settings.eq().auto_preamp);
        let plan = settings.dsp().prepare(48_000).unwrap();
        assert_eq!(plan.auto_preamp_db(), preset.eq.preamp_db);
        let apo = Preset::from_apo("Copy", &preset.to_apo().unwrap()).unwrap();
        assert_eq!(apo.eq.bands, preset.eq.bands);
        assert_eq!(apo.eq.preamp_db, preset.eq.preamp_db);
    }
    presets[0].eq.bands.clear();
    assert!(!built_in_presets()[0].eq.bands.is_empty());
}

#[test]
fn apo_preserves_filters_units_disabled_bands_and_preamp() {
    let text = "\u{feff}# Stereo\r\nPreamp: -4,5 dB\r\nPreamp: +1 db\n\
                Filter 1: ON LSC Fc 80Hz Gain +3.5dB Q 0.7\n\
                Filter 2: off peq fc 1.250 Hz gain -2 db q 2 # optional\n\
                Filter: ON HSC Fc 12000 Hz Gain -1 dB Q 1\n\
                Filter: ON HP Fc 20 Hz\nFilter 05: ON LPQ Fc 16000 Hz Q 1.5\n\
                Filter 6: ON NO Fc 350 Hz Q 8\nFilter 7: OFF None";
    let mut preset = Preset::from_apo("Imported", text).unwrap();
    assert_eq!(preset.eq.preamp_db, -3.5);
    assert!(!preset.eq.auto_preamp);
    assert_eq!(
        preset.eq.bands.iter().map(|b| b.kind).collect::<Vec<_>>(),
        [LowShelf, Peak, HighShelf, LowCut, HighCut, Notch]
    );
    assert!(!preset.eq.bands[1].enabled);
    assert_eq!(preset.eq.bands[1].frequency_hz, 1250.0);
    assert_eq!(preset.eq.bands[3].q, std::f32::consts::FRAC_1_SQRT_2);
    preset.eq.bands[0].frequency_hz = 72.125;
    assert_eq!(Preset::from_apo("Imported", &preset.to_apo().unwrap()).unwrap(), preset);
    let gain = Preset::from_apo("Gain", "Preamp: -8 dB").unwrap();
    assert_eq!(gain.eq.preamp_db, -8.0);
    assert_eq!(gain.eq.bands, [Band::default()]);
}

#[test]
fn apo_shelf_slopes_and_corner_frequencies_convert_to_center_and_q() {
    let preset = Preset::from_apo(
        "Shelves",
        "Filter: ON LS 12dB Fc 100 Hz Gain 8 dB\nFilter: ON HSC 12 dB Fc 800 Hz Gain -2 dB\n\
         Filter: ON HS Fc 1000 Hz Gain 8 dB Q 0.70710677\nFilter: ON LS Fc 200 Hz Gain -4 dB",
    )
    .unwrap();
    let bands = &preset.eq.bands;
    assert!((bands[0].frequency_hz - 125.89254).abs() < 0.001);
    assert_eq!(bands[1].frequency_hz, 800.0);
    assert!((bands[1].q - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert!((bands[2].frequency_hz - 794.3282).abs() < 0.001);
    assert_eq!(bands[3].frequency_hz, 200.0);
    assert!((0.66..0.68).contains(&bands[3].q));
}

#[test]
fn apo_range_errors_point_to_the_line_that_needs_editing() {
    use honeyamp_i18n::tr;
    let valid = "Preamp: -3 dB\nFilter 1: ON PK Fc 250 Hz Gain 2 dB Q 1\n";
    assert!(Preset::from_apo("Example", valid).is_ok());
    for (line, reason) in [
        ("Preamp: -16 dB", "sound-apo-preamp"),
        ("Filter: ON HP Fc 10 Hz", "sound-apo-frequency"),
        ("Filter: ON NO Fc 100 Hz Q 30", "sound-apo-q"),
        ("Filter: OFF LS Fc 80 Hz Gain 15 dB Q 1", "sound-apo-gain"),
        ("Filter: ON HS Fc 80 Hz Gain 1 dB Q 0", "sound-apo-q"),
    ] {
        let error = Preset::from_apo("Bad", &format!("{valid}\n{line}")).unwrap_err();
        assert!(error.contains('4') && error.contains(tr(reason)), "{error}");
    }
    let combined = Preset::from_apo("Sum", "Preamp: -20 dB\nPreamp: 2 dB").unwrap();
    assert_eq!(combined.eq.preamp_db, -18.0);
}

#[test]
fn apo_rejects_malformed_and_unsupported_commands_even_after_valid_filters() {
    let valid = "Filter 1: ON PK Fc 80 Hz Gain 1 dB Q 2\n";
    for invalid in [
        "Preamp: NaN dB",
        "Preamp: -20 dB",
        "Filter 2: OFF PK Fc 50 Hz Gain 15 dB Q 1",
        "Filter: ON PK Fc 100 Hz Gain -1 dB",
        "Filter: ON HP Fc 0 Hz",
        "Filter: ON NO Fc 300 Hz",
        "Filter: ON BP Fc 100 Hz Q 2",
        "Filter: ON LSC Fc 300 Hz Gain -3 dB Q 0.5 extra",
        "Filter: ON PK Fc 100 Hz Gain -1 dB BW Oct 1",
        "Include: other.txt",
        "Channel: L",
        "GraphicEQ: 20 1; 100 0",
    ] {
        assert!(Preset::from_apo("Bad", &format!("{valid}{invalid}")).is_err(), "{invalid}");
    }
    assert!(Preset::from_apo("Empty", "# Filter: OFF None").is_err());
    assert!(Preset::from_apo("Too many", &valid.repeat(MAX_BANDS + 1)).is_err());
    let long = " ".repeat(MAX_PRESET_BYTES);
    assert!(Preset::from_apo("Large", &format!("{long}{valid}")).is_err());
    let json = built_in_presets()[0].to_json().unwrap();
    assert!(Preset::from_json(&format!("{long}{json}")).is_err());
}
