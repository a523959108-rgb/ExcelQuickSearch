//! Exact totals for browsing whole blocks in the sheet tree. The main
//! cursor and every lookup use the same version-bound read transaction.
use super::*;
use rusqlite::{Row, Statement};

pub(super) fn block_sql(restrictions: &[String]) -> String {
    format!(
        "SELECT seq.sheet_id, count(*), min(seq.id) FROM rows seq
         WHERE {} GROUP BY seq.sheet_id ORDER BY seq.sheet_id",
        restrictions.join(" AND ")
    )
}

pub(super) const IDS: &str = "SELECT id FROM rows WHERE sheet_id=?1
                  ORDER BY excel_row_num LIMIT ?2 OFFSET ?3";

pub(super) struct Reader<'db, 'a> {
    by_id: Statement<'db>,
    values: Statement<'db>,
    ids: Statement<'db>,
    args: &'a Value,
    offset: usize,
    limit: usize,
    by_source: bool,
    union: bool,
}

impl<'db, 'a> Reader<'db, 'a> {
    pub(super) fn new(
        c: &'db Connection,
        view: &str,
        args: &'a Value,
        offset: usize,
        limit: usize,
    ) -> Fallible<Self> {
        Ok(Self {
            by_id: c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?,
            values: c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND id!=?2")?,
            ids: c.prepare(IDS)?,
            args,
            offset,
            limit,
            by_source: text(&args["groupBy"]) == "sheet",
            union: text(&args["groupBy"]) == "union",
        })
    }

    fn hit(&mut self, id: i64) -> Fallible<Option<Hit>> {
        let mut rows = self.by_id.query([id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let mut h = read(row, self.by_source)?;
        if self.union {
            h.group = "union".into();
        }
        Ok(Some(h))
    }

    pub(super) fn collect(
        &mut self,
        block: &Row<'_>,
        seen: usize,
        groups: &mut Groups,
        hits: &mut Vec<Hit>,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Option<(Hit, usize)>> {
        let sheet: i64 = block.get(0)?;
        let count: usize = block.get(1)?;
        let first: i64 = block.get(2)?;
        // The view enforces active version, enabled workspace, protection
        // and history for every block. Only block-invariant predicates reach
        // this path. Any per-row visibility rule uses the ordinary scanner.
        let Some(mut sample) = self.hit(first)? else {
            return Ok(None);
        };
        if !query::in_scope(&sample, self.args) || (sample.stale && yes(&self.args["onlineOnly"])) {
            return Ok(None);
        }
        groups.observe(&sample, self.by_source, count);
        // An empty column must be empty on *all* pages. Never infer that
        // from the visible rows. Stop once all fields in this schema have
        // witnesses, even when other blocks contribute unrelated fields.
        let group = groups.index[&sample.group];
        let unresolved = |g: &Groups, schema: &str| {
            let empty = &g.groups[group].1;
            if self.union {
                g.union_indices[schema].iter().any(|&i| empty[i])
            } else {
                empty.contains(&true)
            }
        };
        if count > 1 && unresolved(groups, &sample.schema) {
            let mut rows = self.values.query([sheet, first])?;
            while let Some(row) = rows.next()? {
                check()?;
                replace_values(row.get_ref(0)?.as_bytes()?, &mut sample)?;
                groups.observe(&sample, self.by_source, 0);
                if !unresolved(groups, &sample.schema) {
                    break;
                }
            }
        }
        let skip = self.offset.saturating_sub(seen);
        let take = self.limit - hits.len();
        if skip < count && take > 0 {
            // Seek on (sheet_id, excel_row_num) before fetching JSON, pins
            // and metadata. Resolve only a bounded page through the view.
            let ids = self
                .ids
                .query_map((sheet, take, skip), |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for id in ids {
                check()?;
                hits.push(self.hit(id)?.ok_or("工作表已更新，请重新查询")?);
            }
        }
        Ok(Some((sample, count)))
    }
}
