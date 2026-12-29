use super::*;
use crate::net::fixture::Fixtures;
use std::fs;
use std::time::SystemTime;

const INDEX_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";
const ROW: &str = "- [Example HX-400](./Lab/over-ear/Example%20HX-400) by Lab";
const SECOND: &str = "- [Example HX-400](./Other%20Lab/Rig%20in-ear/Example%20HX-400) by Other Lab on Rig";
const FILTER: &str = "Preamp: -3 dB\nFilter 1: ON PK Fc 450 Hz Gain 2 dB Q 1.4";

fn expire(path: &Path) {
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - REFRESH_AFTER - Duration::from_secs(5)).unwrap();
}

#[test]
fn searches_locally_and_fetches_only_the_selected_source() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let http = Fixtures::default();
    let other = format!("{RESULTS}/Other%20Lab/Rig%20in-ear/Example%20HX-400/Example%20HX-400%20ParametricEQ.txt");
    http.answer(INDEX_URL, 200, format!("# Index\r\n{ROW}\r\n{SECOND}\r\n"));
    http.answer(&other, 200, FILTER);
    assert!(catalogue(dir, &http, &|| false).is_err());
    assert!(http.asked().is_empty());
    let models = catalogue(dir, &http, &|| true).unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].name, "Example HX-400");
    assert_eq!(models[1].source, "Other Lab on Rig");
    assert!(models[0].matches("  hX400 éXAMPLe "));
    assert!(models[1].matches("other hx 400"));
    assert!(models[1].matches(""));
    assert!(!models[0].matches("other hx 400"));
    assert!(models[0].recognizes("Headphones (HX-400 Stereo)"));
    assert_eq!(catalogue(dir, &http, &|| true).unwrap(), models);
    assert_eq!(http.asked(), [INDEX_URL]);

    let preset = models[1].load(dir, &http, &|| true).unwrap();
    assert_eq!(preset.name, "Example HX-400");
    assert_eq!(preset.eq.preamp_db, -3.0);
    assert_eq!(preset.eq.bands[0].gain_db, 2.0);
    assert!(models[0].load(dir, &http, &|| false).is_err());
    let offline = catalogue(dir, &http, &|| false).unwrap();
    assert_eq!(offline[1].load(dir, &http, &|| false).unwrap(), preset);
    assert_eq!(offline[1].load(dir, &http, &|| true).unwrap(), preset);
    assert_eq!(http.asked(), [INDEX_URL, &other]);
}

#[test]
fn recognizes_whole_models_without_guessing_variants_or_generic_outputs() {
    let model = parse_row(ROW).unwrap();
    for device in [
        "Example HX-400",
        "HX400",
        "Headset (HX-400 Hands-Free AG Audio)",
        "Example HX 400 Stereo",
        "Example HX-400 (Bluetooth)",
        "Example HX-400 Analog Stereo",
    ] {
        assert!(model.recognizes(device), "{device}");
    }
    for device in ["", "Example", "HX-40", "HX-4000", "ZX-400", "HX400+", "HX-400 Pro", "Other HX400", "400"] {
        assert!(!model.recognizes(device), "{device}");
    }
    let variant = parse_row("- [Example HX-400 (ANC on)](./Lab/in-ear/Example%20HX-400%20(ANC%20on)) by Lab").unwrap();
    assert!(!variant.recognizes("HX-400"));
    assert!(variant.recognizes("HX-400 (ANC on)"));
    let plus = parse_row("- [Example HX-400+](./Lab/in-ear/Example%20HX-400+) by Lab").unwrap();
    assert!(plus.recognizes("HX400+"));
    assert!(!plus.recognizes("HX400"));
    for name in [
        "Headphones",
        "USB Audio Device",
        "Generic USB DAC",
        "Unknown Device",
        "Stereo",
        "Wireless Headset",
        "Default Output",
        "Pro",
        "1234",
    ] {
        let generic = parse_row(&format!("- [Example {name}](./Lab/in-ear/Model) by Lab")).unwrap();
        assert!(!generic.recognizes(name), "{name}");
    }
}

#[test]
fn repeats_the_encoded_folder_name_and_handles_an_unwritable_cache() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("not-a-directory");
    fs::write(&dir, "").unwrap();
    let http = Fixtures::default();
    let folder = "Ex%C3%A1mple%20HX-400%20(ANC%20on)";
    let url = format!("{RESULTS}/Other%20Lab/Rig%20&%20in-ear/{folder}/{folder}%20ParametricEQ.txt");
    let row = format!("- [Exámple HX-400 (ANC on)](./Other%20Lab/Rig%20&%20in-ear/{folder}) by Other Lab");
    http.answer(INDEX_URL, 200, row);
    http.answer(&url, 200, FILTER);
    let models = catalogue(&dir, &http, &|| true).unwrap();
    assert_eq!(models[0].load(&dir, &http, &|| true).unwrap().name, "Exámple HX-400 (ANC on)");
    assert!(catalogue(&dir, &http, &|| false).is_err());
    assert_eq!(http.asked(), [INDEX_URL, &url]);
}

#[test]
fn rejects_unsafe_links_in_downloaded_and_cached_indexes() {
    let temp = tempfile::tempdir().unwrap();
    let http = Fixtures::default();
    let mut invalid = String::new();
    for link in [
        "https://elsewhere.test/model",
        "//elsewhere.test/model",
        "/absolute/model",
        "./a/b",
        "./a//c",
        "./a/b/..",
        "./../b/c",
        "./a/./c",
        "./a/%2e%2E/c",
        "./a/.%2e/c",
        "./a/%252e%252e/c",
        "./a/b/part%2fother",
        "./a/b/part%5Cother",
        "./a/b/foo\\bar",
        "./a/b/c%00",
        "./a/b/c%0d%0a",
        "./a/b/%ff",
        "./a/b/bad%zz",
        "./a/b/c?query",
        "./a/b/c#fragment",
        "./a/b/c%3Fquery",
        "./https:/host/name",
        "./a/b/file%3Aname",
    ] {
        let line = format!("- [Example HX-400]({link}) by Lab\n");
        assert!(parse_row(&line).is_none(), "{link}");
        invalid.push_str(&line);
    }
    fs::write(temp.path().join(INDEX), &invalid).unwrap();
    assert!(catalogue(temp.path(), &http, &|| false).is_err());
    http.answer(INDEX_URL, 200, format!("{invalid}{ROW}"));
    assert_eq!(catalogue(temp.path(), &http, &|| true).unwrap(), [parse_row(ROW).unwrap()]);
    assert_eq!(http.asked(), [INDEX_URL]);
}

#[test]
fn stale_index_survives_offline_and_failed_refreshes_then_updates() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join(INDEX);
    fs::write(&path, ROW).unwrap();
    expire(&path);
    let old = [parse_row(ROW).unwrap()];
    let offline = Fixtures::default();
    assert_eq!(catalogue(dir, &offline, &|| false).unwrap(), old);
    assert!(offline.asked().is_empty());
    for (status, body) in [(503, SECOND), (200, "# Empty"), (206, SECOND)] {
        let http = Fixtures::default();
        http.answer(INDEX_URL, status, body);
        assert_eq!(catalogue(dir, &http, &|| true).unwrap(), old);
        assert_eq!(http.asked(), [INDEX_URL]);
        assert_eq!(fs::read_to_string(&path).unwrap(), ROW);
    }
    let http = Fixtures::default();
    http.answer(INDEX_URL, 200, SECOND);
    assert_eq!(catalogue(dir, &http, &|| true).unwrap(), [parse_row(SECOND).unwrap()]);
    assert_eq!(fs::read_to_string(&path).unwrap(), SECOND);
}

#[test]
fn revalidates_cached_filters_and_keeps_good_filters_after_bad_downloads() {
    let model = parse_row(ROW).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let good = Fixtures::default();
    good.answer(RESULTS, 200, FILTER);
    let preset = model.load(dir, &good, &|| true).unwrap();
    let path = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    expire(&path);
    let bad = Fixtures::default();
    bad.answer(RESULTS, 200, "Filter 1: ON PK Fc 440 Hz Gain NaN dB Q 1");
    assert_eq!(model.load(dir, &bad, &|| true).unwrap(), preset);
    assert_eq!(bad.asked().len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), FILTER);
    fs::write(&path, "broken preset").unwrap();
    assert!(model.load(dir, &bad, &|| false).is_err());
    assert!(model.load(dir, &bad, &|| true).is_err());
    fs::write(&path, format!("{FILTER}\n{}", " ".repeat(MAX_PRESET_BYTES))).unwrap();
    assert!(model.load(dir, &bad, &|| false).is_err());
    assert_eq!(model.load(dir, &good, &|| true).unwrap(), preset);
    assert_eq!(fs::read_to_string(&path).unwrap(), FILTER);
}

#[test]
fn non_utf8_and_invalid_labels_never_become_cached_entries() {
    let temp = tempfile::tempdir().unwrap();
    let http = Fixtures::default();
    http.answer(RESULTS, 200, [0xff, 0x80]);
    assert!(catalogue(temp.path(), &http, &|| true).is_err());
    assert!(parse_row(ROW).unwrap().load(temp.path(), &http, &|| true).is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    for name in ["", " ", "Example\tHX-400", &"X".repeat(129)] {
        assert!(parse_row(&format!("- [{name}](./lab/in-ear/X) by Lab")).is_none());
        assert!(parse_row(&format!("- [X](./lab/in-ear/X) by {name}")).is_none());
    }
}

#[test]
fn bounds_both_downloads_and_cache_reads() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let model = parse_row(ROW).unwrap();
    let oversized = format!("{ROW}\n{}", " ".repeat(MAX_INDEX_BYTES));
    let http = Fixtures::default();
    http.answer(INDEX_URL, 200, oversized.as_bytes());
    http.answer(RESULTS, 200, format!("{FILTER}\n{}", " ".repeat(MAX_PRESET_BYTES)));
    assert!(catalogue(dir, &http, &|| true).is_err());
    assert!(model.load(dir, &http, &|| true).is_err());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    fs::write(dir.join(INDEX), oversized).unwrap();
    assert!(catalogue(dir, &http, &|| false).is_err());
    assert!(parse_index(&format!("{ROW}\n").repeat(MAX_MODELS + 1)).is_err());
}

#[test]
fn revoked_permission_discards_the_in_flight_response() {
    let temp = tempfile::tempdir().unwrap();
    let http = Fixtures::default();
    http.answer(INDEX_URL, 200, ROW);
    assert!(catalogue(temp.path(), &http, &|| http.asked().is_empty()).is_err());
    assert_eq!(http.asked(), [INDEX_URL]);
    assert!(!temp.path().join(INDEX).exists());
}
