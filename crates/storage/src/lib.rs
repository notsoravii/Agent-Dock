//! AgentDock's own memory: what was installed from where, which providers were
//! registered, and every operation performed. SQLite, one file, no secrets.

use agentdock_core::Inventory;
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub struct Store {
    db: Connection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    pub id: i64,
    pub at: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
    pub backup: Option<String>,
    pub files: Vec<String>,
}

/// A skill AgentDock installed: where it came from and what it looked like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRecord {
    pub path: String,
    pub name: String,
    /// Local directory or Git URL.
    pub source: String,
    /// Folder of the skill inside a Git repository.
    pub subdir: String,
    /// Commit the skill was installed from, for Git sources.
    pub revision: Option<String>,
    pub hash: String,
    /// Newer hash seen by the last `skills update --check`.
    pub available: Option<String>,
}

/// A provider registered with `agentdock api add`. Holds the *name* of the
/// environment variable, never the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub env_key: Option<String>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    pub added: Vec<String>,
    pub gone: Vec<String>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS operations (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  kind TEXT NOT NULL, summary TEXT NOT NULL, status TEXT NOT NULL,
  backup TEXT, files TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS skills (
  path TEXT PRIMARY KEY, name TEXT NOT NULL, source TEXT NOT NULL, subdir TEXT NOT NULL,
  revision TEXT, hash TEXT NOT NULL, available TEXT);
CREATE TABLE IF NOT EXISTS providers (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, base_url TEXT NOT NULL, env_key TEXT, model TEXT);
CREATE TABLE IF NOT EXISTS inventory (
  item TEXT PRIMARY KEY,
  first_seen TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')));
";

impl Store {
    pub fn open(data_dir: &Path) -> Result<Store> {
        std::fs::create_dir_all(data_dir).with_context(|| format!("cannot create {}", data_dir.display()))?;
        restrict(data_dir)?;
        let path = data_dir.join("agentdock.db");
        Self::init(Connection::open(&path).with_context(|| format!("cannot open {}", path.display()))?)
    }

    pub fn in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Store> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        anyhow::ensure!(version <= 1, "this database was written by a newer AgentDock; please upgrade");
        // Only a new database is written to: programs that start together would
        // otherwise wait for each other until one gives up.
        if version < 1 {
            db.execute_batch(&format!("BEGIN IMMEDIATE; {SCHEMA} PRAGMA user_version = 1; COMMIT;"))?;
        }
        Ok(Store { db })
    }

    pub fn record(
        &self,
        kind: &str,
        summary: &str,
        status: &str,
        backup: Option<&str>,
        files: &[String],
    ) -> Result<i64> {
        self.db.execute(
            "INSERT INTO operations (kind, summary, status, backup, files) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, summary, status, backup, serde_json::to_string(files)?],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn set_status(&self, id: i64, status: &str) -> Result<()> {
        self.db.execute("UPDATE operations SET status = ?2 WHERE id = ?1", params![id, status])?;
        Ok(())
    }

    /// Current UTC time in SQLite's `strftime` notation.
    pub fn now(&self, format: &str) -> Result<String> {
        Ok(self.db.query_row("SELECT strftime(?1, 'now')", [format], |r| r.get(0))?)
    }

    pub fn operations(&self, limit: usize) -> Result<Vec<Operation>> {
        let mut query = self
            .db
            .prepare("SELECT id, at, kind, summary, status, backup, files FROM operations ORDER BY id DESC LIMIT ?1")?;
        let rows = query.query_map([limit as i64], |r| {
            Ok(Operation {
                id: r.get(0)?,
                at: r.get(1)?,
                kind: r.get(2)?,
                summary: r.get(3)?,
                status: r.get(4)?,
                backup: r.get(5)?,
                files: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn put_skill(&self, s: &SkillRecord) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO skills (path, name, source, subdir, revision, hash, available) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![s.path, s.name, s.source, s.subdir, s.revision, s.hash, s.available],
        )?;
        Ok(())
    }

    pub fn forget_skill(&self, path: &str) -> Result<()> {
        self.db.execute("DELETE FROM skills WHERE path = ?1", [path])?;
        Ok(())
    }

    pub fn skills(&self) -> Result<Vec<SkillRecord>> {
        let mut query = self
            .db
            .prepare("SELECT path, name, source, subdir, revision, hash, available FROM skills ORDER BY name, path")?;
        let rows = query.query_map([], |r| {
            Ok(SkillRecord {
                path: r.get(0)?,
                name: r.get(1)?,
                source: r.get(2)?,
                subdir: r.get(3)?,
                revision: r.get(4)?,
                hash: r.get(5)?,
                available: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn put_provider(&self, p: &ProviderRecord) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO providers (id, name, base_url, env_key, model) VALUES (?1,?2,?3,?4,?5)",
            params![p.id, p.name, p.base_url, p.env_key, p.model],
        )?;
        Ok(())
    }

    /// Returns whether the provider was registered.
    pub fn remove_provider(&self, id: &str) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM providers WHERE id = ?1", [id])? > 0)
    }

    pub fn provider(&self, id: &str) -> Result<Option<ProviderRecord>> {
        Ok(self
            .db
            .query_row("SELECT id, name, base_url, env_key, model FROM providers WHERE id = ?1", [id], provider_row)
            .optional()?)
    }

    pub fn providers(&self) -> Result<Vec<ProviderRecord>> {
        let mut query = self.db.prepare("SELECT id, name, base_url, env_key, model FROM providers ORDER BY id")?;
        let rows = query.query_map([], provider_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Remember what this scan saw; report what changed since the previous one.
    /// The first scan has nothing to compare with and reports no changes.
    pub fn track(&mut self, inventory: &Inventory) -> Result<Delta> {
        let now = items(inventory);
        let tx = self.db.transaction()?;
        let before: Vec<String> = {
            let mut query = tx.prepare("SELECT item FROM inventory ORDER BY item")?;
            query.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let added: Vec<String> = now.iter().filter(|i| !before.contains(i)).cloned().collect();
        let gone: Vec<String> = before.iter().filter(|i| !now.contains(i)).cloned().collect();
        for item in &added {
            tx.execute("INSERT OR IGNORE INTO inventory (item) VALUES (?1)", [item])?;
        }
        for item in &gone {
            tx.execute("DELETE FROM inventory WHERE item = ?1", [item])?;
        }
        tx.commit()?;
        Ok(if before.is_empty() { Delta { added: vec![], gone: vec![] } } else { Delta { added, gone } })
    }
}

fn provider_row(r: &rusqlite::Row) -> rusqlite::Result<ProviderRecord> {
    Ok(ProviderRecord { id: r.get(0)?, name: r.get(1)?, base_url: r.get(2)?, env_key: r.get(3)?, model: r.get(4)? })
}

/// One line per thing worth noticing when it appears or disappears. Global
/// scope only: project items would flap with the working directory.
fn items(inventory: &Inventory) -> Vec<String> {
    use agentdock_core::Scope::Global;
    let mut out: Vec<String> = inventory.installed().map(|a| format!("agent {}", a.id)).collect();
    out.extend(
        inventory
            .skills
            .iter()
            .filter(|s| s.scope == Global)
            .map(|s| format!("skill {} at {}", s.name, inventory.show(&s.path))),
    );
    out.extend(inventory.mcp().filter(|m| m.scope == Global).map(|m| format!("mcp server {} in {}", m.name, m.agent)));
    out.extend(
        inventory.providers().filter(|p| p.scope == Global).map(|p| format!("provider {} in {}", p.id, p.agent)),
    );
    out.sort();
    out.dedup();
    out
}

/// Owner-only access on Unix. Windows profiles are private by default ACL.
#[cfg(unix)]
pub fn restrict(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn restrict(_dir: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_come_back_newest_first() {
        let store = Store::in_memory().unwrap();
        store.record("mcp", "one", "applied", Some("b1"), &["a".into()]).unwrap();
        store.record("mcp", "two", "rolled back", None, &[]).unwrap();
        let ops = store.operations(10).unwrap();
        assert_eq!(ops.iter().map(|o| o.summary.as_str()).collect::<Vec<_>>(), ["two", "one"]);
        assert_eq!(ops[1].files, ["a"]);
        assert_eq!(store.operations(1).unwrap().len(), 1);
    }

    #[test]
    fn providers_and_skills_round_trip() {
        let store = Store::in_memory().unwrap();
        let p = ProviderRecord {
            id: "x".into(),
            name: "X".into(),
            base_url: "u".into(),
            env_key: Some("X_KEY".into()),
            model: None,
        };
        store.put_provider(&p).unwrap();
        assert_eq!(store.provider("x").unwrap(), Some(p));
        assert!(store.remove_provider("x").unwrap() && !store.remove_provider("x").unwrap());
        let s = SkillRecord {
            path: "/p".into(),
            name: "s".into(),
            source: "src".into(),
            subdir: "".into(),
            revision: None,
            hash: "h".into(),
            available: None,
        };
        store.put_skill(&s).unwrap();
        store.put_skill(&s).unwrap();
        assert_eq!(store.skills().unwrap(), [s]);
    }

    #[test]
    fn tracking_reports_only_changes_after_the_first_scan() {
        let mut store = Store::in_memory().unwrap();
        let skill = |name: &str| agentdock_core::Skill {
            name: name.into(),
            description: String::new(),
            path: name.into(),
            real_path: name.into(),
            linked: false,
            scope: agentdock_core::Scope::Global,
            agents: vec![],
            problems: vec![],
            hash: String::new(),
        };
        let mut inv = Inventory { skills: vec![skill("a")], ..Default::default() };
        assert_eq!(store.track(&inv).unwrap(), Delta { added: vec![], gone: vec![] });
        inv.skills = vec![skill("b")];
        let delta = store.track(&inv).unwrap();
        assert_eq!((delta.added.len(), delta.gone.len()), (1, 1));
        assert!(delta.gone[0].contains("skill a"));
    }

    #[test]
    fn databases_from_the_future_are_left_alone() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        assert!(Store::init(db).is_err());
    }

    #[test]
    fn programs_that_start_together_do_not_block_each_other() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| drop(Store::open(dir.path()).unwrap()));
            }
        });
        let bytes = || std::fs::read(dir.path().join("agentdock.db")).unwrap();
        let before = bytes();
        assert!(Store::open(dir.path()).unwrap().operations(1).unwrap().is_empty());
        assert!(bytes() == before, "opening the database changed it");
    }
}
