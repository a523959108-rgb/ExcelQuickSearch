//! One selected block on each side, one snapshot, in original Excel row order.
//! Store only target keys and row IDs. Duplicate runs are paged arithmetically.
use super::*;

pub(super) struct Side {
    pub id: i64,
    pub col: usize,
    pub headers: Vec<String>,
    pub stale: bool,
}
fn side(c: &Connection, s: &Value) -> Fallible<Side> {
    let (id, raw, stale): (i64, String, bool) = c
        .query_row(
            "SELECT s.id,s.headers_json,f.state!='ok' OR w.state!='online'
        FROM files f JOIN workspaces w ON w.id=f.workspace_id JOIN file_versions v
        ON v.id=f.active_version_id AND v.file_id=f.id JOIN sheets s ON s.version_id=v.id
        WHERE f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3 AND w.enabled=1
        AND f.state NOT IN ('protected','missing') AND v.state='ready'",
            params![number(&s["fileId"])?, text(&s["sheet"]), text(&s["block"])],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or("所选工作表已失效，请刷新后重选")?;
    let headers: Vec<String> = serde_json::from_str(&raw)?;
    let col = headers
        .iter()
        .position(|h| h == text(&s["column"]))
        .ok_or("比对列不在所选工作表中")?;
    Ok(Side {
        id,
        col,
        headers,
        stale,
    })
}
pub(super) fn is_hidden(meta: &Value, col: usize) -> bool {
    yes(&meta["hidden"])
        || yes(&meta["hiddenSheet"])
        || list(&meta["hiddenCols"])
            .iter()
            .any(|x| x.as_u64() == Some(col as u64))
}

pub(super) fn sides(c: &Connection, a: &Value) -> Fallible<(Side, Side)> {
    let left = side(c, &a["source"])?;
    let right = side(c, &a["target"])?;
    if left.id == right.id {
        return Err("请选择不同的目标表".into());
    }
    if yes(&a["onlineOnly"]) && (left.stale || right.stale) {
        return Err("所选表离线或尚未同步，请先同步后重试".into());
    }
    Ok((left, right))
}

pub(super) fn paging(a: &Value) -> Fallible<(&str, usize, usize)> {
    let filter = text(&a["status"]);
    if !matches!(filter, "" | "all" | "none" | "blank" | "many" | "one") {
        return Err("未知的比对状态".into());
    }
    let offset = a["offset"].as_u64().unwrap_or(0) as usize;
    let limit = a["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
    Ok((filter, offset, limit))
}

pub(crate) fn align(c: &Connection, a: &Value) -> Fallible<Value> {
    let task = ticket();
    let (_, revision) = revision(c, a)?;
    let (left, right) = sides(c, a)?;
    let visible = yes(&a["visibleOnly"]);
    let (filter, offset, limit) = paging(a)?;
    let q = Query::parse(text(&a["query"]))?;
    let filters = SourceFilter::parse(a, None)?;
    let pref = manage::prefs(c)?;
    let target_key = linked::alignment_key(&left.headers[left.col], &right.headers[right.col]);
    let source_key = linked::alignment_key(&right.headers[right.col], &left.headers[left.col]);
    let mut index: HashMap<String, (Vec<i64>, usize)> = HashMap::new();
    let mut bytes = 0usize;
    let mut target=c.prepare("SELECT id,json_extract(values_json,?2),CASE WHEN ?3 THEN cell_meta_json END FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num")?;
    let mut data = target.query(params![right.id, format!("$[{}]", right.col), visible])?;
    while let Some(r) = data.next()? {
        check(task)?;
        if visible && is_hidden(&serde_json::from_str(&r.get::<_, String>(2)?)?, right.col) {
            continue;
        }
        let key = target_key(&r.get::<_, String>(1)?);
        if key.is_empty() {
            continue;
        }
        let n = key.len();
        let ids = &mut index.entry(key).or_default().0;
        bytes += if ids.is_empty() { n + 120 } else { 16 };
        if bytes > 160 * 1024 * 1024 {
            return Err("比对键占用过多，请改用较短的编号或拆分目标表".into());
        }
        ids.push(r.get(0)?);
    }
    let mut source = c.prepare(&format!(
        "SELECT {FIELDS} FROM active_rows a WHERE a.sheet_id=?1 ORDER BY a.excel_row_num"
    ))?;
    let mut get =
        c.prepare("SELECT excel_row_num,values_json FROM rows WHERE sheet_id=?1 AND id=?2")?;
    let mut items = vec![];
    let (mut total, mut one, mut many, mut none, mut blank) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut rows = source.query([left.id])?;
    let mut reply_bytes = 0usize;
    let unique = yes(&a["uniqueTargets"]);
    let (mut details, mut distinct) = (0usize, 0usize);
    while let Some(r) = rows.next()? {
        check(task)?;
        let mut h = read(r, true)?;
        if (visible && is_hidden(&h.meta, left.col))
            || !filters.iter().all(|f| f.accepts(&h, &pref, a))
            || !q.accepts(&mut h, &pref, a, false)
        {
            continue;
        }
        let key = source_key(&h.values[left.col]);
        let ids = index.get_mut(&key);
        let n = ids.as_ref().map_or(0, |e| e.0.len());
        let status = match n {
            0 if key.is_empty() => {
                blank += 1;
                "blank"
            }
            0 => {
                none += 1;
                "none"
            }
            1 => {
                one += 1;
                "one"
            }
            _ => {
                many += 1;
                "many"
            }
        };
        if !matches!(filter, "" | "all") && filter != status {
            continue;
        }
        let ids: &[i64] = if let Some((ids, used)) = ids {
            *used += 1;
            details += n;
            if *used == 1 {
                distinct += n;
            } else if unique {
                continue;
            }
            ids
        } else if unique {
            continue;
        } else {
            &[]
        };
        let start = total;
        total += n.max(1);
        for pos in start.max(offset)..total.min(offset.saturating_add(limit)) {
            let seq = pos - start;
            let (row, values) = if let Some(id) = ids.get(seq) {
                let (rn, raw): (u32, String) =
                    get.query_row(params![right.id, id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                reply_bytes += raw.len();
                (Some(rn), serde_json::from_str::<Vec<String>>(&raw)?)
            } else {
                (None, vec![])
            };
            reply_bytes += h.values.iter().map(String::len).sum::<usize>();
            if reply_bytes > 12 * 1024 * 1024 {
                return Err("本页长文本过多，请减少每页行数".into());
            }
            items.push(
                json!({"left":h.values,"sourceRow":h.row,"right":values,"targetRow":row,
                "status":status,"ordinal":seq+1,"count":n}),
            );
        }
    }
    // Only materialize source multiplicities for this page. Each matched
    // run is counted across the entire filtered master, even on page one.
    for item in &mut items {
        let key = source_key(text(&item["left"][left.col]));
        item["sourceCount"] = index.get(&key).map_or(0, |entry| entry.1).into();
        item["key"] = key.into();
    }
    let mut empty = vec![];
    if yes(&a["hideEmpty"]) && index.values().any(|e| e.1 > 0) {
        // A nonempty cell on a later page must keep its column on page one.
        let mut candidates: Vec<_> = (0..right.headers.len()).collect();
        let mut scan =
            c.prepare("SELECT id,values_json FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num")?;
        let mut data = scan.query([right.id])?;
        while let Some(r) = data.next()? {
            check(task)?;
            let values: Vec<String> = serde_json::from_str(&r.get::<_, String>(1)?)?;
            let id = r.get::<_, i64>(0)?;
            if index
                .get(&target_key(&values[right.col]))
                .is_some_and(|(ids, used)| {
                    *used > 0 && (!visible || ids.binary_search(&id).is_ok())
                })
            {
                candidates.retain(|&i| values[i].trim().is_empty());
                if candidates.is_empty() {
                    break;
                }
            }
        }
        empty = candidates.into_iter().map(|i| &right.headers[i]).collect();
    }
    Ok(
        json!({"items":items,"total":total,"details":details,"distinct":distinct,"one":one,"many":many,"none":none,"blank":blank,"empty":empty,
        "revision":revision,"stale":left.stale||right.stale}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn align_preserves_left_and_duplicate_rows_across_pages() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let root = dir.path().join("来源");
        fs::create_dir(&root).map_err(err)?;
        let db = dir.path().join("app.db");
        fs::write(root.join("A.csv"),"机会点编码,分区,项目\nＯＰ-１,北区,甲\nOP-2,北区,乙\nOP-1,南区,丙\n,北区,丁\nOP-3,北区,戊\n").map_err(err)?;
        fs::write(root.join("B.csv"),"机会点编/名称,明细,零,空\nop-1 / 甲,1,,\nOP-1/乙,2,,\n,3,,\nOP-3,4,0,\nOP-4,5,1,备注\n").map_err(err)?;
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let side = |file: &str| {
            list(&cat)
                .iter()
                .find(|s| text(&s["file"]) == file)
                .unwrap()
                .clone()
        };
        let mut a = json!({"source":side("A.csv"),"target":side("B.csv"),"hideEmpty":true,
            "sourceFilters":[{"column":"分区","values":["北区"]}],"limit":1});
        a["source"]["column"] = "机会点编码".into();
        a["target"]["column"] = "机会点编/名称".into();
        let page = |a: &Value| command(&db, "align", a.clone());
        let first = page(&a)?;
        assert_eq!(first["empty"], json!(["空"]));
        assert_eq!(first["total"], 5);
        for k in ["one", "many", "blank", "none"] {
            assert_eq!(first[k], 1);
        }
        assert_eq!(first["items"][0]["targetRow"], 2);
        a["offset"] = 1.into();
        a["limit"] = 50.into();
        let next = page(&a)?;
        let data = &next["items"];
        assert_eq!(data[0]["sourceRow"], 2);
        assert_eq!(data[0]["ordinal"], 2);
        assert_eq!(data[0]["targetRow"], 3);
        assert_eq!(data[1]["status"], "none");
        assert_eq!(data[2]["status"], "blank");
        assert_eq!(data[3]["sourceRow"], 6);
        a["status"] = "many".into();
        a["offset"] = 0.into();
        a["sourceFilters"] = Value::Null;
        assert_eq!(page(&a)?["total"], 4);
        a["query"] = "丙".into();
        assert_eq!(page(&a)?["total"], 2);
        a["target"] = a["source"].clone();
        assert!(page(&a).is_err());
        Ok(())
    }
}
