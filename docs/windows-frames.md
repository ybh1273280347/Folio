# Windows 帧调度基准

基线为 Folio `1e027f4a`、GPUI `cc3aac0e`、gpui-kit `2447cd92`。阶段 0 的 GPUI `4a170716` 仅增加可选计数。参考 [NSH #6660](https://github.com/longbridge/nsh/pull/6660)。本轮不涉及批量删除。

## 复现

在 Windows 可交互桌面，启用系统动画，保持窗口可见，鼠标移出窗口，关闭 FPS 叠加层。各阶段用相同的 test profile、同一台机器与相同场景顺序。构建完成后单独启动，避免将编译时间计入样本。

```powershell
cargo build --locked --profile test --example windows_frames --features frame-bench
& .\target\debug\examples\windows_frames.exe
```

窗口为 960 × 640 逻辑像素。真实 BlockEditor 使用 300 组标题和段落，运行状态复用 Folio 的 loading 模块。每场景预热 600 ms，静止阅读采样 30 秒，输入为每次间隔约 100 ms 的 40 次编辑，其余场景各采样 4 秒。滚动场景按时间推进偏移量，每帧请求下一帧。10 Hz 用独立 SVG 场景动画校验平台节流。mixed 同时显示呼吸文字及转圈图标。

原始 CSV 中 vsync 为同步等待返回次数，redraw 为同步线程主动调用 RedrawWindow 次数，paint 为 WM_PAINT 分发数，request 为 GPUI 帧回调数，draw 和 present 分别在 Window::draw 和 Window::present 入口计数。系统可合并失效区域或另外派发 WM_PAINT。cpu_ms 是进程用户态和内核态 CPU 时间之和，包含后台线程。gap95/99 表示提交间隔分位数，edit95 从调用编辑器插入字符到下一次进入 present，单位均为毫秒。无样本时输出 0。该指标不含键盘、IME、DWM 和屏幕扫描延迟。

这是原生窗口微基准，输入和滚动由程序驱动。CPU 时间受系统调度影响，先比较事件数，再结合提交间隔和延迟判断。每阶段保留一次完整运行，不把单次差异当作稳定的功耗或流畅度结论。

## 阶段 0 · [基线](windows-frames-0.csv)

初测阶段 1 时，未改动的旋转与全速滚动也都只有 120 次 draw，符合后台 30 FPS 限制，无法归因给呼吸限帧。弃用初测对比。正式基准仅对测试窗口设 inactive_frame_interval=None，记录采样开始的 active，并将聚焦移到 caret 场景，隔离输入延迟和光标动画。生产设置不变。

本机空闲约 165 Hz。静止 30 秒收到 4926 次帧回调，实际绘制 0 次。10 Hz 场景 658 次回调、41 次提交、0 次 draw。最小化 662 次 paint，未进入 GPUI 帧回调。连续呼吸和旋转分别触发 571、508 次 draw。输入 P95 13.88 ms。mixed 样本同步次数偏低，不能直接拿它的 CPU 时间计算收益。caret 观察聚焦后的更新，不能仅凭 draw 次数判断闪烁视觉效果。

## 阶段 1 · [文字呼吸上限 24 FPS](windows-frames-1.csv)

保留 1200 ms 周期和原透明度曲线。pulse 从 571 次 draw 降到 76 次，CPU 4015.62 → 406.25 ms。定时器加下一次绘制的实际速率约 19 FPS，P95 间隔 61.61 ms，24 FPS 是上限。此时仍有 660 次帧回调。mixed 的不限帧旋转继续触发 661 次 draw，单独限制呼吸对混合场景无效。

## 阶段 2 · [SVG 场景旋转](windows-frames-2.csv)

gpui-kit `9cc70cfd` 在 Icon 转为 Svg 时传递 TimedTransformation。AI 和知识库共七处，保留 850/900 ms 周期，使用共享时钟和 30 FPS 上限。图标重新挂载时跟随当前相位。测试图标改用同一入口，采样和负载不变。

相对阶段 1，spin 的 draw 661 → 4，present 661 → 122，CPU 2875 → 78.12 ms。mixed 的 draw 661 → 80，present 159 次，文字变化也会提交画面。spin 的 request 仍有 661 次，空闲仍有 4909 次。typing 和 caret 开始时窗口失焦，不能用这轮判断光标是否正常。滚动 P95 从 7.87 升至 8.74 ms，没有证据表明场景动画加快了滚动。
