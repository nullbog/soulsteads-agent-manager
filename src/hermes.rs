//! Explicit local onboarding. No configuration contents, environment or sessions are read.
use crate::node::{valid, validate_plan};
use anyhow::{Context, Result, ensure};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, fstat, openat, statat},
    io::Errno,
};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write,
    path::{Component, Path, PathBuf},
};

const REBOUND: &str = "Hermes directory binding changed during inventory";

struct Directory {
    fd: OwnedFd,
    stat: Stat,
}

impl Directory {
    fn open(parent: impl AsFd, name: impl rustix::path::Arg) -> Result<Self> {
        let fd = openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("expected a physical directory in Hermes inventory")?;
        let stat = fstat(&fd)?;
        Ok(Self { fd, stat })
    }

    fn open_checked(&self, name: &str, expected: &Stat) -> Result<Self> {
        let dir = Self::open(&self.fd, name)?;
        ensure!(same_inode(&dir.stat, expected), "{REBOUND}");
        Ok(dir)
    }

    fn entry(&self, name: &str) -> Result<Option<Stat>> {
        match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(e.into()),
            Ok(stat) => Ok(Some(stat)),
        }
    }

    fn marker(&self) -> Result<Option<Stat>> {
        let marker = self.entry("config.yaml")?;
        ensure!(
            marker
                .as_ref()
                .is_none_or(|s| file_type(s) == FileType::RegularFile),
            "expected a regular config.yaml marker in Hermes inventory"
        );
        Ok(marker)
    }

    fn profiles(&self) -> Result<Option<Self>> {
        self.entry("profiles")?
            .map(|stat| self.open_checked("profiles", &stat))
            .transpose()
    }
}

fn same_inode(a: &Stat, b: &Stat) -> bool {
    (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino)
}

fn file_type(stat: &Stat) -> FileType {
    FileType::from_raw_mode(stat.st_mode)
}

fn open_root(root: &Path) -> Result<Vec<Directory>> {
    let mut chain = vec![Directory::open(CWD, "/")?];
    for component in root.components().skip(1) {
        let Component::Normal(name) = component else {
            anyhow::bail!("use an absolute physical Hermes home without path aliases");
        };
        let dir = Directory::open(&chain.last().unwrap().fd, name)?;
        ensure!(
            !chain
                .iter()
                .any(|parent| same_inode(&parent.stat, &dir.stat)),
            "directory alias in Hermes inventory"
        );
        chain.push(dir);
    }
    Ok(chain)
}

struct Selection {
    /// Default uses the root descriptor rather than a child descriptor.
    dir: Option<Directory>,
    marker: Stat,
}

fn check_marker(dir: &Directory, expected: Option<&Stat>) -> Result<()> {
    match (dir.marker()?.as_ref(), expected) {
        (None, None) => Ok(()),
        (Some(actual), Some(expected)) if same_inode(actual, expected) => Ok(()),
        _ => anyhow::bail!("Hermes config.yaml marker changed during inventory"),
    }
}

fn check_binding(
    root: &Path,
    chain: &[Directory],
    named: Option<&Directory>,
    profiles: &BTreeMap<String, Selection>,
) -> Result<()> {
    // Start at the original absolute spelling, not just the retained root fd:
    // a renamed ancestor can leave all the retained descriptors usable.
    let current = open_root(root)?;
    ensure!(
        current.len() == chain.len()
            && current
                .iter()
                .zip(chain)
                .all(|(a, b)| same_inode(&a.stat, &b.stat)),
        "{REBOUND}"
    );
    let root_dir = current.last().unwrap();
    check_marker(root_dir, profiles.get("default").map(|p| &p.marker))?;
    match (root_dir.profiles()?, named) {
        (None, None) => Ok(()),
        (Some(dir), Some(original)) => {
            ensure!(same_inode(&dir.stat, &original.stat), "{REBOUND}");
            for (name, profile) in profiles {
                if let Some(original) = &profile.dir {
                    let current = dir.open_checked(name, &original.stat)?;
                    check_marker(&current, Some(&profile.marker))?;
                }
            }
            Ok(())
        }
        _ => anyhow::bail!("{REBOUND}"),
    }
}

pub fn plan(node: &str, root: &Path, gateway: Option<&str>, linked: &[String]) -> Result<String> {
    let lexical: PathBuf = root.components().collect();
    ensure!(
        valid(node) && root.is_absolute() && lexical.as_os_str() == root.as_os_str(),
        "use a machine ID and an absolute physical Hermes home"
    );
    ensure!(
        !root
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.eq_ignore_ascii_case("profiles")),
        "use the parent Hermes home, not a named profile root"
    );
    let chain = open_root(root)?;
    let root_dir = chain.last().unwrap();
    #[cfg(test)]
    tests::after_root_open();

    let mut profiles = BTreeMap::new();
    if let Some(marker) = root_dir.marker()? {
        profiles.insert("default".to_string(), Selection { dir: None, marker });
    }
    let named = root_dir.profiles()?;
    if let Some(dir) = &named {
        let mut identities: HashSet<_> = chain
            .iter()
            .map(|d| (d.stat.st_dev, d.stat.st_ino))
            .collect();
        ensure!(
            identities.insert((dir.stat.st_dev, dir.stat.st_ino)),
            "directory alias in Hermes inventory"
        );
        for entry in Dir::read_from(&dir.fd)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_bytes().starts_with(b".") {
                continue;
            }
            let name = name.to_str().context("non-UTF-8 profile name")?;
            let stat = dir.entry(name)?.context(REBOUND)?;
            let kind = file_type(&stat);
            ensure!(
                kind != FileType::Symlink,
                "review symlinked profiles manually"
            );
            if kind != FileType::Directory {
                continue;
            }
            // At a Linux mount point, readdir reports the covered directory's
            // inode. Check the mounted directory via nofollow statat and fstat.
            let candidate = dir.open_checked(name, &stat)?;
            ensure!(
                identities.insert((stat.st_dev, stat.st_ino)),
                "directory alias in Hermes inventory"
            );
            let Some(marker) = candidate.marker()? else {
                continue;
            };
            ensure!(
                valid(name) && !name.contains('.') && name != "default",
                "unsupported or ambiguous profile name"
            );
            ensure!(
                profiles
                    .insert(
                        name.to_owned(),
                        Selection {
                            dir: Some(candidate),
                            marker
                        }
                    )
                    .is_none(),
                "ambiguous profile name"
            );
            ensure!(
                profiles.len() <= 128,
                "too many profiles for a single policy"
            );
        }
    }
    ensure!(!profiles.is_empty(), "no profile config markers found");
    let mut output = format!("# Local Hermes policy draft; review before use.\nid = \"{node}\"\n");
    for (name, profile) in &profiles {
        let agent = format!("{node}.{name}");
        ensure!(
            valid(&agent),
            "machine-qualified profile ID too long; use a shorter machine ID or manual policy"
        );
        let named_path;
        let path = if profile.dir.is_some() {
            named_path = root.join("profiles").join(name);
            named_path.as_path()
        } else {
            root
        };
        let path = path.to_str().context("use a UTF-8 root")?;
        ensure!(
            !path.chars().any(char::is_control),
            "control character in path"
        );
        writeln!(
            output,
            "\n[[resource]]\nid = \"{name}\"\nkind = \"hermes\"\npath = {}\nagents = [\"{agent}\"]",
            serde_json::to_string(path)?
        )?;
    }
    if let Some(unit) = gateway {
        let mut seen = HashSet::new();
        ensure!(
            !linked.is_empty()
                && linked
                    .iter()
                    .all(|n| profiles.contains_key(n) && seen.insert(n)),
            "supply each verified gateway profile once using --linked"
        );
        let ids: Vec<_> = linked.iter().map(|n| format!("{node}.{n}")).collect();
        let id = (0..=profiles.len())
            .map(|i| format!("gateway-{i}"))
            .find(|s| !profiles.contains_key(s))
            .unwrap();
        writeln!(
            output,
            "\n[[resource]]\nid = \"{id}\"\nkind = \"hermes\"\nunit = {}\nagents = {}",
            serde_json::to_string(unit)?,
            serde_json::to_string(&ids)?
        )?;
    } else {
        ensure!(linked.is_empty(), "--linked requires --gateway");
    }
    validate_plan(&output, node)?;
    #[cfg(test)]
    tests::before_output();
    check_binding(root, &chain, named.as_ref(), &profiles)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, fs};

    thread_local! {
        static AFTER_ROOT_OPEN: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
        static BEFORE_OUTPUT: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
    }

    pub(super) fn after_root_open() {
        if let Some(mutate) = AFTER_ROOT_OPEN.take() {
            mutate();
        }
    }

    pub(super) fn before_output() {
        if let Some(mutate) = BEFORE_OUTPUT.take() {
            mutate();
        }
    }

    #[test]
    fn planner_scans_the_open_root_not_its_replacement() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("home");
        let design = root.join("profiles/design");
        fs::create_dir_all(&design).unwrap();
        fs::write(design.join("config.yaml"), "metadata only").unwrap();

        let original = root.clone();
        let swap = move || {
            fs::rename(&original, base.join("detached")).unwrap();
            fs::create_dir(&original).unwrap();
            symlink(base.join("absent"), original.join("profiles")).unwrap();
        };
        AFTER_ROOT_OPEN.with(|hook| hook.replace(Some(Box::new(swap))));
        let result = plan("east", &root, None, &[]);
        assert!(AFTER_ROOT_OPEN.take().is_none());
        // A path-based scan would reject the replacement's symlink before it
        // reached the final binding check, rather than scan the admitted tree.
        assert_eq!(
            result.unwrap_err().to_string(),
            "Hermes directory binding changed during inventory"
        );
    }

    #[test]
    fn planner_rejects_a_rebound_directory_before_output() {
        for component in [
            "outer",
            "outer/home",
            "outer/home/profiles",
            "outer/home/profiles/design",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().canonicalize().unwrap();
            let root = base.join("outer/home");
            let profile = root.join("profiles/design");
            fs::create_dir_all(&profile).unwrap();
            fs::write(profile.join("config.yaml"), "metadata only").unwrap();

            let target = base.join(component);
            let detached = base.join("detached");
            let swap = move || {
                fs::rename(&target, &detached).unwrap();
                fs::create_dir(&target).unwrap();
                // Move the original children back: the replaced directory, not
                // its contents or any other directory, is what must be caught.
                for child in fs::read_dir(&detached).unwrap() {
                    let child = child.unwrap();
                    fs::rename(child.path(), target.join(child.file_name())).unwrap();
                }
            };
            BEFORE_OUTPUT.with(|hook| hook.replace(Some(Box::new(swap))));
            let result = plan("east", &root, None, &[]);
            assert!(BEFORE_OUTPUT.take().is_none());
            assert!(
                result.is_err(),
                "planner accepted rebound {component}: {result:?}"
            );
        }
    }

    #[test]
    fn planner_allows_unrelated_child_changes_at_rebind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(root.join("config.yaml"), "metadata only").unwrap();
        let child = root.join("unrelated");
        BEFORE_OUTPUT
            .with(|hook| hook.replace(Some(Box::new(move || fs::create_dir(child).unwrap()))));
        let result = plan("east", &root, None, &[]);
        assert!(BEFORE_OUTPUT.take().is_none());
        assert!(result.is_ok(), "{result:?}");
    }
}
