//! Bulk retirement of a dominant, read-only split snapshot.
//!
//! In a contentless-delete FTS5 table, deleting millions of adjacent document
//! ids can keep merging the same postings while old readers are still active.
//! Build a replacement index alongside the old one only when copying the
//! remaining sources is cheap. Both index names and the publication pointer
//! change in the same SQLite transaction. Normal tables and legacy databases
//! keep the ordinary path.
use super::*;

pub(super) const MIN_BULK: usize = 16 * BATCH_ROWS;
const MAX_CARRY_ROWS: usize = 16 * BATCH_ROWS;
const MAX_CARRY_BYTES: usize = 64 * 1024 * 1024;
const LIVE: &str = "rows_fts";

fn index_name(version: i64) -> String {
    // Numeric SQLite rowids only. Never put user-provided names in SQL.
    format!("eqs_split_fts_{}", version.unsigned_abs())
}

fn index_ddl() -> (&'static str, &'static str) {
    let ddl = include_str!("../../schema.sql");
    let table = ddl
        .split_once("-- BEGIN COMPACT FTS")
        .unwrap()
        .1
        .split_once("CREATE TRIGGER rows_ai")
        .unwrap()
        .0
        .trim();
    let triggers = &ddl[ddl.find("CREATE TRIGGER rows_ai").unwrap()
        ..ddl.find("CREATE TRIGGER rows_immutable").unwrap()];
    (table, triggers)
}

// Keep the sheet as the outer loop. A LIMIT alone on a scan of rows would
// still visit the entire 10M-row snapshot to find the last temporary CSV.
const CARRY: &str = " FROM sheets s CROSS JOIN rows r ON r.sheet_id=s.id
    WHERE s.version_id<>?1 AND s.version_id<>?2";

fn small_remainder(c: &Connection, previous: i64, next: i64) -> Fallible<bool> {
    let mut q = c.prepare(&format!(
        "SELECT length(CAST(r.values_json AS BLOB))+length(CAST(r.cell_meta_json AS BLOB))
        {CARRY} LIMIT ?3"
    ))?;
    let mut rows = q.query(params![previous, next, MAX_CARRY_ROWS + 1])?;
    let mut bytes = 0usize;
    let mut n = 0;
    while let Some(row) = rows.next()? {
        n += 1;
        bytes += row.get::<_, usize>(0)?;
        if n > MAX_CARRY_ROWS || bytes > MAX_CARRY_BYTES {
            return Ok(false);
        }
    }
    Ok(true)
}

fn large_indexed(c: &Connection, version: i64) -> Fallible<bool> {
    let id = c
        .query_row(
            "SELECT r.id FROM sheets s CROSS JOIN rows r ON r.sheet_id=s.id
         WHERE s.version_id=?1 LIMIT 1 OFFSET ?2",
            params![version, MIN_BULK - 1],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    match id {
        // A previous transaction may already have swapped or emptied the
        // index. Never rebuild it again when recovering a partial drain.
        Some(id) => Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM rows_fts WHERE rowid=?1)",
            [id],
            |r| r.get(0),
        )?),
        None => Ok(false),
    }
}

fn carry(c: &Connection, previous: i64, next: i64, target: &str) -> Fallible<()> {
    let mut select = c.prepare(&format!(
        "SELECT r.id,r.values_json,r.cell_meta_json{CARRY}"
    ))?;
    let mut rows = select.query(params![previous, next])?;
    let mut insert = c.prepare(&format!("INSERT INTO {target}(rowid,tokens) VALUES(?1,?2)"))?;
    while let Some(r) = rows.next()? {
        let values: Vec<String> = serde_json::from_str(r.get_ref(1)?.as_str()?)?;
        let meta: Value = serde_json::from_str(r.get_ref(2)?.as_str()?)?;
        insert.execute(params![r.get::<_, i64>(0)?, query::tokens(&values, &meta)])?;
    }
    Ok(())
}

pub(super) struct Replacement {
    previous: i64,
    next: i64,
    name: String,
}

impl Replacement {
    pub(super) fn start(
        tx: &rusqlite::Transaction<'_>,
        old: Option<i64>,
        next: i64,
    ) -> Fallible<Option<Self>> {
        let Some(previous) = old else { return Ok(None) };
        if !crate::database::compact_index(tx)?
            || !large_indexed(tx, previous)?
            || !small_remainder(tx, previous, next)?
        {
            return Ok(None);
        }
        let name = index_name(next);
        tx.execute_batch(&index_ddl().0.replacen(LIVE, &name, 1))?;
        Ok(Some(Self {
            previous,
            next,
            name,
        }))
    }

    pub(super) fn target(&self) -> &str {
        &self.name
    }

    pub(super) fn publish(&self, tx: &rusqlite::Transaction<'_>, total: usize) -> Fallible<()> {
        let n: usize = tx.query_row(&format!("SELECT count(*) FROM {}", self.name), [], |r| {
            r.get(0)
        })?;
        if n != total || !small_remainder(tx, self.previous, self.next)? {
            return Err("索引内容已变化，请重新刷新拆分库".into());
        }
        // Carry *all* other rows, including disabled/offline sources, with the
        // same cell and formula tokenizer as the standard indexing path.
        carry(tx, self.previous, self.next, &self.name)?;
        tx.execute_batch(&format!(
            "DROP TRIGGER rows_ai; DROP TRIGGER rows_ad;
             ALTER TABLE rows_fts RENAME TO {};
             ALTER TABLE {} RENAME TO rows_fts;
             {}",
            index_name(self.previous),
            self.name,
            index_ddl().1
        ))?;
        Ok(())
    }
}

// Called once at the beginning of a drain, under the same ownership check
// and IMMEDIATE transaction as the first row deletions.
pub(super) fn retire(tx: &rusqlite::Transaction<'_>, version: i64) -> Fallible<Drain> {
    let name = index_name(version);
    let shadow: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?1 AND type='table'
         AND lower(sql) LIKE 'create virtual table %using fts5(%')",
        [&name],
        |r| r.get(0),
    )?;
    if shadow {
        // A failed staging batch or the index of the version just replaced.
        tx.execute_batch(&format!("DROP TABLE {name}"))?;
    } else if large_indexed(tx, version)? {
        if !small_remainder(tx, version, version)? {
            return Ok(Drain::Shared);
        }
        // Explicit removal or cancellation of a first import. Atomic rebuild
        // of the bounded remainder avoids large FTS tombstone hashes.
        tx.execute("INSERT INTO rows_fts(rows_fts) VALUES('delete-all')", [])?;
        carry(tx, version, version, LIVE)?;
    }
    Ok(Drain::Normal)
}

pub(super) enum Drain {
    Normal,
    Shared,
}

impl Drain {
    pub(super) fn batch(&self, tx: &rusqlite::Transaction<'_>, version: i64) -> Fallible<usize> {
        // When several large sources share an index, avoid repeatedly merging
        // all the surviving postings while removing one source. This setting
        // is local to a *single transaction*, including on errors or a crash.
        let auto: i64 = if matches!(self, Self::Shared) {
            tx.query_row(
                "SELECT COALESCE((SELECT v FROM rows_fts_config WHERE k='automerge'),4)",
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        if auto != 0 {
            tx.execute(
                "INSERT INTO rows_fts(rows_fts,rank) VALUES('automerge',0)",
                [],
            )?;
        }
        let removed = tx.execute(
            "DELETE FROM rows WHERE id IN (SELECT r.id FROM sheets s JOIN rows r ON r.sheet_id=s.id
             WHERE s.version_id=?1 LIMIT ?2)",
            params![version, BATCH_ROWS],
        )?;
        if auto != 0 {
            // Flush the pending deletes with a zero-page merge budget before
            // restoring the original policy for ordinary inserts and updates.
            tx.execute("INSERT INTO rows_fts(rows_fts,rank) VALUES('merge',0)", [])?;
            tx.execute(
                "INSERT INTO rows_fts(rows_fts,rank) VALUES('automerge',?1)",
                [auto],
            )?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_drain_restores_policy_and_preserves_formula_terms_after_rebuild() -> Fallible<()> {
        let mut c = Connection::open_in_memory()?;
        c.execute_batch("CREATE TABLE sheets(id INTEGER PRIMARY KEY,version_id INTEGER NOT NULL);
         INSERT INTO sheets VALUES(1,1),(2,2),(3,3);
         CREATE TABLE rows(id INTEGER PRIMARY KEY,sheet_id INTEGER NOT NULL,values_json TEXT NOT NULL,cell_meta_json TEXT NOT NULL,tokens TEXT NOT NULL);
         CREATE INDEX by_sheet ON rows(sheet_id);")?;
        let (t, triggers) = index_ddl();
        c.execute_batch(t)?;
        c.execute_batch(triggers)?;
        c.execute_batch("INSERT INTO rows_fts(rows_fts,rank) VALUES('automerge',8);")?;
        let tx = c.transaction()?;
        for (sheet, n, token) in [(1, MIN_BULK, "old"), (2, MAX_CARRY_ROWS + 1, "secondary")] {
            tx.execute("WITH RECURSIVE data(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM data WHERE x<?1)
            INSERT INTO rows(sheet_id,values_json,cell_meta_json,tokens) SELECT ?2,'[]','{}',?3 FROM data",params![n,sheet,token])?;
        }
        for indexed in [true, false] {
            let meta = json!({"indexFormula":indexed, "formulas":["=ABC(42)"]});
            tx.execute(
                "INSERT INTO rows(sheet_id,values_json,cell_meta_json,tokens) VALUES(3,?1,?2,?3)",
                params![
                    r#"["临时"]"#,
                    meta.to_string(),
                    query::tokens(&["临时".to_string()], &meta)
                ],
            )?;
        }
        tx.commit()?;
        let setting = |c: &Connection| {
            c.query_row(
                "SELECT v FROM rows_fts_config WHERE k='automerge'",
                [],
                |r| r.get::<_, i64>(0),
            )
        };
        let hits = |c: &Connection, token: &str| {
            c.query_row(
                "SELECT count(*) FROM rows_fts WHERE rows_fts MATCH ?1",
                [token],
                |r| r.get::<_, usize>(0),
            )
        };
        let tx = c.transaction()?;
        assert!(Replacement::start(&tx, Some(1), 4)?.is_none());
        let drain = retire(&tx, 1)?;
        assert!(matches!(drain, Drain::Shared));
        assert_eq!(drain.batch(&tx, 1)?, BATCH_ROWS);
        assert_eq!(setting(&tx)?, 8);
        tx.rollback()?;
        assert_eq!(hits(&c, "old")?, MIN_BULK);
        assert_eq!(setting(&c)?, 8);
        for version in [1, 2] {
            let mut tx = c.transaction()?;
            let drain = retire(&tx, version)?;
            assert_eq!(matches!(drain, Drain::Shared), version == 1);
            loop {
                let n = drain.batch(&tx, version)?;
                tx.commit()?;
                assert_eq!(setting(&c)?, 8);
                if n < BATCH_ROWS {
                    break;
                }
                tx = c.transaction()?;
            }
            assert_eq!(hits(&c, "old")?, 0);
            assert_eq!(
                hits(&c, "secondary")?,
                if version == 1 { MAX_CARRY_ROWS + 1 } else { 0 }
            );
            assert_eq!(hits(&c, "abc")?, 1);
            assert_eq!(hits(&c, "临时")?, 2);
        }
        c.execute(
            "INSERT INTO rows_fts(rows_fts,rank) VALUES('integrity-check',1)",
            [],
        )?;
        Ok(())
    }
}
