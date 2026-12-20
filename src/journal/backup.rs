use super::Journal;
use crate::{
    skillstore_backup::{Candidate, ItemResult, Revision, Status, Target, valid_selection},
    transport::valid_revision,
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub(super) const BACKUP_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS backup_operation(
    ticket TEXT PRIMARY KEY,
    time INTEGER NOT NULL,
    node TEXT NOT NULL,
    root TEXT NOT NULL,
    profile TEXT NOT NULL,
    destination TEXT NOT NULL,
    transport TEXT NOT NULL,
    transport_kind TEXT NOT NULL CHECK (transport_kind IN ('local','ssh')),
    binding TEXT NOT NULL,
    source TEXT NOT NULL,
    scope TEXT NOT NULL,
    readback_generation INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS backup_item(
    ticket TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    candidate TEXT NOT NULL,
    state TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY(ticket,ordinal),
    UNIQUE(ticket,candidate)
);
CREATE TABLE IF NOT EXISTS backup_attempt(
    attempt TEXT PRIMARY KEY,
    review TEXT NOT NULL UNIQUE,
    ticket TEXT NOT NULL,
    time INTEGER NOT NULL,
    state TEXT NOT NULL,
    selection TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS backup_target
    ON backup_operation(node,root,profile,destination);
CREATE INDEX IF NOT EXISTS backup_attempt_ticket ON backup_attempt(ticket);
UPDATE backup_item SET state='unconfirmed',
    result=json_set(result,'$.status','unconfirmed','$.initial_revision',NULL,'$.head_revision',NULL)
    WHERE state='pending';
UPDATE backup_attempt SET state='unconfirmed' WHERE state='pending';
";

pub(super) fn ensure_columns(db: &rusqlite::Connection) -> Result<()> {
    let present = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('backup_item') WHERE name='superseded_by')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !present {
        db.execute("ALTER TABLE backup_item ADD COLUMN superseded_by TEXT", [])?;
    }
    let present = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('backup_operation') WHERE name='namespace')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !present {
        db.execute(
            "ALTER TABLE backup_operation ADD COLUMN namespace TEXT CHECK (namespace IS NULL OR
                (typeof(namespace)='text' AND length(namespace)=64 AND namespace NOT GLOB '*[^0-9a-f]*'))",
            [],
        )?;
    }
    db.execute(
        "CREATE INDEX IF NOT EXISTS backup_namespace ON backup_operation(namespace)",
        [],
    )?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct BackupClaim {
    pub(crate) ticket: Uuid,
    pub(crate) node: String,
    pub(crate) target: Target,
    pub(crate) transport: String,
    pub(crate) transport_kind: String,
    pub(crate) revision: Revision,
}

pub(crate) struct Snapshot {
    pub(crate) claim: BackupClaim,
    pub(crate) items: Vec<ItemResult>,
    pub(crate) readback_generation: i64,
    last_attempt: Uuid,
    superseded: HashMap<String, Uuid>,
    namespace_pending: bool,
}

#[derive(Serialize)]
pub(crate) struct BackupReceipt {
    ticket: Uuid,
    node: String,
    root: String,
    profile: String,
    destination: String,
    status: &'static str,
    transport: String,
    items: Vec<ReceiptItem>,
    can_review_again: bool,
    last_attempt: Uuid,
}

#[derive(Serialize)]
struct ReceiptItem {
    #[serde(flatten)]
    result: ItemResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_by: Option<Uuid>,
}

impl Snapshot {
    pub(crate) fn pending(&self) -> bool {
        self.items.iter().any(|item| item.status == Status::Pending)
    }

    pub(crate) fn unresolved(&self) -> impl Iterator<Item = &ItemResult> {
        self.items.iter().filter(|item| {
            item.status == Status::Unconfirmed && !self.superseded.contains_key(&item.candidate_id)
        })
    }

    pub(crate) fn verified_absent(&self) -> impl Iterator<Item = &ItemResult> {
        self.unresolved().filter(|item| item.verified_absent())
    }

    pub(crate) fn can_review_again(&self) -> bool {
        !self.pending() && self.readback_generation > 0 && self.verified_absent().next().is_some()
    }

    pub(crate) fn receipt(self) -> BackupReceipt {
        let can_review_again = self.can_review_again();
        let status = if self.pending() {
            "pending"
        } else if self.unresolved().next().is_some() {
            "unconfirmed"
        } else if self.superseded.len() == self.items.len() {
            "superseded"
        } else if self.items.iter().all(|item| item.status == Status::Refused) {
            "refused"
        } else {
            "complete"
        };
        BackupReceipt {
            ticket: self.claim.ticket,
            node: self.claim.node,
            root: self.claim.target.profile.root,
            profile: self.claim.target.profile.profile,
            destination: self.claim.target.destination,
            status,
            transport: self.claim.transport_kind,
            items: self
                .items
                .into_iter()
                .map(|result| ReceiptItem {
                    superseded_by: self.superseded.get(&result.candidate_id).copied(),
                    result,
                })
                .collect(),
            can_review_again,
            last_attempt: self.last_attempt,
        }
    }
}

pub(crate) enum AttemptResult {
    Known(Vec<ItemResult>),
    Refused,
    Unknown,
}

fn item_state(result: &ItemResult) -> &'static str {
    match result.status {
        Status::Pending => "pending",
        Status::Unconfirmed => "unconfirmed",
        Status::Refused => "refused",
        status if status.covered() => "verified",
        _ => "failed",
    }
}

fn write_item(tx: &Transaction<'_>, ticket: Uuid, item: &ItemResult, before: &str) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE backup_item SET state=?, result=? WHERE ticket=? AND candidate=? AND state=?",
            params![
                item_state(item),
                serde_json::to_string(item)?,
                ticket.to_string(),
                item.candidate_id,
                before
            ],
        )? == 1,
        "backup item changed before transition"
    );
    Ok(())
}

impl Journal {
    pub(crate) fn begin_backup(
        &self,
        claim: &BackupClaim,
        review: Uuid,
        selected: &[Candidate],
    ) -> Result<bool> {
        ensure!(valid_selection(selected), "invalid backup admission");
        self.reconcile_failed_backups()?;
        let ticket = claim.ticket.to_string();
        let target = &claim.target;
        let revision = &claim.revision;
        let tx = self.db.unchecked_transaction()?;
        let Some(updates) = competing_items(&tx, claim, selected, false)? else {
            return Ok(false);
        };
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO backup_operation
                (ticket,time,node,root,profile,destination,transport,transport_kind,binding,source,scope,namespace)
             SELECT ?,unixepoch(),?,?,?,?,?,?,?,?,?,?
             WHERE NOT EXISTS (SELECT 1 FROM activity WHERE ticket=?)
               AND NOT EXISTS (SELECT 1 FROM backup_attempt WHERE attempt=? OR review=?)
               AND NOT EXISTS (SELECT 1 FROM activity
                   WHERE node=? AND action='install_skillstore' AND outcome IN ('pending','unknown'))",
            params![ticket, claim.node, target.profile.root, target.profile.profile, target.destination,
                claim.transport, claim.transport_kind, revision.binding, revision.source, revision.scope, revision.namespace,
                ticket, ticket, review.to_string(), claim.node],
        )? == 1;
        if !inserted {
            return Ok(false);
        }
        apply_peer_updates(&tx, Some(&ticket), updates)?;
        for (ordinal, candidate) in selected.iter().enumerate() {
            let item = ItemResult::with_status(candidate.clone(), Status::Pending);
            tx.execute(
                "INSERT INTO backup_item (ticket,ordinal,candidate,state,result) VALUES(?,?,?,'pending',?)",
                params![
                    ticket,
                    ordinal as i64,
                    candidate.candidate_id,
                    serde_json::to_string(&item)?
                ],
            )?;
        }
        append_attempt(&tx, claim.ticket, claim.ticket, review, selected)?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn reapprove_backup(
        &self,
        previous: &Snapshot,
        revision: &Revision,
        review: Uuid,
        attempt: Uuid,
        selection: &[Candidate],
    ) -> Result<bool> {
        ensure!(valid_selection(selection), "invalid backup reapproval");
        self.reconcile_failed_backups()?;
        let ticket = previous.claim.ticket;
        let tx = self.db.unchecked_transaction()?;
        let mut current = self
            .backup_snapshot(ticket)?
            .ok_or_else(|| anyhow::anyhow!("backup receipt missing"))?;
        if !current.claim.revision.matches_verified(revision) {
            return Ok(false);
        }
        current.claim.revision = revision.clone();
        if !current.can_review_again()
            || previous.readback_generation != current.readback_generation
            || current
                .verified_absent()
                .map(ItemResult::candidate)
                .ne(selection.iter().cloned())
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM backup_attempt WHERE attempt=? OR review=?)
                     OR EXISTS(SELECT 1 FROM backup_operation WHERE ticket=?)
                     OR EXISTS(SELECT 1 FROM activity WHERE ticket=?)
                     OR EXISTS(SELECT 1 FROM activity WHERE node=? AND action='install_skillstore'
                         AND outcome IN ('pending','unknown'))",
                params![
                    attempt.to_string(),
                    review.to_string(),
                    attempt.to_string(),
                    attempt.to_string(),
                    current.claim.node
                ],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        let Some(updates) = competing_items(&tx, &current.claim, selection, true)? else {
            return Ok(false);
        };
        apply_peer_updates(&tx, None, updates)?;
        for candidate in selection {
            let item = ItemResult::with_status(candidate.clone(), Status::Pending);
            write_item(&tx, ticket, &item, "unconfirmed")?;
        }
        append_attempt(&tx, ticket, attempt, review, selection)?;
        tx.execute(
            "UPDATE backup_operation SET readback_generation=readback_generation+1, namespace=? WHERE ticket=?",
            params![revision.namespace, ticket.to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn finish_backup(
        &self,
        ticket: Uuid,
        attempt: Uuid,
        result: AttemptResult,
    ) -> Result<()> {
        self.failed_backup_attempts
            .borrow_mut()
            .insert((ticket, attempt));
        let tx = self.db.unchecked_transaction()?;
        finish(&tx, ticket, attempt, result)?;
        tx.commit()?;
        self.failed_backup_attempts
            .borrow_mut()
            .remove(&(ticket, attempt));
        Ok(())
    }

    pub(super) fn reconcile_failed_backups(&self) -> Result<()> {
        let mut failed = self.failed_backup_attempts.borrow_mut();
        if failed.is_empty() {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        for (ticket, attempt) in failed.iter() {
            finish(&tx, *ticket, *attempt, AttemptResult::Unknown)?;
        }
        tx.commit()?;
        failed.clear();
        Ok(())
    }

    pub(crate) fn backup_snapshot(&self, ticket: Uuid) -> Result<Option<Snapshot>> {
        self.reconcile_failed_backups()?;
        let claim = self.db.query_row(
            "SELECT o.node,o.root,o.profile,o.destination,o.transport,o.transport_kind,o.binding,o.source,o.scope,
                    o.namespace,o.readback_generation,EXISTS(
                       SELECT 1 FROM backup_operation peer JOIN backup_item i ON i.ticket=peer.ticket
                       WHERE peer.ticket<>o.ticket AND i.state='pending'
                         AND (peer.namespace=o.namespace OR peer.namespace IS NULL OR o.namespace IS NULL)
                    )
             FROM backup_operation o WHERE o.ticket=?",
            [ticket.to_string()], |row| {
                Ok((
                    BackupClaim {
                        ticket,
                        node: row.get(0)?,
                        target: Target {
                            profile: crate::skillstore_backup::Profile { root: row.get(1)?, profile: row.get(2)? },
                            destination: row.get(3)?,
                        },
                        transport: row.get(4)?,
                        transport_kind: row.get(5)?,
                        revision: Revision { binding: row.get(6)?, source: row.get(7)?, scope: row.get(8)?, namespace: row.get(9)? },
                    },
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        ).optional()?;
        let Some((claim, readback_generation, namespace_pending)) = claim else {
            return Ok(None);
        };
        let mut stmt = self.db.prepare(
            "SELECT result,superseded_by FROM backup_item WHERE ticket=? ORDER BY ordinal",
        )?;
        let rows = stmt.query_map([ticket.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let mut items = Vec::new();
        let mut superseded = HashMap::new();
        for row in rows {
            let (item, successor) = row?;
            let item: ItemResult = serde_json::from_str(&item)?;
            if let Some(successor) = successor {
                superseded.insert(item.candidate_id.clone(), Uuid::parse_str(&successor)?);
            }
            items.push(item);
        }
        let last_attempt: String = self.db.query_row(
            "SELECT attempt FROM backup_attempt WHERE ticket=? ORDER BY rowid DESC LIMIT 1",
            [ticket.to_string()],
            |row| row.get(0),
        )?;
        Ok(Some(Snapshot {
            claim,
            items,
            readback_generation,
            last_attempt: Uuid::parse_str(&last_attempt)?,
            superseded,
            namespace_pending,
        }))
    }

    pub(crate) fn check_backup(
        &self,
        before: &Snapshot,
        revision: &Revision,
        results: &[ItemResult],
    ) -> Result<()> {
        self.reconcile_failed_backups()?;
        let ticket = before.claim.ticket;
        let tx = self.db.unchecked_transaction()?;
        let current = self
            .backup_snapshot(ticket)?
            .ok_or_else(|| anyhow::anyhow!("backup receipt missing"))?;
        if current.pending() || current.readback_generation != before.readback_generation {
            return Ok(());
        }
        ensure!(
            current.claim.revision.matches_verified(revision),
            "wrong readback binding"
        );
        ensure!(
            current.unresolved().count() == results.len(),
            "incomplete readback receipt"
        );
        for (known, fresh) in current.unresolved().zip(results) {
            ensure!(
                known.candidate() == fresh.candidate(),
                "wrong readback receipt"
            );
            let mut item = fresh.clone();
            let safe_absence =
                item.verified_absent() && !(before.namespace_pending || current.namespace_pending);
            if !item.status.covered() && item.status != Status::Conflict && !safe_absence {
                item = ItemResult::with_status(item.candidate(), Status::Unconfirmed);
            }
            write_item(&tx, ticket, &item, "unconfirmed")?;
        }
        tx.execute(
            "UPDATE backup_operation SET readback_generation=readback_generation+1, namespace=? WHERE ticket=?",
            params![revision.namespace, ticket.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn invalidate_backup_check(&self, before: &Snapshot) -> Result<()> {
        self.reconcile_failed_backups()?;
        let ticket = before.claim.ticket.to_string();
        let tx = self.db.unchecked_transaction()?;
        let generation = tx.query_row(
            "SELECT readback_generation FROM backup_operation WHERE ticket=?",
            [&ticket],
            |row| row.get::<_, i64>(0),
        )?;
        if generation == before.readback_generation {
            tx.execute(
                "UPDATE backup_item SET result=json_set(result,'$.head_revision',NULL)
                 WHERE ticket=? AND state='unconfirmed' AND superseded_by IS NULL",
                [&ticket],
            )?;
            tx.execute(
                "UPDATE backup_operation SET readback_generation=readback_generation+1 WHERE ticket=?",
                [&ticket],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

struct PeerUpdate {
    ticket: String,
    candidate: String,
    supersede: bool,
}

fn apply_peer_updates(
    tx: &Transaction<'_>,
    replacement: Option<&str>,
    updates: Vec<PeerUpdate>,
) -> Result<()> {
    for PeerUpdate {
        ticket,
        candidate,
        supersede,
    } in updates
    {
        let changed = if supersede {
            let replacement =
                replacement.ok_or_else(|| anyhow::anyhow!("missing replacement ticket"))?;
            tx.execute(
                "UPDATE backup_item SET superseded_by=?
                 WHERE ticket=? AND candidate=? AND state='unconfirmed' AND superseded_by IS NULL",
                params![replacement, ticket, candidate],
            )?
        } else {
            tx.execute(
                "UPDATE backup_item SET result=json_set(result,'$.head_revision',NULL)
                 WHERE ticket=? AND candidate=? AND state='unconfirmed' AND superseded_by IS NULL",
                params![ticket, candidate],
            )?
        };
        ensure!(changed == 1, "backup peer changed before admission");
        tx.execute(
            "UPDATE backup_operation SET readback_generation=readback_generation+1 WHERE ticket=?",
            [ticket],
        )?;
    }
    Ok(())
}

// No active work may share a namespace. After verified absence, an exact
// retry can invalidate peer readbacks. A new overlapping intent instead needs
// a changed package under its own predecessor's binding for each shared name.
fn competing_items(
    tx: &Transaction<'_>,
    claim: &BackupClaim,
    selected: &[Candidate],
    reapproval: bool,
) -> Result<Option<Vec<PeerUpdate>>> {
    let namespace = claim
        .revision
        .namespace
        .as_deref()
        .filter(|key| valid_revision(key))
        .ok_or_else(|| anyhow::anyhow!("backup namespace unverified"))?;
    let mut stmt = tx.prepare(
        "SELECT o.ticket,o.transport,o.binding,o.source,o.scope,o.readback_generation,i.result,
                (o.node=? AND o.root=? AND o.profile=? AND o.destination=?), o.namespace IS NULL
         FROM backup_operation o JOIN backup_item i ON i.ticket=o.ticket
         WHERE (o.namespace=? OR o.namespace IS NULL) AND o.ticket<>?
           AND i.state IN ('pending','unconfirmed') AND i.superseded_by IS NULL",
    )?;
    let mut rows = stmt.query(params![
        claim.node,
        claim.target.profile.root,
        claim.target.profile.profile,
        claim.target.destination,
        namespace,
        claim.ticket.to_string()
    ])?;
    let mut updates = Vec::new();
    let mut replacements = HashSet::new();
    let mut known_peers = HashSet::new();
    while let Some(row) = rows.next()? {
        let item: ItemResult = serde_json::from_str(&row.get::<_, String>(6)?)?;
        if !item.verified_absent() || row.get::<_, i64>(5)? <= 0 {
            return Ok(None);
        }
        // A verified absence does not reserve unrelated names, even when
        // another legacy ticket reached this namespace through a different binding.
        // For an overlapping name, a legacy NULL remains a possible peer:
        // neither the display route nor connector scope establishes separation.
        let Some(next) = selected.iter().find(|next| next.name == item.name) else {
            continue;
        };
        let same_binding = row.get::<_, bool>(7)?
            && row.get_ref(1)?.as_str()? == claim.transport
            && row.get_ref(2)?.as_str()? == claim.revision.binding
            && row.get_ref(3)?.as_str()? == claim.revision.source
            && row.get_ref(4)?.as_str()? == claim.revision.scope;
        let supersede = if reapproval {
            false
        } else if same_binding {
            if next.digest == item.digest {
                return Ok(None);
            }
            replacements.insert(next.name.as_str());
            true
        } else {
            if row.get::<_, bool>(8)? {
                return Ok(None);
            }
            known_peers.insert(next.name.as_str());
            false
        };
        updates.push(PeerUpdate {
            ticket: row.get(0)?,
            candidate: item.candidate_id,
            supersede,
        });
    }
    Ok(known_peers.is_subset(&replacements).then_some(updates))
}

fn append_attempt(
    tx: &Transaction<'_>,
    ticket: Uuid,
    attempt: Uuid,
    review: Uuid,
    selected: &[Candidate],
) -> Result<()> {
    tx.execute(
        "INSERT INTO backup_attempt VALUES(?,?,?,unixepoch(),'pending',?)",
        params![
            attempt.to_string(),
            review.to_string(),
            ticket.to_string(),
            serde_json::to_string(selected)?
        ],
    )?;
    Ok(())
}

fn finish(tx: &Transaction<'_>, ticket: Uuid, attempt: Uuid, result: AttemptResult) -> Result<()> {
    let selection = tx
        .query_row(
            "SELECT selection FROM backup_attempt WHERE attempt=? AND ticket=? AND state='pending'",
            params![attempt.to_string(), ticket.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let Some(selection) = selection else {
        return Ok(());
    };
    let selected: Vec<Candidate> = serde_json::from_str(&selection)?;
    let (outcome, items) = match result {
        AttemptResult::Known(mut items) => {
            ensure!(
                items
                    .iter()
                    .map(ItemResult::candidate)
                    .eq(selected.into_iter()),
                "wrong confirmation receipt"
            );
            for item in &mut items {
                if item.verified_absent() {
                    // Absence grants reapproval only when observed in a separate readback.
                    item.head_revision = None;
                }
            }
            let outcome = if items.iter().any(|item| item.status == Status::Unconfirmed) {
                "unconfirmed"
            } else {
                "complete"
            };
            (outcome, items)
        }
        AttemptResult::Refused if attempt == ticket => (
            "refused",
            selected
                .into_iter()
                .map(|item| ItemResult::with_status(item, Status::Refused))
                .collect(),
        ),
        AttemptResult::Refused | AttemptResult::Unknown => (
            "unconfirmed",
            selected
                .into_iter()
                .map(|item| ItemResult::with_status(item, Status::Unconfirmed))
                .collect(),
        ),
    };
    for item in &items {
        write_item(tx, ticket, item, "pending")?;
    }
    tx.execute(
        "UPDATE backup_attempt SET state=? WHERE attempt=?",
        params![outcome, attempt.to_string()],
    )?;
    Ok(())
}

pub(super) fn activity_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut value = serde_json::json!({
        "ticket": row.get::<_, String>(0)?,
        "time": row.get::<_, i64>(1)?,
        "node": row.get::<_, String>(2)?,
        "id": row.get::<_, String>(3)?,
        "action": row.get::<_, String>(4)?,
        "outcome": row.get::<_, String>(5)?,
        "revision": row.get::<_, String>(6)?,
    });
    if let Some(root) = row.get::<_, Option<String>>(7)? {
        value["backup"] = serde_json::json!({
            "root": root,
            "profile": row.get::<_, String>(8)?,
            "destination": row.get::<_, String>(9)?,
            "transport": row.get::<_, String>(10)?,
        });
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skillstore_backup::Profile;

    fn claim(ticket: Uuid) -> BackupClaim {
        BackupClaim {
            ticket,
            node: "node".into(),
            target: Target {
                profile: Profile {
                    root: "user".into(),
                    profile: "atlas".into(),
                },
                destination: "archive".into(),
            },
            transport: "a".repeat(64),
            transport_kind: "local".into(),
            revision: Revision {
                binding: "b".repeat(64),
                source: "c".repeat(64),
                scope: "d".repeat(64),
                namespace: Some("a".repeat(64)),
            },
        }
    }

    fn candidate(id: char, name: &str, byte: char) -> Candidate {
        Candidate {
            candidate_id: id.to_string().repeat(64),
            name: name.into(),
            digest: format!("sha256:{}", byte.to_string().repeat(64)),
        }
    }

    fn absent(item: Candidate) -> ItemResult {
        let mut item = ItemResult::with_status(item, Status::Unconfirmed);
        item.head_revision = Some(0);
        item
    }

    #[test]
    fn same_skillstore_namespace_cannot_start_twice_under_different_routes() {
        let root = tempfile::tempdir().unwrap();
        let journal = Journal::open(root.path()).unwrap();
        let original = claim(Uuid::new_v4());
        let mut alias = claim(Uuid::new_v4());
        alias.node = "other-node".into();
        alias.target.profile.profile = "other-profile".into();
        alias.target.destination = "alias".into();
        alias.revision.binding = "e".repeat(64);
        alias.revision.source = "f".repeat(64);
        alias.revision.scope = "0".repeat(64);
        let selected = [candidate('1', "fixture-skill", 'a')];
        assert!(
            journal
                .begin_backup(&original, Uuid::new_v4(), &selected)
                .unwrap()
        );
        assert!(
            !journal
                .begin_backup(&alias, Uuid::new_v4(), &selected)
                .unwrap()
        );
        journal
            .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
            .unwrap();
        drop(journal);

        let journal = Journal::open(root.path()).unwrap();
        assert!(
            !journal
                .begin_backup(&alias, Uuid::new_v4(), &selected)
                .unwrap()
        );
        assert!(journal.backup_snapshot(alias.ticket).unwrap().is_none());
        let exact = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert_eq!(exact.claim.target, original.target);
        assert_eq!(exact.claim.revision, original.revision);
        assert!(exact.unresolved().next().is_some());
    }

    #[test]
    fn a_reused_route_for_another_namespace_does_not_inherit_old_contention() {
        let root = tempfile::tempdir().unwrap();
        let journal = Journal::open(root.path()).unwrap();
        let original = claim(Uuid::new_v4());
        let mut rebound = claim(Uuid::new_v4());
        rebound.revision.binding = "e".repeat(64);
        rebound.revision.scope = "f".repeat(64);
        rebound.revision.namespace = Some("0".repeat(64));
        let selected = [candidate('1', "fixture-skill", 'a')];
        assert!(
            journal
                .begin_backup(&original, Uuid::new_v4(), &selected)
                .unwrap()
        );
        journal
            .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
            .unwrap();
        assert!(
            journal
                .begin_backup(&rebound, Uuid::new_v4(), &selected)
                .unwrap()
        );
        let retained = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert_eq!(retained.claim.revision, original.revision);
        assert!(retained.unresolved().next().is_some());
        let fresh = journal.backup_snapshot(rebound.ticket).unwrap().unwrap();
        assert_eq!(fresh.claim.revision, rebound.revision);
        assert!(fresh.pending());
    }

    #[test]
    fn legacy_namespace_is_recorded_only_after_exact_readback() {
        let root = tempfile::tempdir().unwrap();
        let journal = Journal::open(root.path()).unwrap();
        let original = claim(Uuid::new_v4());
        let selected = [candidate('1', "fixture-skill", 'a')];
        assert!(
            journal
                .begin_backup(&original, Uuid::new_v4(), &selected)
                .unwrap()
        );
        journal
            .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
            .unwrap();
        journal
            .db
            .execute_batch(
                "DROP INDEX backup_namespace; ALTER TABLE backup_operation DROP COLUMN namespace;",
            )
            .unwrap();
        drop(journal);

        let journal = Journal::open(root.path()).unwrap();
        let legacy = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert!(legacy.claim.revision.namespace.is_none());
        let mut distinct = claim(Uuid::new_v4());
        distinct.target.destination = "another-destination".into();
        distinct.revision.namespace = Some("0".repeat(64));
        let unknown = [ItemResult::with_status(
            selected[0].clone(),
            Status::Unconfirmed,
        )];
        assert!(
            !journal
                .begin_backup(&distinct, Uuid::new_v4(), &selected)
                .unwrap()
        );
        let mut wrong = original.revision.clone();
        wrong.binding = "0".repeat(64);
        assert!(journal.check_backup(&legacy, &wrong, &unknown).is_err());
        let still_legacy = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert!(still_legacy.claim.revision.namespace.is_none());
        assert_eq!(still_legacy.readback_generation, legacy.readback_generation);

        journal
            .check_backup(&legacy, &original.revision, &unknown)
            .unwrap();
        let bound = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert_eq!(bound.claim.revision, original.revision);
        assert!(bound.unresolved().next().is_some());
        assert!(
            journal
                .begin_backup(&distinct, Uuid::new_v4(), &selected)
                .unwrap()
        );
        let mut alias = claim(Uuid::new_v4());
        alias.target.destination = "alias".into();
        assert!(
            !journal
                .begin_backup(&alias, Uuid::new_v4(), &selected)
                .unwrap()
        );
    }

    #[test]
    fn legacy_aliases_can_reapprove_disjoint_absent_skills_one_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let first = claim(Uuid::new_v4());
        let mut alias = claim(Uuid::new_v4());
        alias.target.destination = "alias".into();
        alias.revision.binding = "e".repeat(64);
        let first_selection = [candidate('1', "first-skill", 'a')];
        let alias_selection = [candidate('2', "alias-skill", 'b')];
        let journal = Journal::open(root.path()).unwrap();
        let mut fixture_alias = alias.clone();
        fixture_alias.revision.namespace = Some("0".repeat(64));
        // As in the old release, both label-disjoint receipts already exist.
        assert!(
            journal
                .begin_backup(&first, Uuid::new_v4(), &first_selection)
                .unwrap()
        );
        assert!(
            journal
                .begin_backup(&fixture_alias, Uuid::new_v4(), &alias_selection)
                .unwrap()
        );
        journal
            .db
            .execute_batch(
                "DROP INDEX backup_namespace; ALTER TABLE backup_operation DROP COLUMN namespace;",
            )
            .unwrap();
        drop(journal);

        let journal = Journal::open(root.path()).unwrap();
        let recover = |claim: &BackupClaim, selected: &Candidate| {
            let receipt = journal.backup_snapshot(claim.ticket).unwrap().unwrap();
            assert!(receipt.claim.revision.namespace.is_none());
            journal
                .check_backup(&receipt, &claim.revision, &[absent(selected.clone())])
                .unwrap();
            let ready = journal.backup_snapshot(claim.ticket).unwrap().unwrap();
            assert!(ready.can_review_again());
            ready
        };
        let first_ready = recover(&first, &first_selection[0]);
        let alias_ready = recover(&alias, &alias_selection[0]);

        let mut wrong_binding = alias.clone();
        wrong_binding.ticket = Uuid::new_v4();
        let overlapping = [candidate('3', "first-skill", 'c')];
        assert!(
            !journal
                .begin_backup(&wrong_binding, Uuid::new_v4(), &overlapping)
                .unwrap()
        );
        assert!(
            journal
                .backup_snapshot(wrong_binding.ticket)
                .unwrap()
                .is_none()
        );

        let attempt = Uuid::new_v4();
        assert!(
            journal
                .reapprove_backup(
                    &first_ready,
                    &first.revision,
                    Uuid::new_v4(),
                    attempt,
                    &first_selection
                )
                .unwrap()
        );
        let same_alias = |receipt: &Snapshot| {
            journal
                .reapprove_backup(
                    receipt,
                    &alias.revision,
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    &alias_selection,
                )
                .unwrap()
        };
        assert!(
            !same_alias(&alias_ready),
            "pending work still blocks across labels"
        );
        let mut saved = ItemResult::with_status(first_selection[0].clone(), Status::Saved);
        saved.initial_revision = Some(1);
        saved.head_revision = Some(1);
        journal
            .finish_backup(first.ticket, attempt, AttemptResult::Known(vec![saved]))
            .unwrap();
        assert!(same_alias(&alias_ready));
    }

    #[test]
    fn overlapping_legacy_alias_retry_requires_sibling_readback() {
        check_legacy_overlap(false, false);
    }

    #[test]
    fn overlapping_unbound_legacy_alias_is_not_assumed_to_be_a_different_namespace() {
        check_legacy_overlap(true, false);
    }

    #[test]
    fn changed_package_can_supersede_only_its_original_binding_with_two_alias_receipts() {
        check_legacy_overlap(false, true);
    }

    fn check_legacy_overlap(peer_unbound: bool, replace: bool) {
        let root = tempfile::tempdir().unwrap();
        let journal = Journal::open(root.path()).unwrap();
        let first = claim(Uuid::new_v4());
        let mut alias = claim(Uuid::new_v4());
        alias.target.destination = "alias".into();
        alias.revision.binding = "e".repeat(64);
        let left = [candidate('1', "shared-skill", 'a')];
        alias.revision.scope = "f".repeat(64);
        let right = [candidate('2', "shared-skill", 'a')];
        let mut fixture_alias = alias.clone();
        fixture_alias.revision.namespace = Some("0".repeat(64));
        assert!(journal.begin_backup(&first, Uuid::new_v4(), &left).unwrap());
        assert!(
            journal
                .begin_backup(&fixture_alias, Uuid::new_v4(), &right)
                .unwrap()
        );
        journal
            .db
            .execute("UPDATE backup_operation SET namespace=NULL", [])
            .unwrap();
        drop(journal);

        let journal = Journal::open(root.path()).unwrap();
        let snapshot =
            |claim: &BackupClaim| journal.backup_snapshot(claim.ticket).unwrap().unwrap();
        journal
            .check_backup(
                &snapshot(&first),
                &first.revision,
                &[absent(left[0].clone())],
            )
            .unwrap();
        journal
            .check_backup(
                &snapshot(&alias),
                &alias.revision,
                &[absent(right[0].clone())],
            )
            .unwrap();
        if peer_unbound {
            // Equivalent to a verified-absent row retained from before the
            // upgrade; preview under the exact binding can supply its new key.
            journal
                .db
                .execute(
                    "UPDATE backup_operation SET namespace=NULL WHERE ticket=?",
                    [alias.ticket.to_string()],
                )
                .unwrap();
        }
        let (first_ready, alias_ready) = (snapshot(&first), snapshot(&alias));
        assert!(first_ready.can_review_again() && alias_ready.can_review_again());
        let mut replacement = first.clone();
        replacement.ticket = Uuid::new_v4();
        let changed = [candidate('3', "shared-skill", 'c')];
        let mut external = replacement.clone();
        external.revision.binding = "0".repeat(64);
        assert!(
            !journal
                .begin_backup(&external, Uuid::new_v4(), &changed)
                .unwrap()
        );
        if peer_unbound {
            assert!(
                !journal
                    .begin_backup(&replacement, Uuid::new_v4(), &changed)
                    .unwrap()
            );
        }
        let (active, attempt, saved_item, sibling_status) = if replace {
            assert!(
                journal
                    .begin_backup(&replacement, Uuid::new_v4(), &changed)
                    .unwrap()
            );
            let archive = snapshot(&first);
            assert_eq!(
                archive.superseded[&left[0].candidate_id],
                replacement.ticket
            );
            assert_eq!(archive.items[0].head_revision, Some(0));
            assert_eq!(archive.claim.revision, first.revision);
            (
                replacement.ticket,
                replacement.ticket,
                &changed[0],
                Status::Conflict,
            )
        } else {
            let attempt = Uuid::new_v4();
            assert!(
                journal
                    .reapprove_backup(
                        &first_ready,
                        &first.revision,
                        Uuid::new_v4(),
                        attempt,
                        &left,
                    )
                    .unwrap()
            );
            (first.ticket, attempt, &left[0], Status::Confirmed)
        };
        let retry_alias = || {
            journal
                .reapprove_backup(
                    &alias_ready,
                    &alias.revision,
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    &right,
                )
                .unwrap()
        };
        assert!(!retry_alias());
        let sibling = snapshot(&alias);
        assert_eq!(sibling.claim.revision, alias_ready.claim.revision);
        assert!(sibling.claim.revision.matches_verified(&alias.revision));
        assert_eq!(sibling.claim.revision.namespace.is_none(), peer_unbound);
        assert!(sibling.superseded.is_empty() && !sibling.can_review_again());
        assert_eq!(sibling.unresolved().count(), 1);
        assert!(sibling.readback_generation > alias_ready.readback_generation);

        let mut saved = ItemResult::with_status(saved_item.clone(), Status::Saved);
        saved.initial_revision = Some(1);
        saved.head_revision = Some(1);
        journal
            .finish_backup(active, attempt, AttemptResult::Known(vec![saved]))
            .unwrap();
        assert!(
            !retry_alias(),
            "a stale review cannot dispatch after its sibling settles"
        );
        journal
            .check_backup(&sibling, &alias.revision, &[absent(right[0].clone())])
            .unwrap();
        let unresolved = snapshot(&alias);
        assert!(
            !unresolved.can_review_again(),
            "an absence check begun while the peer was pending cannot admit another retry"
        );
        let mut confirmed = ItemResult::with_status(right[0].clone(), sibling_status);
        confirmed.initial_revision = Some(1);
        confirmed.head_revision = Some(1);
        journal
            .check_backup(&unresolved, &alias.revision, &[confirmed])
            .unwrap();
        let terminal = snapshot(&alias);
        assert_eq!(terminal.items[0].status, sibling_status);
        assert_eq!(terminal.last_attempt, alias.ticket);
        assert!(terminal.superseded.is_empty() && !terminal.can_review_again());
    }

    #[test]
    fn archived_absence_survives_interruption_before_the_replacement_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let original = claim(Uuid::new_v4());
        let replacement = claim(Uuid::new_v4());
        let unchanged = candidate('1', "unchanged", 'a');
        let previous = candidate('2', "replacement", 'b');
        let changed = candidate('2', "replacement", 'c');
        let original_review = Uuid::new_v4();
        let replacement_review = Uuid::new_v4();
        let journal = Journal::open(root.path()).unwrap();
        assert!(
            journal
                .begin_backup(
                    &original,
                    original_review,
                    &[unchanged.clone(), previous.clone()]
                )
                .unwrap()
        );
        journal
            .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
            .unwrap();
        let unknown = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert!(
            !journal
                .begin_backup(
                    &replacement,
                    replacement_review,
                    std::slice::from_ref(&changed)
                )
                .unwrap()
        );
        journal
            .check_backup(
                &unknown,
                &original.revision,
                &[absent(unchanged.clone()), absent(previous.clone())],
            )
            .unwrap();
        let old_check = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert!(
            journal
                .begin_backup(
                    &replacement,
                    replacement_review,
                    std::slice::from_ref(&changed)
                )
                .unwrap()
        );
        drop(journal);

        let journal = Journal::open(root.path()).unwrap();
        let recovered = journal
            .backup_snapshot(replacement.ticket)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.items[0].status, Status::Unconfirmed);
        assert!(!recovered.can_review_again());
        let archive = journal.backup_snapshot(original.ticket).unwrap().unwrap();
        assert_eq!(
            archive.superseded[&previous.candidate_id],
            replacement.ticket
        );
        assert_eq!(archive.items[1].candidate(), previous);
        assert_eq!(archive.items[1].head_revision, Some(0));
        assert_eq!(
            archive
                .verified_absent()
                .map(ItemResult::candidate)
                .collect::<Vec<_>>(),
            std::slice::from_ref(&unchanged)
        );
        assert!(
            !journal
                .reapprove_backup(
                    &archive,
                    &original.revision,
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    std::slice::from_ref(&unchanged)
                )
                .unwrap()
        );
        assert!(
            !journal
                .begin_backup(&replacement, Uuid::new_v4(), std::slice::from_ref(&changed))
                .unwrap()
        );
        journal
            .check_backup(
                &old_check,
                &original.revision,
                &[absent(unchanged), absent(previous)],
            )
            .unwrap();
        assert_eq!(
            journal
                .backup_snapshot(original.ticket)
                .unwrap()
                .unwrap()
                .superseded,
            archive.superseded
        );
    }
}
