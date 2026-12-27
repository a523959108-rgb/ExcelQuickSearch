//! Exact totals for browsing whole blocks in the sheet tree. The main
//! cursor and every lookup use the same version-bound read transaction.
use super::*;
use rusqlite::{Row, Statement};
use std::sync::Arc;

pub(super) fn block_sql(restrictions: &[String]) -> String {
    // Only block-invariant restrictions enter here. Split snapshots have
    // dense 1-based ordinals, validated before publication. A workbook can
    // contain gaps, so it retains the exact indexed count and sparse paging.
    let scope = if restrictions.is_empty() {
        "1".to_owned()
    } else {
        restrictions.join(" AND ").replace("seq.sheet_id", "b.id")
    };
    format!(
        "SELECT b.id,
            CASE WHEN f.path_key GLOB 'eqs:split:*' THEN b.last_row_num
                 ELSE (SELECT count(*) FROM rows seq WHERE seq.sheet_id=b.id) END,
            (SELECT id FROM rows WHERE sheet_id=b.id ORDER BY excel_row_num LIMIT 1),
            f.path_key GLOB 'eqs:split:*', v.fingerprint
         FROM sheets b JOIN file_versions v ON v.id=b.version_id
         JOIN files f ON f.id=v.file_id AND f.active_version_id=v.id
         WHERE {scope} ORDER BY b.id"
    )
}

pub(super) const IDS: &str = "SELECT id FROM rows WHERE sheet_id=?1
                  ORDER BY excel_row_num LIMIT ?2 OFFSET ?3";

pub(super) struct Reader<'db, 'a> {
    by_id: Statement<'db>,
    values: Statement<'db>,
    ids: Statement<'db>,
    dense: Statement<'db>,
    args: &'a Value,
    offset: usize,
    limit: usize,
    by_source: bool,
    union: bool,
    revision: i64,
    coverage: Option<&'a coverage::Cache>,
}

impl<'db, 'a> Reader<'db, 'a> {
    pub(super) fn new(
        c: &'db Connection,
        view: &str,
        args: &'a Value,
        offset: usize,
        limit: usize,
        revision: i64,
        coverage: Option<&'a coverage::Cache>,
    ) -> Fallible<Self> {
        Ok(Self {
            by_id: c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?,
            values: c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND id!=?2")?,
            ids: c.prepare(IDS)?,
            dense: c.prepare(
                "SELECT id FROM rows WHERE sheet_id=?1 AND excel_row_num>?3
                              ORDER BY excel_row_num LIMIT ?2",
            )?,
            args,
            offset,
            limit,
            revision,
            coverage,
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
        if count == 0 {
            return Ok(None);
        }
        let first: i64 = block.get(2)?;
        let dense = block.get::<_, bool>(3)?;
        // The view enforces active version, enabled workspace, protection
        // and history for every block. Only block-invariant predicates reach
        // this path. Any per-row visibility rule uses the ordinary scanner.
        let Some(mut sample) = self.hit(first)? else {
            return Ok(None);
        };
        let group = text(&self.args["group"]);
        if (!group.is_empty() && sample.group != group)
            || !query::in_scope(&sample, self.args)
            || (sample.stale && yes(&self.args["onlineOnly"]))
        {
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
            // Cache a whole block in source-column order, never a group's
            // aggregate. Other sheets, column order and unionBase can change.
            let key = coverage::Key {
                revision: self.revision,
                sheet,
                first,
                count,
                width: sample.headers.len(),
            };
            let mut scan = || -> Fallible<Arc<[bool]>> {
                if dense {
                    let fingerprint = block.get::<_, Option<String>>(4)?;
                    if let Some(bits) = fingerprint
                        .as_deref()
                        .and_then(|v| v.strip_prefix("split-columns-v1:"))
                        .filter(|v| {
                            v.len() == key.width && v.bytes().all(|b| matches!(b, b'0' | b'1'))
                        })
                    {
                        return Ok(bits.bytes().map(|b| b == b'1').collect::<Vec<_>>().into());
                    }
                }
                let mut filled = vec![false; key.width];
                let mut pending: Vec<_> = (0..key.width).collect();
                let mut rows = self.values.query([sheet, first])?;
                loop {
                    check()?;
                    pending.retain(|&i| {
                        filled[i] = sample.values.get(i).is_some_and(|s| !s.trim().is_empty());
                        !filled[i]
                    });
                    if pending.is_empty() {
                        break;
                    }
                    let Some(row) = rows.next()? else { break };
                    replace_values(row.get_ref(0)?.as_bytes()?, &mut sample)?;
                }
                check()?;
                Ok(filled.into())
            };
            let filled = match self.coverage {
                Some(cache) => cache.resolve(key, scan)?,
                None => scan()?,
            };
            let empty = &mut groups.groups[group].1;
            if self.union {
                for (&idx, &has_value) in groups.union_indices[&sample.schema]
                    .iter()
                    .zip(filled.iter())
                {
                    empty[idx] &= !has_value;
                }
            } else {
                for (flag, &has_value) in empty.iter_mut().zip(filled.iter()) {
                    *flag &= !has_value;
                }
            }
        }
        let skip = self.offset.saturating_sub(seen);
        let take = self.limit - hits.len();
        if skip < count && take > 0 {
            // Seek on (sheet_id, excel_row_num) before fetching JSON, pins
            // and metadata. Resolve only a bounded page through the view.
            let cursor = if dense {
                &mut self.dense
            } else {
                &mut self.ids
            };
            let ids = cursor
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
