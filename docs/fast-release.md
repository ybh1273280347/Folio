# Folio 日常构建与编译耗时

Windows x64 GNU、rustup、MinGW GCC 环境下，在仓库根目录执行以下命令。

```powershell
pwsh -NoProfile -File .\scripts\fast-release.ps1 -Run
```

省略 `-Run` 仅构建。输出为 `target/fast-release/folio-gpui-prototype.exe` 和同目录的 WebView2Loader.dll。首次要编译依赖，后续沿用同一个命令以复用缓存。正式包仍由 `scripts/package.ps1` 调用 `cargo build --release`，性能验收以正式版为准。

日常 profile 继承 release，只为主包启用增量编译、256 个代码生成单元和一级优化。Cargo 不支持按包覆盖 LTO，脚本使用 `cargo rustc` 将 `-C lto=off` 和 Rust 附带的 MinGW LLD 参数只传给最终二进制。依赖继续使用原有二级优化。脚本直接调用 rustup 选定的编译器，避免在本机编译 gpui_renderer_d3d11 时 rustup 二次转发超出 Windows 命令行长度。无需修改全局 Cargo 配置。

## 编译实验

基线 0663f81e，i7-14650HX，rustc 1.100.1，x86_64-pc-windows-gnu，LLD 23.1.5。每组先预热，再连续修改侧栏最大宽度、局部图谱按钮闭包、percent_decode 容量和 ProjectFile 字段顺序。各项是单次实测墙钟秒数，包含 Cargo 启动和链接。字段换序测试声明变化，不代表增加字段或修改全部调用方的成本。

| 主程序设置 | 侧栏宽度 | 视图闭包 | 普通函数 | 结构体 |
| --- | ---: | ---: | ---: | ---: |
| 当前 Release | 192.60 | 214.28 | 196.83 | 186.60 |
| 增量 16 | 122.61 | 116.24 | 144.62 | 158.35 |
| 增量 64 | 108.25 | 89.06 | 99.42 | 129.90 |
| 增量 128 | 92.36 | 80.82 | 75.31 | 114.48 |
| 增量 256 | 91.14 | 83.96 | 63.40 | 110.39 |
| 增量 256、一级优化 | 83.61 | 78.30 | 52.83 | 93.55 |
| 上行加 LLD | 62.18 | 57.77 | 41.61 | 84.34 |
| 增量 256、一级优化、关闭 LTO | 47.73 | 45.27 | 25.58 | 59.05 |
| **日常脚本参数，关闭 LTO 并用 LLD** | **36.13** | **34.44** | **16.23** | **48.84** |
| 同上，512 单元 | 38.14 | 34.61 | 17.29 | 50.72 |
| 同上，1024 单元 | 36.73 | 34.95 | 15.75 | 48.63 |

侧栏样本的 Release 本地 ThinLTO 耗时 78.29 秒，链接 18.32 秒。日常参数下链接 2.62 秒，LLVM_passes 仍耗时 22.40 秒。编译阶段有重叠，不能直接相加。提高到 512 和 1024 未稳定改善 UI 耗时。普通 UI 30 秒目标尚未达到。日常 EXE 约 259 MiB，正式版约 200 MiB。独立日常构建的主程序增量缓存约 452 MiB，另需依赖和构建目录空间。实际脚本无改动重跑 2.91 秒。

## 运行时观察

用同一份示例分别按正式配置和日常脚本参数构建，各跑一次。Markdown 为 2000 项列表，Windows 窗口在滚动与输入采样时均为活动状态。单位为毫秒。

| P95 | Release | 日常 |
| --- | ---: | ---: |
| 全量搜索后的帧 | 3.24 | 4.22 |
| 局部文字编辑帧 | 3.02 | 2.43 |
| 局部结构插入帧 | 4.38 | 3.05 |
| 滚动提交间隔 | 58.72 | 48.13 |
| 插入字符到下一次 present | 42.44 | 29.78 |

两版三组 Markdown 结构变化标记、投影节点计数一致，输入均提交 40 帧。单次结果受桌面调度影响，不能证明运行性能等价。示例只覆盖编辑器和帧调度，未覆盖 PDF、Canvas、AI 等完整工作流。

## 复测

在干净的源码版本执行。每次实验使用新的 Run 名称，先跑 release。脚本在 target 下复制源码，以目录联接引用依赖和资源，使用 git apply 只改副本。预留约 35 GiB 以上空间。单组超时后可加 `-Resume` 从已有 CSV 续跑。CSV 中 TotalCacheMiB 为所有组共用的增量目录累计大小。无改动时 Cargo 可能回放先前诊断，以实际 Compiling 行判断是否重新链接。

```powershell
foreach ($case in 'release','inc16','inc64','inc128','inc256','opt1','lld','off','offlld') {
    pwsh -NoProfile -File scripts/bench-compile.ps1 -Run trial1 -Case $case
    if ($LASTEXITCODE) { throw "构建失败 $case" }
}
pwsh -NoProfile -File scripts/bench-compile.ps1 -Run trial1 -Case offlld -Units 512
pwsh -NoProfile -File scripts/bench-compile.ps1 -Run trial1 -Case offlld -Units 1024
```

基准在 release 下用按包覆盖模拟候选配置，限制 `RUSTC_BOOTSTRAP` 到主二进制以采集 `-Ztime-passes`。日常和正式构建不需要该环境变量。首次实验复制过已有 release 缓存，部分依赖仍然重编，复测脚本直接使用独立缓存，均排除预热耗时。各组原始日志和 CSV 位于 `target/<Run>/<Case>/`。

运行时复测使用 `cargo rustc --locked --profile <profile> --example markdown_layout_bench` 或 `--example windows_frames --features frame-bench`。日常版追加脚本中 `--` 及其后的编译参数。构建后单独启动 `target/<profile>/examples/` 下相应程序，窗口环境参见 [Windows 帧调度基准](windows-frames.md)。
