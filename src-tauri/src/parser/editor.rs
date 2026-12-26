use super::*;
use crate::{database, engine};
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn preview(path: &Path, args: &Value) -> Result<Value, String> {
    let cfg: Rules =
        serde_json::from_value(args.get("rules").unwrap_or(args).clone()).map_err(err)?;
    let sheet = args["sheet"].as_str().unwrap_or_default();
    let mut out = json!({});
    let names = source::visit(path, &cfg, Some(sheet), |g| {
        let offset =
            |v: &Value, max: u32| v.as_u64().unwrap_or(1).clamp(1, max.max(1) as u64) as u32;
        let top = offset(&args["top"], g.bottom());
        let left = offset(&args["left"], g.right());
        let cells: Vec<_> = (top..=g.bottom().min(top + 19))
            .map(|r| {
                let row = r.checked_sub(g.top).and_then(|i| g.data.get(i as usize));
                (left..=g.right().min(left + 49))
                    .map(|c| {
                        c.checked_sub(g.left)
                            .and_then(|i| row?.get(i as usize))
                            .map_or("", String::as_str)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        out = json!({"sheet":g.name,"hidden":g.hidden,"warnings":g.warnings,"top":top,"left":left,"cells":cells,
            "bottom":g.bottom(),"right":g.right(),"firstRow":g.top,"firstCol":g.left,
            "hiddenRows":g.layout.hidden_rows.iter().filter(|&&x|x>=top&&x<top+20).collect::<Vec<_>>(),
            "hiddenCols":g.layout.hidden_cols.iter().filter(|&&x|x>=left&&x<left+50).collect::<Vec<_>>()});
        let blocks = g.blocks(&cfg, true)?;
        out["blocks"]=Value::Array(blocks.into_iter().map(|b|{
            let last_col=b.first_col+b.headers.len() as u32-1;
            json!({"sheet":b.sheet,"blockKey":b.key,"headerRow":b.header_row,"firstCol":b.first_col,
                "lastCol":last_col,"lastRow":b.last_row,"depth":b.depth,"headers":b.headers,
                "businessKeyColumns":b.key_columns,"rows":b.rows.len(),"meta":b.meta})
        }).collect());
        Ok(())
    })?;
    if names.is_empty() {
        return Err("工作簿内没有可用工作表".into());
    }
    out["sheets"] = Value::Array(names);
    Ok(out)
}

pub fn command(db: &Path, op: &str, args: Value) -> Result<Value, String> {
    if op.starts_with("export_") {
        return crate::output::command(db, op, args);
    }
    let c = database::connect(db)?;
    // A returned file can need a new header before its old history becomes searchable again.
    const EDITABLE: &str = "FROM files f JOIN workspaces w ON f.workspace_id=w.id
        WHERE w.enabled=1 AND w.path_key NOT GLOB 'eqs:split:*' AND f.state!='protected'
        AND (f.state!='missing' OR (f.error_msg IS NOT NULL AND f.last_attempt_ms>=f.missing_since_ms))";
    if op == "files" {
        let mut s = c
            .prepare(&format!("SELECT file_path {EDITABLE} ORDER BY file_path"))
            .map_err(err)?;
        let paths = s
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        return Ok(json!(paths));
    }
    let path = args["path"].as_str().ok_or("请先选择来源文件")?;
    let (id, key): (i64, String) = c
        .query_row(
            &format!("SELECT f.id,f.path_key {EDITABLE} AND f.file_path=?1"),
            [path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "来源文件不可用，请先同步工作区")?;
    let rules = engine::load_rules(&c, &key)?;
    drop(c);
    match op {
        "load" => Ok(json!({"fileId":id,"rules":rules})),
        "preview" => preview(Path::new(path), &args),
        "save" => {
            if args["before"] != rules {
                return Err("解析规则已变更，请重新打开编辑器".into());
            }
            engine::save_rules(db, &key, &args["rules"])?;
            Ok(Value::Null)
        }
        _ => Err("未知编辑操作".into()),
    }
}
