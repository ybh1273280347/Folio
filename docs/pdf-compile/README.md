# PDF 编译边界基准

在仓库根目录分别执行 `pwsh -NoProfile -File scripts/bench-pdf.ps1 -Stage baseline`、`-Stage engine`、`-Stage viewer`，每个版本仅跑一轮。重复实验使用新的阶段名。脚本在 target/pdf-bench/baseline/source 保留固定的源码副本路径，与主项目共享 target 缓存，期间不要同时构建应用。测试副本含刻意改变行为的补丁，不可用于验收或发布。

每步先 cargo check，再用 scripts/fast-release.ps1 的 cargo rustc 参数加 -Ztime-passes 构建。预热后依次测无改动、侧栏保存延迟、关系图控件高度、PDF 矩形阈值、查看器侧栏阈值、内部中位数计算、公开 NormRect 字段顺序。补丁逐步叠加。CSV 中 Seconds 是命令墙钟秒数，MainSeconds 是主程序 rustc total（含链接），LinkSeconds 是 run_linker，Built 只列 Cargo 实际检查或编译的 folio-* 包。无改动时忽略 Cargo 重放的计时。原始日志在 target/pdf-bench/<阶段名>。

环境为 Windows GNU、rustc 1.100.1。基线为 7fb22a2e，使用默认并发。为了降低桌面负担，之后的脚本使用 BelowNormal 和 Cargo 两个作业。预热包含缓存差异，不参与比较。单次测量受并发、温度和桌面负载影响，耗时仅作观察。

第一阶段见 [engine.csv](engine.csv)。Workspace 和查看器改动复用引擎。修改引擎内部实现仍触发主程序构建。公开字段换序的快速构建从 62.27 秒增至 159.79 秒，其中主程序 rustc 占 147.29 秒，不能把新边界理解为下游免编译。
