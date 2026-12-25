# ExcelQuickSearch

Windows 本地表格检索、批量对账、图钉对照和带列头导出。数据保存在本机，日常搜索和导出无需安装办公软件。以 Windows 11 x64 为主，支持调用 Excel 和 WPS 表格。

## 0.6.0-beta.1 · 快速查询与数据拆分

此页为稳定版源码。双工作台与 GitHub 自动更新在 [Beta 分支](https://github.com/a523959108-rgb/ExcelQuickSearch/tree/beta) 提供，下载请按下方版本选择。

[下载 Windows x64 安装包](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.6.0-beta.1/ExcelQuickSearch-0.6.0-beta.1-x64-setup.exe) · [下载便携版](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.6.0-beta.1/ExcelQuickSearch-0.6.0-beta.1-x64-portable.zip) · [双工作台样表](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.6.0-beta.1/ExcelQuickSearch-0.6.0-beta.1-samples.zip) · [发布说明和校验值](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/tag/v0.6.0-beta.1) · [稳定版 0.4.0](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/tag/v0.4.0)

[双工作台图解](https://github.com/a523959108-rgb/ExcelQuickSearch/blob/beta/docs/beta6/workbenches.md) · [构建与测试](https://github.com/a523959108-rgb/ExcelQuickSearch/actions/runs/51759855423) · [Windows 测试报告](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.6.0-beta.1/Windows-tests.md) · [百万行压测数据](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.6.0-beta.1/Windows-benchmark.csv) · [构建提交](https://github.com/a523959108-rgb/ExcelQuickSearch/commit/fa1ac2041385f5ef88aa34acb5d34a877e80f7d6)

同一个窗口顶部切换工作台，切换时保留各自的进度，重启后回到上次的工作台。已有 Beta 用户打开安装包点「更新」。便携版解压到新目录，保留 `npu`、`splitter` 和 `portable.flag`，启动 `ExcelQuickSearchBeta.exe`。无需安装 Python、DuckDB 或 Office。Windows 程序未使用 Authenticode 签名，需要 WebView2。稳定版和 Beta 可并装，避免同时打开同一数据库。

| 要做的事 | 从哪里开始 | 哪些数据会参与 |
| --- | --- | --- |
| 临时查表、联查、对账、固定对照 | 快速查询 | 原查询资料库及自己添加的来源。勾选、图钉、暂存和结果均不会送入拆分 |
| 查正式业务明细 | 快速查询 → 只读查拆分库 | 查看当前或临时选定的 DuckDB，支持字段筛选、分页和复制。关闭即清除页面，不改变正式拆分目标 |
| 按日期、分区、客户交付文件 | 数据拆分 → 导入 Excel → 预览拆分 | 仅当前拆分库内已经提交的正式批次。导入需在此单独选文件并确认，没有自动扫描或反向同步 |

### 从 GitHub 更新 Beta

- 首次升级到本版请运行上方安装包。此后两个工作台右上角都有「Beta 更新」，启动后和常驻每 24 小时自动检查，可关闭或手动检查。发现新版会显示「有更新」和变更摘要。只跟随本仓库的 Windows x64 Beta，稳定版不受影响。
- 保存工作后点「更新并重启」，程序下载完整安装包，检查更新清单的 Ed25519 签名、目标版本、文件大小和 SHA-256，再交给安装器原地升级。同步、拆分和导出等任务未结束时会阻止安装。便携版和未注册的副本会下载已校验的 ZIP 并定位文件，退出后请解压到新目录，保留原数据。
- 只有检查和下载更新需要访问 GitHub，无需登录，不上传工作簿、路径、搜索词或数据库。更新失败时可继续使用当前版本，或在 Release 手动下载。更新签名用于应用内校验，Windows 仍可能提示未知发布者。详见[发布与签名流程](https://github.com/a523959108-rgb/ExcelQuickSearch/blob/beta/docs/Beta-updates.md)。

### 从原客户拆分工具继续工作

1. 退出[原工具](https://github.com/a523959108-rgb/excel-customer-splitter)并备份旧库。进入「数据拆分」点「打开库」，选择原 `splitter.duckdb` 即可继续。更早的 `splitter.sqlite3` 请新建空拆分库，从「配置维护」执行「迁移旧 SQLite」，按成功批次核对行数和分月金额。快速查询原有的 SQLite / SQLCipher 库、图钉和配置保持独立。拆分库沿用原 DuckDB 格式，不继承查询库的密码保护。
2. 导入只读取每份 `.xlsx` 或 `.xlsm` 的首张工作表，前 30 行识别表头。使用已保存的公式值，缺少缓存请先用 Excel / WPS 重算并保存。**同一业务日期的所有文件须一次选齐。** 新批次实际包含的日期会整日替换旧明细，导入失败或提交前停止会回滚。未出现的日期原样保留。
3. 在「配置维护」加载原有 `customer_config.json` 和 `regions.json`。选择客户字段、可选分区和日期，勾选客户与输出列。无名单时覆盖全部客户。选日期范围会合并区间内明细，清除日期时按天输出，无有效日期的记录归入当天。
4. 预览核对库路径、行数、客户和文件数，再确认导出。文件按「日期或范围 / 分区 / 客户.xlsx」保存，超限自动分卷。库或规则变化需重新预览。建议将输出目录放在查询监听目录外。重复导出可能替换同名文件或留下旧分卷，交付请以本次 CSV 清单为准。
5. 验证两边没有混入数据，见 [09 双工作台隔离](https://github.com/a523959108-rgb/ExcelQuickSearch/blob/beta/samples/09_双工作台隔离/说明.txt)。两边同一天都有“示例青禾科技”，只有正式库的 FORMAL-001 应进入该客户文件。详见[拆分引擎、旧库和样本说明](https://github.com/a523959108-rgb/ExcelQuickSearch/blob/beta/splitter/README.md)。

## 快速查询使用示例（延续 0.5.0-beta.3）

### 这次怎么核对一份业务清单

1. **客户改名了，合同还在吗？** 加入 `samples/05_主字段对照`，只勾选「客户名录」「合同明细」，搜「示例青禾科技」。在「主字段对照」中选「客户编码」，主表选「客户名录」。直接命中 3 行。点「按编码补齐明细」后，HT-003 会以「补入」标记出现，改过的名称标黄。再点「仅看直接命中」即可返回。补齐会检查选定范围内的全部页，建议先圈定来源。
2. **防止把备份重复算进去。** 在「左右联查」核对目标范围，按需点「排除疑似备份」，把常用组合保存为「联查方案」。同一张工作表可选另一个表块。左侧点一格发起联查，右侧点一格复制原值。换行时保留相同结果表的横向位置。混合的「编码 / 名称」也能反查。批量比对遇到多对多时，先核对匹配明细和独立目标数量，汇总金额请点「按目标行汇总」。
3. **交付给同事。** 要把结果贴回原清单，请下载「回填表」，含空行、重复输入与未命中。只要查出的记录，请下载「命中明细」。多版本对比可先「预览重复率」，有歧义时试用组合键。点「导出全部差异」得到含版本来源、字段修改、整行增删、结构变化、待核对的工作簿。

![按客户编码补入改名合同 HT-003，标出名称差异](docs/beta3/supplement.png)

**常用操作**　在搜索框按 ↓ 进入结果，方向键移动，空格勾选，Ctrl+C 复制，Esc 返回。拖列名或六点手柄调序，拖右边缘调宽。列被遮挡时悬停读值，点「详情」旁的 › 向右查看。最近一次列调整、范围或筛选操作可点「撤销」或按 Ctrl+Z。换关键词前点「锁定临时筛选」可保留列条件。搜不到时可保留关键词扩大工作表范围。

[复审逐项验收与操作边界](docs/beta3/review.md) · [多版本操作](docs/version-comparison.md) · [完整变更](CHANGELOG.md)

[Windows 云构建](https://github.com/a523959108-rgb/ExcelQuickSearch/actions/runs/51497350447) · [测试记录](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.5.0-beta.3/Windows-tests.md) · [基准明细](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.5.0-beta.3/Windows-benchmark.csv) · [构建提交](https://github.com/a523959108-rgb/ExcelQuickSearch/commit/b23af24965f538609c8cde03aec04e17a0208b20)

### 从 Beta.2 更新

已安装 Beta.2 的用户请关闭软件，运行新版安装包并点「更新」。便携版请解压到新目录，选择打开已有的 Beta 测试库。手动指定过目标列时，请在「目标列」里点「恢复自动」再试新的匹配规则。

- **左右联查**会识别「CRM 机会点编码」和「机会点编码」。将 `samples/08_CRM机会点联查` 加入测试库，选 A 为主表、B 为目标表。点 A 的 OP-001，应得到 HT-001、HT-002 两份合同。点 OP-003 应无结果。CPU 和 Intel NPU 推荐共用这套字段规则，无需开启 NPU。
- **左键复制**适用于查出的非空数据格，一次复制一个完整原值。单击左侧主表仍会发起联查。点击空单元格会保留剪贴板内容。结果格右键可查看完整内容、复制可见行、筛选、钉住或打开原表。整行或多行按原来的勾选加 Ctrl+C 操作。
- **调列宽**请拖动表头右边缘，双击边缘按本页适配，方向键微调。标准查询、联查两侧、批量比对和版本对比都可调整。结果表与联查主表还可以右键表头恢复默认列宽。
- **调列序**请按住结果表头的列名或六点手柄拖动，靠近左右边缘可自动滚动，Esc 取消。单击手柄选择整列。

<details>
<summary>查看第 08 组样表的操作截图（Beta.2）</summary>

在左侧选择 OP-001 后，右侧会出现两份合同。图中已将「备注」移至首列。表头右侧的绿色竖线是调宽位置，左侧的六点手柄用来调整列序。

![拖动右边缘调宽备注列](docs/beta2/width.png)

如果备注仍显示省略号，右键点单元格，选「查看完整内容」。

![右键数据格后的菜单](docs/beta2/menu.png)

点击「复制完整内容」可以复制整段。也可以直接单击原来的结果格。

![在独立窗口查看并复制全文](docs/beta2/text.png)

</details>

### 测试计算与缓存

1. 用 `samples/07_主表筛选与机会点联查` 打开「左右联查 → 批量比对」。筛选北区后，选 A 主表「机会点编码」和 B 明细「机会点编/名称」。切换普通、多核 CPU 和 WebGPU，核对 3 行主表、4 条明细和实际耗时。默认多核 CPU，记住上次选择。GPU 只接收临时整数键，CPU 逐条核验。加密库、不可用的显卡或校验失败时用 CPU。小表使用显卡可能更慢。
2. 在选择目标列时点「推荐对应列」，检查候选和理由。先在 CPU 上计算，可点「用 Intel NPU 试算」。使用本地 OpenVINO 模型，仅传入表头特征。需匹配的 Intel NPU 驱动和 VC++ 2015–2022 x64 运行库。若显示 CPU，请看回退原因。选择后才应用。
3. 普通库可在「设置 → 计算与缓存」测试本机 Redis 后点「本次开启」。仅连接已有的 `127.0.0.1:6379` 服务，暂未支持认证，请勿为此关闭服务的认证。重复相同标准查询，观察底栏是否出现「Redis 命中」。Redis 默认关闭，软件不会安装后台服务。加密资料库不使用 Redis，可另建普通测试库试用。

[十万行合成样表与核对清单](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.5.0-beta.3/ExcelQuickSearch-Beta-100k.zip)包含 A、B 两个 CSV 和参考答案。只添加解压后的 data 文件夹，按上述两列比对，未筛选时应展开 66,667 行，只筛主表北区后为 33,333 行。若已开启本机 Redis，可依次搜索 `分区:北区`、`分区:南区`、`分区:北区`，每次等到 50,000 行完整统计出现，120 秒内第三次查询可验证命中。仅一页的小结果可能不使用缓存。

打开工作簿、首次建库及首屏速查仍走原有本地流程。可从「设置 → 诊断与日志」导出排错记录，反馈时请一并记录计算方式、显示的设备与耗时，先检查再分享。

## 试用 0.4.0

- [便携包（含模拟样表）](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.4.0/ExcelQuickSearch-0.4.0-x64-portable.zip) · [安装包](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.4.0/ExcelQuickSearch-0.4.0-x64-setup.exe) · [发布记录和校验值](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/tag/v0.4.0)
- 解压到本机可写目录，运行 `ExcelQuickSearch.exe`，新建索引库，添加 `samples/01_索引源`。搜索「云岚」应有 5 行。试着钉住合同 HT-001，然后换词查询。
- 当前程序未签名。便携版需 WebView2，安装版可在线补装。升级前备份旧库。请先用合成样本验证本机 Excel、WPS 的复制、跳转与文件重开。详见 [Windows 使用说明](docs/Windows-guide.txt)。

已安装旧版的用户可下载上方安装包，等同步、导出完成后打开，确认版本和安装位置，点一次「更新」。完成后从原快捷方式启动。便携版请退出后仅替换程序文件，保留原目录下的 `portable.flag`、`bootstrap.json` 和资料库。

### 0.4.0 有哪些变化

- **标准查询切表**。点左侧工作表先取首批，停止上一页的过期统计，减少多表排序、分组重复计数和宽表内存占用。右键快捷条件或点铅笔，可改名称、内容和顺序。
- **左右联查**。主表可隐藏和冻结列，右侧可移动列、忽略全空列，悬停来源查看完整路径。在机会点练习表中筛选「北区」，点「批量比对」，选择主表「机会点编码」和 B 明细「机会点编/名称」，3 个主表行对应 4 条明细。一对多逐条显示。
- **多版本对比**。先按目录和日期选工作簿，再选工作表和表块。隐藏页按需启用，加密 XLSX 支持通过本机 Excel 或 WPS 临时解锁可见页。
- **缩小旧库**。升级后原库可继续使用。先备份，到「设置 → 资料库」查看主库、WAL 和可复用空间，点「整理空间」升级旧索引。请按提示预留空间，完成前不要退出。
- **反馈卡顿**。记下操作时间，复现一次，在「设置 → 诊断与日志」复制近期记录或导出日志。若卡住可重启后从启动页进入。附上操作顺序和大致行列数即可，无需发送客户表格。日志保存在本机，请检查后再分享。

[完整变更记录、限制和实测条件](CHANGELOG.md)

### 在自己的电脑上比较 CPU 和 GPU

[下载独立测速工具](https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v0.4.0/ExcelQuickSearch-CPU-GPU.zip) · [测试方法](docs/gpu/使用说明.txt) · [离线页面源码](docs/gpu/ExcelQuickSearch-CPU-GPU.html)

解压后用 Edge 或 Chrome 打开里面的 HTML。保持页面在前台，目标选 **10 万行**，每批分别试 **500 个**和 **10 万个**编号，各重复 7 轮。确认「设备信息」是你的显卡、逐行核验通过，再分别保存 TXT。偶尔查一次看「首次总计」，反复核对同一张表看「重复比对」。GPU 计时包含上传与读回。

工具仅用合成整数编号，不读取业务表。CPU 用浏览器单个工作线程，GPU 用 WebGPU。结果用于评估批量匹配，不包含 Excel 解析、SQLite、界面渲染。桌面程序保持本地运行，无需 Redis 或独立显卡。

### 用客户编码对照两张表

在便携包中添加 `samples/05_主字段对照`。左侧展开文件，只勾选「客户名录」和「合同明细」，搜索 `C001`。点击「主字段对照」，选「客户编码」和主表「客户名录」，应用后先看到一行名录，下面是三份合同。HT-003 的名称与名录不同，点击「有差异」可看两个原值。按名称搜索可能只命中一边，核对名称时建议搜编码。

可随时切换「按来源独立展示」「相同表头合并」「全部合并展示」，程序记住上次选择。各组独立翻页。合并展示会按同名列对齐，保留原表行。整行去重默认关闭，主动打开后仅折叠全部字段和值相同的记录。主字段对照和去重需要处理完整命中集，命中量大时建议先限定工作表或关键词。

### 从一格查到其他表

同样勾选「客户名录」「合同明细」，点「左右联查」。左侧主表选「客户名录」。点客户编码 `C001`，右侧有 3 份合同。点同一行的客户名称「示例青禾科技」，右侧有 2 份合同，第三份的名称不同。右侧可继续筛选、复制和导出。

用 [机会点练习表](samples/07_主表筛选与机会点联查) 试试不同表头。选择 A 主表，目标只选 B 明细和 C 跟进。

1. 点击左侧「分区」列头，勾选「北区」并应用，5 行中只显示 3 行。再筛选「负责人」为「林夏」，剩 2 行。点条件旁的 × 可逐个移除。
2. 点「机会点编码」下的 `OP-001`。顶部列出自动匹配的「机会点编/名称」「机会点编码/名称」。整格匹配能查到编码单独填写和 `OP-001 / 北区项目` 这两种写法，共 3 行。包含匹配也会查到 `OP-0012`，共 5 行。
3. 自动匹配按同名列以及同一对象的编码、编号、ID 和名称对应关系查找。若两张表命名完全不同，点「自动匹配」或「选择目标列」，勾选所需的一列或多列，点「应用」。本次联查会按源字段记住手动选择，点「恢复自动」可撤销。

### 查找多次下载的工作簿改了哪些地方

添加 `samples/06_多版本对比`。点「多版本对比」，勾选 v1 到 v4 四份工作簿，再选「合同明细」，核对版本顺序，按合同编号开始对比。点「检查同名工作表」可快速切换到有变化的工作表。悬停表名看整表时间轴，悬停蓝色单元格看前后值和日期，移开自动收起。颜色越深，改动次数越多。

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

推送到 main、beta 或向这两个分支发起 PR 会触发 [Windows x64 工作流](.github/workflows/windows.yml)，仅文档变化除外。可从 [Actions](https://github.com/a523959108-rgb/ExcelQuickSearch/actions/workflows/windows.yml) 手动运行。工作流核对数据契约和样表，构建 Tauri 桌面程序，检查 EXE 的运行库依赖，执行 Rust 测试和实际 EXE 的 `--self-test`。随后上传待验证的程序、安装包、便携包、构建号和 SHA-256 清单供并行试机。再生成百万行测试数据，分别验证普通与加密库。另测 1,000 个未变文件跳过和导入单张 50 万行 XLSX 时的并发检索。以全部测试通过后的 Release 为下载入口。

## 开发

默认分支 main 对应 0.4.0 稳定版。[Beta 源码与构建步骤](https://github.com/a523959108-rgb/ExcelQuickSearch/tree/beta#开发)在 beta 分支。

Windows 需 Node.js 22、Rust stable MSVC、Visual Studio C++ 工具、Perl、NASM 和 WebView2。运行 `npm ci`、`npm run tauri dev`。核心测试见 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`。生成压力样本后执行 `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib engine::validation::million_rows -- --ignored --exact --nocapture`，环境变量 `EQS_BENCH_ENCRYPTED=1` 启用加密。测试计时范围为引擎调用，界面和办公套件需另测。3.1 为目标需求版本，桌面实现的调用接口见 src/data.ts 和 src-tauri/src/desktop.rs。

## 项目资料

- [完整需求与验收规则](PRD.md) · [Word 确认稿](docs/EQS-v3.1-产品需求确认稿.docx) · [离线阅读版](docs/EQS-v3.1-产品需求确认稿.html)
- [数据模型和目标接口](contracts/README.md) · [新建库 SQL](contracts/schema.sql) · [目标接口类型](contracts/ipc.ts)
- [样表操作与预期](samples/00_样表使用与预期.md) · [同页双表](samples/04_同页双表/介绍与预期.md) · [Excel 与 WPS 验收记录](samples/03_对账与预期/双套件验收记录.xlsx)

## 测试数据

仅使用虚构数据。复制 `samples/01_索引源` 作为基础库的工作区，共 6 个源文件。替换样本和答案不要加入工作区。同页双表请单独建库，索引 `samples/04_同页双表`。核对 4 条订单、3 条项目，以及同一行两个表块不交叉命中。

在根目录运行 `python tools/generate_stress.py` 可重建并检查 10 个 CSV、100 万行数据与 500 词对账清单。脚本拒绝覆盖已有的 `stress` 目录。只将生成的 `stress/01_仅扫描此目录` 用于压力库。请勿提交真实表格、密码、索引库或导出记录。
