use std::{
    ffi::CString,
    fs,
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

fn check(dir: &Path, port: Option<&str>) -> Output {
    check_with("check-inventory", dir, port)
}

fn check_with(subcommand: &str, dir: &Path, port: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_soulsteads-agent-manager"));
    cmd.arg(subcommand).arg(dir);
    if let Some(port) = port {
        cmd.args(["--port", port]);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let failure = loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().unwrap(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => break "exceeded its 2-second deadline".to_owned(),
            Err(error) => break format!("could not poll child: {error}"),
        }
    };
    let _ = child.kill();
    child.wait().expect("reap inventory check");
    panic!("{subcommand} {failure}");
}

fn private_root() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(dir.join("key"), "a".repeat(64)).unwrap();
    fs::set_permissions(dir.join("key"), fs::Permissions::from_mode(0o600)).unwrap();
    temp
}

fn fifo(path: &Path) {
    let path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: path is a valid NUL-terminated string for the duration of the call.
    if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } != 0 {
        panic!("mkfifo: {}", std::io::Error::last_os_error());
    }
}

#[test]
fn check_fleet_rejects_a_local_policy_fifo_without_a_writer() {
    let temp = private_root();
    let dir = temp.path();
    let policy = dir.join("node.toml");
    fifo(&policy);
    fs::write(
        dir.join("fleet.toml"),
        format!("[[machine]]\nid='east'\nlocal='{}'", policy.display()),
    )
    .unwrap();

    let report = check(dir, None);
    assert!(!report.status.success());
    assert!(report.stdout.is_empty());
    let error = String::from_utf8(report.stderr).unwrap();
    assert!(error.contains("check local policy for east"), "{error}");
    assert!(
        error.contains("node policy must be a regular file"),
        "{error}"
    );
}

#[test]
fn check_fleet_rejects_a_fleet_toml_fifo_without_a_writer() {
    let temp = private_root();
    let dir = temp.path();
    fifo(&dir.join("fleet.toml"));

    let report = check(dir, None);
    assert!(!report.status.success());
    assert!(report.stdout.is_empty());
    let error = String::from_utf8(report.stderr).unwrap();
    assert!(
        error.contains("fleet.toml must be a regular file"),
        "{error}"
    );
}

#[test]
fn check_fleet_is_offline_and_leaves_no_activity_state() {
    let temp = private_root();
    let dir = temp.path();
    let policy = dir.join("node.toml");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let console_port = listener.local_addr().unwrap().port().to_string();
    let app_port = if console_port == "3456" {
        "3457"
    } else {
        "3456"
    };
    let config = format!(
        "[[machine]]\nid='east'\nlocal='{}'\n[[machine]]\nid='west'\nssh='away'\n\
         [[app]]\nname='Chat'\nnode='east'\nresource='web'\nurl='http://127.0.0.1:{app_port}/chat'",
        policy.display()
    );
    fs::write(dir.join("fleet.toml"), &config).unwrap();
    // Share the occupied port with the local resource to catch inventory probes too.
    let node = format!("id='east'\n[[resource]]\nid='web'\nkind='messaging'\nport={console_port}");
    fs::write(&policy, &node).unwrap();
    let report = check(dir, Some(&console_port));
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let alias = check_with("check-fleet", dir, Some(&console_port));
    assert_eq!(alias.status, report.status);
    assert_eq!(alias.stdout, report.stdout);
    assert_eq!(alias.stderr, report.stderr);
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock),
        "preflight connected to the occupied console port"
    );
    let out = String::from_utf8(report.stdout).unwrap();
    assert_eq!(
        out.trim(),
        "Configuration valid. Local policies: 1. Local resources: 1. App bindings: 1. SSH nodes not checked: 1."
    );
    let reject = |port, reason: &str| {
        let report = check(dir, Some(port));
        assert!(!report.status.success(), "expected refusal: {reason}");
        assert!(report.stdout.is_empty());
        let error = String::from_utf8(report.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains("private-marker"));
        assert!(!error.contains(&"a".repeat(64)));
    };
    reject(app_port, "separate origin");
    reject("0", "invalid value");
    fs::write(&policy, node.replace("east", "private-marker")).unwrap();
    reject("7810", "invalid node");
    fs::write(&policy, node.replace("web", "private-marker")).unwrap();
    reject("7810", "unknown resource for local app on east");
    fs::write(&policy, format!("{node}\nprivate-marker = true")).unwrap();
    reject("7810", "invalid node policy");
    fs::write(&policy, node).unwrap();
    fs::set_permissions(dir.join("key"), fs::Permissions::from_mode(0o640)).unwrap();
    reject("7810", "private key file");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}

#[test]
fn check_fleet_rejects_the_console_origin_at_the_http_default_port() {
    let temp = private_root();
    let dir = temp.path();
    let config = "[[machine]]\nid='west'\nssh='away'\n\
                  [[app]]\nname='Chat'\nnode='west'\nresource='web'\nurl='http://127.0.0.1/chat'";

    for (app, port, allowed) in [
        ("127.0.0.1", Some("80"), false),
        ("127.0.0.1:3456", Some("80"), true),
        ("127.0.0.1", Some("3456"), true),
        ("127.0.0.1", None, true),
        ("127.0.0.1:7810", None, false),
    ] {
        fs::write(dir.join("fleet.toml"), config.replace("127.0.0.1", app)).unwrap();
        let report = check(dir, port);
        let error = String::from_utf8(report.stderr).unwrap();
        assert_eq!(
            report.status.success(),
            allowed,
            "app={app}, port={port:?}: {error}"
        );
        if !allowed {
            assert!(error.contains("app needs a separate origin"), "{error}");
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn inspect_messaging_artifact_rejects_bad_bytes_and_fifo_without_installing() {
    let root = tempfile::tempdir().unwrap();
    let asset_name = if cfg!(target_arch = "aarch64") {
        "soulsteads-agent-messaging-v0.7.0-linux-aarch64.tar.gz"
    } else {
        "soulsteads-agent-messaging-v0.7.0-linux-x86_64.tar.gz"
    };
    let asset = root.path().join(asset_name);
    fs::write(&asset, b"not the official archive").unwrap();
    let reply = check_with("inspect-messaging-artifact", &asset, None);
    assert!(!reply.status.success());
    assert!(reply.stdout.is_empty());
    assert!(String::from_utf8_lossy(&reply.stderr).contains("archive size differs"));
    assert_eq!(fs::read(&asset).unwrap(), b"not the official archive");
    fs::remove_file(&asset).unwrap();
    fifo(&asset);
    let reply = check_with("inspect-messaging-artifact", &asset, None);
    assert!(!reply.status.success());
    assert!(reply.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&reply.stderr).contains("archive must be a regular file")
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn install_messaging_artifact_requires_exact_release_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let asset = root.path().join("not-an-archive");
    let reply = Command::new(env!("CARGO_BIN_EXE_soulsteads-agent-manager"))
        .arg("install-messaging-artifact")
        .arg(asset)
        .arg(root.path())
        .args(["--confirm-release", "latest"])
        .output()
        .unwrap();
    assert!(!reply.status.success());
    assert!(reply.stdout.is_empty());
    assert!(String::from_utf8_lossy(&reply.stderr).contains("confirm v0.7.0"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
