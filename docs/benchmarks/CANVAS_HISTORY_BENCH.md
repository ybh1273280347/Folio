# 画布历史内存与耗时对照

基线为 `7d0b17ab`，使用 `36c548ff` 的完整元素快照。对照版本使用元素级写时复制。两者均保留 100 步。基准入口为 [canvas_history_bench.rs](../../examples/canvas_history_bench.rs)。

## 固定场景

场景包含 256 条手绘笔迹（每条 512 个点和 512 个宽度值）、256 段长文本（每段 6 KiB UTF-8）和一个矩形。连续记录 100 次，每次只平移矩形一个单位，再全部撤销、全部重做，断言两个终点的矩形坐标。每次运行使用新进程。

下表为同一台 Windows 机器的三次运行，使用 fast-release 配置。内存取第 100 步和第 0 步的进程 Private Bytes 差值，包含分配器开销。记录计时包括平移和绑定同步。所有计时均不包含采样握手。

| 指标 | 完整元素快照 | 元素共享快照 |
| --- | --- | --- |
| 私有内存增量（MiB） | 491.336 / 491.336 / 491.340 | 0.633 / 0.633 / 0.633 |
| 记录并移动 100 次（ms） | 210.76 / 241.06 / 217.95 | 1.36 / 1.39 / 1.42 |
| 撤销 100 次再重做 100 次（μs） | 15.5 / 19.3 / 9.4 | 21.9 / 11.6 / 17.2 |

## 结果与边界

局部改动时共享未修改的笔迹和文本，显著降低历史内存和记录耗时。撤销、重做仍交换整个场景，两组耗时范围重叠。每一步仍复制按图层排列的引用列表，复杂度为 O(元素数)。每个被写入的共享元素都会复制其完整内容，全选移动或反复修改同一条超长笔迹时收益有限。基准没有包含 GPUI 渲染、正文序列化、分屏同步或磁盘保存耗时。

路径迁移按共享对象的身份复用迁移结果，同一元素 ID 在不同历史版本中的位置和内容分别保留。画布 JSON 仍是 v2，引用共享只存在于内存。

## 在仓库根目录复现

使用 PowerShell 7。两个采样点由标准输入输出同步，不依赖固定等待时间。

```powershell
cargo build --locked --profile fast-release --example canvas_history_bench
if ($LASTEXITCODE) { throw '构建失败' }
$exe = (Resolve-Path target/fast-release/examples/canvas_history_bench.exe).Path
1..3 | ForEach-Object {
    $p = [Diagnostics.Process]::new()
    $p.StartInfo = [Diagnostics.ProcessStartInfo]::new($exe, '--sample')
    $p.StartInfo.UseShellExecute = $false
    $p.StartInfo.RedirectStandardInput = $true
    $p.StartInfo.RedirectStandardOutput = $true
    $p.StartInfo.CreateNoWindow = $true
    [void]$p.Start()
    if ($p.StandardOutput.ReadLine() -ne 'step=0') { throw '缺少初始采样点' }
    $base = $p.PrivateMemorySize64
    $p.StandardInput.WriteLine()
    if ($p.StandardOutput.ReadLine() -ne 'step=100') { throw '缺少最终采样点' }
    $p.Refresh()
    $delta = ($p.PrivateMemorySize64 - $base) / 1MB
    $p.StandardInput.WriteLine()
    $p.StandardOutput.ReadToEnd()
    $p.WaitForExit()
    if ($p.ExitCode) { throw '基准失败' }
    "private delta MiB=$delta"
    $p.Dispose()
}
```
