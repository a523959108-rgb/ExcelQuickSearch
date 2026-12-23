# ExcelQuickSearch

Windows 本地表格检索、图钉对照和带列头导出。面向 Excel 和 WPS 用户，首先在 Windows 11 x64 验收。

## 项目资料

- [完整需求与验收规则](PRD.md) · [Word 确认稿](docs/EQS-v3.1-产品需求确认稿.docx) · [离线阅读版](docs/EQS-v3.1-产品需求确认稿.html)
- [数据模型和目标接口](contracts/README.md) · [新建库 SQL](contracts/schema.sql) · [目标接口类型](contracts/ipc.ts)
- [样表操作与预期](samples/00_样表使用与预期.md) · [同页双表](samples/04_同页双表/介绍与预期.md) · [Excel 与 WPS 验收记录](samples/03_对账与预期/双套件验收记录.xlsx)

## 测试数据

仅使用虚构数据。复制 `samples/01_索引源` 作为基础库的工作区，共 6 个源文件。替换样本和答案不要加入工作区。同页双表请单独建库，索引 `samples/04_同页双表`。核对 4 条订单、3 条项目，以及同一行两个表块不交叉命中。

在根目录运行 `python tools/generate_stress.py` 可重建并检查 10 个 CSV、100 万行数据与 500 词对账清单。脚本拒绝覆盖已有的 `stress` 目录。只将生成的 `stress/01_仅扫描此目录` 用于压力库。请勿提交真实表格、密码、索引库或导出记录。
