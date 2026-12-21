use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use rustix::fs::{CWD, Mode, OFlags, fstat, fstatvfs, openat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::OpenOptions,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_VOLUMES: usize = 16;
const HISTORY_LIMIT: i64 = 48;
const RETENTION_MS: i64 = 30 * 86400 * 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrollment {
    id: String,
    path: PathBuf,
    label: Option<String>,
}

pub fn validate(enrollments: &[Enrollment]) -> Result<()> {
    ensure!(enrollments.len() <= MAX_VOLUMES, "too many storage volumes");
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for item in enrollments {
        ensure!(
            crate::node::valid(&item.id)
                && ids.insert(&item.id)
                && physical(&item.path)
                && paths.insert(&item.path)
                && item.label.as_deref().is_none_or(valid_label),
            "invalid storage enrollment"
        );
    }
    Ok(())
}

fn physical(path: &Path) -> bool {
    let raw = path.as_os_str().as_bytes();
    path.is_absolute()
        && raw.len() <= 512
        && (raw == b"/"
            || raw[1..].split(|byte| *byte == b'/').all(|part| {
                !part.is_empty()
                    && part != b"."
                    && part != b".."
                    && !part.iter().any(u8::is_ascii_control)
            }))
}

fn valid_label(label: &str) -> bool {
    (1..=64).contains(&label.len())
        && label.trim() == label
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" -_.".contains(&c))
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capacity {
    total: u64,
    used: u64,
    available: u64,
    reserved: u64,
}

impl Capacity {
    fn from_blocks(blocks: u64, free: u64, available: u64, unit: u64) -> Option<Self> {
        let measure = Self {
            total: blocks.checked_mul(unit)?,
            used: blocks.checked_sub(free)?.checked_mul(unit)?,
            available: available.checked_mul(unit)?,
            reserved: free.checked_sub(available)?.checked_mul(unit)?,
        };
        measure.valid().then_some(measure)
    }

    fn valid(self) -> bool {
        self.total > 0
            && self.total <= i64::MAX as u64
            && self
                .used
                .checked_add(self.available)
                .and_then(|x| x.checked_add(self.reserved))
                == Some(self.total)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub node: String,
    volumes: Vec<WireVolume>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WireVolume {
    id: String,
    label: String,
    definition: String,
    alias_of: Option<String>,
    sample: Option<WireSample>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WireSample {
    identity: String,
    capacity: Capacity,
}

impl Reply {
    pub fn valid_for(&self, node: &str) -> bool {
        let mut ids = HashSet::new();
        self.node == node
            && self.volumes.len() <= MAX_VOLUMES
            && self.volumes.iter().all(|item| {
                crate::node::valid(&item.id)
                    && ids.insert(&item.id)
                    && valid_label(&item.label)
                    && crate::transport::valid_revision(&item.definition)
                    && item.alias_of.as_deref().is_none_or(|id| {
                        item.sample.is_none()
                            && id != item.id
                            && self.volumes.iter().any(|primary| {
                                primary.id == id
                                    && primary.alias_of.is_none()
                                    && primary.sample.is_some()
                            })
                    })
                    && item.sample.as_ref().is_none_or(|reading| {
                        crate::transport::valid_revision(&reading.identity)
                            && reading.capacity.valid()
                    })
            })
    }
}

pub fn observe(node: &str, enrollments: &[Enrollment]) -> Reply {
    let mut devices = HashMap::<String, String>::new();
    let mut enrollments: Vec<_> = enrollments.iter().collect();
    enrollments.sort_by(|left, right| left.id.cmp(&right.id));
    let volumes = enrollments
        .into_iter()
        .map(|item| {
            let definition = format!("{:x}", Sha256::digest(item.path.as_os_str().as_bytes()));
            let (alias_of, sample) = match measure(&item.path) {
                Ok((device, sample)) => match devices.entry(device) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        (Some(entry.get().clone()), None)
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(item.id.clone());
                        (None, Some(sample))
                    }
                },
                Err(_) => (None, None),
            };
            WireVolume {
                id: item.id.clone(),
                label: item.label.clone().unwrap_or_else(|| item.id.clone()),
                definition,
                alias_of,
                sample,
            }
        })
        .collect();
    Reply {
        node: node.to_owned(),
        volumes,
    }
}

fn measure(path: &Path) -> Result<(String, WireSample)> {
    // Descriptor-relative traversal never follows a symlink, including in an ancestor.
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = openat(CWD, "/", flags, Mode::empty())?;
    let mut parent = None;
    for piece in path.components() {
        if let Component::Normal(name) = piece {
            let next = openat(&directory, name, flags, Mode::empty())?;
            parent = Some(directory);
            directory = next;
        }
    }
    let device = fstat(&directory)?.st_dev;
    let mount = mount_id(&directory);
    if let Some(parent) = parent {
        let distinct = match (mount, mount_id(&parent)) {
            (Some(volume), Some(container)) => volume != container,
            _ => device != fstat(&parent)?.st_dev,
        };
        ensure!(distinct, "storage mount unavailable");
    }
    let capacity = fstatvfs(&directory)?;
    let filesystem = format!("{}:{}", device, capacity.f_fsid);
    let identity = format!("{:x}", Sha256::digest(format!("{filesystem}:{mount:?}")));
    let capacity = Capacity::from_blocks(
        capacity.f_blocks,
        capacity.f_bfree,
        capacity.f_bavail,
        capacity.f_frsize,
    )
    .context("invalid filesystem capacity")?;
    Ok((filesystem, WireSample { identity, capacity }))
}

#[cfg(target_os = "linux")]
fn mount_id(directory: &impl std::os::fd::AsFd) -> Option<u64> {
    use rustix::fs::{AtFlags, StatxFlags, statx};
    let stat = statx(directory, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID).ok()?;
    (stat.stx_mask & StatxFlags::MNT_ID.bits() != 0).then_some(stat.stx_mnt_id)
}

#[cfg(not(target_os = "linux"))]
fn mount_id(_: &impl std::os::fd::AsFd) -> Option<u64> {
    None
}

#[derive(Serialize)]
pub struct MachineReport {
    pub id: String,
    pub group: String,
    pub transport: &'static str,
    checked_at: Option<i64>,
    reachable: bool,
    volumes: Vec<Volume>,
}

#[derive(Serialize)]
struct Volume {
    id: String,
    label: String,
    current: bool,
    alias_of: Option<String>,
    sample: Option<Sample>,
    series_changed: bool,
}

#[derive(Serialize)]
pub struct Sample {
    at: i64,
    series: i64,
    connected: bool,
    total: String,
    used: String,
    available: String,
    reserved: String,
}

fn sample_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Sample> {
    Ok(Sample {
        at: row.get(0)?,
        series: row.get(1)?,
        connected: row.get(2)?,
        total: row.get::<_, i64>(3)?.to_string(),
        used: row.get::<_, i64>(4)?.to_string(),
        available: row.get::<_, i64>(5)?.to_string(),
        reserved: row.get::<_, i64>(6)?.to_string(),
    })
}

fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

pub struct Store {
    path: PathBuf,
    db: Option<Connection>,
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join("storage.db"),
            db: None,
        }
    }

    fn db(&mut self) -> Result<&mut Connection> {
        if self.db.is_none() {
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&self.path)?;
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            ensure!(
                meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0,
                "invalid storage database"
            );
            let db = Connection::open(&self.path)?;
            db.execute_batch(
                "PRAGMA foreign_keys=ON;
                 CREATE TABLE IF NOT EXISTS storage_machines(
                     node TEXT PRIMARY KEY, checked INTEGER NOT NULL, reachable INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS storage_volumes(
                     node TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL, definition TEXT NOT NULL,
                     identity TEXT, series INTEGER NOT NULL, current INTEGER NOT NULL, alias_of TEXT,
                     PRIMARY KEY(node,id), FOREIGN KEY(node) REFERENCES storage_machines(node) ON DELETE CASCADE);
                 CREATE TABLE IF NOT EXISTS storage_samples(
                     sequence INTEGER PRIMARY KEY, node TEXT NOT NULL, id TEXT NOT NULL, at INTEGER NOT NULL,
                     series INTEGER NOT NULL, connected INTEGER NOT NULL, total INTEGER NOT NULL, used INTEGER NOT NULL,
                     available INTEGER NOT NULL, reserved INTEGER NOT NULL,
                     FOREIGN KEY(node,id) REFERENCES storage_volumes(node,id) ON DELETE CASCADE);
                 CREATE INDEX IF NOT EXISTS storage_samples_volume
                     ON storage_samples(node,id,sequence DESC);",
            )?;
            self.db = Some(db);
        }
        Ok(self.db.as_mut().unwrap())
    }

    pub fn report(&mut self, machine: &crate::transport::Machine) -> Result<MachineReport> {
        let db = self.db()?;
        let state = db
            .query_row(
                "SELECT checked, reachable FROM storage_machines WHERE node=?",
                [&machine.id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        let (checked_at, reachable) = state.map_or((None, false), |(at, ok)| (Some(at), ok));
        let mut volumes = db.prepare(
            "SELECT id,label,current,series,alias_of FROM storage_volumes WHERE node=? ORDER BY id",
        )?;
        let records = volumes.query_map([&machine.id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut latest = db.prepare(
            "SELECT at,series,connected,total,used,available,reserved FROM storage_samples
             WHERE node=? AND id=? AND at>=? ORDER BY sequence DESC LIMIT 1",
        )?;
        let cutoff = now()? - RETENTION_MS;
        let mut result = Vec::new();
        for record in records {
            let (id, label, available, series, alias_of) = record?;
            let sample = latest
                .query_row(params![machine.id, id, cutoff], sample_row)
                .optional()?;
            result.push(Volume {
                id,
                label,
                current: reachable && available && sample.is_some(),
                alias_of,
                sample,
                series_changed: series > 1,
            });
        }
        Ok(MachineReport {
            id: machine.id.clone(),
            group: machine.group.clone(),
            transport: if machine.ssh.is_some() {
                "ssh"
            } else {
                "local"
            },
            checked_at,
            reachable,
            volumes: result,
        })
    }

    pub fn history(&mut self, node: &str, volume: &str) -> Result<Option<Vec<Sample>>> {
        let db = self.db()?;
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM storage_volumes WHERE node=? AND id=?)",
            params![node, volume],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let mut stmt = db.prepare(
            "SELECT at,series,connected,total,used,available,reserved FROM storage_samples
             WHERE node=? AND id=? AND at>=? ORDER BY sequence DESC LIMIT ?",
        )?;
        let mut points = stmt
            .query_map(
                params![node, volume, now()? - RETENTION_MS, HISTORY_LIMIT],
                sample_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        points.reverse();
        Ok(Some(points))
    }

    pub fn record(
        &mut self,
        node: &str,
        reply: Option<Reply>,
        fleet: &crate::transport::Fleet,
    ) -> Result<()> {
        let at = now()?;
        let db = self.db()?;
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM storage_samples WHERE at<?",
            [at - RETENTION_MS],
        )?;
        let known = {
            let mut query = tx.prepare("SELECT node FROM storage_machines")?;
            query
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in known {
            if !fleet.machine.iter().any(|machine| machine.id == id) {
                tx.execute("DELETE FROM storage_machines WHERE node=?", [id])?;
            }
        }
        let previously_reachable = tx
            .query_row(
                "SELECT reachable FROM storage_machines WHERE node=?",
                [node],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        tx.execute(
            "INSERT INTO storage_machines VALUES(?,?,?) ON CONFLICT(node)
             DO UPDATE SET checked=excluded.checked,reachable=excluded.reachable",
            params![node, at, reply.is_some()],
        )?;
        if let Some(reply) = reply {
            let enrolled: HashSet<_> = reply
                .volumes
                .iter()
                .map(|volume| volume.id.as_str())
                .collect();
            let existing = {
                let mut query = tx.prepare("SELECT id FROM storage_volumes WHERE node=?")?;
                query
                    .query_map([node], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for id in existing {
                if !enrolled.contains(id.as_str()) {
                    tx.execute(
                        "DELETE FROM storage_volumes WHERE node=? AND id=?",
                        params![node, id],
                    )?;
                }
            }
            for volume in reply.volumes {
                record_volume(&tx, node, at, previously_reachable, volume)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn record_volume(
    tx: &Transaction<'_>,
    node: &str,
    at: i64,
    previously_reachable: bool,
    volume: WireVolume,
) -> Result<()> {
    let prior = tx
        .query_row(
            "SELECT definition,identity,series,current FROM storage_volumes WHERE node=? AND id=?",
            params![node, volume.id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?;
    let mut series = prior.as_ref().map_or(1, |record| record.2);
    let mut identity = prior.as_ref().and_then(|record| record.1.clone());
    let prior_series = series;
    let has_previous = previously_reachable && prior.as_ref().is_some_and(|record| record.3);
    if prior.is_some_and(|record| record.0 != volume.definition)
        || (identity.is_some() && volume.alias_of.is_some())
    {
        tx.execute(
            "DELETE FROM storage_samples WHERE node=? AND id=?",
            params![node, volume.id],
        )?;
        series += 1;
        identity = None;
    }
    if let Some(sample) = &volume.sample {
        if identity
            .as_ref()
            .is_some_and(|previous| *previous != sample.identity)
        {
            series += 1;
        }
        identity = Some(sample.identity.clone());
    }
    tx.execute(
        "INSERT INTO storage_volumes VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(node,id) DO UPDATE SET
         label=excluded.label,definition=excluded.definition,identity=excluded.identity,
         series=excluded.series,current=excluded.current,alias_of=excluded.alias_of",
        params![
            node,
            volume.id,
            volume.label,
            volume.definition,
            identity,
            series,
            volume.sample.is_some(),
            volume.alias_of
        ],
    )?;
    if let Some(sample) = volume.sample {
        let Capacity {
            total,
            used,
            available,
            reserved,
        } = sample.capacity;
        tx.execute(
            "INSERT INTO storage_samples(node,id,at,series,connected,total,used,available,reserved) VALUES(?,?,?,?,?,?,?,?,?)",
            params![node,volume.id,at,series,has_previous && series == prior_series,
                total as i64,used as i64,available as i64,reserved as i64],
        )?;
        tx.execute(
            "DELETE FROM storage_samples WHERE node=? AND id=? AND sequence NOT IN
             (SELECT sequence FROM storage_samples WHERE node=? AND id=? ORDER BY sequence DESC LIMIT ?)",
            params![node,volume.id,node,volume.id,HISTORY_LIMIT],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_capacity_preserves_reserved_space() {
        let sample = Capacity::from_blocks(100, 40, 35, 4096).unwrap();
        assert_eq!(
            (sample.total, sample.used, sample.available, sample.reserved),
            (409600, 245760, 143360, 20480)
        );
        for (total, free, available, unit) in [
            (0, 0, 0, 4096),
            (1, 0, 0, 0),
            (100, 101, 30, 512),
            (100, 40, 41, 512),
            (u64::MAX, 0, 0, 2),
            (1, 0, 0, u64::MAX),
        ] {
            assert!(Capacity::from_blocks(total, free, available, unit).is_none());
        }
    }

    #[test]
    fn only_physical_exact_paths_are_admitted() {
        for value in ["/", "/mnt/approved path", "/var/data"] {
            assert!(physical(Path::new(value)));
        }
        for value in [
            "mnt/data",
            "/mnt//data",
            "/mnt/../data",
            "/mnt/./data",
            "/mnt/data/",
            "/bad\tpath",
        ] {
            assert!(!physical(Path::new(value)));
        }
    }

    #[test]
    fn retention_and_failure_interruption_are_per_volume() -> Result<()> {
        let root = tempfile::tempdir()?;
        let fleet = crate::transport::Fleet {
            machine: vec![crate::transport::Machine {
                id: "west".into(),
                hostname: None,
                local: Some(root.path().join("policy")),
                ssh: None,
                group: "lab".into(),
                vault_ssh: None,
            }],
            app: Vec::new(),
        };
        let mut store = Store::new(root.path());
        let sample = || {
            Some(Reply {
                node: "west".into(),
                volumes: vec![WireVolume {
                    id: "root".into(),
                    label: "System disk".into(),
                    definition: "a".repeat(64),
                    alias_of: None,
                    sample: Some(WireSample {
                        identity: "b".repeat(64),
                        capacity: Capacity::from_blocks(100, 30, 20, 4096).unwrap(),
                    }),
                }],
            })
        };
        for _ in 0..HISTORY_LIMIT + 2 {
            store.record("west", sample(), &fleet)?;
        }
        store.record("west", None, &fleet)?;
        assert!(!store.report(&fleet.machine[0])?.volumes[0].current);
        store.record("west", sample(), &fleet)?;
        let history = store.history("west", "root")?.unwrap();
        assert_eq!(history.len(), HISTORY_LIMIT as usize);
        assert!(history[0].connected);
        assert!(!history.last().unwrap().connected);
        store.db()?.execute(
            "UPDATE storage_samples SET at=?",
            [now()? - RETENTION_MS - 1],
        )?;
        assert!(store.history("west", "root")?.unwrap().is_empty());
        assert!(store.report(&fleet.machine[0])?.volumes[0].sample.is_none());
        Ok(())
    }
}
