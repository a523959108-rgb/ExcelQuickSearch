use super::*;
use std::ffi::c_void;
use zeroize::Zeroizing;
type Callback = extern "C" fn(*mut c_void, *const u16, i32, i32, *const u16) -> bool;
extern "C" {
    fn eqs_office(
        mode: i32,
        suite: i32,
        file: *const u16,
        sheet: *const u16,
        cell: *const u16,
        row: i32,
        password: *const u16,
        output: *const u16,
        push: Callback,
        ctx: *mut c_void,
    ) -> i32;
    fn eqs_local(path: *const u16) -> bool;
    fn eqs_inactive() -> bool;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn inactive() -> bool {
    unsafe { eqs_inactive() }
}
pub fn local(path: &Path) -> bool {
    unsafe { eqs_local(wide(&path.to_string_lossy()).as_ptr()) }
}
fn address(mut col: i32, row: i32) -> String {
    let mut s = String::new();
    while col > 0 {
        col -= 1;
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        col /= 26;
    }
    format!("{s}{row}")
}
unsafe fn read(p: *const u16) -> String {
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}
#[derive(Default)]
struct Cells {
    rows: Vec<(String, i32, Vec<String>)>,
    bytes: usize,
}
extern "C" fn push(ctx: *mut c_void, sheet: *const u16, r: i32, c: i32, text: *const u16) -> bool {
    // The C++ callback is synchronous and receives live, NUL-terminated wide strings.
    unsafe {
        let data = &mut *ctx.cast::<Cells>();
        let (name, txt) = (read(sheet), read(text));
        data.bytes += name.len() + txt.len();
        if data.bytes > 16_000_000 {
            return false;
        }
        if !data
            .rows
            .last()
            .is_some_and(|(s, row, _)| *row == r && s == &name)
        {
            data.rows.push((name, r, vec![]));
        }
        data.rows
            .last_mut()
            .unwrap()
            .2
            .push(format!("{}  {}", address(c, r), txt));
    }
    true
}
fn call(
    mode: i32,
    suite: &str,
    file: &str,
    sheet: &str,
    cell: &str,
    row: i32,
    pass: &str,
    output: &str,
) -> Res<(i32, Cells)> {
    if [file, sheet, cell, pass, output]
        .iter()
        .any(|s| s.contains('\0'))
    {
        return Err("路径、名称或口令含无效字符".into());
    }
    let suite = match suite {
        "excel" => 1,
        "wps" => 2,
        _ => 0,
    };
    let pw = Zeroizing::new(wide(pass));
    let mut cells = Cells::default();
    let status = unsafe {
        eqs_office(
            mode,
            suite,
            wide(file).as_ptr(),
            wide(sheet).as_ptr(),
            wide(cell).as_ptr(),
            row,
            pw.as_ptr(),
            wide(output).as_ptr(),
            push,
            (&mut cells as *mut Cells).cast(),
        )
    };
    Ok((status, cells))
}
pub fn private(app: &AppHandle, db: &Path, id: i64, password: &str) -> Res<Value> {
    let c = database::connect(db)?;
    let file: String = c
        .query_row(
            "SELECT file_path FROM files WHERE id=?1 AND state='protected'",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| "请先刷新来源状态")?;
    if !file.to_lowercase().ends_with(".xlsx") || !Path::new(&file).is_file() {
        return Err("临时会话支持可访问的加密 XLSX 文件".into());
    }
    if password.is_empty() {
        return Err("请输入本次打开密码".into());
    }
    let suite = app
        .state::<Library>()
        .settings
        .lock()
        .unwrap()
        .suite
        .clone();
    let (status, cells) = call(1, &suite, &file, "", "", 1, password, "")?;
    if status != 0 || inactive() {
        return Err("无法临时读取。请检查密码、Excel / WPS 可用性及文件规模，或手动打开".into());
    }
    Ok(json!(cells.rows))
}
pub fn convert(app: &AppHandle) -> Res<Value> {
    let Some(f) = app
        .dialog()
        .file()
        .add_filter("WPS 表格", &["et"])
        .blocking_pick_file()
    else {
        return Ok(Value::Null);
    };
    let src = select_path(f.into_path().map_err(err)?, "et")?;
    if !src.is_file() {
        return Err("未找到原文件".into());
    }
    let Some(dest) = save_as(app, "转换副本.xlsx", "xlsx", None)? else {
        return Ok(Value::Null);
    };
    let dir = tempfile::Builder::new()
        .prefix(".eqs-")
        .tempdir_in(dest.parent().ok_or("无效目录")?)
        .map_err(err)?;
    let tmp = dir.path().join("convert.xlsx");
    let (rc, _) = call(
        2,
        "wps",
        &src.to_string_lossy(),
        "",
        "",
        1,
        "",
        &tmp.to_string_lossy(),
    )?;
    if rc != 0 || !tmp.is_file() {
        return Err("WPS 无法安全转换，请手工另存为 .xlsx".into());
    }
    // The temporary directory is on the same volume. No replacement of an existing file.
    std::fs::hard_link(&tmp, &dest).map_err(err)?;
    Ok(json!({"path":dest,"source":src}))
}
pub fn locate(
    app: &AppHandle,
    db: &Path,
    id: i64,
    snapshot: bool,
    suite: Option<String>,
) -> Res<String> {
    let c = database::connect(db)?;
    let cond = if snapshot {
        "JOIN snapshots s ON s.path_key=a.path_key AND s.sheet_name=a.sheet_name AND s.block_key=a.block_key
         AND s.excel_row_num=a.excel_row_num AND s.first_column_num=a.first_column_num AND s.row_digest=a.row_digest
         AND s.schema_hash=a.schema_hash WHERE s.id=?1"
    } else {
        "WHERE a.row_id=?1"
    };
    let sql = format!(
        "SELECT a.file_path,a.sheet_name,a.first_column_num,a.excel_row_num,
        v.mtime_ns,v.size_bytes,json_extract(a.cell_meta_json,'$.physicalRow')
        FROM active_rows a JOIN file_versions v ON v.id=a.version_id {cond} AND a.file_state='ok'"
    );
    let (file, sheet, col, row, mtime, bytes, first): (
        String,
        String,
        i32,
        i32,
        i64,
        u64,
        Option<i64>,
    ) = c
        .query_row(&sql, [id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .map_err(|_| "原记录已变更、离线或位置不符，请先刷新并核对快照")?;
    let path = Path::new(&file);
    let mt = path.metadata().map_err(|_| "找不到原表，请检查文件位置")?;
    if !path.is_absolute()
        || !mt.is_file()
        || bytes != mt.len()
        || mtime
            != mt
                .modified()
                .map_err(err)?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(err)?
                .as_nanos() as i64
    {
        return Err("来源已变动，请同步后重试".into());
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if !matches!(
        ext.as_str(),
        "xlsx" | "xls" | "xlsb" | "xlsm" | "csv" | "ods"
    ) {
        return Err("此来源不能直接打开".into());
    }
    let suite = suite.unwrap_or_else(|| {
        app.state::<Library>()
            .settings
            .lock()
            .unwrap()
            .suite
            .clone()
    });
    if suite == "folder" {
        app.opener().reveal_item_in_dir(path).map_err(err)?;
        return Ok("已显示原文件".into());
    }
    let cell = address(col, row);
    if ext == "csv" {
        app.opener().open_path(file, None::<&str>).map_err(err)?;
        return Ok(format!(
            "请查找第 {row} 条记录，物理起始行 {}",
            first.unwrap_or(row as i64)
        ));
    }
    let plain = ext == "xlsx";
    if suite != "system" || !plain {
        let (rc, _) = call(0, &suite, &file, &sheet, &cell, row, "", "")?;
        if rc == 0 {
            return Ok(format!("已定位到 {sheet} · {cell}"));
        }
        if rc == 4 {
            return Err("原表有尚未保存的修改，请先保存并同步后再定位".into());
        }
        if !plain || rc == 2 {
            return Err(format!("无法安全自动定位，请手动查看 {sheet} · {cell}"));
        }
    }
    app.opener().open_path(file, None::<&str>).map_err(err)?;
    Ok(format!("已请求打开文件，请定位到 {sheet} · {cell}"))
}
