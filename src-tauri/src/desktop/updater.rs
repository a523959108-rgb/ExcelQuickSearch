//! Only accept signed Windows Beta metadata. The webview can request a version,
//! never a URL, a file to execute, command-line arguments or a signing key.
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    time::Duration,
};

const FEEDS: [&str; 2] = [
    "https://raw.githubusercontent.com/a523959108-rgb/ExcelQuickSearch/beta/updates/windows-x64.json",
    "https://api.github.com/repos/a523959108-rgb/ExcelQuickSearch/contents/updates/windows-x64.json?ref=beta",
];
const DOWNLOAD: &str = "https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download";
const KEY: &str = include_str!("../../windows/beta-update.pub");
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const INVALID: &str = "更新清单无效或签名不符，已停止更新。";
const NETWORK: &str = "无法读取 GitHub 上的版本信息。";
const DAMAGED: &str = "下载不完整或 SHA-256 校验失败，已丢弃下载。";
const DISK: &str = "无法保存更新包，请检查磁盘空间和目录权限。";
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    channel: String,
    version: String,
    notes: String,
    setup: Package,
    portable: Package,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    size: u64,
    sha256: String,
}

fn hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    if value.len() != N * 2 || !value.is_ascii() {
        return Err(INVALID.into());
    }
    let mut out = [0; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(out)
}
fn beta(text: &str) -> Result<Version> {
    let v = Version::parse(text).map_err(|_| INVALID)?;
    if !v.build.is_empty()
        || !v
            .pre
            .as_str()
            .strip_prefix("beta.")
            .is_some_and(|s| s.parse::<u32>().is_ok())
    {
        return Err(INVALID.into());
    }
    Ok(v)
}
fn verify(bytes: &[u8]) -> Result<Manifest> {
    if bytes.len() > 32 * 1024 {
        return Err(INVALID.into());
    }
    let signed: Signed = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let key =
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, hex::<32>(KEY.trim())?);
    key.verify(signed.payload.as_bytes(), &hex::<64>(&signed.signature)?)
        .map_err(|_| INVALID)?;
    let m: Manifest = serde_json::from_str(&signed.payload).map_err(|_| INVALID)?;
    if m.channel != "beta-windows-x64" || m.notes.len() > 4096 {
        return Err(INVALID.into());
    }
    beta(&m.version)?;
    for p in [&m.setup, &m.portable] {
        if !(1..=512 * 1024 * 1024).contains(&p.size) {
            return Err(INVALID.into());
        }
        hex::<32>(&p.sha256)?;
    }
    Ok(m)
}
impl Manifest {
    fn package(&self, portable: bool) -> (&Package, String) {
        let (pkg, suffix) = if portable {
            (&self.portable, "portable.zip")
        } else {
            (&self.setup, "setup.exe")
        };
        (
            pkg,
            format!("ExcelQuickSearch-{}-x64-{suffix}", self.version),
        )
    }
    fn available(&self, current: &str, requested: Option<&str>) -> Result<bool> {
        let newer = beta(&self.version)? > beta(current)?;
        if requested.is_some_and(|v| !newer || v != self.version) {
            return Err("版本已变化或没有更高版本，请重新检查更新。".into());
        }
        Ok(newer)
    }
}
fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .user_agent("ExcelQuickSearch-Beta-Updater")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or_default();
            if attempt.previous().len() >= 6
                || attempt.url().scheme() != "https"
                || !(host == "github.com"
                    || host == "api.github.com"
                    || host.ends_with(".githubusercontent.com"))
            {
                return attempt.stop();
            }
            attempt.follow()
        }))
        .build()
        .map_err(|_| NETWORK.into())
}
fn fetch(c: &Client) -> Result<Manifest> {
    for url in FEEDS {
        let Ok(res) = c
            .get(url)
            .header("Accept", "application/vnd.github.raw+json")
            .header("Cache-Control", "no-cache")
            .timeout(Duration::from_secs(12))
            .send()
        else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let mut bytes = Vec::new();
        if res.take(32769).read_to_end(&mut bytes).is_ok() {
            return verify(&bytes);
        }
    }
    Err(NETWORK.into())
}
// Stream into a private temporary file. Never run from a partial download.
fn receive(
    p: &Package,
    mut src: impl Read,
    mut out: impl Write,
    mut report: impl FnMut(u64),
) -> Result<()> {
    let mut buf = vec![0; 128 * 1024];
    let mut hash = Sha256::new();
    let mut count = 0;
    let mut last = 0;
    loop {
        let n = src.read(&mut buf).map_err(|_| DAMAGED)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > p.size {
            return Err(DAMAGED.into());
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|_| DISK)?;
        if count - last >= 512 * 1024 || count == p.size {
            report(count);
            last = count;
        }
    }
    if count != p.size || hash.finalize()[..] != hex::<32>(&p.sha256)? {
        return Err(DAMAGED.into());
    }
    out.flush().map_err(|_| DISK.into())
}
fn download(
    c: &Client,
    m: &Manifest,
    portable: bool,
    out: impl Write,
    report: impl FnMut(u64),
) -> Result<()> {
    let (pkg, name) = m.package(portable);
    let response = c
        .get(format!("{DOWNLOAD}/v{}/{name}", m.version))
        .timeout(Duration::from_secs(600))
        .send()
        .map_err(|_| "与 GitHub 连接中断，请重试。")?;
    if !response.status().is_success() || response.content_length().is_some_and(|n| n != pkg.size) {
        return Err("无法下载对应的 GitHub 发布包，请稍后重试。".into());
    }
    receive(pkg, response, out, report)
}

#[cfg(windows)]
use tauri::{AppHandle, Emitter, Manager};
#[cfg(windows)]
fn installed() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
    else {
        return false;
    };
    if exe.with_file_name("portable.flag").exists() {
        return false;
    }
    let Ok(reg) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ExcelQuickSearch Beta")
    else {
        return false;
    };
    let Ok(folder): std::io::Result<String> = reg.get_value("InstallLocation") else {
        return false;
    };
    std::path::Path::new(folder.trim_matches('"'))
        .join("ExcelQuickSearchBeta.exe")
        .canonicalize()
        .is_ok_and(|path| path == exe)
}
#[cfg(windows)]
#[tauri::command]
pub(super) async fn beta_update(
    app: AppHandle,
    action: String,
    version: String,
) -> Result<serde_json::Value> {
    tauri::async_runtime::spawn_blocking(move || update(app, action, version))
        .await
        .map_err(|_| "更新任务未完成，请重试。".to_string())?
}
#[cfg(windows)]
fn update(app: AppHandle, action: String, version: String) -> Result<serde_json::Value> {
    use serde_json::json;
    use tauri_plugin_opener::OpenerExt;
    static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());

    let _only = BUSY
        .try_lock()
        .map_err(|_| "正在检查或下载更新，请稍候。")?;
    let apply = match action.as_str() {
        "check" => false,
        "apply" => true,
        _ => return Err(INVALID.into()),
    };
    let portable = !installed();
    if !portable {
        if let Ok(cache) = app.path().app_cache_dir() {
            let previous = cache
                .join("beta-updates")
                .join(format!("ExcelQuickSearch-{CURRENT}-x64-setup.exe"));
            let _ = std::fs::remove_file(previous);
        }
    }
    let c = client()?;
    let m = fetch(&c)?;
    let available = m.available(CURRENT, apply.then_some(version.as_str()))?;
    let (package, name) = m.package(portable);
    let total = package.size;
    let mut reply = json!({
      "current": CURRENT, "version": m.version, "portable": portable,
      "notes": m.notes, "bytes": total, "available": available
    });
    if !apply {
        return Ok(reply);
    }
    let folder = if portable {
        app.path().download_dir().map_err(|_| DISK)?
    } else {
        app.path()
            .app_cache_dir()
            .map_err(|_| DISK)?
            .join("beta-updates")
    };
    std::fs::create_dir_all(&folder).map_err(|_| DISK)?;
    let mut temp = tempfile::NamedTempFile::new_in(&folder).map_err(|_| DISK)?;
    download(&c, &m, portable, &mut temp, |done| {
        let _ = app.emit("beta-update-progress", json!({"done":done,"total":total}));
    })?;
    temp.as_file().sync_all().map_err(|_| DISK)?;
    if portable {
        let mut dest = folder.join(&name);
        for i in 1..=999 {
            if !dest.exists() {
                break;
            }
            dest = folder.join(format!("{} ({i}).zip", name.trim_end_matches(".zip")));
        }
        drop(temp.persist_noclobber(&dest).map_err(|_| DISK)?);
        reply["path"] = json!(dest);
        let _ = app.opener().reveal_item_in_dir(&dest);
        return Ok(reply);
    }
    super::with_update_lock(&app, || {
        if !installed() {
            return Err("安装位置已变动，请重新打开软件。".into());
        }
        let path = folder.join(name);
        // The private update cache contains no user documents. Keep the
        // installer until the process has run, not in the working folder.
        drop(temp.persist(&path).map_err(|_| DISK)?);
        std::process::Command::new(&path)
            .args(["/P", "/UPDATE", "/R"])
            .current_dir(&folder)
            .spawn()
            .map_err(|_| "安装器启动失败，原版本仍可使用。")?;
        app.exit(0);
        Ok(reply)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    const PREVIOUS: &[u8] = include_bytes!("../../windows/test-beta.json");
    #[test]
    fn signed_beta_only_never_downgrade_or_swap() {
        let m = verify(PREVIOUS).unwrap();
        assert!(m.available("0.5.0-beta.2", Some("0.5.0-beta.3")).unwrap());
        assert!(!m.available(CURRENT, None).unwrap());
        assert!(m.available(CURRENT, Some("0.5.0-beta.3")).is_err());
        assert!(m.available("0.5.0-beta.2", Some("0.5.0-beta.4")).is_err());
        assert!(!m.available(&m.version, None).unwrap());
        assert!(beta("0.6.0-beta.10").unwrap() > beta("0.6.0-beta.9").unwrap());
        for bad in [
            "0.6.0",
            "1.2.3-rc.1",
            "0.9.0-beta.2+edit",
            "0.9.0-beta.1/evil",
        ] {
            assert!(beta(bad).is_err());
        }
        let forged = std::str::from_utf8(PREVIOUS)
            .unwrap()
            .replace("0.5.0-beta.3", "7.0.0-beta.1");
        assert!(verify(forged.as_bytes()).is_err());
        assert!(verify(&[0; 32769]).is_err());
    }
    #[test]
    fn exact_bytes_only() {
        let p = Package {
            size: 3,
            sha256: format!("{:x}", Sha256::digest(b"xyz")),
        };
        let mut out = Vec::new();
        receive(&p, &b"xyz"[..], &mut out, |n| assert_eq!(n, 3)).unwrap();
        assert_eq!(&out, b"xyz");
        for bad in ["xy", "xya", "xyzz"] {
            assert!(receive(&p, bad.as_bytes(), std::io::sink(), |_| {}).is_err());
        }
    }
    #[test]
    #[ignore = "uses live GitHub release downloads"]
    fn published_packages() {
        let c = client().unwrap();
        let m = if std::env::var_os("EQS_TEST_FEED").is_some() {
            fetch(&c).unwrap()
        } else {
            verify(PREVIOUS).unwrap()
        };
        for portable in [false, true] {
            download(&c, &m, portable, std::io::sink(), |_| {}).unwrap();
            println!(
                "Verified GitHub release {} (portable = {portable})",
                m.version
            );
        }
    }
}
