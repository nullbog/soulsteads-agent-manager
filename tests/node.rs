use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn node(config: &str, request: Value) -> Option<Value> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("node.toml");
    fs::write(&file, config).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_soulsteads-agent-manager"))
        .arg("node")
        .arg(file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    result
        .status
        .success()
        .then(|| serde_json::from_slice(&result.stdout).unwrap())
}
#[test]
fn manager_is_an_observation_only_port_probe() {
    let policy = "id='local'\n[[resource]]\nid='console'\nkind='manager'\nport=7810\n";
    let request = json!({"op":"inventory","node":"local"});
    let reply = node(policy, request.clone()).expect("starter policy");
    assert_eq!(reply["resources"][0]["actions"], json!([]));
    for extra in ["unit='other.service'", "path='/other'", "agents=['other']"] {
        assert!(node(&format!("{policy}{extra}"), request.clone()).is_none());
    }
}
#[test]
fn inventory_of_registered_resources_only() {
    let config = r#"id="east"
[[resource]]
id="atlas"
kind="home"
path="/private/absent-agent-root"
"#;
    let reply =
        node(config, json!({"op":"inventory","node":"east"})).expect("inventory unavailable");
    assert_eq!(reply["resources"][0]["presence"], "missing");
    assert_eq!(reply["resources"][0]["actions"], json!([]));
    assert!(!reply.to_string().contains("private"));
    assert!(node(config, json!({"op":"inventory","node":"west"})).is_none());
}
#[test]
fn grants_follow_observed_state_and_stale_requests_refuse() {
    let config = r#"id="east"
[[resource]]
id="chat"
kind="messaging"
unit="manager-absent-check.service"
control=true
"#;
    let reply = node(config, json!({"op":"inventory","node":"east"})).expect("unit inventory");
    let chat = &reply["resources"][0];
    assert_eq!(chat["actions"], json!([]));
    assert!(chat["revision"].is_string());
    assert!(
        node(
            &config.replace("manager-absent-check", "*"),
            json!({"op":"inventory","node":"east"})
        )
        .is_none()
    );
}
#[test]
fn checks_are_target_bound_and_output_free() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), "private-marker").unwrap();
    let config = format!(
        "id='lab'\n[[resource]]\nid='agent'\nkind='hermes'\npath='{}'\ncli='/usr/bin/true'",
        dir.path().display()
    );
    let reply = node(&config, json!({"op":"inventory","node":"lab"})).unwrap();
    let agent = &reply["resources"][0];
    assert_eq!(agent["actions"], json!(["check"]));
    let req =
        json!({"op":"act","node":"lab","id":"agent","action":"check","revision":agent["revision"]});
    assert_eq!(node(&config, req.clone()).unwrap()["outcome"], "passed");
    assert_eq!(
        node(&config.replace("/true", "/false"), req).unwrap()["outcome"],
        "refused"
    );
    assert!(!reply.to_string().contains("private-marker"));
}
