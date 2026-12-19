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

## 阶段 3 · Windows 按需重绘

GPUI `1d27087d` 将窗口失效、下一帧请求和场景动画期限接入 Windows 的 VSyncProvider。等待线程仍按桌面频率检查设备和可见性。不可见窗口跳过主动失效，恢复显示时立即安排首帧。每个窗口只保留最早期限。场景动画沿用 FramePacer 的相位和容差，普通输入、强制重绘、重入重试及触控板手势可提前唤醒。其他平台沿用原调度方式。

[首次结果](windows-frames-3-first.csv) 中静止回调已归零，10 Hz 也只有 40 次回调，但 pulse 的 75 次提交有 150 次回调，mixed 的 152 次提交有 533 次回调。帧内读取电源状态时，App::flush_effects 仍可看到本帧未处理的 dirty，再次安排下一帧。纯场景动画遇到过早请求还会进入节流重试。

GPUI `c42be9a4` 合并处理当前帧期间的 schedule_frame，由 frame_waker 负责唤醒尚未完成的工作。真实视图失效、重入与手势续帧仍可独立唤醒。[复测](windows-frames-3.csv) 中 pulse 的 77 次提交对应 77 次回调，mixed 的 153 次提交对应 153 次回调。重复唤醒减少，pulse 的 CPU 时间却从 187.50 增至 421.88 ms，未能证实这次合并单独降低了 CPU 时间。

### 同一基准的阶段对比

| 指标 | 0 基线 | 1 呼吸 | 2 旋转 | 3 按需重绘 |
|---|---:|---:|---:|---:|
| 静止 30 秒 request | 4926 | 4950 | 4909 | 0 |
| 静止 CPU ms | 765.62 | 781.25 | 625.00 | 46.88 |
| 10 Hz request / present | 658 / 41 | 663 / 40 | 662 / 40 | 40 / 40 |
| 呼吸 request / draw | 571 / 571 | 660 / 76 | 661 / 76 | 77 / 77 |
| 旋转 request / draw / present | 508 / 508 / 508 | 661 / 661 / 661 | 661 / 4 / 122 | 120 / 0 / 120 |
| 混合 request / draw | 299 / 299 | 661 / 661 | 660 / 80 | 153 / 77 |
| 最小化 paint | 662 | 660 | 662 | 0 |
| 滚动 present | 406 | 656 | 637 | 616 |
| 滚动间隔 P95 / P99 ms | 13.25 / 14.49 | 7.87 / 9.38 | 8.74 / 10.64 | 8.86 / 11.05 |
| 编辑 P95 ms | 13.88 | 10.67 | 12.58 | 12.16 |

阶段 3 静止时仍有 4952 次同步等待返回。变化集中在 UI 线程。滚动保留不限帧路径，阶段 3 相对阶段 2 少提交了 21 帧，间隔略增。编辑 P95 未超过基线，但阶段 2、3 的输入样本开始时窗口失焦，不能据此宣称交互延迟改善。全程未对功耗、真实触控板或屏幕实际显示时间做测量。

### 补充验证

上表各阶段均使用 GPUI 默认 DirectComposition 配置。Folio 的 src/main.rs 显式设置 `GPUI_DISABLE_DIRECT_COMPOSITION=true`。在同一终端设置 `$env:GPUI_DISABLE_DIRECT_COMPOSITION = 'true'` 后，再运行同一阶段 3 二进制得到[补充样本](windows-frames-3-folio.csv)。静止 30 秒收到 1 次回调，10 Hz 收到 40 次，旋转提交 120 次、0 次 draw，混合提交 153 次、76 次 draw。滚动提交 662 次，P95 / P99 为 7.84 / 9.06 ms。40 次编辑提交 40 次，P95 为 10.47 ms。这轮只检查最终实现，不参与跨阶段比较。

Folio 主程序用 `cargo build --locked --offline --profile test --bin folio-gpui-prototype` 构建，未开启计数。GPUI 通过 6 项定向测试，覆盖刷新率、停顿后的节奏、帧需求唤醒、挂起回调、空闲后恢复以及帧内新回调。未验证真实触控板、设备丢失、跨虚拟桌面和多窗口场景。

### 版本对应

| 阶段 | Folio | GPUI | gpui-kit |
|---|---|---|---|
| 0 | `df10668f`，正式口径 `1ced5048` | `4a170716` | `2447cd92` |
| 1 | `2fc698ea` | `4a170716` | `2447cd92` |
| 2 | `ac7f00ca` | `4a170716` | `9cc70cfd` |
| 3 | 本次 Cargo.lock | `c42be9a4` | `9cc70cfd` |

跨机器复现需要两个 fork 的对应提交可供 Cargo 获取。基准计数由可选 feature 开启，普通构建不采集。
