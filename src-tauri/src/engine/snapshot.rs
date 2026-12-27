//! Snapshots outlive source files. Physical row position never proves identity by itself.
use super::*;
#[cfg(test)]
mod tests;

fn kind(a: &Value) -> Fallible<&str> {
    match text(&a["kind"]) {
        "pin" => Ok("pin"),
        "collection" => Ok("collection"),
        _ => Err("请选择图钉或收集区".into()),
    }
}
fn read(c: &Connection, filter: &str, params: impl rusqlite::Params) -> Fallible<Vec<Hit>> {
    let matches = include_str!("snapshot/matches.sql");
    let mut q=c.prepare(&format!("SELECT p.id,p.file_path,p.sheet_name,p.block_key,p.excel_row_num,p.first_column_num,
    p.headers_json,p.values_json,p.cell_meta_json,p.matched_keywords_json,p.key_columns_json,p.note,p.group_name,p.projection_json,
    p.schema_hash,p.kind,p.captured_ms,ifnull(f.id,0),ifnull(f.workspace_id,0),ifnull(f.state,'missing'),
    NOT EXISTS(SELECT 1 FROM active_rows a WHERE a.file_state='ok' AND a.workspace_state='online' AND {matches})
    FROM snapshots p LEFT JOIN files f ON f.path_key=p.path_key WHERE {filter} ORDER BY p.sort_order,p.id"))?;
    let mut rows = q.query(params)?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let s = |i: usize| r.get::<_, String>(i);
        let path = s(1)?;
        let schema = s(14)?;
        let meta: Value = serde_json::from_str(&s(8)?)?;
        let projection: Value = serde_json::from_str(&s(13)?)?;
        let projection = strings(&projection["columns"]);
        let headers: Vec<String> = serde_json::from_str(&s(6)?)?;
        // Older versions could replace the row without updating its selected fields.
        let stale = r.get::<_, bool>(20)?
            || (projection != headers && !projection.is_empty() && {
                let names: HashSet<_> = headers.iter().collect();
                projection.iter().any(|field| !names.contains(field))
            });
        let mut types = strings(&meta["types"]);
        types.resize_with(headers.len(), || "text".into());
        out.push(Hit {
            id: r.get(0)?,
            file: Path::new(&path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path,
            sheet: s(2)?,
            block: s(3)?,
            row: r.get(4)?,
            first_col: r.get(5)?,
            headers,
            values: serde_json::from_str(&s(7)?)?,
            types,
            meta,
            matched_keywords: serde_json::from_str(&s(9)?)?,
            key_columns: serde_json::from_str(&s(10)?)?,
            note: s(11)?,
            group_name: s(12)?,
            projection,
            group: schema.clone(),
            schema,
            pinned: s(15)? == "pin",
            captured_ms: r.get(16)?,
            file_id: r.get(17)?,
            workspace_id: r.get(18)?,
            state: s(19)?,
            stale,
            ..Hit::default()
        })
    }
    Ok(out)
}
fn dedup(c: &Connection, h: &Hit) -> Fallible<String> {
    let (key,unique):(Option<String>,bool)=c.query_row("SELECT a.business_key,(SELECT count(*) FROM rows r WHERE r.sheet_id=a.sheet_id AND r.business_key=a.business_key)=1 FROM active_rows a WHERE a.row_id=?1",[h.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
    Ok(if let Some(k) = key.filter(|_| unique) {
        format!("key:{}:{k}", json!(h.key_columns))
    } else {
        format!(
            "row:{}:{}:{}",
            h.row,
            h.schema,
            hash(&json!(h.values).to_string())
        )
    })
}
// Use the filtered row for restricted captures. Otherwise the INSERT ... SELECT
// below would silently copy all fields back from the unfiltered source. Store
// the policy on the snapshot so comparing or refreshing cannot undo it.
type Cells = (Option<String>, Option<String>, Option<String>);
fn restricted_cells(h: &Hit, visible: bool) -> Fallible<Cells> {
    if !visible {
        return Ok((None, None, None));
    }
    let mut meta = h.meta.clone();
    if let Some(fields) = meta.as_object_mut() {
        for transient in [
            "primaryMatch",
            "primaryLocation",
            "differentColumns",
            "primaryValues",
            "supplemented",
            "originalHeaders",
        ] {
            fields.remove(transient);
        }
    }
    meta["visibleOnly"] = true.into();
    let values = serde_json::to_string(&h.values)?;
    Ok((Some(hash(&values)), Some(values), Some(meta.to_string())))
}

fn add(c: &Connection, a: &Value) -> Fallible<Value> {
    let kind = kind(a)?;
    let group = a["groupName"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if kind == "pin" {
            "默认对照"
        } else {
            "默认清单"
        });
    let conflict = text(&a["collectionConflict"]);
    let mut added = 0;
    let mut skipped = 0;
    let mut conflicts = vec![];
    let task = ticket();
    let (_, hits) = result::run(c, a, "add")?;
    let mut next_order: i64 = c.query_row(
        "SELECT coalesce(max(sort_order),0) FROM snapshots",
        [],
        |r| r.get(0),
    )?;
    for h in hits {
        check(task)?;
        let mut d = dedup(c, &h)?;
        let old = c
            .query_row(
                "SELECT id,projection_json,row_digest,schema_hash FROM snapshots
           WHERE kind=?1 AND group_name=?2 AND path_key=(SELECT path_key FROM files WHERE id=?3)
           AND sheet_name=?4 AND block_key=?5 AND dedup_key=?6",
                params![kind, group, h.file_id, h.sheet, h.block, d],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, proj, digest, schema)) = old {
            if kind == "collection" && conflict == "saveCopy" {
                let random: String = c.query_row("SELECT hex(randomblob(12))", [], |r| r.get(0))?;
                d.push_str(&format!(":copy:{random}"));
            } else if kind == "collection"
                && conflict == "appendFields"
                && digest == hash(&json!(h.values).to_string())
                && schema == h.schema
            {
                let projection: Value = serde_json::from_str(&proj)?;
                let mut fields = strings(&projection["columns"]);
                for s in h.projection {
                    if !fields.contains(&s) {
                        fields.push(s)
                    }
                }
                c.execute(
                    "UPDATE snapshots SET projection_json=?2,updated_ms=?3 WHERE id=?1",
                    params![id, json!({"columns":fields}).to_string(), now()],
                )?;
                added += 1;
                continue;
            } else {
                conflicts.push(json!({"rowId":h.id,"snapshotId":id}));
                skipped += 1;
                continue;
            }
        }
        next_order = next_order.checked_add(1).ok_or("快照排序已超出范围")?;
        let (digest, values, meta) = restricted_cells(&h, yes(&a["visibleOnly"]))?;
        let n=c.execute("INSERT INTO snapshots(kind,group_name,dedup_key,path_key,file_path,sheet_name,block_key,excel_row_num,first_column_num,
           key_columns_json,business_key,row_digest,schema_hash,headers_json,values_json,cell_meta_json,matched_keywords_json,projection_json,
           note,sort_order,captured_ms,updated_ms)
           SELECT ?2,?3,?4,path_key,file_path,sheet_name,block_key,excel_row_num,first_column_num,key_columns_json,business_key,
           coalesce(?10,row_digest),schema_hash,headers_json,coalesce(?11,values_json),coalesce(?12,cell_meta_json),?5,?6,?7,?9,?8,?8
           FROM active_rows WHERE row_id=?1",params![h.id,kind,group,d,json!(h.matched_keywords).to_string(),json!({"columns":h.projection}).to_string(),text(&a["note"]),now(),next_order,digest,values,meta])?;
        if n != 1 {
            return Err("原记录已变化，请刷新".into());
        }
        added += 1;
    }
    Ok(json!({"added":added,"skipped":skipped,"conflicts":conflicts}))
}
// Build a fresh search in the snapshot's transaction. Client options must
// never widen the source or visibility policy, even on subsequent pages.
fn manual_candidates(c: &Connection, a: &Value) -> Fallible<Value> {
    let h = read(c, "p.id=?1", [number(&a["id"])?])?
        .pop()
        .ok_or("快照不存在")?;
    // A missing file ID or empty sheet would be a wildcard in a normal search.
    if h.file_id <= 0 || h.sheet.is_empty() || h.state != "ok" {
        return Err("请恢复来源文件并同步后重新关联".into());
    }
    if yes(&h.meta["splitSource"]) {
        return Err("拆分库明细仅支持核对唯一相同的记录".into());
    }
    let scope = json!({
        "query":text(&a["query"]), "limit":a["limit"], "offset":a["offset"],
        "fileId":h.file_id, "sheet":h.sheet, "onlineOnly":true,
        "visibleOnly":yes(&h.meta["visibleOnly"])
    });
    Ok(result::run(c, &scope, "search")?.0)
}

fn compare(c: &Connection, h: &Hit) -> Fallible<Value> {
    let mut out = json!({"id":h.id,"status":"unverified","reason":"来源不可用，暂不能核对","moved":false,"changedColumns":[],"candidates":[]});
    let Some((state, online, enabled, stamp, size, path, path_key)) = c
        .query_row(
            "SELECT f.state,w.state='online',w.enabled,ifnull(v.mtime_ns,0),ifnull(v.size_bytes,0),
                f.file_path,f.path_key
         FROM files f JOIN workspaces w ON f.workspace_id=w.id
         LEFT JOIN file_versions v ON f.active_version_id=v.id WHERE f.id=?1",
            [h.file_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(out);
    };
    if !online || !enabled {
        return Ok(out);
    }
    if state == "missing" {
        out["status"] = "missing".into();
        out["reason"] = "来源文件已删除".into();
        return Ok(out);
    }
    let split = yes(&h.meta["splitSource"]);
    // read() resolved h.file_id by the immutable snapshot path_key. Keep its
    // historical path for display, but verify the latest authorized spelling.
    let current = if state != "ok" {
        None
    } else if split {
        split_source::current_signature(&path, &path_key)
    } else {
        signature(Path::new(&h.path)).ok()
    };
    if current != Some((stamp, size)) {
        out["reason"] = if state == "protected" {
            "来源已加密"
        } else if split {
            "拆分库已变化或不可用，请先刷新只读快照"
        } else {
            "来源未同步，请先重试同步"
        }
        .into();
        return Ok(out);
    }
    if split {
        // A split row number is its ordinal within a snapshot, never an Excel
        // row address or a durable record ID. Only identical content is safe.
        let candidates = result::fetch(
            c,
            "a.file_id=?1 AND a.sheet_name=?2 AND a.block_key=?3 AND a.row_digest=?4
             AND a.schema_hash=?5 ORDER BY a.excel_row_num LIMIT 2",
            params![
                h.file_id,
                h.sheet,
                h.block,
                hash(&json!(h.values).to_string()),
                h.schema
            ],
        )?;
        if let [next] = candidates.as_slice() {
            let moved = next.row != h.row;
            out["moved"] = moved.into();
            out["status"] = if moved { "moved" } else { "unchanged" }.into();
            out["reason"] = "".into();
            out["candidates"] = json!(candidates);
        } else {
            out["reason"] = "当前拆分库快照中没有唯一相同的明细，请重新查询核对".into();
        }
        return Ok(out);
    }
    let schema=c.query_row("SELECT s.key_columns_json FROM files f JOIN sheets s ON f.active_version_id=s.version_id WHERE f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3",params![h.file_id,h.sheet,h.block],|r|r.get::<_,String>(0)).optional()?;
    let business: Option<String> = c.query_row(
        "SELECT CASE WHEN dedup_key LIKE 'key:%' THEN business_key END FROM snapshots WHERE id=?1",
        [h.id],
        |r| r.get(0),
    )?;
    let reliable = schema.as_deref() == Some(&json!(h.key_columns).to_string())
        && business.is_some()
        && !h.key_columns.is_empty();
    let mut candidates = if reliable {
        result::fetch(
            c,
            "a.file_id=?1 AND a.sheet_name=?2 AND a.block_key=?3 AND a.business_key=?4",
            params![h.file_id, h.sheet, h.block, business],
        )?
    } else {
        result::fetch(c,"a.file_id=?1 AND a.sheet_name=?2 AND (a.excel_row_num=?3 OR a.row_digest=?4) ORDER BY a.row_id",params![h.file_id,h.sheet,h.row,hash(&json!(h.values).to_string())])?
    };
    if yes(&h.meta["visibleOnly"]) {
        candidates.retain(|item| !yes(&item.meta["hiddenSheet"]) && !yes(&item.meta["hidden"]));
        for item in &mut candidates {
            result::mask_hidden(item);
        }
    }
    out["candidates"] = json!(candidates);
    if !reliable || candidates.len() > 1 {
        out["status"] = "ambiguous".into();
        out["reason"] = if reliable {
            "识别字段重复，请手动确认"
        } else {
            "识别字段缺失、表块或规则变化，请手动确认"
        }
        .into();
    } else if candidates.is_empty() {
        out["status"] = "missing".into();
        out["reason"] = "该业务键已不存在".into();
    } else {
        let next = &candidates[0];
        let moved = (next.row, next.first_col) != (h.row, h.first_col);
        let mut changed = vec![];
        for field in h.headers.iter().chain(&next.headers) {
            let val = |item: &Hit| {
                item.headers
                    .iter()
                    .position(|s| s == field)
                    .map(|i| item.values[i].clone())
            };
            if val(h) != val(next) && !changed.contains(field) {
                changed.push(field.clone())
            }
        }
        out["moved"] = moved.into();
        out["changedColumns"] = json!(changed);
        out["reason"] = "".into();
        out["status"] = if !changed.is_empty() {
            "modified"
        } else if h.headers != next.headers {
            out["reason"] =
                "列顺序已调整，按字段名核对的值一致。确认后更新快照，保留已选字段。".into();
            "reordered"
        } else if moved {
            "moved"
        } else {
            "unchanged"
        }
        .into()
    }
    Ok(out)
}
// A renamed field needs an explicit replacement. Existing selections stay in place.
// An empty projection means "all visible columns" to clients, so never emit one
// when a selection disappears. For legacy rows preserve only the original headers.
fn refreshed_columns(h: &Hit, next: &Hit, mappings: &Value) -> Fallible<Vec<String>> {
    let mut replacements = HashMap::new();
    if !mappings.is_null() {
        for pair in mappings.as_array().ok_or("字段对应关系无效")? {
            let from = pair["from"].as_str().ok_or("原字段无效")?;
            let to = match pair.get("to") {
                Some(Value::Null) => None,
                Some(Value::String(name)) => Some(name.as_str()),
                _ => return Err("请选择对应字段或明确移除此列".into()),
            };
            if replacements.insert(from, to).is_some() {
                return Err("每个原字段只能对应一列".into());
            }
        }
    }
    let available: HashSet<_> = next.headers.iter().map(String::as_str).collect();
    let original = if h.projection.is_empty() {
        &h.headers
    } else {
        &h.projection
    };
    let mut used = HashSet::new();
    let mut columns = Vec::with_capacity(original.len());
    for name in original {
        let target = if available.contains(name.as_str()) {
            Some(name.as_str())
        } else {
            replacements
                .remove(name.as_str())
                .ok_or_else(|| format!("最新表中缺少已选字段「{name}」，请先确认对应字段"))?
        };
        if let Some(field) = target {
            if !available.contains(field) || !used.insert(field) {
                return Err("对应字段不存在或重复，请重新选择".into());
            }
            columns.push(field.to_owned());
        }
    }
    if !replacements.is_empty() {
        return Err("只可替换缺失的已选字段，请重新核对".into());
    }
    if columns.is_empty() {
        return Err("请至少保留一个交付字段，或保留原快照".into());
    }
    Ok(columns)
}

fn refresh(c: &Connection, a: &Value) -> Fallible<()> {
    let id = number(&a["id"])?;
    let candidate = number(&a["candidateId"])?;
    let h = read(c, "p.id=?1", [id])?.pop().ok_or("快照不存在")?;
    let report = compare(c, &h)?;
    // An explicit mapping can resolve an Excel ambiguity, but a snapshot
    // ordinal must never authorize replacing a split pin with another detail.
    let manual = yes(&a["manual"]) && !yes(&h.meta["splitSource"]);
    if text(&report["status"]) == "unverified"
        || (!manual
            && (text(&report["status"]) == "ambiguous"
                || report["candidates"][0]["id"].as_i64() != Some(candidate)))
    {
        return Err("原记录已更新或无法唯一核对，请重新核对".into());
    }
    let mut next = result::fetch(
        c,
        "a.row_id=?1 AND a.file_id=?2 AND a.sheet_name=?3",
        params![candidate, h.file_id, h.sheet],
    )?
    .pop()
    .ok_or("候选记录已更新，请重试")?;
    let visible = yes(&h.meta["visibleOnly"]);
    if visible {
        if yes(&next.meta["hiddenSheet"]) || yes(&next.meta["hidden"]) {
            return Err("候选记录在原表中已隐藏，已保留原快照".into());
        }
        result::mask_hidden(&mut next);
    }
    let (digest, values, meta) = restricted_cells(&next, visible)?;
    let columns = refreshed_columns(&h, &next, &a["fieldMappings"])?;
    let mut d = dedup(c, &next)?;
    let prior: String = c.query_row("SELECT dedup_key FROM snapshots WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    if let Some((_, suffix)) = prior.rsplit_once(":copy:") {
        if suffix.len() == 24 && suffix.bytes().all(|v| v.is_ascii_hexdigit()) {
            d.push_str(&format!(":copy:{suffix}"));
        }
    }
    let n=c.execute("UPDATE snapshots SET (dedup_key,block_key,excel_row_num,first_column_num,key_columns_json,business_key,row_digest,schema_hash,headers_json,values_json,cell_meta_json,updated_ms,captured_ms,projection_json)=
        (SELECT ?3,block_key,excel_row_num,first_column_num,key_columns_json,business_key,coalesce(?6,row_digest),schema_hash,headers_json,coalesce(?7,values_json),coalesce(?8,cell_meta_json),?4,?4,?5 FROM active_rows WHERE row_id=?2) WHERE id=?1",
        params![id,candidate,d,now(),json!({"columns":columns}).to_string(),digest,values,meta])?;
    if n != 1 {
        return Err("快照更新失败".into());
    }
    Ok(())
}
pub(super) fn dispatch(c: &mut Connection, op: &str, a: &Value) -> Fallible<Value> {
    let tx = c.transaction()?;
    revision(&tx, a)?;
    let mut response = Value::Null;
    match op {
        "snapshots" => {
            response = json!(read(
                &tx,
                "p.kind=?1 AND (?2='' OR p.group_name=?2)",
                params![kind(a)?, text(&a["groupName"])]
            )?)
        }
        "snapshot_candidates" => response = manual_candidates(&tx, a)?,
        "add" => response = add(&tx, a)?,
        "edit" => {
            let id = number(&a["id"])?;
            tx.execute("UPDATE snapshots SET group_name=coalesce(?2,group_name),note=coalesce(?3,note),updated_ms=?4 WHERE id=?1",
                params![id,a["groupName"].as_str(),a["note"].as_str(),now()])?;
            if a["projection"].is_array() {
                tx.execute(
                    "UPDATE snapshots SET projection_json=?2 WHERE id=?1",
                    params![id, json!({"columns":a["projection"]}).to_string()],
                )?;
            }
        }
        "delete" | "check" | "reorder" => {
            let mut reports = vec![];
            let task = ticket();
            for (i, v) in list(&a["ids"]).iter().enumerate() {
                check(task)?;
                let id = number(v)?;
                match op {
                    "delete" => {
                        tx.execute(
                            "DELETE FROM snapshots WHERE id=?1 AND (?2='' OR kind=?2)",
                            params![id, text(&a["kind"])],
                        )?;
                    }
                    "reorder" => {
                        tx.execute(
                            "UPDATE snapshots SET sort_order=?2 WHERE id=?1",
                            params![id, i + 1],
                        )?;
                    }
                    _ => {
                        let h = read(&tx, "p.id=?1", [id])?.pop().ok_or("快照不存在")?;
                        reports.push(compare(&tx, &h)?);
                    }
                }
            }
            if op == "check" {
                response = Value::Array(reports)
            }
        }
        "refresh" => refresh(&tx, a)?,
        _ => return Err("快照操作无效".into()),
    }
    tx.commit()?;
    Ok(response)
}
