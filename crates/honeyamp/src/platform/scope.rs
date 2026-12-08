//! The systemd user unit that lets the desktop portal identify the player.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::time::Duration;

use ashpd::{zbus, zvariant::Value};
use async_io::Timer;
use futures_util::future::{Either, select};

use crate::{app::APP_ID, log};

const CGROUP: &str = "/proc/self/cgroup";
const START_TIMEOUT: Duration = Duration::from_secs(1);
const CGROUP_POLL_INTERVAL: Duration = Duration::from_millis(15);

pub(crate) fn enter() {
    if let Err(error) = try_enter() {
        log::info(format_args!("could not join a systemd app scope: {error}"));
    }
}

fn try_enter() -> Result<(), Box<dyn Error>> {
    if ashpd::is_sandboxed() || cgroup_components(&fs::read_to_string(CGROUP)?).any(is_app_unit) {
        return Ok(());
    }

    async_io::block_on(async {
        match select(Box::pin(start_scope()), Timer::after(START_TIMEOUT)).await {
            Either::Left((result, _)) => result,
            Either::Right(_) => Err("timed out waiting for systemd to move the process".into()),
        }
    })
}

async fn start_scope() -> Result<(), Box<dyn Error>> {
    let name = new_scope_name()?;
    let connection = zbus::Connection::session().await?;
    let properties = [
        ("PIDs", Value::from(vec![std::process::id()])),
        ("CollectMode", Value::from("inactive-or-failed")),
        ("Description", Value::from("honeyamp music player")),
    ];
    let auxiliary: [(&str, &[(&str, Value<'_>)]); 0] = [];
    connection
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "StartTransientUnit",
            &(name.as_str(), "fail", properties.as_slice(), auxiliary.as_slice()),
        )
        .await?;

    // The reply only queues a job. Wait until the portal can see the new unit.
    while !cgroup_components(&fs::read_to_string(CGROUP)?).any(|unit| unit == name) {
        Timer::after(CGROUP_POLL_INTERVAL).await;
    }
    Ok(())
}

fn cgroup_components(cgroups: &str) -> impl Iterator<Item = &str> {
    cgroups
        .lines()
        .filter_map(|line| {
            let (hierarchy, rest) = line.split_once(':')?;
            let (controllers, path) = rest.split_once(':')?;
            match (hierarchy, controllers) {
                ("0", "") | (_, "name=systemd") => Some(path),
                _ => None,
            }
        })
        .flat_map(|path| path.split('/'))
}

fn is_app_unit(unit: &str) -> bool {
    let Some((name, "scope" | "service")) = unit.strip_prefix("app-").and_then(|unit| unit.rsplit_once('.')) else {
        return false;
    };
    // Launchers can add their name after `app-`, for example `app-gnome-`.
    let name = match name.split_once('-') {
        Some((launcher, name)) if launcher.bytes().all(|byte| byte.is_ascii_alphanumeric()) => name,
        _ => name,
    };
    name.strip_prefix(APP_ID).is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['-', '@']))
}

fn new_scope_name() -> io::Result<String> {
    let mut random = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(format!("app-{APP_ID}-{:032x}.scope", u128::from_be_bytes(random)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_app_scope_or_launcher_unit_in_cgroup_v2() {
        for unit in [
            format!("app-{APP_ID}-abcd.scope"),
            format!("app-{APP_ID}@launcher.service"),
            format!("app-gnome-{APP_ID}-abcd.scope"),
        ] {
            let cgroups = format!("0::/user.slice/user@1000.service/app.slice/{unit}/subgroup\n");
            assert!(cgroup_components(&cgroups).any(is_app_unit), "{cgroups}");
        }
    }

    #[test]
    fn checks_the_systemd_hierarchy_in_cgroup_v1() {
        let scope = format!("app-{APP_ID}-abcd.scope");
        let cgroups = format!("3:memory:/somewhere\n2:name=systemd:/user.slice/{scope}\n1:cpu:/\n");
        assert!(cgroup_components(&cgroups).any(is_app_unit));
        let cgroups = format!("3:memory:/{scope}\n2:name=systemd:/user.slice/other.scope\n");
        assert!(!cgroup_components(&cgroups).any(is_app_unit));
    }

    #[test]
    fn ignores_unrelated_units() {
        let other_app = format!("0::/app.slice/app-{APP_ID}.other-abcd.scope\n");
        assert!(!cgroup_components(&other_app).any(is_app_unit));
        assert!(!cgroup_components("0::/user.slice/session-3.scope\n").any(is_app_unit));
        let parent_slice = format!("0::/app.slice/app-{APP_ID}.slice/session-3.scope\n");
        assert!(!cgroup_components(&parent_slice).any(is_app_unit));
    }

    #[test]
    fn generates_app_scope_name_with_32_hex_digits() {
        let name = new_scope_name().expect("generate scope name");
        let random = name.strip_prefix(&format!("app-{APP_ID}-")).unwrap().strip_suffix(".scope").unwrap();
        assert_eq!(random.len(), 32);
        assert!(random.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(is_app_unit(&name));
    }

    #[test]
    fn moves_into_app_scope_on_systemd() {
        if std::env::var("HONEYAMP_TEST_SCOPE").as_deref() != Ok("1") {
            return;
        }

        let before = fs::read_to_string(CGROUP).unwrap();
        assert!(!cgroup_components(&before).any(is_app_unit), "start the test outside a honeyamp unit");
        try_enter().expect("join a systemd app scope");
        let pid = std::process::id();
        let after = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
        assert!(cgroup_components(&after).any(is_app_unit), "{after}");
        println!("PID {pid} before:\n{before}PID {pid} after:\n{after}");
        // Keep the scope populated briefly so it can be inspected with systemctl.
        std::thread::sleep(Duration::from_secs(5));
    }
}
