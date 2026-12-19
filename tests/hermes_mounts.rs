#![cfg(target_os = "linux")]
// Opt in with `cargo test --test hermes_mounts -- --ignored`.
// Requires bubblewrap and permission to create private user/mount namespaces.

use std::{
    fs,
    process::{Command, Output},
};

fn mounted_plan(duplicate: bool) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("home");
    let source = tmp.path().join("source");
    fs::create_dir_all(root.join("profiles/design")).unwrap();
    fs::create_dir(&source).unwrap();
    fs::write(source.join("config.yaml"), "synthetic marker").unwrap();

    let mut sandbox = Command::new("bwrap");
    sandbox
        .args([
            "--unshare-user",
            "--unshare-net",
            "--die-with-parent",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--ro-bind",
        ])
        .arg(env!("CARGO_BIN_EXE_soulsteads-agent-manager"))
        .args(["/manager", "--ro-bind"])
        .arg(&root)
        .args(["/home-test", "--ro-bind"])
        .arg(&source)
        .arg("/home-test/profiles/design");
    if duplicate {
        fs::create_dir(root.join("profiles/alias")).unwrap();
        sandbox
            .arg("--ro-bind")
            .arg(&source)
            .arg("/home-test/profiles/alias");
    }
    sandbox
        .args([
            "--chdir",
            "/",
            "/manager",
            "hermes-plan",
            "east",
            "/home-test",
        ])
        .output()
        .expect("could not start bwrap for the opt-in mount test")
}

#[test]
#[ignore = "requires Linux bubblewrap and private mount namespaces"]
fn admits_a_bind_mounted_named_profile() {
    let output = mounted_plan(false);
    assert!(
        output.status.success(),
        "CLI status {}; stdout {:?}; stderr {:?}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.stderr.is_empty());
    let draft: toml::Value = toml::from_str(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    let rows = draft["resource"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"].as_str(), Some("design"));
    assert_eq!(rows[0]["kind"].as_str(), Some("hermes"));
    assert_eq!(rows[0]["path"].as_str(), Some("/home-test/profiles/design"));
    assert_eq!(
        rows[0]["agents"].as_array().unwrap(),
        &[toml::Value::from("east.design")]
    );
}

#[test]
#[ignore = "requires Linux bubblewrap and private mount namespaces"]
fn rejects_two_named_mounts_of_the_same_profile() {
    let output = mounted_plan(true);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: directory alias in Hermes inventory\n"
    );
}
