//! Per-database workspace configuration. Rule changes publish with their replacement version.
use super::*;
#[cfg(test)]
mod retry_tests;

pub(super) fn prefs(c: &Connection) -> Fallible<Value> {
    let (db, rev) = revision(c, &Value::Null)?;
    let body = c
        .query_row(
            "SELECT body_json FROM preferences WHERE category='settings' AND name='desk'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(|| "{}".to_owned());
    let mode: String = c.query_row("SELECT last_batch_mode FROM app_meta", [], |r| r.get(0))?;
    let mut v: Value = serde_json::from_str(&body)?;
    if !v.is_object() {
        return Err("偏好设置格式不正确".into());
    }
    v["dbId"] = db.into();
    v["revision"] = rev.into();
    v["mode"] = mode.into();
    Ok(v)
}

fn save(c: &Connection, name: &str, body: &Value) -> Fallible<()> {
    c.execute("INSERT INTO preferences(category,name,body_json,updated_ms) VALUES('settings',?1,?2,?3)
        ON CONFLICT(category,name) DO UPDATE SET body_json=excluded.body_json,updated_ms=excluded.updated_ms",params![name,body.to_string(),now()])?;
    Ok(())
}
pub fn exclude(db: &Path, path: &Path) -> Res<()> {
    let c = open(db).map_err(err)?;
    let mut files = excluded(&c).map_err(err)?;
    let normalized = canonical_path(path)
        .or_else(|_| -> Fallible<String> {
            let mut full =
                std::path::PathBuf::from(canonical_path(path.parent().ok_or("缺少目录")?)?);
            full.push(path.file_name().ok_or("缺少文件名")?);
            Ok(full.to_str().ok_or("文件名无效")?.to_owned())
        })
        .map_err(err)?;
    files.insert(key(&normalized));
    save(&c, "excluded", &json!(files)).map_err(err)
}
pub(super) fn excluded(c: &Connection) -> Fallible<HashSet<String>> {
    let data = c
        .query_row(
            "SELECT body_json FROM preferences WHERE category='settings' AND name='excluded'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    Ok(serde_json::from_str(data.as_deref().unwrap_or("[]"))?)
}
fn validate_conditions(value: &Value) -> Res<()> {
    // Null restores suggestions from aliases. An empty list explicitly hides them.
    if value.is_null() {
        return Ok(());
    }
    let mut names = HashSet::new();
    for (i, item) in value
        .as_array()
        .ok_or("快捷条件须为列表")?
        .iter()
        .enumerate()
    {
        let row = i + 1;
        let name = text(&item["name"]).trim();
        let query = text(&item["query"]).trim();
        if name.is_empty() || query.is_empty() || item.as_object().map(|v| v.len()) != Some(2) {
            return Err(format!("第 {row} 行请填写名称和搜索内容"));
        }
        if !names.insert(query::fold(name)) {
            return Err(format!("第 {row} 行名称重复，请换一个名称"));
        }
        // A column prefix is intentionally unfinished. Check it with a sample
        // value using the same parser as the search box, without running a query.
        let prefix = query.strip_suffix(['=', '＝']).unwrap_or(query);
        let result = if prefix.ends_with([':', '：']) {
            Query::parse(&format!("{query}x"))
        } else {
            Query::parse(query)
        };
        result.map_err(|e| format!("第 {row} 行搜索内容有误，{e}"))?;
    }
    Ok(())
}
fn update(c: &mut Connection, args: &Value) -> Fallible<Value> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut pref = prefs(&tx)?;
    let map = args.as_object().ok_or("偏好设置须为对象")?;
    let mut changed = false;
    for (k, val) in map {
        match k.as_str() {
            "dbId" | "revision" | "queryId" => continue,
            "password" | "secret" | "readSessionIds" | "sessionId" | "memoryOnly" => {
                return Err("不能保存口令或受保护的临时会话".into())
            }
            "mode" => {
                if !matches!(text(val), "lookup" | "reconcile") {
                    return Err("无效批量模式".into());
                }
                tx.execute("UPDATE app_meta SET last_batch_mode=?1", [text(val)])?;
            }
            "quickConditions" => validate_conditions(val)?,
            "aliases" if !val.is_array() => return Err("别名须为数组".into()),
            "pinyin" | "abbr" if !val.is_object() => return Err("词典须为对象".into()),
            "aliases" | "pinyin" | "abbr" => changed |= pref[k] != *val,
            _ => {}
        }
        pref[k] = val.clone();
    }
    if let Some(h) = pref["history"].as_array_mut() {
        h.truncate(50)
    }
    if let Some(m) = pref.as_object_mut() {
        for key in ["revision", "dbId", "mode"] {
            m.remove(key);
        }
    }
    save(&tx, "desk", &pref)?;
    if changed {
        bump(&tx)?;
    }
    let v = prefs(&tx)?;
    tx.commit()?;
    Ok(v)
}
pub fn load_rules(c: &Connection, path_key: &str) -> Res<Value> {
    let body=c.query_row("SELECT rules_json FROM sheet_rules WHERE path_key=?1 AND sheet_name='' AND block_key='@file'",[path_key],|r|r.get::<_,String>(0)).optional().map_err(err)?;
    if let Some(data) = body {
        let v: Value = serde_json::from_str(&data).map_err(err)?;
        return Ok(v["rules"].clone());
    }
    let mut q = c
        .prepare(
            "SELECT rules_json FROM sheet_rules WHERE path_key=?1 ORDER BY sheet_name,block_key",
        )
        .map_err(err)?;
    let mut rows = q.query([path_key]).map_err(err)?;
    let mut out = vec![];
    while let Some(r) = rows.next().map_err(err)? {
        out.push(serde_json::from_str::<Value>(&r.get::<_, String>(0).map_err(err)?).map_err(err)?);
    }
    Ok(if out.is_empty() {
        json!({})
    } else {
        json!({"blocks":out})
    })
}
pub(super) fn persist_rules(c: &Connection, k: &str, config: &Value) -> Fallible<()> {
    if !config.is_object() {
        return Err("解析规则须为对象".into());
    }
    c.execute("DELETE FROM sheet_rules WHERE path_key=?1", [k])?;
    let insert = |s: &str, b: &str, v: &Value| {
        c.execute("INSERT INTO sheet_rules(path_key,sheet_name,block_key,rules_json,updated_ms) VALUES(?1,?2,?3,?4,?5)",params![k,s,b,v.to_string(),now()])
    };
    insert(
        "",
        "@file",
        &json!({"blockKey":"@file","businessKeyColumns":[],"rules":config}),
    )?;
    for item in list(&config["blocks"]) {
        let mut v = item.clone();
        if v["businessKeyColumns"].is_null() {
            v["businessKeyColumns"] = json!([])
        }
        insert(text(&item["sheet"]), text(&item["blockKey"]), &v)?;
    }
    Ok(())
}
fn rebuild_file(c: &mut Connection, id: i64, path: &str, rules: Option<&Value>) -> Fallible<()> {
    if let Err(e) = ingest(c, id, Path::new(path), true, rules, ticket()) {
        fail(c, id, &e.to_string())?;
        return Err(e);
    }
    Ok(())
}
pub fn save_rules(db: &Path, path_key: &str, args: &Value) -> Res<()> {
    if path_key.starts_with(split_source::PREFIX) {
        return Err(split_source::READ_ONLY.into());
    }
    let mut c = open(db).map_err(err)?;
    let (id, path): (i64, String) = c
        .query_row(
            "SELECT id,file_path FROM files WHERE path_key=?1 AND state!='protected'",
            [path_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(err)?;
    rebuild_file(&mut c, id, &path, Some(args)).map_err(err)
}

pub(super) fn key_indices(headers: &[String], keys: &[String]) -> Fallible<Vec<usize>> {
    keys.iter()
        .map(|k| {
            headers
                .iter()
                .position(|s| s == k)
                .ok_or_else(|| format!("缺少识别列「{k}」，请检查原表列头").into())
        })
        .collect()
}
pub(super) fn business_key(values: &[String], indices: &[usize]) -> Option<String> {
    if indices.is_empty() {
        return None;
    }
    let parts: Vec<_> = indices
        .iter()
        .map(|&i| query::fold(values.get(i).map_or("", |s| s.trim())))
        .collect();
    if parts.iter().any(String::is_empty) {
        None
    } else {
        Some(json!(parts).to_string())
    }
}
fn review(block: &parser::Block, keys: &[String]) -> Fallible<Value> {
    let columns = key_indices(&block.headers, keys)?;
    let mut map = HashMap::<String, usize>::new();
    let mut missing = 0;
    for (_, v) in &block.rows {
        if let Some(k) = business_key(v, &columns) {
            *map.entry(k).or_default() += 1
        } else {
            missing += 1
        }
    }
    let duplicates: usize = map.values().filter(|n| **n > 1).sum();
    Ok(
        json!({"sheet":block.sheet,"block":block.key,"headers":block.headers,"rows":block.rows.len(),"duplicates":duplicates,"incomplete":missing}),
    )
}

fn workspaces(c: &Connection, catalog: bool) -> Fallible<Value> {
    let mut roots = vec![];
    let mut files = vec![];
    let mut flat = vec![];
    let mut wr=c.prepare("SELECT id,root_path,enabled,state,ifnull(last_scan_ms,0),ifnull(error_msg,''),path_key GLOB 'eqs:split:*' FROM workspaces
        WHERE enabled=1 OR last_scan_ms IS NOT NULL OR path_key NOT GLOB 'eqs:split:*' ORDER BY id")?;
    let mut rows = wr.query([])?;
    let mut fq=c.prepare("SELECT f.id,f.file_name,f.file_path,f.path_key,f.state,
        CASE WHEN f.state!='missing' OR f.last_attempt_ms>=f.missing_since_ms THEN ifnull(f.error_msg,'') ELSE '' END,ifnull(v.built_ms,0),
        coalesce(f.active_version_id,0) FROM files f LEFT JOIN file_versions v ON f.active_version_id=v.id WHERE workspace_id=?1 ORDER BY f.file_path")?;
    let mut sq=c.prepare("SELECT s.sheet_name,s.block_key,s.headers_json,s.first_column_num,s.last_column_num,s.last_row_num,s.header_row_num,s.header_depth,s.key_columns_json,s.meta_json,
        CASE WHEN ?2 THEN s.last_row_num ELSE (SELECT COUNT(*) FROM rows WHERE sheet_id=s.id) END FROM sheets s WHERE version_id=?1 ORDER BY s.id")?;
    while let Some(w) = rows.next()? {
        let wid = w.get::<_, i64>(0)?;
        let enabled = w.get::<_, bool>(2)?;
        let last_scan = w.get::<_, i64>(4)?;
        let split = w.get::<_, bool>(6)?;
        let mut fr = fq.query([wid])?;
        let mut wc = 0;
        let mut row_count = 0;
        while let Some(f) = fr.next()? {
            let id = f.get::<_, i64>(0)?;
            let name = f.get::<_, String>(1)?;
            let path = f.get::<_, String>(2)?;
            let state = f.get::<_, String>(4)?;
            let mut blocks = vec![];
            let mut n = 0;
            let mut sr = sq.query(params![f.get::<_, i64>(7)?, split])?;
            while let Some(s) = sr.next()? {
                let sheet = s.get::<_, String>(0)?;
                let block = s.get::<_, String>(1)?;
                let headers: Value = serde_json::from_str(&s.get::<_, String>(2)?)?;
                let keys: Value = serde_json::from_str(&s.get::<_, String>(8)?)?;
                let meta: Value = serde_json::from_str(&s.get::<_, String>(9)?)?;
                let count = s.get::<_, usize>(10)?;
                n += count;
                if catalog && enabled && state != "missing" {
                    flat.push(json!({"fileId":id,"workspaceId":wid,"file":name,"sheet":sheet,"block":block,"headers":headers,"rows":count,"path":path,"keyColumns":keys,"splitSource":split,"lastScanMs":last_scan}));
                }
                blocks.push(json!({"sheet":sheet,"block":block,"headers":headers,"firstCol":s.get::<_,u32>(3)?,"lastCol":s.get::<_,u32>(4)?,"lastRow":s.get::<_,u32>(5)?,"headerRow":s.get::<_,u32>(6)?,"depth":s.get::<_,u32>(7)?,"keyColumns":keys,"warnings":strings(&meta["warnings"]),"rows":count}));
            }
            if state != "missing" {
                wc += 1;
                row_count += n;
            }
            if !catalog {
                let rules = load_rules(c, &f.get::<_, String>(3)?)?;
                files.push(json!({"id":id,"workspaceId":wid,"file":name,"path":path,"state":state,"rows":n,"error":f.get::<_,String>(5)?,"lastGoodMs":f.get::<_,i64>(6)?,"blocks":blocks,"rules":rules,"splitSource":split,"lastScanMs":last_scan}));
            }
        }
        roots.push(json!({"id":wid,"path":w.get::<_,String>(1)?,"enabled":enabled,"state":w.get::<_,String>(3)?,"lastScanMs":last_scan,"error":w.get::<_,String>(5)?,"files":wc,"rows":row_count,"splitSource":split}));
    }
    if catalog {
        return Ok(Value::Array(flat));
    }
    let (db, rev) = revision(c, &Value::Null)?;
    Ok(json!({"roots":roots,"files":files,"revision":rev,"dbId":db}))
}

// Reuse the original import rules. Modified times can differ after copying, and
// identical times/sizes do not establish that the target is the same workbook.
fn same_content(c: &Connection, version: i64, was: &str, path: &Path, task: u64) -> Fallible<bool> {
    let before = signature(path)?;
    let rules = load_rules(c, was)?;
    let parsed = std::panic::catch_unwind(|| parser::parse_with(path, &rules))
        .map_err(|_| "新目录文件无法解析")??;
    let mut sheets=c.prepare("SELECT id, sheet_name,block_key,first_column_num,headers_json FROM sheets WHERE version_id=?1 ORDER BY id")?;
    let mut sheets = sheets.query([version])?;
    let mut rows = c.prepare(
        "SELECT excel_row_num,row_digest FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num",
    )?;
    for block in parsed.into_iter().filter(|b| !b.headers.is_empty()) {
        let Some(sheet) = sheets.next()? else {
            return Ok(false);
        };
        if block.sheet != sheet.get::<_, String>(1)?
            || block.key != sheet.get::<_, String>(2)?
            || block.first_col != sheet.get::<_, u32>(3)?
            || serde_json::to_string(&block.headers)? != sheet.get::<_, String>(4)?
        {
            return Ok(false);
        }
        let mut found = rows.query([sheet.get::<_, i64>(0)?])?;
        for (line, v) in block.rows {
            check(task)?;
            let Some(record) = found.next()? else {
                return Ok(false);
            };
            if line != record.get::<_, u32>(0)?
                || hash(&serde_json::to_string(&v)?) != record.get::<_, String>(1)?
            {
                return Ok(false);
            }
        }
        if found.next()?.is_some() {
            return Ok(false);
        }
    }
    Ok(sheets.next()?.is_none() && signature(path)? == before)
}

fn relocate(c: &mut Connection, args: &Value) -> Fallible<()> {
    let id = number(&args["id"])?;
    let tx = c.transaction()?;
    let (old, split): (String, bool) = tx.query_row(
        "SELECT root_path,path_key GLOB 'eqs:split:*' FROM workspaces WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if split {
        return Err(split_source::READ_ONLY.into());
    }

    let max: i64 = tx.query_row("SELECT max(id) FROM workspaces", [], |r| r.get(0))?;
    register(&tx, Path::new(text(&args["path"])))?;
    let temp: i64 = tx.query_row("SELECT max(id) FROM workspaces", [], |r| r.get(0))?;
    if temp <= max {
        return Err("请选择其他未使用的目录".into());
    }
    let new: String = tx.query_row(
        "SELECT root_path FROM workspaces WHERE id=?1",
        [temp],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM workspaces WHERE id=?1", [temp])?;
    let task = ticket();
    let mut excluded = excluded(&tx)?;
    let old_key = key(&old);
    for name in excluded.clone() {
        if let Ok(suffix) = Path::new(&name).strip_prefix(&old_key) {
            excluded.insert(key(&Path::new(&new).join(suffix).to_string_lossy()));
        }
    }
    let mut present = HashSet::new();
    for e in WalkDir::new(&new)
        .follow_links(false)
        .into_iter()
        .filter_entry(visible)
    {
        check(task)?;
        let e = e?;
        if e.file_type().is_file() {
            let k = key(e.path().to_str().ok_or("文件路径无法表示")?);
            if !excluded.contains(&k) {
                present.insert(k);
            }
        }
    }
    let mut stmt = tx.prepare(
        "SELECT id,file_path,path_key,state,active_version_id FROM files WHERE workspace_id=?1",
    )?;
    let mut files = stmt.query([id])?;
    while let Some(r) = files.next()? {
        let name = r.get::<_, String>(1)?;
        let was = r.get::<_, String>(2)?;
        let path = Path::new(&new).join(Path::new(&name).strip_prefix(&old)?);
        let full = path.to_str().ok_or("无法表示该路径")?;
        let k = key(full);
        let state = r.get::<_, String>(3)?;
        let version = r.get::<_, Option<i64>>(4)?;
        let found = present.contains(&k);
        if !found && state != "missing" {
            return Err(format!(
                "新目录缺少可读文件 {}，已取消重定位，原目录及快照保持不变",
                path.display()
            )
            .into());
        }
        let mut verified = false;
        if let Some(version) = version.filter(|_| found) {
            if !same_content(&tx, version, &was, &path, task)? {
                return Err(format!(
                    "{} 与原索引内容不一致，已取消重定位，请核对目录",
                    path.display()
                )
                .into());
            }
            verified = true;
        }
        tx.execute(
            "UPDATE sheet_rules SET path_key=?1 WHERE path_key=?2",
            params![k, was],
        )?;
        // Never rebind a historical or protected snapshot without verified source data.
        if verified {
            tx.execute(
                "UPDATE snapshots SET path_key=?1,file_path=?2 WHERE path_key=?3",
                params![k, full, was],
            )?;
        }
        tx.execute("UPDATE files SET path_key=?1,file_path=?2,state=CASE WHEN state IN ('protected','missing') THEN state ELSE 'pending' END WHERE id=?3",params![k,full,r.get::<_,i64>(0)?])?;
    }
    drop(files);
    drop(stmt);
    check(task)?;
    save(&tx, "excluded", &json!(excluded))?;
    tx.execute("UPDATE workspaces SET root_path=?1,path_key=?2,enabled=1,state='offline',last_scan_ms=NULL WHERE id=?3",params![new,key(&new),id])?;
    tx.commit()?;
    Ok(())
}
pub(super) fn dispatch(c: &mut Connection, op: &str, a: &Value) -> Fallible<Value> {
    match op {
        "set" => return update(c, a),
        "get" => return prefs(c),
        "catalog" | "workspaces" => return workspaces(c, op == "catalog"),
        "toggle" => {
            let tx = c.transaction()?;
            tx.execute(
                "UPDATE workspaces SET enabled=?1 WHERE id=?2",
                params![yes(&a["enabled"]), number(&a["id"])?],
            )?;
            bump(&tx)?;
            tx.commit()?;
        }
        "relocate" => relocate(c, a)?,
        _ => {
            let id = number(&a["fileId"])?;
            let (path,k):(String,String)=c.query_row("SELECT f.file_path,f.path_key FROM files f JOIN workspaces w ON f.workspace_id=w.id WHERE w.enabled=1 AND f.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if k.starts_with(split_source::PREFIX) {
                return Err(split_source::READ_ONLY.into());
            }
            match op {
                "retry" => rebuild_file(c, id, &path, None)?,
                "rules" => rebuild_file(c, id, &path, Some(&a["rules"]))?,
                "preview" => return Ok(parser::preview(Path::new(&path), a)?),
                "review" => {
                    return Ok(Value::Array(
                        parser::parse_with(Path::new(&path), &a["rules"])?
                            .iter()
                            .map(|b| review(b, &b.key_columns))
                            .collect::<Fallible<Vec<_>>>()?,
                    ))
                }
                "keys" => {
                    let keys = strings(&a["keyColumns"]);
                    let mut rules = load_rules(c, &k)?;
                    let mut blocks = parser::parse_with(Path::new(&path), &rules)?;
                    let matches =
                        |s: &str, b: &str| s == text(&a["sheet"]) && b == text(&a["block"]);
                    let b = blocks
                        .iter_mut()
                        .find(|b| matches(&b.sheet, &b.key))
                        .ok_or("表块已变化，请重新选择")?;
                    let report = review(b, &keys)?;
                    if !yes(&a["preview"]) {
                        if rules["blocks"].is_null() {
                            rules["blocks"] = json!([]);
                        }
                        let items = rules["blocks"].as_array_mut().ok_or("解析规则无效")?;
                        if let Some(item) = items
                            .iter_mut()
                            .find(|v| matches(text(&v["sheet"]), text(&v["blockKey"])))
                        {
                            item["businessKeyColumns"] = json!(keys)
                        } else {
                            items.push(
                                json!({"sheet":b.sheet,"blockKey":b.key,"businessKeyColumns":keys}),
                            )
                        }
                        drop(blocks);
                        rebuild_file(c, id, &path, Some(&rules))?;
                    }
                    return Ok(report);
                }
                _ => return Err("工作区操作无效".into()),
            }
        }
    }
    Ok(json!(summary(c)?))
}
