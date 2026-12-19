use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
const MANAGER: &str = env!("CARGO_BIN_EXE_soulsteads-agent-manager");
fn plan(root: &Path, args: &[&str]) -> Output {
    Command::new(MANAGER)
        .args(["hermes-plan", "east"])
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn local_plan_and_node_keep_gateway_separate_from_profiles() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("hermes space");
    fs::create_dir_all(root.join("profiles/design")).unwrap();
    for p in [&root, &root.join("profiles/design")] {
        fs::write(p.join("config.yaml"), "PRIVATE CONFIG MARKER").unwrap();
        fs::write(p.join(".env"), "PRIVATE ENV MARKER").unwrap();
    }
    let before = plan(&root, &[]);
    assert!(
        before.status.success(),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    let text = String::from_utf8(before.stdout).unwrap();
    assert!(!text.contains("unit ="));
    assert!(!text.contains("PRIVATE"));
    let output = plan(
        &root,
        &[
            "--gateway",
            "manager-unavailable-test.service",
            "--linked",
            "default",
            "--linked",
            "design",
        ],
    );
    assert!(output.status.success());
    let gateway_draft: toml::Value =
        toml::from_str(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    let rows = gateway_draft["resource"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[2]["agents"].as_array().unwrap(),
        &[
            toml::Value::from("east.default"),
            toml::Value::from("east.design")
        ]
    );
    assert_eq!(
        rows[2]["unit"].as_str(),
        Some("manager-unavailable-test.service")
    );
    assert!(
        rows.iter()
            .all(|row| row.get("cli").is_none() && row.get("control").is_none())
    );

    // Only exercise node inventory without a gateway, so no service is probed.
    let policy = tmp.path().join("node.toml");
    fs::write(&policy, text).unwrap();
    let mut child = Command::new(MANAGER)
        .arg("node")
        .arg(&policy)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"op":"inventory","node":"east"}"#)
        .unwrap();
    let reply = child.wait_with_output().unwrap();
    assert!(reply.status.success());
    let data: Value = serde_json::from_slice(&reply.stdout).unwrap();
    assert!(!data.to_string().contains("hermes space"));
    let rows = data["resources"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["agents"], json!(["east.default"]));
    assert_eq!(rows[1]["agents"], json!(["east.design"]));

    assert!(
        rows.iter()
            .all(|r| r["actions"] == json!([]) && r["kind"] == "hermes")
    );
    for args in [
        vec!["--linked", "design"],
        vec!["--gateway", "*.service", "--linked", "default"],
        vec!["--gateway", "test.service", "--linked", "other"],
    ] {
        let o = plan(&root, &args);
        assert!(!o.status.success() && o.stdout.is_empty());
    }
    fs::rename(
        root.join("profiles/design"),
        root.join("profiles/team.design"),
    )
    .unwrap();
    let ambiguous = plan(&root, &[]);
    assert!(!ambiguous.status.success() && ambiguous.stdout.is_empty());
    fs::rename(
        root.join("profiles/team.design"),
        root.join("profiles/design"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&root, root.join("profiles/alias")).unwrap();
    let rejected = plan(&root, &[]);
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
}

#[test]
fn omitted_default_does_not_turn_a_named_profile_into_default() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("hermes");
    let named = root.join("profiles/design");
    fs::create_dir_all(&named).unwrap();
    fs::write(named.join("config.yaml"), "NOT READ").unwrap();

    let output = plan(&root, &[]);
    assert!(output.status.success());
    let draft: toml::Value = toml::from_str(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    let rows = draft["resource"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"].as_str(), Some("design"));

    let rejected = plan(&named, &[]);
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("parent Hermes home"));

    let omitted = Command::new(MANAGER)
        .args(["hermes-plan", "east"])
        .output()
        .unwrap();
    assert!(!omitted.status.success() && omitted.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn planner_ignores_hidden_non_utf8_profile_names() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("hermes");
    let profiles = root.join("profiles");
    let design = profiles.join("design");
    fs::create_dir_all(&design).unwrap();
    fs::write(design.join("config.yaml"), "NOT READ").unwrap();

    let baseline = plan(&root, &[]);
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
    assert!(!baseline.stdout.is_empty());

    let hidden = profiles.join(OsStr::from_bytes(b".profile-\xff"));
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("config.yaml"), "NOT READ").unwrap();
    let with_hidden = plan(&root, &[]);
    assert!(
        with_hidden.status.success(),
        "{}",
        String::from_utf8_lossy(&with_hidden.stderr)
    );
    assert_eq!(with_hidden.stdout, baseline.stdout);

    let visible = profiles.join(OsStr::from_bytes(b"profile-\xff"));
    fs::rename(&hidden, &visible).unwrap();
    let rejected = plan(&root, &[]);
    assert!(rejected.status.code().is_some_and(|code| code != 0));
    assert!(rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("non-UTF-8 profile name"));
}

#[test]
fn refuses_symlinks_in_inventory_paths() {
    use std::os::unix::fs::symlink;

    for component in [
        "outer",
        "outer/home",
        "outer/home/profiles",
        "outer/home/profiles/design",
        "outer/home/config.yaml",
        "outer/home/profiles/design/config.yaml",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("outer/home");
        let design = root.join("profiles/design");
        fs::create_dir_all(&design).unwrap();
        for dir in [&root, &design] {
            fs::write(dir.join("config.yaml"), "NOT READ").unwrap();
        }
        assert!(plan(&root, &[]).status.success());
        let original = base.join(component);
        let elsewhere = base.join("elsewhere");
        fs::rename(&original, &elsewhere).unwrap();
        symlink(&elsewhere, &original).unwrap();
        let rejected = plan(&root, &[]);
        assert!(
            !rejected.status.success() && rejected.stdout.is_empty(),
            "accepted {component}"
        );
        fs::rename(elsewhere, base.join("absent-target")).unwrap();
        let dangling = plan(&root, &[]);
        assert!(
            !dangling.status.success() && dangling.stdout.is_empty(),
            "accepted dangling {component}"
        );
    }
}

#[test]
fn refuses_noncanonical_root_spellings() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("home");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("config.yaml"), "NOT READ").unwrap();
    assert!(plan(&root, &[]).status.success());

    for alias in [
        base.join("./home"),
        base.join("home/../home"),
        base.join("home/"),
        base.join(".//home"),
    ] {
        let rejected = plan(&alias, &[]);
        assert!(
            !rejected.status.success() && rejected.stdout.is_empty(),
            "accepted {alias:?}"
        );
    }
}
