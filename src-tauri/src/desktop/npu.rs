//! Optional inference is isolated from both the database and the UI thread.
//! The child receives a bounded array of numeric header features, never names.
#[path = "../../../npu/model.rs"]
mod model;

use model::{Features, Header, W};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{LazyLock, Mutex},
    thread,
    time::{Duration, Instant},
};

static WEIGHTS: LazyLock<[f32; W]> = LazyLock::new(|| {
    include_str!("../../../npu/weights.inc")
        .split(',')
        .filter(|x| !x.trim().is_empty())
        .map(|x| x.trim().parse::<f32>().expect("numeric model parameter"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("invalid model dimensions")
});
static NPU: Mutex<()> = Mutex::new(());
const NO_WORKER: &str = "未找到完整的 NPU 组件，已使用 CPU。";
const FAILED: &str = "NPU 试算失败，请检查 Intel NPU 驱动和 VC++ x64 运行库。已使用 CPU。";
const BAD_RESULT: &str = "NPU 返回的分数未通过核对，已使用 CPU。";
const MAX_PAIRS: usize = 8192;

fn checked_scores(output: &[u8], cpu: &[f32]) -> Result<(Vec<f32>, f32), &'static str> {
    if !output.starts_with(b"NPU1") || output.len() != 4 + cpu.len() * 4 {
        return Err(BAD_RESULT);
    }
    let mut maximum = 0.0_f32;
    let mut scores = Vec::with_capacity(cpu.len());
    for (&bytes, reference) in output[4..].as_chunks::<4>().0.iter().zip(cpu) {
        let score = f32::from_le_bytes(bytes);
        let delta = (score - reference).abs();
        if !(0.0..=1.0).contains(&score) || !delta.is_finite() || delta > 0.02 {
            return Err(BAD_RESULT);
        }
        maximum = maximum.max(delta);
        scores.push(score);
    }
    Ok((scores, maximum))
}

fn run_worker(dir: &Path, rows: &[Features]) -> Result<Vec<u8>, &'static str> {
    for file in [
        "eqs-npu.exe",
        "openvino_c.dll",
        "openvino.dll",
        "openvino_ir_frontend.dll",
        "openvino_intel_npu_plugin.dll",
        "tbb12.dll",
    ] {
        if !dir.join(file).is_file() {
            return Err(NO_WORKER);
        }
    }
    #[cfg(windows)]
    if let Some(win) = std::env::var_os("SystemRoot") {
        let sys = Path::new(&win).join("System32");
        for dll in ["MSVCP140.dll", "VCRUNTIME140.dll", "VCRUNTIME140_1.dll"] {
            if !sys.join(dll).is_file() && !dir.join(dll).is_file() {
                return Err("未找到 VC++ x64 运行库，已使用 CPU。");
            }
        }
    }
    let _only_one = NPU.try_lock().map_err(|_| "NPU 正忙，已使用 CPU。")?;
    let mut cmd = Command::new(dir.join("eqs-npu.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .current_dir(dir)
        .arg("--infer")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    let mut input = Vec::with_capacity(4 + rows.len() * model::D * 4);
    input.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for value in rows.iter().flatten() {
        input.extend_from_slice(&value.to_le_bytes());
    }
    let limit = (5 + rows.len() * 4) as u64;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // Keep the timeout effective even when the driver blocks before reading.
    let exchange = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        stdin.write_all(&input)?;
        drop(stdin);
        let mut out = vec![];
        stdout.take(limit).read_to_end(&mut out)?;
        Ok(out)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("NPU 未及时响应，已使用 CPU。");
            }
        }
    };
    match status.code() {
        Some(0) => exchange.join().ok().and_then(Result::ok).ok_or(FAILED),
        Some(10) => Err("未检测到可用的 Intel NPU，请检查设备和驱动。已使用 CPU。"),
        Some(11) => Err("当前 NPU 无法编译表头模型，已使用 CPU。"),
        Some(13) => Err("未能确认实际推理设备为 NPU，已使用 CPU。"),
        _ => Err(FAILED),
    }
}

pub(crate) fn suggest(column: &str, names: &[String], npu: bool) -> Result<Value, String> {
    let start = Instant::now();
    if column.trim().is_empty() || names.is_empty() {
        return Err("请先选择主表列和目标表".into());
    }
    if names.len() > MAX_PAIRS || column.len() > 2048 || names.iter().any(|s| s.len() > 2048) {
        return Err(
            "一次最多推荐 8192 个表头，每个名称不超过 2048 字节。请缩小范围或手动指定。".into(),
        );
    }
    let mut seen = HashSet::new();
    let names: Vec<_> = names
        .iter()
        .filter(|s| !s.trim().is_empty() && seen.insert(s.as_str()))
        .collect();
    let main = Header::new(column);
    let rows: Vec<_> = names
        .iter()
        .map(|s| main.features(&Header::new(s)))
        .collect();
    let mut scores: Vec<_> = rows.iter().map(|f| model::forward(f, &WEIGHTS).1).collect();
    let mut reason = "";
    let mut max_error = None;
    if npu && !rows.is_empty() {
        let test = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("npu")))
            .ok_or(NO_WORKER)
            .and_then(|dir| run_worker(&dir, &rows))
            .and_then(|output| checked_scores(&output, &scores));
        match test {
            Ok((checked, delta)) => {
                scores = checked;
                max_error = Some(delta);
            }
            Err(msg) => reason = msg,
        }
    }
    // Never promote a pure name to a code field (or the reverse).
    let mut order: Vec<_> = (0..names.len())
        .filter(|&i| scores[i] >= 0.55 && rows[i][5] == 0.)
        .collect();
    order.sort_by(|&i, &j| {
        rows[j][0]
            .total_cmp(&rows[i][0])
            .then_with(|| rows[j][1].total_cmp(&rows[i][1]))
            .then_with(|| scores[j].total_cmp(&scores[i]))
    });
    let items: Vec<_> = order
        .iter()
        .take(5)
        .map(|&i| json!({"name": names[i], "score": scores[i], "why": model::why(&rows[i])}))
        .collect();
    Ok(json!({
        "device": if max_error.is_some() {"NPU"} else {"CPU"},
        "reason":reason, "maxError":max_error, "elapsedMs":start.elapsed().as_millis(), "items":items
    }))
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn field_advice(
    app: tauri::AppHandle,
    column: String,
    names: Vec<String>,
    npu: bool,
) -> Result<Value, String> {
    super::worker(move || {
        super::with_db(&app, false, |_| Ok(()))?;
        suggest(&column, &names, npu)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranked(column: &str, names: &[&str]) -> Vec<String> {
        let options: Vec<_> = names.iter().map(|s| s.to_string()).collect();
        let result = suggest(column, &options, false).unwrap();
        assert_eq!(result["device"], "CPU");
        assert!(result["maxError"].is_null());
        result["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn opportunity_aliases_exclude_unrelated_and_wrong_type() {
        let list = ranked(
            "机会点编码",
            &[
                "机会点名称",
                "客户编码",
                "机会点编/名称",
                "机会点负责人",
                "旧机会点编码",
                "机会点编/名称",
            ],
        );
        assert_eq!(list, ["机会点编/名称"]);
        assert_eq!(
            ranked("机会点编码", &["商机ID", "机会点编码", "商机名称"]),
            ["机会点编码", "商机ID"]
        );
        assert_eq!(
            ranked("客户编码", &["ＣＬＩＥＮＴ＿ＩＤ", "企业名称", "员工代码"]),
            ["ＣＬＩＥＮＴ＿ＩＤ"]
        );
        assert_eq!(ranked("分区", &["地区负责人", "区域", "金额"]), ["区域"]);
        assert!(ranked("合同金额", &["项目名称", "合同日期", "客户"]).is_empty());
    }

    #[test]
    fn crm_opportunity_advice_is_bidirectional_and_role_safe() {
        for (left, right) in [
            ("CRM 机会点编码", "机会点编码"),
            ("机会点编码", "CRM 机会点编码"),
            ("ＣＲＭ / 机会点 / 编码", "商机 ID"),
            ("机会点编码（CRM）", "Opportunity Code"),
        ] {
            assert_eq!(
                ranked(
                    left,
                    &[
                        "旧机会点编码",
                        "CRM 机会点名称",
                        "CRM 客户编码",
                        "关联机会点编码",
                        "CRM 机会点负责人",
                        "机会点名称/项目编码",
                        "CRM 机会点编码 / 机会点名称",
                        right,
                        left
                    ]
                ),
                [left, right, "CRM 机会点编码 / 机会点名称"]
            );
        }
        assert_eq!(
            ranked("CRM 机会点名称", &["机会点编码", "机会点名称"]),
            ["机会点名称"]
        );
    }

    #[test]
    fn numerical_verification_rejects_malformed_or_unverified_output() {
        let packet = |x: f32| [b"NPU1".as_slice(), &x.to_le_bytes()].concat();
        assert!(checked_scores(&packet(0.51), &[0.5]).is_ok());
        for output in [
            packet(0.6),
            packet(f32::NAN),
            packet(-1.),
            vec![],
            b"CPU1xxxx".to_vec(),
        ] {
            assert_eq!(checked_scores(&output, &[0.5]), Err(BAD_RESULT));
        }
        assert_eq!(checked_scores(&packet(0.51), &[0.5, 0.5]), Err(BAD_RESULT));
    }

    #[test]
    fn unavailable_worker_and_bounds() {
        assert_eq!(run_worker(Path::new("absent-worker"), &[]), Err(NO_WORKER));
        assert!(suggest("列", &vec!["A".to_owned(); MAX_PAIRS + 1], true).is_err());
        assert!(suggest("", &[], true).is_err());
    }
}
