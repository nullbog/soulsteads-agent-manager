//! Local, owner-invoked verification and staged native product installation.
//! No network, remote requests, service control, or activation.
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

/// Supported local products with reviewed official Linux release artifacts.
/// No caller-provided URL, executable, member name or destination leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NativeProduct {
    Messaging,
    Workboard,
    Router,
    Harness,
    Gateway,
    Forge,
    Computer,
    Acp,
}

impl NativeProduct {
    pub(crate) fn version(self) -> &'static str {
        match self {
            Self::Messaging => "v0.7.0",
            Self::Workboard => "v0.5.0",
            Self::Router | Self::Forge => "v0.4.0",
            Self::Harness | Self::Gateway | Self::Computer | Self::Acp => "v0.2.0",
        }
    }

    #[cfg(target_os = "linux")]
    fn directory(self) -> &'static str {
        match self {
            Self::Messaging => "soulsteads-agent-messaging-v0.7.0",
            Self::Workboard => "soulsteads-agent-workboard-v0.5.0",
            Self::Router => "soulsteads-model-router-v0.4.0",
            Self::Harness => "soulsteads-agent-harness-v0.2.0",
            Self::Gateway => "soulsteads-agent-gateway-v0.2.0",
            Self::Forge => "soulsteads-agent-forge-v0.4.0",
            Self::Computer => "soulsteads-agent-computer-v0.2.0",
            Self::Acp => "soulsteads-acp-v0.2.0",
        }
    }

    #[cfg(target_os = "linux")]
    fn binary(self) -> &'static str {
        match self {
            Self::Messaging => "soulsteads-messaging",
            Self::Workboard => "soulsteads-workboard",
            Self::Router => "soulsteads-router",
            Self::Harness => "soulsteads-harness",
            Self::Gateway => "soulsteads-agent-gateway",
            Self::Forge => "soulsteads-forge",
            Self::Computer => "agent-computer",
            Self::Acp => "soulsteads-acp",
        }
    }

    #[cfg(target_os = "linux")]
    fn glibc_minor(self) -> u32 {
        match self {
            Self::Router => 34,
            Self::Gateway => 38,
            Self::Messaging
            | Self::Workboard
            | Self::Harness
            | Self::Forge
            | Self::Computer
            | Self::Acp => 39,
        }
    }
}

#[derive(Clone, Copy)]
struct Release {
    product: NativeProduct,
    asset: &'static str,
    sha256: &'static str,
    bytes: u64,
    #[cfg(target_os = "linux")]
    member: &'static str,
}

// Pin reviewed asset metadata from each official release. Do not infer
// trust from a checksum supplied alongside an arbitrary file.
const X86_64: Release = Release {
    product: NativeProduct::Messaging,
    asset: "soulsteads-agent-messaging-v0.7.0-linux-x86_64.tar.gz",
    sha256: "700fc449de731091f72675c21985e68a0847ce11c74e040301b8b49a72d42275",
    bytes: 40_828_991,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-messaging-linux-x86_64/soulsteads-messaging",
};
const AARCH64: Release = Release {
    product: NativeProduct::Messaging,
    asset: "soulsteads-agent-messaging-v0.7.0-linux-aarch64.tar.gz",
    sha256: "0165108b622331833ca8f58ad2670880b4e03433f4ca31fcf4dd3bef1e89816f",
    bytes: 41_428_921,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-messaging-linux-aarch64/soulsteads-messaging",
};

const WORKBOARD_X86_64: Release = Release {
    product: NativeProduct::Workboard,
    asset: "soulsteads-agent-workboard-linux-x86_64.tar.gz",
    sha256: "24df7ab7f52292b6a3bcff2b7483242bde33898a4f176368b05e63d3fe688a01",
    bytes: 4_361_986,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-workboard-linux-x86_64/soulsteads-workboard",
};
const WORKBOARD_AARCH64: Release = Release {
    product: NativeProduct::Workboard,
    asset: "soulsteads-agent-workboard-linux-aarch64.tar.gz",
    sha256: "37040782860d1331c3d303fac9b14ec9f10213a7c7238e887b7f23667b079f29",
    bytes: 4_334_375,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-workboard-linux-aarch64/soulsteads-workboard",
};
const ROUTER_X86_64: Release = Release {
    product: NativeProduct::Router,
    asset: "soulsteads-model-router-linux-x86_64.tar.gz",
    sha256: "4ae3759de6bf6fbe5d66047978ea5d9508adbf86e270042d8dc62b013d2aef4c",
    bytes: 7_121_147,
    #[cfg(target_os = "linux")]
    member: "soulsteads-model-router-linux-x86_64/soulsteads-router",
};
const ROUTER_AARCH64: Release = Release {
    product: NativeProduct::Router,
    asset: "soulsteads-model-router-linux-aarch64.tar.gz",
    sha256: "129e8bc2813c964291686e69a2beb70d079284d90b8a148a7f6096b596545e07",
    bytes: 7_128_699,
    #[cfg(target_os = "linux")]
    member: "soulsteads-model-router-linux-aarch64/soulsteads-router",
};
const HARNESS_X86_64: Release = Release {
    product: NativeProduct::Harness,
    asset: "soulsteads-harness-0.2.0-linux-amd64.tar.gz",
    sha256: "7e5fc14a871b8119b8a6269049757813a1dd38e39c17e2439dea3700b6bb7e91",
    bytes: 15_527_912,
    #[cfg(target_os = "linux")]
    member: "soulsteads-harness",
};
const HARNESS_AARCH64: Release = Release {
    product: NativeProduct::Harness,
    asset: "soulsteads-harness-0.2.0-linux-arm64.tar.gz",
    sha256: "ac4f7288a22f0f80e2e7c174249d0fc8f1c60d64c9afd223793825833cd96bc9",
    bytes: 14_657_987,
    #[cfg(target_os = "linux")]
    member: "soulsteads-harness",
};
const GATEWAY_X86_64: Release = Release {
    product: NativeProduct::Gateway,
    asset: "soulsteads-agent-gateway-linux-x86_64.tar.gz",
    sha256: "4dfe628f08166abbeeb8fb5f68215ff0eb6e481d32e3700d4f14a3013c59d4dd",
    bytes: 8_429_398,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-gateway-linux-x86_64/soulsteads-agent-gateway",
};
const GATEWAY_AARCH64: Release = Release {
    product: NativeProduct::Gateway,
    asset: "soulsteads-agent-gateway-linux-aarch64.tar.gz",
    sha256: "32f12a6e0819f5f11a2a981655e8c5806429cbdff4efeb9a11946c9fcdcc5698",
    bytes: 8_484_826,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-gateway-linux-aarch64/soulsteads-agent-gateway",
};
const FORGE_X86_64: Release = Release {
    product: NativeProduct::Forge,
    asset: "soulsteads-agent-forge-linux-x86_64.tar.gz",
    sha256: "9100dfbe1f1452fe43e4f156d0d1dc4954677692df93dd9eb91b008a48003e4c",
    bytes: 18_008_208,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-forge-linux-x86_64/soulsteads-forge",
};
const FORGE_AARCH64: Release = Release {
    product: NativeProduct::Forge,
    asset: "soulsteads-agent-forge-linux-aarch64.tar.gz",
    sha256: "3d32aae534e6abc7557885da057e48ec5f651bbd0ffa0ddc4d7fbc28fbd1a5d4",
    bytes: 17_967_212,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-forge-linux-aarch64/soulsteads-forge",
};
const COMPUTER_X86_64: Release = Release {
    product: NativeProduct::Computer,
    asset: "agent-computer-v0.2.0-x86_64-unknown-linux-gnu.tar.gz",
    sha256: "a501f4117998b9277d91cd9b36b9d16d1395931f4e0da7b5d940318b099909ce",
    bytes: 2_299_962,
    #[cfg(target_os = "linux")]
    member: "agent-computer",
};
const COMPUTER_AARCH64: Release = Release {
    product: NativeProduct::Computer,
    asset: "agent-computer-v0.2.0-aarch64-unknown-linux-gnu.tar.gz",
    sha256: "53a4e5ce698c5e56669bc999e1fb81ff7a76bad009315c2e11710adc48731b9f",
    bytes: 2_217_279,
    #[cfg(target_os = "linux")]
    member: "agent-computer",
};

const ACP_X86_64: Release = Release {
    product: NativeProduct::Acp,
    asset: "soulsteads-acp-v0.2.0-linux-x86_64.tar.gz",
    sha256: "eb35b54caa87f4a6de20dd4b98d76005c537c0892310abfba570696248dc92ed",
    bytes: 3_813_888,
    #[cfg(target_os = "linux")]
    member: "soulsteads-acp-linux-x86_64/soulsteads-acp",
};
const ACP_AARCH64: Release = Release {
    product: NativeProduct::Acp,
    asset: "soulsteads-acp-v0.2.0-linux-aarch64.tar.gz",
    sha256: "8286ad3ef84593d1940514c505c79eb45a021c265d29edccf02ab096a7883ab7",
    bytes: 3_668_637,
    #[cfg(target_os = "linux")]
    member: "soulsteads-acp-linux-aarch64/soulsteads-acp",
};

fn target(product: NativeProduct) -> Result<Release> {
    ensure!(
        std::env::consts::OS == "linux",
        "Native archive preflight currently supports Linux only"
    );
    use NativeProduct::*;
    match (product, std::env::consts::ARCH) {
        (Messaging, "x86_64") => Ok(X86_64),
        (Messaging, "aarch64") => Ok(AARCH64),
        (Workboard, "x86_64") => Ok(WORKBOARD_X86_64),
        (Workboard, "aarch64") => Ok(WORKBOARD_AARCH64),
        (Router, "x86_64") => Ok(ROUTER_X86_64),
        (Router, "aarch64") => Ok(ROUTER_AARCH64),
        (Harness, "x86_64") => Ok(HARNESS_X86_64),
        (Harness, "aarch64") => Ok(HARNESS_AARCH64),
        (Gateway, "x86_64") => Ok(GATEWAY_X86_64),
        (Gateway, "aarch64") => Ok(GATEWAY_AARCH64),
        (Forge, "x86_64") => Ok(FORGE_X86_64),
        (Forge, "aarch64") => Ok(FORGE_AARCH64),
        (Computer, "x86_64") => Ok(COMPUTER_X86_64),
        (Computer, "aarch64") => Ok(COMPUTER_AARCH64),
        (Acp, "x86_64") => Ok(ACP_X86_64),
        (Acp, "aarch64") => Ok(ACP_AARCH64),
        _ => anyhow::bail!("unsupported host architecture for native archive preflight"),
    }
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    release: &'static str,
    asset: &'static str,
    sha256: String,
    bytes: u64,
    archive_verified: bool,
    runtime_checked: bool,
    installed: bool,
    service_started: bool,
}

pub fn inspect(archive: &Path) -> Result<Inspection> {
    inspect_expected(archive, target(NativeProduct::Messaging)?)
}

fn inspect_expected(archive: &Path, release: Release) -> Result<Inspection> {
    Ok(read_verified(archive, release)?.0)
}

fn read_verified(archive: &Path, release: Release) -> Result<(Inspection, Vec<u8>)> {
    ensure!(
        archive.file_name().and_then(|name| name.to_str()) == Some(release.asset),
        "select the official {} archive for this host",
        release.asset,
    );
    // Do not follow a final symlink or block opening a FIFO. Inspection is
    // local only and uses a single opened descriptor throughout.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(archive)
        .context("unable to open local native archive")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "archive must be a regular file");
    ensure!(
        metadata.len() == release.bytes,
        "archive size differs from reviewed release"
    );
    let mut reader = file.take(release.bytes + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    let mut data = Vec::new();
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buffer[..n]);
        data.extend_from_slice(&buffer[..n]);
    }
    ensure!(
        total == release.bytes,
        "archive length changed during inspection"
    );
    let sha256 = format!("{:x}", hasher.finalize());
    ensure!(
        sha256 == release.sha256,
        "archive checksum differs from reviewed release"
    );
    Ok((
        Inspection {
            release: release.product.version(),
            asset: release.asset,
            sha256,
            bytes: total,
            archive_verified: true,
            runtime_checked: false,
            installed: false,
            service_started: false,
        },
        data,
    ))
}

/// Exact host-owner native archive enrollment. Install and observation grants
/// are distinct and neither permits service control.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObservationPolicy {
    archive: std::path::PathBuf,
    root: std::path::PathBuf,
    inspect: bool,
    #[serde(default)]
    install: bool,
}

impl ObservationPolicy {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.inspect
                && self.archive.is_absolute()
                && self.root.is_absolute()
                && !self.archive.starts_with(&self.root)
                && !self.root.starts_with(&self.archive),
            "Native install observation requires an explicit grant and separate absolute paths"
        );
        Ok(())
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Observation {
    NotEnrolled,
    Unavailable,
    #[cfg(target_os = "linux")]
    ArchiveRejected,
    #[cfg(target_os = "linux")]
    ArchiveVerified,
    #[cfg(target_os = "linux")]
    ReceiptMatches,
    #[cfg(target_os = "linux")]
    ExistingUnverified,
}

#[derive(Debug, Serialize)]
pub(crate) struct Status {
    pub outcome: Observation,
    pub release: &'static str,
    pub archive_sha256: Option<&'static str>,
    pub runtime_checked: bool,
    pub install_granted: bool,
}

impl Status {
    pub(crate) fn new(
        product: NativeProduct,
        outcome: Observation,
        archive_sha256: Option<&'static str>,
    ) -> Self {
        Self {
            outcome,
            release: product.version(),
            archive_sha256,
            runtime_checked: false,
            install_granted: false,
        }
    }
}

pub(crate) fn observe(product: NativeProduct, policy: &ObservationPolicy) -> Status {
    let Ok(release) = target(product) else {
        return Status::new(product, Observation::Unavailable, None);
    };
    #[cfg(target_os = "linux")]
    {
        local::observe(policy, release)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (policy, release);
        Status::new(product, Observation::Unavailable, None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallBinding {
    product: NativeProduct,
    root_dev: u64,
    root_ino: u64,
    root_uid: u32,
    root_mode: u32,
    pub(crate) archive_sha256: String,
}

pub(crate) fn review_install(
    product: NativeProduct,
    policy: &ObservationPolicy,
) -> Result<InstallBinding> {
    ensure!(
        policy.install,
        "Native install is not granted by the host owner"
    );
    policy.validate()?;
    #[cfg(target_os = "linux")]
    {
        local::review_install(product, policy)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = product;
        anyhow::bail!("local native installation currently supports Linux only")
    }
}

pub(crate) fn confirm_install(
    product: NativeProduct,
    policy: &ObservationPolicy,
    binding: &InstallBinding,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(
        policy.install,
        "Native install is not granted by the host owner"
    );
    policy.validate()?;
    #[cfg(target_os = "linux")]
    {
        local::install_reviewed(
            product,
            &policy.archive,
            &policy.root,
            Some(binding),
            recheck,
        )?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (product, binding, recheck);
        anyhow::bail!("local native installation currently supports Linux only")
    }
}

#[derive(Debug, Serialize)]
pub struct InstallReceipt {
    release: &'static str,
    archive_sha256: String,
    binary_sha256: String,
    binary_bytes: u64,
    install_directory: std::path::PathBuf,
    archive_verified: bool,
    installed: bool,
    runtime_checked: bool,
    service_started: bool,
}

pub fn install(archive: &Path, root: &Path, confirm_release: &str) -> Result<InstallReceipt> {
    ensure!(
        confirm_release == "v0.7.0",
        "review the archive and confirm v0.7.0"
    );
    #[cfg(target_os = "linux")]
    {
        local::install_reviewed(NativeProduct::Messaging, archive, root, None, || Ok(()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (archive, root);
        anyhow::bail!("local native installation currently supports Linux only")
    }
}

#[cfg(target_os = "linux")]
mod local {
    use super::*;
    use rustix::fs::{self as at, RenameFlags};
    use std::{
        fs::{self, File, Permissions},
        io::{self, Seek, SeekFrom, Write},
        os::unix::fs::{MetadataExt, PermissionsExt},
        process::{Command, Stdio},
    };

    const RECEIPT: &str = "install-receipt.json";
    const MAX_BINARY: u64 = 256 * 1024 * 1024;

    fn open_root(product: NativeProduct, root: &Path) -> Result<(File, fs::Metadata)> {
        ensure!(
            crate::policy_edit::owner_uid() != 0,
            "run as the host owner, not root"
        );
        ensure!(
            root.is_absolute() && fs::canonicalize(root)? == root,
            "choose an existing canonical absolute install parent (no symlinks)"
        );
        crate::owner::private_root(root)?;
        let root_file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(root)?;
        let parent = root_file.metadata()?;
        ensure!(
            parent.uid() == crate::policy_edit::owner_uid() && parent.mode() & 0o077 == 0,
            "use an owned private install parent (0700)"
        );
        ensure!(same_directory(root, &parent)?, "install parent changed");
        match fs::symlink_metadata(root.join(product.directory())) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            _ => anyhow::bail!("destination exists or cannot be inspected"),
        }
        Ok((root_file, parent))
    }

    fn binding(
        product: NativeProduct,
        parent: &fs::Metadata,
        archive_sha256: String,
    ) -> InstallBinding {
        InstallBinding {
            product,
            root_dev: parent.dev(),
            root_ino: parent.ino(),
            root_uid: parent.uid(),
            root_mode: parent.mode(),
            archive_sha256,
        }
    }

    pub(super) fn review_install(
        product: NativeProduct,
        policy: &ObservationPolicy,
    ) -> Result<InstallBinding> {
        let release = target(product)?;
        check_glibc(product)?;
        let (_root_file, parent) = open_root(product, &policy.root)?;
        ensure!(
            fs::canonicalize(&policy.archive)? == policy.archive,
            "archive path must be canonical"
        );
        let inspection = inspect_expected(&policy.archive, release)?;
        ensure!(
            same_directory(&policy.root, &parent)?,
            "install parent changed"
        );
        Ok(binding(product, &parent, inspection.sha256))
    }

    pub(super) fn install_reviewed(
        product: NativeProduct,
        archive: &Path,
        root: &Path,
        expected: Option<&InstallBinding>,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<InstallReceipt> {
        let release = target(product)?;
        check_glibc(product)?;
        let (root_file, parent) = open_root(product, root)?;
        if expected.is_some() {
            ensure!(
                fs::canonicalize(archive)? == archive,
                "archive path must be canonical"
            );
        }
        let (inspection, data) = read_verified(archive, release)?;
        ensure!(
            expected.is_none_or(
                |reviewed| *reviewed == binding(product, &parent, inspection.sha256.clone())
            ),
            "reviewed root or archive differs"
        );
        let stage = tempfile::Builder::new()
            .prefix(".native-install-")
            .tempdir_in(root)?;
        ensure!(
            same_directory(root, &parent)?,
            "install parent changed; no installation published"
        );
        let mut binary = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(stage.path().join(product.binary()))?;
        extract_member(&data, release.member, &mut binary)?;
        commit(root, &root_file, &parent, stage, binary, release, recheck)
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct StoredReceipt {
        release: String,
        archive_sha256: String,
        binary_sha256: String,
        binary_bytes: u64,
        install_directory: std::path::PathBuf,
        archive_verified: bool,
        installed: bool,
        runtime_checked: bool,
        service_started: bool,
    }

    pub(super) fn observe(policy: &ObservationPolicy, release: Release) -> Status {
        let product = release.product;
        if policy.validate().is_err()
            || fs::canonicalize(&policy.root).ok().as_deref() != Some(policy.root.as_path())
            || crate::owner::private_root(&policy.root).is_err()
        {
            return Status::new(product, Observation::Unavailable, None);
        }
        let installed = policy.root.join(product.directory());
        match fs::symlink_metadata(&installed) {
            Ok(_) => {
                // Receipt matching is distinct from proving package provenance
                // or runtime health. A local install may predate Manager.
                let outcome = if receipt_matches(&installed, release).unwrap_or(false) {
                    Observation::ReceiptMatches
                } else {
                    Observation::ExistingUnverified
                };
                Status::new(product, outcome, None)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if fs::canonicalize(&policy.archive).ok().as_deref()
                    != Some(policy.archive.as_path())
                    || inspect_expected(&policy.archive, release).is_err()
                {
                    Status::new(product, Observation::ArchiveRejected, None)
                } else {
                    let mut status =
                        Status::new(product, Observation::ArchiveVerified, Some(release.sha256));
                    status.install_granted = policy.install;
                    status
                }
            }
            Err(_) => Status::new(product, Observation::Unavailable, None),
        }
    }

    fn receipt_matches(installed: &Path, release: Release) -> Result<bool> {
        crate::owner::private_root(installed)?;
        let open = |name: &str, mode: u32| -> Result<File> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(installed.join(name))?;
            let meta = file.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.uid() == crate::policy_edit::owner_uid()
                    && meta.mode() & 0o777 == mode
                    && meta.nlink() == 1,
                "not a private installation file"
            );
            Ok(file)
        };
        let receipt = open(RECEIPT, 0o600)?;
        ensure!(receipt.metadata()?.len() <= 4096, "receipt too large");
        let stored: StoredReceipt = serde_json::from_reader(receipt.take(4097))?;
        ensure!(
            stored.release == release.product.version()
                && stored.archive_sha256 == release.sha256
                && stored.install_directory == installed
                && stored.archive_verified
                && stored.installed
                && !stored.runtime_checked
                && !stored.service_started,
            "wrong installation receipt"
        );
        let mut binary = open(release.product.binary(), 0o700)?;
        Ok(binary_digest(&mut binary)? == (stored.binary_sha256, stored.binary_bytes))
    }

    fn check_glibc(product: NativeProduct) -> Result<()> {
        let output = Command::new("/usr/bin/getconf")
            .arg("GNU_LIBC_VERSION")
            .env_clear()
            .output()
            .context("check required glibc version")?;
        let version = std::str::from_utf8(&output.stdout)?
            .trim()
            .strip_prefix("glibc ")
            .context("unable to identify glibc")?;
        let (major, minor) = version.split_once('.').context("invalid glibc version")?;
        let major: u32 = major.parse()?;
        let minor: u32 = minor.parse()?;
        ensure!(
            output.status.success()
                && (major > 2 || (major == 2 && minor >= product.glibc_minor())),
            "native release requires glibc 2.{} or newer",
            product.glibc_minor()
        );
        Ok(())
    }

    fn same_directory(path: &Path, previous: &fs::Metadata) -> Result<bool> {
        let current = fs::symlink_metadata(path)?;
        Ok(current.is_dir()
            && current.dev() == previous.dev()
            && current.ino() == previous.ino()
            && current.uid() == previous.uid()
            && current.mode() & 0o077 == 0)
    }

    // The input is a private copy of the exact pinned archive bytes. Never
    // unpack a directory tree; stream only one fixed member into our own file.
    fn extract_member(data: &[u8], member: &str, output: &mut File) -> Result<()> {
        let mut input = tempfile::tempfile()?;
        input.write_all(data)?;
        input.seek(SeekFrom::Start(0))?;
        let mut child = Command::new("/usr/bin/tar")
            .args(["-xOzf", "-", "--", member])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start system tar for official native archive")?;
        let mut stdout = child
            .stdout
            .take()
            .context("read archive member")?
            .take(MAX_BINARY + 1);
        let copied = io::copy(&mut stdout, output);
        drop(stdout);
        if !matches!(copied, Ok(size) if size > 0 && size <= MAX_BINARY) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("archive member is empty, too large, or could not be read");
        }
        ensure!(
            child.wait()?.success(),
            "expected native archive member could not be extracted"
        );
        Ok(())
    }

    fn binary_digest(file: &mut File) -> Result<(String, u64)> {
        file.seek(SeekFrom::Start(0))?;
        let mut reader = file.take(MAX_BINARY + 1);
        let mut total = 0;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            hasher.update(&buf[..n]);
        }
        ensure!(total > 0 && total <= MAX_BINARY, "invalid binary length");
        Ok((format!("{:x}", hasher.finalize()), total))
    }

    fn commit(
        root: &Path,
        root_file: &File,
        parent: &fs::Metadata,
        stage: tempfile::TempDir,
        mut binary: File,
        release: Release,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<InstallReceipt> {
        let product = release.product;
        fs::set_permissions(stage.path(), Permissions::from_mode(0o700))?;
        let (binary_sha256, binary_bytes) = binary_digest(&mut binary)?;
        binary.set_permissions(Permissions::from_mode(0o700))?;
        binary.sync_all()?;
        let receipt = InstallReceipt {
            release: product.version(),
            archive_sha256: release.sha256.to_owned(),
            binary_sha256,
            binary_bytes,
            install_directory: root.join(product.directory()),
            archive_verified: true,
            installed: true,
            runtime_checked: false,
            service_started: false,
        };
        let mut report = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(stage.path().join(RECEIPT))?;
        let mut receipt_bytes = serde_json::to_vec_pretty(&receipt)?;
        receipt_bytes.push(b'\n');
        report.write_all(&receipt_bytes)?;
        report.sync_all()?;
        File::open(stage.path())?.sync_all()?;
        ensure!(
            same_directory(root, parent)?,
            "install parent changed; no installation published"
        );
        let stage_name = stage
            .path()
            .file_name()
            .context("missing staging directory name")?;
        // Publish binary and receipt together. Never replace an existing
        // destination, even if it appeared after inspection.
        recheck()?;
        at::renameat_with(
            root_file,
            stage_name,
            root_file,
            product.directory(),
            RenameFlags::NOREPLACE,
        )
        .context("install not published; destination may already exist")?;
        // From this point onward, an error must be treated as an uncertain
        // receipt; do not retry into that directory or remove it automatically.
        root_file
            .sync_all()
            .context("installation published; inspect receipt before retrying")?;
        ensure!(
            same_directory(root, parent)?,
            "installation published; install parent changed, inspect receipt"
        );
        let mut readback = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(receipt.install_directory.join(product.binary()))
            .context("installation published; inspect receipt before retrying")?;
        let metadata = readback.metadata()?;
        ensure!(
            metadata.is_file()
                && metadata.uid() == parent.uid()
                && metadata.mode() & 0o777 == 0o700,
            "installation published; binary ownership or permissions changed"
        );
        ensure!(
            binary_digest(&mut readback)? == (receipt.binary_sha256.clone(), receipt.binary_bytes),
            "installation published; readback differs from receipt"
        );
        let report = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(receipt.install_directory.join(RECEIPT))
            .context("installation published; inspect receipt before retrying")?;
        let metadata = report.metadata()?;
        ensure!(
            metadata.is_file()
                && metadata.uid() == parent.uid()
                && metadata.mode() & 0o777 == 0o600,
            "installation published; receipt ownership or permissions changed"
        );
        let mut actual = Vec::new();
        report
            .take(receipt_bytes.len() as u64 + 1)
            .read_to_end(&mut actual)?;
        ensure!(
            actual == receipt_bytes,
            "installation published; receipt readback differs"
        );
        Ok(receipt)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn extracts_only_the_expected_member_from_disposable_fixture() -> Result<()> {
            let root = tempfile::tempdir()?;
            fs::create_dir(root.path().join("fixture"))?;
            fs::write(root.path().join("fixture/binary"), b"binary")?;
            fs::write(root.path().join("fixture/other"), b"other")?;
            let archive = Command::new("/usr/bin/tar")
                .args(["-czf", "-", "fixture"])
                .current_dir(root.path())
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .output()?;
            ensure!(archive.status.success(), "fixture archive creation failed");
            let mut out = tempfile::tempfile()?;
            extract_member(&archive.stdout, "fixture/binary", &mut out)?;
            out.seek(SeekFrom::Start(0))?;
            let mut bytes = Vec::new();
            out.read_to_end(&mut bytes)?;
            assert_eq!(bytes, b"binary");
            assert!(
                extract_member(
                    &archive.stdout,
                    "fixture/missing",
                    &mut tempfile::tempfile()?
                )
                .is_err()
            );
            Ok(())
        }

        #[test]
        fn commits_binary_and_receipt_without_replacement() -> Result<()> {
            let root = tempfile::tempdir()?;
            fs::set_permissions(root.path(), Permissions::from_mode(0o700))?;
            let root_file = File::open(root.path())?;
            let parent = root_file.metadata()?;
            let commit_fixture = |release: Release, bytes: &[u8]| -> Result<InstallReceipt> {
                let product = release.product;
                let stage = tempfile::tempdir_in(root.path())?;
                let mut binary = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(stage.path().join(product.binary()))?;
                binary.write_all(bytes)?;
                commit(
                    root.path(),
                    &root_file,
                    &parent,
                    stage,
                    binary,
                    release,
                    || Ok(()),
                )
            };
            let product = NativeProduct::Messaging;
            let receipt = commit_fixture(X86_64, b"test binary")?;
            assert!(!receipt.runtime_checked);
            assert!(!receipt.service_started);
            assert_eq!(
                fs::read(receipt.install_directory.join(product.binary()))?,
                b"test binary"
            );
            let receipt_before = fs::read(receipt.install_directory.join(RECEIPT))?;
            assert!(receipt_matches(&receipt.install_directory, X86_64)?);
            assert!(commit_fixture(X86_64, b"different binary").is_err());
            assert_eq!(
                fs::read(receipt.install_directory.join(product.binary()))?,
                b"test binary"
            );
            assert_eq!(
                fs::read(receipt.install_directory.join(RECEIPT))?,
                receipt_before
            );
            for release in [
                WORKBOARD_X86_64,
                ROUTER_X86_64,
                HARNESS_X86_64,
                GATEWAY_X86_64,
                FORGE_X86_64,
                COMPUTER_X86_64,
                ACP_X86_64,
            ] {
                let other = commit_fixture(release, b"other product binary")?;
                assert_ne!(other.install_directory, receipt.install_directory);
                assert_eq!(other.release, release.product.version());
                assert!(receipt_matches(&other.install_directory, release)?);
                assert!(receipt_matches(&other.install_directory, X86_64).is_err());
                assert!(commit_fixture(release, b"replacement").is_err());
            }
            assert!(receipt_matches(&receipt.install_directory, X86_64)?);
            fs::write(
                receipt.install_directory.join(product.binary()),
                b"tampered",
            )?;
            assert!(!receipt_matches(&receipt.install_directory, X86_64)?);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    const TEST_RELEASE: Release = Release {
        product: NativeProduct::Messaging,
        asset: "fixture.tar.gz",
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        bytes: 3,
        #[cfg(target_os = "linux")]
        member: "fixture/binary",
    };

    #[test]
    fn inspection_verifies_bytes_without_installing() -> Result<()> {
        let root = tempfile::tempdir()?;
        let archive = root.path().join(TEST_RELEASE.asset);
        fs::write(&archive, b"abc")?;
        let result = inspect_expected(&archive, TEST_RELEASE)?;
        assert!(result.archive_verified);
        assert!(!result.runtime_checked);
        assert!(!result.installed);
        assert!(!result.service_started);
        assert_eq!(result.bytes, 3);
        assert_eq!(fs::read(&archive)?, b"abc");
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn preflight_rejects_tamper_wrong_name_directory_and_symlink() -> Result<()> {
        let root = tempfile::tempdir()?;
        let archive = root.path().join(TEST_RELEASE.asset);
        let other = root.path().join("other");
        fs::write(&archive, b"abd")?;
        assert!(inspect_expected(&archive, TEST_RELEASE).is_err());
        fs::write(&archive, b"abcd")?;
        assert!(inspect_expected(&archive, TEST_RELEASE).is_err());
        fs::write(&other, b"abc")?;
        assert!(inspect_expected(&other, TEST_RELEASE).is_err());
        fs::remove_file(&archive)?;
        fs::create_dir(&archive)?;
        assert!(inspect_expected(&archive, TEST_RELEASE).is_err());
        fs::remove_dir(&archive)?;
        symlink(&other, &archive)?;
        assert!(inspect_expected(&archive, TEST_RELEASE).is_err());
        Ok(())
    }
}
