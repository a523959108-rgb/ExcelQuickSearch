# ExcelQuickSearch

Windows 本地表格检索、图钉对照和带列头导出。面向 Excel 和 WPS 用户，首先在 Windows 11 x64 验收。

## 下载 Windows x64 预览版

在 [GitHub Actions](https://github.com/a523959108-rgb/ExcelQuickSearch/actions/workflows/windows.yml) 打开最近一次绿色通过的运行，在 **Artifacts** 下载 `ExcelQuickSearch-Windows-x64-序号`。私有仓库需要登录有权限的账号。解压后可直接运行 `ExcelQuickSearch.exe`，也可选用 `*-setup.exe` 安装。两者使用同一套应用数据，均需 WebView2。详见 [Windows 使用说明](docs/Windows-preview.txt)。

**预览版 0.1.0 未签名，索引库未加密。请先用本仓库的模拟样本试用。** 3.1 是目标需求文档版本，当前发布范围如下。

- 新建或打开本地资料库，添加多个目录、手动增量同步、跳过未修改文件，重启后恢复索引与图钉。
- 只读解析 XLSX、XLSM、XLS、XLSB、ODS、CSV。按有意义的空列自动区分并排表块，XLSX 支持常见合并格、补零编号及缓存日期。复杂格式和特殊工作簿需另行核对。
- 搜索支持中文单字、英文和编号片段、`客户:云岚`、`服务器 -停用`、`北京|上海`、`file:合同`、`sheet:项目`。结果每页 200 行，支持按来源查看、选择、图钉和字段详情。
- 按可见列复制或导出选中行。XLSX 使用文本保存显示值，保留编号，带表头、筛选和冻结。CSV 有 UTF-8 BOM，请将长编号按文本导入。导出只新建文件。双击通过系统关联打开源表。
- 后续范围包括加密库与迁移、后台实时监听、手动表块规则、按业务键追踪图钉、批量回填、全量导出及原生 COM 精准定位。真实 Excel / WPS 互操作和百万行速度尚待专项验收。

## GitHub 云编译

推送到 `main` 或发起指向它的 PR 会触发 [Windows x64 工作流](.github/workflows/windows.yml)，仅文档变化除外。也可在 Actions 页选 **Run workflow**。运行时校验 DDL、样本和 TypeScript，使用锁文件构建 Tauri 2，执行 Rust 测试，并以 `--self-test` 运行实际 EXE。在临时目录验证 CSV → SQLite FTS5 → 检索 → 图钉 → XLSX 回读。通过后上传 EXE、NSIS 安装包、提交号和 SHA-256 校验清单，保留 30 天。

## 开发

Windows 开发环境采用 Node.js 22、Rust stable MSVC、Visual Studio C++ 工具和 WebView2。在仓库根目录运行 `npm ci`、`npm run tauri dev`。只检查核心可执行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`。预览版桌面命令见 `src/data.ts` 与 `src-tauri/src/desktop.rs`。开发附件描述完整的目标契约。

## 项目资料

- [完整需求与验收规则](PRD.md) · [Word 确认稿](docs/EQS-v3.1-产品需求确认稿.docx) · [离线阅读版](docs/EQS-v3.1-产品需求确认稿.html)
- [数据模型和目标接口](contracts/README.md) · [新建库 SQL](contracts/schema.sql) · [目标接口类型](contracts/ipc.ts)
- [样表操作与预期](samples/00_样表使用与预期.md) · [同页双表](samples/04_同页双表/介绍与预期.md) · [Excel 与 WPS 验收记录](samples/03_对账与预期/双套件验收记录.xlsx)

## 测试数据

仅使用虚构数据。复制 `samples/01_索引源` 作为基础库的工作区，共 6 个源文件。替换样本和答案不要加入工作区。同页双表请单独建库，索引 `samples/04_同页双表`。核对 4 条订单、3 条项目，以及同一行两个表块不交叉命中。

在根目录运行 `python tools/generate_stress.py` 可重建并检查 10 个 CSV、100 万行数据与 500 词对账清单。脚本拒绝覆盖已有的 `stress` 目录。只将生成的 `stress/01_仅扫描此目录` 用于压力库。请勿提交真实表格、密码、索引库或导出记录。
