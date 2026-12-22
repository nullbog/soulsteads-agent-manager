//! Local, owner-invoked Messaging archive verification and staged installation.
//! No network, remote requests, service control, or activation.
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

#[derive(Clone, Copy)]
struct Release {
    asset: &'static str,
    sha256: &'static str,
    bytes: u64,
    #[cfg(target_os = "linux")]
    member: &'static str,
}

// Pin reviewed asset metadata from the official v0.7.0 release. Do not infer
// trust from a checksum supplied alongside an arbitrary file.
const X86_64: Release = Release {
    asset: "soulsteads-agent-messaging-v0.7.0-linux-x86_64.tar.gz",
    sha256: "700fc449de731091f72675c21985e68a0847ce11c74e040301b8b49a72d42275",
    bytes: 40_828_991,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-messaging-linux-x86_64/soulsteads-messaging",
};
const AARCH64: Release = Release {
    asset: "soulsteads-agent-messaging-v0.7.0-linux-aarch64.tar.gz",
    sha256: "0165108b622331833ca8f58ad2670880b4e03433f4ca31fcf4dd3bef1e89816f",
    bytes: 41_428_921,
    #[cfg(target_os = "linux")]
    member: "soulsteads-agent-messaging-linux-aarch64/soulsteads-messaging",
};

fn target() -> Result<Release> {
    ensure!(
        std::env::consts::OS == "linux",
        "Messaging archive preflight currently supports Linux only"
    );
    match std::env::consts::ARCH {
        "x86_64" => Ok(X86_64),
        "aarch64" => Ok(AARCH64),
        _ => anyhow::bail!("unsupported host architecture for Messaging archive preflight"),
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
    inspect_expected(archive, target()?)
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
        .context("unable to open local Messaging archive")?;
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
            release: "v0.7.0",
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

/// Host-owner enrollment used only for local observation in the Manager UI.
/// The grant does not allow install confirmation or service control.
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
            "Messaging install observation requires an explicit grant and separate absolute paths"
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
    pub(crate) fn new(outcome: Observation, archive_sha256: Option<&'static str>) -> Self {
        Self {
            outcome,
            release: "v0.7.0",
            archive_sha256,
            runtime_checked: false,
            install_granted: false,
        }
    }
}

pub(crate) fn observe(policy: &ObservationPolicy) -> Status {
    let Ok(release) = target() else {
        return Status::new(Observation::Unavailable, None);
    };
    #[cfg(target_os = "linux")]
    {
        local::observe(policy, release)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (policy, release);
        Status::new(Observation::Unavailable, None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallBinding {
    root_dev: u64,
    root_ino: u64,
    root_uid: u32,
    root_mode: u32,
    pub(crate) archive_sha256: String,
}

pub(crate) fn review_install(policy: &ObservationPolicy) -> Result<InstallBinding> {
    ensure!(
        policy.install,
        "Messaging install is not granted by the host owner"
    );
    policy.validate()?;
    #[cfg(target_os = "linux")]
    {
        local::review_install(policy)
    }
    #[cfg(not(target_os = "linux"))]
    anyhow::bail!("local Messaging installation currently supports Linux only")
}

pub(crate) fn confirm_install(
    policy: &ObservationPolicy,
    binding: &InstallBinding,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(
        policy.install,
        "Messaging install is not granted by the host owner"
    );
    policy.validate()?;
    #[cfg(target_os = "linux")]
    {
        local::install_reviewed(&policy.archive, &policy.root, Some(binding), recheck)?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (binding, recheck);
        anyhow::bail!("local Messaging installation currently supports Linux only")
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
        local::install_reviewed(archive, root, None, || Ok(()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (archive, root);
        anyhow::bail!("local Messaging installation currently supports Linux only")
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

    const DIRECTORY: &str = "soulsteads-agent-messaging-v0.7.0";
    const BINARY: &str = "soulsteads-messaging";
    const RECEIPT: &str = "install-receipt.json";
    const MAX_BINARY: u64 = 256 * 1024 * 1024;

    fn open_root(root: &Path) -> Result<(File, fs::Metadata)> {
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
        match fs::symlink_metadata(root.join(DIRECTORY)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            _ => anyhow::bail!("destination exists or cannot be inspected"),
        }
        Ok((root_file, parent))
    }

    fn binding(parent: &fs::Metadata, archive_sha256: String) -> InstallBinding {
        InstallBinding {
            root_dev: parent.dev(),
            root_ino: parent.ino(),
            root_uid: parent.uid(),
            root_mode: parent.mode(),
            archive_sha256,
        }
    }

    pub(super) fn review_install(policy: &ObservationPolicy) -> Result<InstallBinding> {
        let release = target()?;
        check_glibc()?;
        let (_root_file, parent) = open_root(&policy.root)?;
        ensure!(
            fs::canonicalize(&policy.archive)? == policy.archive,
            "archive path must be canonical"
        );
        let inspection = inspect_expected(&policy.archive, release)?;
        ensure!(
            same_directory(&policy.root, &parent)?,
            "install parent changed"
        );
        Ok(binding(&parent, inspection.sha256))
    }

    pub(super) fn install_reviewed(
        archive: &Path,
        root: &Path,
        expected: Option<&InstallBinding>,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<InstallReceipt> {
        let release = target()?;
        check_glibc()?;
        let (root_file, parent) = open_root(root)?;
        if expected.is_some() {
            ensure!(
                fs::canonicalize(archive)? == archive,
                "archive path must be canonical"
            );
        }
        let (inspection, data) = read_verified(archive, release)?;
        ensure!(
            expected
                .is_none_or(|reviewed| *reviewed == binding(&parent, inspection.sha256.clone())),
            "reviewed root or archive differs"
        );
        let stage = tempfile::Builder::new()
            .prefix(".messaging-install-")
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
            .open(stage.path().join(BINARY))?;
        extract_member(&data, release.member, &mut binary)?;
        commit(
            root,
            &root_file,
            &parent,
            stage,
            binary,
            &inspection.sha256,
            recheck,
        )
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
        if policy.validate().is_err()
            || fs::canonicalize(&policy.root).ok().as_deref() != Some(policy.root.as_path())
            || crate::owner::private_root(&policy.root).is_err()
        {
            return Status::new(Observation::Unavailable, None);
        }
        let installed = policy.root.join(DIRECTORY);
        match fs::symlink_metadata(&installed) {
            Ok(_) => {
                // Receipt matching is distinct from proving package provenance
                // or runtime health. A local install may predate Manager.
                let outcome = if receipt_matches(&installed, release).unwrap_or(false) {
                    Observation::ReceiptMatches
                } else {
                    Observation::ExistingUnverified
                };
                Status::new(outcome, None)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if fs::canonicalize(&policy.archive).ok().as_deref()
                    != Some(policy.archive.as_path())
                    || inspect_expected(&policy.archive, release).is_err()
                {
                    Status::new(Observation::ArchiveRejected, None)
                } else {
                    let mut status =
                        Status::new(Observation::ArchiveVerified, Some(release.sha256));
                    status.install_granted = policy.install;
                    status
                }
            }
            Err(_) => Status::new(Observation::Unavailable, None),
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
            stored.release == "v0.7.0"
                && stored.archive_sha256 == release.sha256
                && stored.install_directory == installed
                && stored.archive_verified
                && stored.installed
                && !stored.runtime_checked
                && !stored.service_started,
            "wrong installation receipt"
        );
        let mut binary = open(BINARY, 0o700)?;
        Ok(binary_digest(&mut binary)? == (stored.binary_sha256, stored.binary_bytes))
    }

    fn check_glibc() -> Result<()> {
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
            output.status.success() && (major > 2 || (major == 2 && minor >= 39)),
            "Messaging requires glibc 2.39 or newer"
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
            .context("start system tar for official Messaging archive")?;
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
            "expected Messaging archive member could not be extracted"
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
        archive_sha256: &str,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<InstallReceipt> {
        fs::set_permissions(stage.path(), Permissions::from_mode(0o700))?;
        let (binary_sha256, binary_bytes) = binary_digest(&mut binary)?;
        binary.set_permissions(Permissions::from_mode(0o700))?;
        binary.sync_all()?;
        let receipt = InstallReceipt {
            release: "v0.7.0",
            archive_sha256: archive_sha256.to_owned(),
            binary_sha256,
            binary_bytes,
            install_directory: root.join(DIRECTORY),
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
            DIRECTORY,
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
            .open(receipt.install_directory.join(BINARY))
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
            let commit_fixture = |bytes: &[u8]| -> Result<InstallReceipt> {
                let stage = tempfile::tempdir_in(root.path())?;
                let mut binary = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(stage.path().join(BINARY))?;
                binary.write_all(bytes)?;
                commit(
                    root.path(),
                    &root_file,
                    &parent,
                    stage,
                    binary,
                    X86_64.sha256,
                    || Ok(()),
                )
            };
            let receipt = commit_fixture(b"test binary")?;
            assert!(!receipt.runtime_checked);
            assert!(!receipt.service_started);
            assert_eq!(
                fs::read(receipt.install_directory.join(BINARY))?,
                b"test binary"
            );
            let receipt_before = fs::read(receipt.install_directory.join(RECEIPT))?;
            assert!(receipt_matches(&receipt.install_directory, X86_64)?);
            assert!(commit_fixture(b"different binary").is_err());
            assert_eq!(
                fs::read(receipt.install_directory.join(BINARY))?,
                b"test binary"
            );
            assert_eq!(
                fs::read(receipt.install_directory.join(RECEIPT))?,
                receipt_before
            );
            fs::write(receipt.install_directory.join(BINARY), b"tampered")?;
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
