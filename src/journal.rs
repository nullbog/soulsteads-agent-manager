use crate::node::Action;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashSet, path::Path};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub node: String,
    pub id: String,
    pub revision: String,
    pub action: Action,
    pub ticket: Uuid,
}
pub struct Journal {
    db: Connection,
    _guard: std::fs::File,
    failed_tickets: RefCell<HashSet<Uuid>>,
}
impl Journal {
    pub fn open(root: &Path) -> Result<Self> {
        let guard = std::fs::File::open(root)?;
        guard.try_lock()?;
        let db = Connection::open(root.join("activity.db"))?;
        db.execute_batch("PRAGMA synchronous=FULL;
 CREATE TABLE IF NOT EXISTS activity(ticket TEXT PRIMARY KEY, time INTEGER NOT NULL, node TEXT NOT NULL, id TEXT NOT NULL, revision TEXT NOT NULL, action TEXT NOT NULL, outcome TEXT NOT NULL);
 CREATE UNIQUE INDEX IF NOT EXISTS busy_node ON activity(node) WHERE outcome='pending';
 UPDATE activity SET outcome='unknown' WHERE outcome='pending';")?;
        Ok(Self {
            db,
            _guard: guard,
            failed_tickets: RefCell::default(),
        })
    }
    pub fn begin(&self, i: &Intent) -> Result<bool> {
        self.reconcile_failed()?;
        let action = serde_json::to_value(i.action)?;
        Ok(self.db.execute(
            "INSERT OR IGNORE INTO activity VALUES (?,unixepoch(),?,?,?,?,'pending')",
            params![
                i.ticket.to_string(),
                i.node,
                i.id,
                i.revision,
                action.as_str()
            ],
        )? == 1)
    }
    pub fn finish(&self, ticket: Uuid, outcome: &Value) -> Result<()> {
        let updated = self.db.execute(
            "UPDATE activity SET outcome=? WHERE ticket=? AND outcome='pending'",
            params![outcome.as_str(), ticket.to_string()],
        );
        if !matches!(&updated, Ok(1)) {
            self.failed_tickets.borrow_mut().insert(ticket);
        }
        ensure!(updated? == 1, "missing receipt");
        Ok(())
    }
    fn reconcile_failed(&self) -> Result<()> {
        let mut failed = self.failed_tickets.borrow_mut();
        if failed.is_empty() {
            return Ok(());
        }
        // Only failed finalizations are uncertain; other pending actions may still be running.
        let tx = self.db.unchecked_transaction()?;
        for ticket in failed.iter() {
            tx.execute(
                "UPDATE activity SET outcome='unknown' WHERE ticket=? AND outcome='pending'",
                [ticket.to_string()],
            )?;
        }
        tx.commit()?;
        failed.clear();
        Ok(())
    }
    pub fn history(&self) -> Result<Vec<Value>> {
        self.reconcile_failed()?;
        let mut stmt=self.db.prepare("SELECT ticket,time,node,id,action,outcome,revision FROM activity ORDER BY rowid DESC LIMIT 200")?;
        let rows=stmt.query_map([],|r|Ok(json!({"ticket":r.get::<_,String>(0)?,"time":r.get::<_,i64>(1)?,"node":r.get::<_,String>(2)?,"id":r.get::<_,String>(3)?,"action":r.get::<_,String>(4)?,"outcome":r.get::<_,String>(5)?,"revision":r.get::<_,String>(6)?})))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_receipts_recover_without_replay_or_clearing_active_receipts() {
        for recover_on_history in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let journal = Journal::open(root.path()).unwrap();
            let intent = |node: &str, ticket| Intent {
                node: node.into(),
                id: "service".into(),
                revision: "a".repeat(64),
                action: Action::Restart,
                ticket: Uuid::from_u128(ticket),
            };
            let failed = intent("node-a", 1);
            let active = intent("node-b", 2);
            let next = intent("node-a", 3);
            assert!(journal.begin(&failed).unwrap());
            assert!(journal.begin(&active).unwrap());

            journal
                .db
                .execute_batch(
                    "CREATE TRIGGER fail_receipt BEFORE UPDATE OF outcome ON activity
                 WHEN OLD.outcome = 'pending'
                 BEGIN SELECT RAISE(ABORT, 'receipt write unavailable'); END;",
                )
                .unwrap();
            let error = journal.finish(failed.ticket, &json!("passed")).unwrap_err();
            assert_eq!(error.to_string(), "receipt write unavailable");
            // Give reconciliation a chance to fail before recovery as well.
            drop(journal.history());
            journal
                .db
                .execute_batch("DROP TRIGGER fail_receipt")
                .unwrap();

            if !recover_on_history {
                assert!(journal.begin(&next).unwrap(), "begin must free the node");
            }
            let history = journal.history().unwrap();
            let outcome = |i: &Intent| {
                &history
                    .iter()
                    .find(|row| row["ticket"] == i.ticket.to_string())
                    .unwrap()["outcome"]
            };
            assert_eq!(
                outcome(&failed),
                "unknown",
                "history must reconcile the failed receipt"
            );
            assert_eq!(
                outcome(&active),
                "pending",
                "active receipt must stay pending"
            );
            if recover_on_history {
                assert!(journal.begin(&next).unwrap());
            }
            journal.finish(next.ticket, &json!("passed")).unwrap();
            assert!(
                !journal.begin(&failed).unwrap(),
                "the original ticket must not replay"
            );
            journal.finish(active.ticket, &json!("passed")).unwrap();
        }
    }
}
