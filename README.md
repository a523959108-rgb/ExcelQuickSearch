# ExcelQuickSearch

Windows 本地表格检索、批量对账、图钉对照和带列头导出。数据保存在本机，日常搜索和导出无需安装办公软件。以 Windows 11 x64 为主，支持调用 Excel 和 WPS 表格。

## 试用 0.3.0

- [便携包（含模拟样表）](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.3.0/ExcelQuickSearch-0.3.0-x64-portable.zip) · [安装包](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.3.0/ExcelQuickSearch-0.3.0-x64-setup.exe) · [发布记录和校验值](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/tag/v0.3.0)
- 解压到本机可写目录，运行 `ExcelQuickSearch.exe`，新建索引库，添加 `samples/01_索引源`。搜索「云岚」应有 5 行。试着钉住合同 HT-001，然后换词查询。
- 当前程序未签名。便携版需 WebView2，安装版可在线补装。升级前备份旧库。请先用合成样本验证本机 Excel、WPS 的复制、跳转与文件重开。详见 [Windows 使用说明](docs/Windows-guide.txt)。

已安装旧版的用户可下载上方安装包，等同步、导出完成后打开，确认版本和安装位置，点一次「更新」。完成后从原快捷方式启动。便携版请退出后仅替换程序文件，保留原目录下的 `portable.flag`、`bootstrap.json` 和资料库。

### 用客户编码对照两张表

在便携包中添加 `samples/05_主字段对照`。左侧展开文件，只勾选「客户名录」和「合同明细」，搜索 `C001`。点击「主字段对照」，选「客户编码」和主表「客户名录」，应用后先看到一行名录，下面是三份合同。HT-003 的名称与名录不同，点击「有差异」可看两个原值。按名称搜索可能只命中一边，核对名称时建议搜编码。

可随时切换「按来源独立展示」「相同表头合并」「全部合并展示」，程序记住上次选择。各组独立翻页。合并展示会按同名列对齐，保留原表行。整行去重默认关闭，主动打开后仅折叠全部字段和值相同的记录。主字段对照和去重需要处理完整命中集，命中量大时建议先限定工作表或关键词。

### 从一格查到其他表

同样勾选「客户名录」「合同明细」，点「左右联查」。左侧主表选「客户名录」。点客户编码 `C001`，右侧有 3 份合同。点同一行的客户名称「示例青禾科技」，右侧有 2 份合同，第三份的名称不同。默认只在其他工作表的同名列内整格匹配。可改为包含匹配，或手动指定目标工作表和一列或多列，例如将「客户编码」对应到「客户 ID」。右侧可继续筛选、复制和导出。

### 查找多次下载的工作簿改了哪些地方

添加 `samples/06_多版本对比`。点「多版本对比」，选择 v1 到 v4 四份台账的「合同明细」，核对版本顺序，按合同编号开始对比。点「检查同名工作表」可快速切换到有变化的工作表。悬停表名看整表时间轴，悬停蓝色单元格看前后值和日期，移开自动收起。颜色越深，改动次数越多。

默认按本地创建时间排列，读不到时取最后修改时间。可改按最后修改时间，或用箭头手动调序。两项时间都取自本地文件，无法还原在线文档的编辑历史。对比需保留各版文件，每次选 2 至 20 份，每组总计最多 50 万行、128 MiB 单元格数据。详见[多版本对比使用说明](docs/version-comparison.md)。

### 工作流程

1. **管理资料库**。可选 SQLCipher 加密或普通库，支持手动锁定、备份恢复、迁移和压缩。添加多个本地来源，重启沿用索引，支持监听及定时增量同步。
2. **调整表格**。识别 XLSX、XLSM、XLS、XLSB、ODS、CSV。按表块处理多层表头、合并区域和同页多表。可手动指定数据范围、表头及业务键。
3. **查找与对账**。支持 `客户:云岚`、`服务器 -停用`、`北京|上海`、`file:合同`、`sheet:项目` 和别名。批量查询可查看所有明细，或按输入顺序回填并核对未命中清单。
4. **对照与收集**。钉住基线值，按设置的业务键核对原表。收集不同查询的选区，调整列序，复用检索条件和模板。
5. **复制和导出**。支持表格、聊天卡片、Markdown 和自定义格式。按当前列、筛选及排序导出 XLSX 或 UTF-8 BOM CSV。另存为新文件，避免覆盖源表。

### 限制

公式读取已保存的缓存值。旧格式的合并、隐藏和数字样式需核对。加密 XLSX 的临时查阅仅限可见工作表共 10 万格，ET 转换需本机 WPS。原表定位依赖套件自动化接口及本机策略。对大范围命中先显示首批，再完成总数计算。按输入顺序展开的对账明细一次最多导出 200 万行。大批量排序、矩形选区及导出前需留足内存和磁盘。导出及剪贴板内容不会随库加密。

## GitHub 云编译

推送到 main 或发起指向它的 PR 会触发 [Windows x64 工作流](.github/workflows/windows.yml)，仅文档变化除外。可从 [Actions](https://github.com/a523959108-rgb/ExcelQuickSearch/actions/workflows/windows.yml) 手动运行。工作流核对数据契约和样表，构建 Tauri 桌面程序，检查 EXE 的运行库依赖，执行 Rust 测试和实际 EXE 的 `--self-test`。随后上传待验证的程序、安装包、便携包、构建号和 SHA-256 清单供并行试机。再生成百万行测试数据，分别验证普通与加密库。另测 1,000 个未变文件跳过和导入单张 50 万行 XLSX 时的并发检索。以全部测试通过后的 Release 为下载入口。

## 开发

Windows 需 Node.js 22、Rust stable MSVC、Visual Studio C++ 工具、Perl、NASM 和 WebView2。运行 `npm ci`、`npm run tauri dev`。核心测试见 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`。生成压力样本后执行 `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib engine::validation::million_rows -- --ignored --exact --nocapture`，环境变量 `EQS_BENCH_ENCRYPTED=1` 启用加密。测试计时范围为引擎调用，界面和办公套件需另测。3.1 为目标需求版本，桌面实现的调用接口见 src/data.ts 和 src-tauri/src/desktop.rs。

## 项目资料

- [完整需求与验收规则](PRD.md) · [Word 确认稿](docs/EQS-v3.1-产品需求确认稿.docx) · [离线阅读版](docs/EQS-v3.1-产品需求确认稿.html)
- [数据模型和目标接口](contracts/README.md) · [新建库 SQL](contracts/schema.sql) · [目标接口类型](contracts/ipc.ts)
- [样表操作与预期](samples/00_样表使用与预期.md) · [同页双表](samples/04_同页双表/介绍与预期.md) · [Excel 与 WPS 验收记录](samples/03_对账与预期/双套件验收记录.xlsx)

## 测试数据

仅使用虚构数据。复制 `samples/01_索引源` 作为基础库的工作区，共 6 个源文件。替换样本和答案不要加入工作区。同页双表请单独建库，索引 `samples/04_同页双表`。核对 4 条订单、3 条项目，以及同一行两个表块不交叉命中。

在根目录运行 `python tools/generate_stress.py` 可重建并检查 10 个 CSV、100 万行数据与 500 词对账清单。脚本拒绝覆盖已有的 `stress` 目录。只将生成的 `stress/01_仅扫描此目录` 用于压力库。请勿提交真实表格、密码、索引库或导出记录。
