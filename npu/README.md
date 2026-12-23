# Beta 版离线表头推荐

在「左右联查」打开目标列选择框，或在「批量比对」选择目标表，点击「推荐对应列」。CPU 先给出候选。点击「用 Intel NPU 试算」可在本机验证硬件推理，界面会列出实际设备、总耗时和两种算法的最大分差。选择「选用」才会把推荐填回当前对话框，左右联查仍需点击「应用」。按 Esc 可关闭推荐并保留上一步的选择。

例如，主表「机会点编码」可以推荐「机会点编/名称」和「机会点编码/名称」，会排除仅有名称的「机会点名称」。推荐只看表头，不核对内容。分数用于排序，不能证明两列实际存放相同的数据。已有联查匹配规则继续独立生效。这个模型只给列名排序，不参与索引、正文搜索、批量逐行匹配或版本对比。请求很小时，启动单独进程和编译模型往往比 CPU 直接执行耗时更长。

## 设备与验证

- 试算需要可用的 Intel NPU、配套驱动及 Microsoft Visual C++ 2015–2022 x64 运行库。普通 CPU 推荐由 Rust 直接运行，缺少这些组件也可以使用。参见 [OpenVINO NPU 官方文档](https://docs.openvino.ai/2025/openvino-workflow/running-inference/inference-devices-and-modes/npu-device.html)。
- 只有手动试算才会启动应用程序旁的 `npu/eqs-npu.exe`。子进程通过标准输入接收数值特征，不接收原始表头、文件路径或单元格内容。每次最多 8192 个目标表头，每个名称最多 2048 个 UTF-8 字节。
- 子进程使用 OpenVINO C API 枚举设备，指定 `NPU` 编译和推理，再核实 `EXECUTION_DEVICES`。主进程逐项检查分数是否在 0 到 1 之间，且与同一模型的 Rust 分数相差不超过 0.02。运行库缺失、设备不可用、编译失败、超时 20 秒、设备核验失败或数值超差时均显示 CPU 及原因。每次最多一个 NPU 进程。
- 可从安装目录运行独立硬件验收，无需打开资料库或提供测试表格。

```powershell
.\npu\eqs-npu.exe --self-test
$LASTEXITCODE
```

验收使用 67 组可复现的合成特征，覆盖两次推理和最后一批补零。通过时输出 `EXECUTION_DEVICES=NPU`、样本数、最大绝对误差和耗时，退出码为 0。退出码 10 表示无设备，11 表示编译失败，12 表示推理失败，13 表示执行设备不符，14 表示结果不符。在没有 Intel NPU 的机器上运行 CPU 自测，无法替代这项硬件验收。

## 构建与模型

在 Windows x64、Visual Studio 2022 C++、CMake、Python 3 和 PowerShell 7 环境中运行以下命令。构建脚本从 [PyPI 上的 OpenVINO 2025.4.1](https://pypi.org/project/openvino/2025.4.1/) 下载指定 Windows x64 包，先校验固定 SHA-256，再提取头文件、导入库、运行时 DLL 与许可文件。运行时无需 Python，不连接网络。

```powershell
pwsh -NoProfile -File npu/prepare.ps1
cargo test --manifest-path src-tauri/Cargo.toml --locked --release --features custom-protocol --bin ExcelQuickSearchBeta desktop::npu::tests
```

准备脚本在临时目录附加 OpenVINO CPU 插件执行 `--self-test-cpu`，验证编译、加载、计算、执行设备属性和数值误差。打包目录 `src-tauri/npu-runtime/` 仅包含助手、8 个 DLL、来源与原始许可文件。CPU 插件不分发。安装包和便携包都将该目录放在主程序旁的 `npu/`。

`model.rs` 从归一化列名、常用业务别名、编码或名称后缀、单字及双字重合度等提取 16 项特征。`train.rs` 用合成样本训练 16 → 16 → 1 的小型神经网络，隐藏层 ReLU，输出 Sigmoid。Rust 和 OpenVINO 共用 `weights.inc` 中的 289 个参数。固定图 `field.xml` 每批 64 对。仅展示得分至少 55 分、类型相容的前 5 项，表头一致者优先。构建和运行时都不重新训练。

如需复现实验，安装 openvino==2025.4.1 和 NumPy，在项目根目录运行以下命令。图导出步骤会检查权重序列化顺序。

```powershell
rustc -O npu/train.rs -o train.exe
.\train.exe | Set-Content npu/weights.inc -Encoding ascii
python npu/export_ir.py
```
