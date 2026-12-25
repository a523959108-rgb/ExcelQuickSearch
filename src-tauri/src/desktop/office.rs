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
    fn eqs_workbook_prompt(
        parent: *mut c_void,
        message: *const u16,
        password: *mut u16,
        size: u32,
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
type Cell = (String, u32, u32, String);
#[derive(Default)]
struct Cells {
    entries: Vec<Cell>,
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
        if r < 1 || c < 1 || data.entries.len() >= 100_000 {
            return false;
        }
        data.entries.push((name, r as u32, c as u32, txt));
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
    let mut rows: Vec<(String, u32, Vec<String>)> = Vec::new();
    for (name, r, c, text) in cells.entries {
        if !rows
            .last()
            .is_some_and(|(s, row, _)| *row == r && s == &name)
        {
            rows.push((name, r, vec![]));
        }
        rows.last_mut()
            .unwrap()
            .2
            .push(format!("{}  {}", address(c as i32, r as i32), text));
    }
    Ok(json!(rows))
}
pub(super) fn version_cells(app: &AppHandle, file: &str) -> Res<Vec<Cell>> {
    let path = Path::new(file);
    if !path.is_absolute() || !local(path) || file.contains('\0') {
        return Err("临时对比仅支持本机的 XLSX 工作簿".into());
    }
    let window = app.get_webview_window("main").ok_or("请先打开主窗口")?;
    let hwnd = window.hwnd().map_err(err)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let message = wide(&format!(
        "请输入此 Excel 文件的打开密码，用户名无需更改。请勿输入 Windows 登录密码。\n{name}"
    ));
    let mut buffer = Zeroizing::new([0u16; 256]);
    match unsafe {
        eqs_workbook_prompt(
            hwnd.0 as *mut c_void,
            message.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } {
        0 => {}
        1 => return Err("已取消解锁".into()),
        _ => return Err("无法显示工作簿密码输入框".into()),
    }
    let n = buffer.iter().position(|v| *v == 0).ok_or("密码无效")?;
    if n == 0 || inactive() {
        return Err("请在本机输入本次打开密码".into());
    }
    let pass = Zeroizing::new(String::from_utf16(&buffer[..n]).map_err(|_| "密码含无效字符")?);
    drop(buffer);
    let suite = app
        .state::<Library>()
        .settings
        .lock()
        .unwrap()
        .suite
        .clone();
    let (status, cells) = call(1, &suite, file, "", "", 1, &pass, "")?;
    if status != 0 || inactive() {
        return Err("无法临时读取，请检查工作簿密码、Excel / WPS 和文件规模。每份文件最多 10 万个可见工作表单元格、16 MB 文本。".into());
    }
    Ok(cells.entries)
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
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("duckdb"))
    {
        return Err(
            "这是拆分库的只读快照，记录序号不对应 Excel 行号。请用「只读查拆分库」核对。".into(),
        );
    }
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
