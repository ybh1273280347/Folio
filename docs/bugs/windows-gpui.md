# Windows 与 GPUI 平台边界隐蔽 Bug 经验

## 从资源管理器打开资料后，早先的独立文件消失

旧侧栏直接使用当前窗口的标签列表。冷启动只恢复最后一个标签，多个进程又会依次用自己的标签覆盖同一条会话。即使写入有文件锁，旧快照仍然会覆盖其他窗口新增的路径。

独立文件清单和窗口导航状态要分开维护。验证时先在两个进程分别打开不同文件，再让旧窗口切换标签并关闭，检查双方侧栏及重启后的清单。只看最后启动的窗口会漏掉旧窗口回写的问题。

## 1. Windows GUI 进程 panic 无日志、无 WER 静默闪退

### 现象与误导点
- **现象**：Release 版 `Folio.exe` 在渲染期间发生 Rust panic 直接退出，但：
  - `%APPDATA%\folio-gpui\crash-reports\gpui-window-panic.log` 不存在；
  - Windows Application 事件日志和 `%LOCALAPPDATA%\CrashDumps` 无当次崩溃记录；
  - 容易误以为是原生 C++/GPU 崩溃、系统杀进程或根本没有发生 Rust panic。

### 真实根因
1. **Windows 桌面应用使用 `#![windows_subsystem = "windows"]`**，无控制台 stderr，Rust 默认 panic 输出直接丢失。
2. **GPUI Windows 后端存在两个 `window_procedure`**：
   - `target/folio-gpui/crates/gpui_platform_windows/src/platform.rs`：仅负责隐藏的平台消息窗口；此前补丁（`ad28c3199`）只在这里加了 `catch_unwind` 与 `gpui-window-panic.log`。
   - `target/folio-gpui/crates/gpui_platform_windows/src/window.rs`：负责实际可见应用窗口（`Zed::Window`），所有 `WM_PAINT`、布局、绘制与 UI 回调都在这里运行，此处没有 `catch_unwind`。
3. 当 UI 渲染在 `window.rs::window_procedure` 内发生 panic 时，unwind 撞上 `extern "system"` FFI 边界直接由 Rust `panic_cannot_unwind` 终止进程，完全不会进入 `platform.rs` 的日志分支。

### 修复要点
- 在 [src/main.rs](../../src/main.rs) 启动入口通过 `std::panic::set_hook` 安装全局 panic hook，在转发默认 hook 之前，同步把时间戳、PID、线程名/ID、源码位置、panic payload 与 `Backtrace::force_capture()` 落盘并 `sync_all()` 到 `<data_directory>/crash-reports/panic.log`（默认 `%APPDATA%\folio-gpui\crash-reports\panic.log`）。
- panic hook 在 unwind 触达任何 FFI 边界或线程退出之前就会执行，因此不修改 GPUI fork 即可覆盖可见窗口 `WM_PAINT`、异步任务与后台工作线程的全部 Rust panic。

### 通用防线
- **排查 Windows 闪退先查 `%APPDATA%\folio-gpui\crash-reports\panic.log`**（以及 `FOLIO_USER_DATA` 对应目录）。
- 凡修改 `gpui_platform_windows` 窗口消息相关逻辑时，务必同时确认涉及的是平台隐藏窗口（`platform.rs`）还是可见业务窗口（`window.rs`）。

## 所有面板的 CJK 设置同时失效

- **现象**　切换回退字体和中西文比例后，面板文字、字宽都没有变化。
- **根因**　Folio 的 `theme::apply_settings` 已传入两项设置，但 Cargo 锁定的 GPUI 提交 `1e6f962e` 中，两个 setter 都是空实现。仓库里的 `vendor/gpui-pre` 有同名实现，却没有参与本次构建。
- **修复**　在 GPUI 字体解析时应用默认回退列表。DirectWrite 以缩放后的字号排版，字形保留该字号供绘制使用。设置变化时更新字体缓存版本。
- **验证**　从 `Cargo.lock` 确认实际源码版本。在安装宋体和微软雅黑的 Windows 上，在 GPUI 仓库运行 `cargo test -p gpui_platform_windows --lib cjk_settings_relayout -- --ignored`，验证同一窗口的实际字体、字号与行宽。
- 编写 panic hook 时内部绝不能再发生 panic（I/O 错误必须静默忽略），否则会触发 double panic 直接 abort。

## 2. 给共享按钮重复注册 hover 导致批注抽屉闪退

**现象与误导点。** 批注已成功写入正文和旁车文件，但打开含批注的抽屉时，Windows 窗口直接退出。`crash-reports/panic.log` 显示 `hover style already set`；没有批注时不会渲染删除按钮，不能用空抽屉排除这个问题。

**真实根因。** Markdown 和 PDF 抽屉的删除按钮从 `ui::control_sized` 取得已注册默认悬停样式的 GPUI 控件，又通过 `.hover(...)` 注册危险态样式。GPUI 在构造控件时断言每个元素只能设置一次悬停样式。

**修复与通用防线。** 用 `control_sized_with_hover` 在构造时传入危险态，保留共享按压反馈。自定义共享控件的交互态之前先确认构造器已注册哪些状态；桌面用例应实际打开有数据的抽屉并操作删除按钮，不只覆盖批注写入。

## 3. LaTeX 跳转定义时重入编辑器更新

**现象与误导点。** Ctrl 悬停能显示插图，点击引用却闪退。panic.log 记录的是编辑器实体 already being updated，章节引用也能触发。

**真实根因。** GPUI Kit 在编辑器更新期间同步调用 show_document。Folio 的 open_source_at_line 会打开文件并调用 jump_to_document_line，同文件定位会再次更新源编辑器。只验证标签解析无法覆盖这个调用时序。

**修复要点。** 在 src/latex/lsp.rs 识别内部 URI 后立即返回已处理，通过 window.defer 在当前更新结束后打开文件并定位。验收分别点击同文件图引用与跨文件章节引用，核对目标文件、行号和高亮。

**通用防线。** 接入编辑器同步回调时，沿宿主调用链检查是否会再次访问当前实体，尤其注意打开已存在的标签页和切换焦点。
