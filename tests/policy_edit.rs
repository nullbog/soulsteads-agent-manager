use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_soulsteads-agent-manager");
const POLICY: &str = concat!(
    "id = 'east'\r\n",
    "# preceding profile comment\r\n",
    "[[resource]] # profile heading\r\n",
    "id = 'atlas' # ID comment\r\n",
    "kind = 'hermes'\r\n",
    "path = '/private/atlas'\r\n",
    "display_name = 'Original' # keep label comment\r\n",
    "agents = [\r\n",
    "  'one',\r\n",
    "] # members\r\n",
    "\r\n# gateway comment\r\n",
    "[[resource]]\r\n",
    "id = 'gateway'\r\n",
    "kind = 'hermes'\r\n",
    "unit = 'gateway.service'\r\n",
    "control = true\r\n",
    "agents = ['one', 'two']\r\n",
);

fn private_policy(root: &Path, source: &str) -> PathBuf {
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let policy = root.join("node.toml");
    fs::write(&policy, source).unwrap();
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
    policy
}

fn stage(policy: &Path, output: &Path, id: &str, hash: &str, operation: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(["stage-hermes-registration", "east"])
        .arg(policy)
        .args([id, "--expected-sha256", hash, "--output"])
        .arg(output)
        .args(operation);
    cmd
}

fn expect_ok(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn digest(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

#[test]
fn stage_keeps_active_policy_and_preserves_untouched_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let policy = private_policy(&root, POLICY);
    let hash = digest(POLICY);
    let inspect = Command::new(BIN)
        .args(["inspect-hermes-registration", "east"])
        .arg(&policy)
        .arg("atlas")
        .output()
        .unwrap();
    assert!(inspect.status.success());
    assert!(String::from_utf8_lossy(&inspect.stdout).contains(&hash));

    let renamed = root.join("rename.toml");
    expect_ok(
        stage(
            &policy,
            &renamed,
            "atlas",
            &hash,
            &["--display-name", "Atlas Ω"],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(&renamed).unwrap(),
        POLICY.replace("'Original'", "\"Atlas Ω\"")
    );
    assert_eq!(
        fs::metadata(&renamed).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let cleared = root.join("clear.toml");
    expect_ok(
        stage(&policy, &cleared, "atlas", &hash, &["--clear-display-name"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(&cleared).unwrap(),
        POLICY.replace("display_name = 'Original'", "")
    );

    let removed = root.join("remove.toml");
    expect_ok(
        stage(&policy, &removed, "atlas", &hash, &["--remove"])
            .output()
            .unwrap(),
    );
    let expected = POLICY
        .replace("[[resource]] # profile heading", " # profile heading")
        .replace("id = 'atlas'", "")
        .replace("kind = 'hermes'\r\npath = '/private/atlas'", "\r\n")
        .replace("display_name = 'Original'", "")
        .replace("agents = [\r\n  'one',\r\n]", "");
    assert_eq!(fs::read_to_string(&removed).unwrap(), expected);
    assert_eq!(fs::read_to_string(&policy).unwrap(), POLICY);
    expect_ok(
        Command::new(BIN)
            .args(["check-policy", "east"])
            .arg(&removed)
            .output()
            .unwrap(),
    );
}

#[test]
fn stale_combined_ambiguous_and_unsafe_paths_publish_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let policy = private_policy(&root, POLICY);
    let hash = digest(POLICY);
    let unborn = root.join("new.toml");
    let bad_hash = digest("outdated");
    let malformed = root.join("foreign.toml");
    fs::write(&malformed, POLICY.replace("id = 'east'", "id = 'other'")).unwrap();
    fs::set_permissions(&malformed, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = root.join("link.toml");
    symlink(&policy, &alias).unwrap();
    let occupied = root.join("occupied.toml");
    fs::write(&occupied, "keep").unwrap();
    for (source, target, id, expected) in [
        (&policy, &unborn, "atlas", bad_hash.as_str()),
        (&policy, &unborn, "missing", hash.as_str()),
        (&policy, &unborn, "gateway", hash.as_str()),
        (&malformed, &unborn, "atlas", hash.as_str()),
        (&alias, &unborn, "atlas", hash.as_str()),
        (&policy, &occupied, "atlas", hash.as_str()),
        (&policy, &alias, "atlas", hash.as_str()),
        (&policy, &policy, "atlas", hash.as_str()),
    ] {
        assert!(
            !stage(source, target, id, expected, &["--remove"])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!unborn.exists());
    }
    let inline = "id='east'\nresource=[{id='atlas',kind='hermes',path='/private/atlas'}]\n";
    fs::write(&policy, inline).unwrap();
    assert!(
        !stage(
            &policy,
            &unborn,
            "atlas",
            &digest(inline),
            &["--display-name", "new"]
        )
        .output()
        .unwrap()
        .status
        .success()
    );
    assert!(!unborn.exists());
    assert_eq!(fs::read_to_string(&occupied).unwrap(), "keep");
}

#[test]
fn two_writers_cannot_replace_the_same_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let policy = private_policy(&root, POLICY);
    let output = root.join("staged.toml");
    let hash = digest(POLICY);
    let a = stage(
        &policy,
        &output,
        "atlas",
        &hash,
        &["--display-name", "First"],
    )
    .spawn()
    .unwrap();
    let b = stage(
        &policy,
        &output,
        "atlas",
        &hash,
        &["--display-name", "Second"],
    )
    .spawn()
    .unwrap();
    let outcomes = [a.wait_with_output().unwrap(), b.wait_with_output().unwrap()];
    assert_eq!(outcomes.iter().filter(|o| o.status.success()).count(), 1);
    let text = fs::read_to_string(&output).unwrap();
    assert!(
        text == POLICY.replace("'Original'", "\"First\"")
            || text == POLICY.replace("'Original'", "\"Second\"")
    );
    assert_eq!(fs::read_to_string(policy).unwrap(), POLICY);
    assert_eq!(root.read_dir().unwrap().count(), 2);
}

#[test]
fn removal_refuses_to_discard_comments_inside_multiline_assignments() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let commented = POLICY.replacen("'one',", "'one', # preserve this note", 1);
    let policy = private_policy(&root, &commented);
    let output = root.join("stage.toml");
    let result = stage(
        &policy,
        &output,
        "atlas",
        &digest(&commented),
        &["--remove"],
    )
    .output()
    .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("preserve its comments"));
    assert!(!output.exists());
    assert_eq!(fs::read_to_string(policy).unwrap(), commented);
}

#[test]
fn refuses_final_resource_removal_and_accepts_joined_hyphenated_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let single = "id='east'\n[[resource]]\nid='atlas'\nkind='hermes'\npath='/private/atlas'\n";
    let policy = private_policy(&root, single);
    let output = root.join("stage.toml");
    let result = stage(&policy, &output, "atlas", &digest(single), &["--remove"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("only resource") && error.contains("register another observation"));
    assert!(!output.exists());
    expect_ok(
        stage(
            &policy,
            &output,
            "atlas",
            &digest(single),
            &["--display-name=- Owner's \"Review\" Ω"],
        )
        .output()
        .unwrap(),
    );
    let text = fs::read_to_string(&output).unwrap();
    let parsed: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(
        parsed["resource"][0]["display_name"].as_str(),
        Some("- Owner's \"Review\" Ω")
    );
    assert_eq!(fs::read_to_string(policy).unwrap(), single);
}
