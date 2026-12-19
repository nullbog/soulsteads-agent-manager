use crate::hermes::{Discovery, Review};
use crate::node::{
    INVENTORY_PROBE_BUDGET, MAX_INVENTORY_RESOURCES, Reply, Request, read_regular_file, valid,
};
use crate::skillstore_install::{
    Operation as InstallOperation, Outcome as InstallOutcome, Reply as InstallReply,
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

const SSH_CONNECT_TIMEOUT_SECS: u64 = 5;

fn rpc_timeout(inventory: bool) -> Duration {
    if inventory {
        // Allow time beyond the probe and SSH handshake budgets for startup and reply I/O.
        INVENTORY_PROBE_BUDGET + Duration::from_secs(SSH_CONNECT_TIMEOUT_SECS + 7)
    } else {
        Duration::from_secs(32)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fleet {
    pub machine: Vec<Machine>,
    #[serde(default)]
    pub app: Vec<Integration>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub id: String,
    pub local: Option<PathBuf>,
    pub ssh: Option<String>,
    #[serde(default)]
    pub group: String,
}
impl Fleet {
    pub fn load(root: &Path) -> Result<Self> {
        let file = read_regular_file(&root.join("fleet.toml"), "fleet.toml")?;
        let fleet: Self =
            toml::from_str(&file).map_err(|_| anyhow::anyhow!("invalid fleet.toml"))?;
        let mut seen = HashSet::new();
        ensure!(
            (1..=64).contains(&fleet.machine.len()),
            "expected 1–64 machines"
        );
        for m in &fleet.machine {
            ensure!(
                valid(&m.id) && seen.insert(&m.id) && (m.group.is_empty() || valid(&m.group)),
                "invalid machine ID or group"
            );
            match (&m.local, &m.ssh) {
                (Some(p), None) if p.is_absolute() => {}
                (None, Some(alias)) if valid(alias) => {}
                _ => anyhow::bail!("set one absolute local policy or SSH alias"),
            }
        }
        ensure!(fleet.app.len() <= 128, "too many applications");
        for app in &fleet.app {
            ensure!(
                seen.contains(&app.node)
                    && valid(&app.resource)
                    && !app.name.trim().is_empty()
                    && app.name.len() <= 64,
                "invalid app binding"
            );
            app.endpoint()?;
        }
        Ok(fleet)
    }
}
impl Machine {
    pub async fn skillstore_install(
        &self,
        root: &Path,
        request: InstallOperation,
    ) -> Result<InstallReply> {
        let preview = matches!(request, InstallOperation::Preview);
        let (ticket, deadline) = match &request {
            InstallOperation::Confirm { ticket, .. } => (Some(*ticket), Duration::from_secs(65)),
            InstallOperation::Readback { ticket } => (Some(*ticket), Duration::from_secs(12)),
            _ => (None, Duration::from_secs(12)),
        };
        let bytes = self
            .exchange(
                root,
                Request::SkillstoreInstall {
                    node: self.id.clone(),
                    request,
                },
                deadline,
            )
            .await?;
        let reply: InstallReply = serde_json::from_slice(&bytes)?;
        ensure!(
            reply.node == self.id
                && reply.ticket == ticket
                && valid_revision(&reply.artifact_sha256)
                && (reply.revision.is_some()
                    == (preview && reply.outcome == InstallOutcome::Ready))
                && reply.revision.as_deref().is_none_or(valid_revision)
                && (ticket.is_none() || reply.outcome != InstallOutcome::Ready)
                && (reply.outcome != InstallOutcome::Verified
                    || (reply.executable_verified
                        && reply.registry_initialized
                        && reply.unit_present)),
            "wrong Skillstore installation reply"
        );
        Ok(reply)
    }
    async fn exchange(&self, root: &Path, req: Request, deadline: Duration) -> Result<Vec<u8>> {
        let mut cmd = if let Some(file) = &self.local {
            let mut cmd = Command::new(std::env::current_exe()?);
            cmd.arg("node").arg(file);
            cmd
        } else {
            let mut cmd = Command::new("/usr/bin/ssh");
            cmd.arg("-F").arg(root.join("ssh_config")).args([
                "-T",
                "-oBatchMode=yes",
                "-oForwardAgent=no",
                "-oForwardX11=no",
                "-oClearAllForwardings=yes",
                "-oStrictHostKeyChecking=yes",
                "-oUpdateHostKeys=no",
                &format!("-oConnectTimeout={SSH_CONNECT_TIMEOUT_SECS}"),
                "-oControlPath=none",
                "-oIdentitiesOnly=yes",
                "--",
                self.ssh.as_deref().unwrap(),
                "soulsteads-manager-node",
            ]);
            cmd
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        timeout(deadline, async {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&serde_json::to_vec(&req)?)
                .await?;
            let mut bytes = Vec::new();
            child
                .stdout
                .take()
                .unwrap()
                .take(524289)
                .read_to_end(&mut bytes)
                .await?;
            ensure!(
                bytes.len() <= 524288 && child.wait().await?.success(),
                "node failed"
            );
            Ok(bytes)
        })
        .await?
    }

    pub async fn call(&self, root: &Path, req: Request) -> Result<Reply> {
        let inventory = matches!(req, Request::Inventory { .. });
        let bytes = self.exchange(root, req, rpc_timeout(inventory)).await?;
        let reply: Reply = serde_json::from_slice(&bytes)?;
        ensure!(
            reply.node == self.id
                && reply.outcome.is_none() == inventory
                && (if inventory {
                    (1..=MAX_INVENTORY_RESOURCES).contains(&reply.resources.len())
                } else {
                    reply.resources.is_empty()
                }),
            "wrong response"
        );
        let mut ids = HashSet::new();
        for r in &reply.resources {
            ensure!(
                valid(&r.id)
                    && ids.insert(&r.id)
                    && r.revision.len() == 64
                    && r.revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid resource"
            );
        }
        Ok(reply)
    }

    pub async fn storage(&self, root: &Path) -> Result<crate::disk::Reply> {
        let budget = Duration::from_secs(if self.ssh.is_some() { 9 } else { 3 });
        let request = Request::Storage {
            node: self.id.clone(),
        };
        let bytes = self.exchange(root, request, budget).await?;
        let reply: crate::disk::Reply = serde_json::from_slice(&bytes)?;
        ensure!(reply.valid_for(&self.id), "invalid storage response");
        Ok(reply)
    }

    pub async fn discover_hermes(&self, root: &Path, review: Option<Review>) -> Result<Discovery> {
        let req = Request::DiscoverHermes {
            node: self.id.clone(),
            review: review.clone(),
        };
        let bytes = self.exchange(root, req, Duration::from_secs(12)).await?;
        let reply: Discovery = serde_json::from_slice(&bytes)?;
        ensure!(
            reply.validate(&self.id, review.as_ref()),
            "wrong Hermes discovery response"
        );
        Ok(reply)
    }
}
pub(crate) fn valid_revision(revision: &str) -> bool {
    revision.len() == 64
        && revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub node: String,
    pub resource: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub embed: bool,
}
impl Integration {
    pub fn endpoint(&self) -> Result<url::Url> {
        let u = url::Url::parse(&self.url).map_err(|_| anyhow::anyhow!("invalid app URL"))?;
        ensure!(
            self.url.len() <= 1024
                && u.as_str() == self.url
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && (u.scheme() == "https"
                    || u.scheme() == "http"
                        && matches!(u.host_str(), Some("127.0.0.1" | "localhost"))),
            "use canonical HTTPS or loopback app URLs without credentials, queries or fragments"
        );
        Ok(u)
    }
}
#[test]
fn inventory_rpc_deadline_covers_full_probe_and_ssh_budgets() {
    let deadline = rpc_timeout(true);
    assert!(
        deadline > INVENTORY_PROBE_BUDGET + Duration::from_secs(SSH_CONNECT_TIMEOUT_SECS),
        "inventory deadline {deadline:?} cannot cover the probes and SSH"
    );
    assert!(deadline <= Duration::from_secs(45));
    assert_eq!(rpc_timeout(false), Duration::from_secs(32));
}

#[test]
fn only_direct_trusted_destinations() {
    for (url, ok) in [
        ("http://127.0.0.1:3420/chat", true),
        ("https://chat.example/", true),
        ("https://someone@chat.example/", false),
        ("http://chat.example/", false),
        ("https://chat.example/?access=hidden", false),
        ("javascript:void(0)", false),
    ] {
        let app = Integration {
            url: url.into(),
            node: "east".into(),
            resource: "chat".into(),
            name: "chat".into(),
            embed: true,
        };
        assert_eq!(app.endpoint().is_ok(), ok);
    }
}
