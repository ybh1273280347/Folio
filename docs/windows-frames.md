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

本机约 165 Hz。静止 30 秒收到 4945 次帧回调，实际绘制 2 次。10 Hz 场景 660 次回调、41 次提交、0 次 draw。最小化 662 次 paint，未进入 GPUI 帧回调。连续呼吸和旋转分别触发 648、626 次 draw。输入 P95 14.97 ms。caret 是输入结束后的编辑器静置观察，基线未观察到周期性绘制，不能据此证明光标闪烁正常。
