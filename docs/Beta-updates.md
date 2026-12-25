# Windows Beta 更新发布流程

两个工作台共用「Beta 更新」。默认启动 3 秒后检查，常驻时每 24 小时检查一次。关闭开关后仅手动检查。请求固定的 GitHub 公开版本清单，网络故障时会尝试 GitHub Contents API。首次使用旧版本的用户需要手动下载安装 0.6.0-beta.1 或更高版本。

应用内置公钥在 `src-tauri/windows/beta-update.pub`。使用 Ed25519 验证清单中 payload 的完整 UTF-8 字节，按语义版本比较，仅允许更高的 x.y.z-beta.n。用户确认时重新检查目标版本，下载地址固定由仓库、版本和包类型组成。安装包和便携包均流式校验大小和 SHA-256。应用内验签与 Windows Authenticode 分开，后者暂未配置。

注册安装目录中的程序确认后调用安装器 `/P /UPDATE /R` 并退出，安装器成功后启动新版。安装前需独占工作台任务锁，若有任务运行则放弃安装并提示重试。存在 portable.flag 或无法确认注册位置时，仅将便携包另存到下载目录，不覆盖同名文件、不替换数据目录。工作台不需要联网，版本清单和发布包的请求不会携带用户表格或搜索信息。

## 维护者发布步骤

1. 统一更新 package、Cargo、Tauri 版本与变更说明。推送 beta，等待 Windows x64 与 Redis 检查通过。核对下载工件 BUILD.txt 的提交和 SHA256SUMS.txt 的两个包。不要在同一个版本号下重打包。
2. 在持有发布密钥的本机运行下方命令。需要 Python 3.11+ 和 OpenSSL 3+。默认密钥为用户配置目录下的 `~/.config/ExcelQuickSearch/beta-update-ed25519.pem`，也可以传 `--key`。做好该文件的离线私密备份。不要把私钥交给构建工作流、仓库或 Release。遗失密钥时旧版无法信任新密钥，需手动安装带新公钥的版本。
3. 将生成的 windows-x64.json 与两个已验证发布包、变更说明和校验文件一起发布为对应版本的 GitHub Pre-release，标签格式为 v0.6.0-beta.1。核验可公开下载后，才将同一份清单复制到 beta 分支的 `updates/windows-x64.json` 并推送。无需重编译。未经签名或仅创建草稿的版本不会推送给用户。
4. 等待 GitHub 缓存刷新，再执行下方最后一行联网测试，核对输出中安装包与便携包的版本号和预期版本一致。遇到发布问题可先恢复上一份已签名清单，已安装版本不会自动降级。

```sh
python3 tools/sign_beta.py /path/to/downloads --notes "本次变更摘要"
# 发布 GitHub Release 并核对文件后再更新 beta 分支
mkdir -p updates
cp /path/to/downloads/windows-x64.json updates/windows-x64.json
git add updates/windows-x64.json
git commit -m '更新 Windows Beta 签名清单'
git push origin beta
EQS_TEST_FEED=1 cargo test --manifest-path src-tauri/Cargo.toml --locked --bin ExcelQuickSearchBeta desktop::updater::tests::published_packages -- --ignored --exact --nocapture
```
