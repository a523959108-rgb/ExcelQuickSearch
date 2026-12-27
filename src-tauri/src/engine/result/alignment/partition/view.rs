use super::*;

impl Plan {
    fn load(&mut self, index: usize, task: u64) -> Fallible<()> {
        if self
            .current
            .as_ref()
            .is_some_and(|(cached, _)| *cached == index)
        {
            return Ok(());
        }
        let mut records = self.current.take().map_or_else(Vec::new, |(_, rows)| rows);
        records.clear();
        self.blocks[index]
            .records
            .visit(&mut self.store, task, |raw| {
                let (rows, rest) = raw.as_chunks::<{ Record::SIZE }>();
                debug_assert!(rest.is_empty());
                records.extend(rows.iter().map(Record::read));
                Ok(())
            })?;
        records.sort_unstable_by_key(|r| r.row);
        self.current = Some((index, records));
        Ok(())
    }

    fn empty(&mut self, c: &Connection, right: &Side, status: usize, task: u64) -> Fallible<()> {
        if self.empty[status].is_some() {
            return Ok(());
        }
        let mut empty = Empty::new(c, right)?;
        let mut previous = 0;
        'blocks: for index in 0..self.blocks.len() {
            let end = self.blocks[index].ends.unique[status];
            if previous == end {
                continue;
            }
            previous = end;
            self.load(index, task)?;
            for &r in &self.current.as_ref().unwrap().1 {
                let selected = r.select(status, true);
                let mut excluded = 0;
                for i in 0..selected.count(r.target.len) {
                    check(task)?;
                    let ordinal =
                        selected.ordinal(&mut self.positions, &mut self.store, i, &mut excluded)?;
                    let row = self.positions.get(&mut self.store, r.target, ordinal)?;
                    empty.observe(row)?;
                    if empty.candidates.is_empty() {
                        break 'blocks;
                    }
                }
            }
        }
        self.empty[status] = Some(empty.finish());
        Ok(())
    }

    pub(in super::super::super) fn serve(
        &mut self,
        c: &Connection,
        a: &Value,
        visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
        export_limit: usize,
        task: u64,
    ) -> Fallible<(Value, usize)> {
        check(task)?;
        let (_, revision) = revision(c, a)?;
        let (left, right) = sides(c, a)?;
        let (filter, offset, limit) = paging(a)?;
        let status = STATUS.iter().position(|&s| s == filter).unwrap_or(ALL);
        let unique = yes(&a["uniqueTargets"]);
        let totals = self.blocks.last().map_or_else(Totals::default, |b| b.ends);
        let total = totals.count(status, unique);
        let mut export = visitor
            .map(|emit| report::Export::new(a, &left, &right, emit))
            .transpose()?;
        let (mut pos, end) = if export.is_some() {
            if a["expectedRows"]
                .as_u64()
                .is_some_and(|expected| expected != total)
            {
                return Err("比对结果已变化，请重新比对后导出".into());
            }
            (0, total.min(export_limit as u64))
        } else {
            (
                offset as u64,
                total.min(offset.saturating_add(limit) as u64),
            )
        };
        let mut empty = vec![];
        if export.is_none() && yes(&a["hideEmpty"]) {
            self.empty(c, &right, status, task)?;
            empty.extend(
                self.empty[status]
                    .iter()
                    .flatten()
                    .map(|&i| &right.headers[i]),
            );
        }
        empty.extend(right.hidden.iter().map(|&i| &right.headers[i]));
        let (source_key, _) =
            linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
        let mut get =
            c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND excel_row_num=?2")?;
        let mut fetch = |side: &Side, row: u32| -> Fallible<(Vec<String>, usize)> {
            let raw: String = get.query_row(params![side.id, row], |r| r.get(0))?;
            let mut values = serde_json::from_str::<Vec<String>>(&raw)?;
            side.mask(&mut values);
            Ok((values, raw.len()))
        };
        let mut items = Vec::with_capacity(limit);
        let mut bytes = 0usize;
        let mut source = Hit::default();
        while pos < end {
            let initial = pos;
            let block = self
                .blocks
                .partition_point(|b| b.ends.count(status, unique) <= pos);
            let before = if block == 0 {
                0
            } else {
                self.blocks[block - 1].ends.count(status, unique)
            };
            let mut skip = pos - before;
            self.load(block, task)?;
            for &r in &self.current.as_ref().unwrap().1 {
                let pick = r.select(status, unique);
                let n = pick.count(r.target.len) as u64;
                if skip >= n {
                    skip -= n;
                    continue;
                }
                if source.row != r.row {
                    source.values = fetch(&left, r.row)?.0;
                    source.row = r.row;
                }
                let class = STATUS[r.class()];
                let mut excluded = 0;
                for k in skip..n.min(skip + end - pos) {
                    check(task)?;
                    let ordinal = pick.ordinal(
                        &mut self.positions,
                        &mut self.store,
                        k as u32,
                        &mut excluded,
                    )?;
                    let (target, values, length) = if r.target.len == 0 {
                        (None, vec![], 0)
                    } else {
                        let row = self.positions.get(&mut self.store, r.target, ordinal)?;
                        let (values, len) = fetch(&right, row)?;
                        (Some(row), values, len)
                    };
                    if let Some(export) = &mut export {
                        export.push(&source, target, &values, class, &self.fields)?;
                    } else {
                        bytes += length + source.values.iter().map(String::len).sum::<usize>();
                        if bytes > 12 * 1024 * 1024 {
                            return Err("本页长文本过多，请减少每页行数".into());
                        }
                        let mut item = json!({"left":source.values,"sourceRow":r.row,
                            "right":values,"targetRow":target,"status":class,"ordinal":ordinal+1,
                            "count":r.target.len,"key":source_key(&source.values[left.col]),"sourceCount":r.uses});
                        self.fields.annotate(&mut item, &source.values, &values);
                        items.push(item);
                    }
                    pos += 1;
                }
                skip = 0;
                if pos == end {
                    break;
                }
            }
            if pos == initial {
                return Err("比对页计数不一致，请重新比对".into());
            }
        }
        if export.is_some() {
            return Ok((Value::Null, total as usize));
        }
        let [blank, none, one, many] = self.classes;
        let mut result = json!({"total":total,"details":totals.details(status),
            "distinct":totals.unique[status],"one":one,"many":many,"none":none,"blank":blank,
            "empty":empty,"revision":revision,"stale":left.stale || right.stale});
        result["items"] = items.into();
        if self.fields.enabled() {
            result["same"] = totals.rows[SAME].into();
            result["different"] = totals.rows[DIFFERENT].into();
            result["bothBlank"] = totals.rows[BOTH].into();
        }
        Ok((result, total as usize))
    }
}
