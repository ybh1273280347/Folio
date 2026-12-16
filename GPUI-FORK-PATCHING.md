# Folio Fork 补丁维护规范

这份文档是修改 GPUI 相关代码时的操作入口。目标是让每一次 Folio 改动都保留上游来源、职责边界和可重放的提交关系，避免再次把 Fork 代码复制回 `vendor/` 本地快照。

## 维护边界

| 行为 | 代码归属 | 修改位置 |
| --- | --- | --- |
| GPUI Kit 公开 host API 的兼容 | 共享上游层 | [ybh1273280347/gpui-kit](https://github.com/ybh1273280347/gpui-kit) 的 `folio/v1.0` 或后续版本分支 |
| 绘制捕获、路径、图片、字体、平台输入和帧生命周期 | GPUI runtime | [ybh1273280347/gpui](https://github.com/ybh1273280347/gpui) 的 `folio/v0.3.0` 或后续版本分支 |
| Markdown 文档模型、编辑事务、裁剪、表格和脚注 | Folio 自有编辑器 | `vendor/gpui-kit-markdown-editor`（已自 `ybh1273280347/gpui-kit-markdown-editor` `folio/1.0` `@ d8b28b3` 收编至主仓库本地维护） |
| 终端协议与 GPUI Kit 宿主适配 | 独立组件加 Folio adapter | [ybh1273280347/gpui_xterm](https://github.com/ybh1273280347/gpui_xterm) 的 `folio/1.0` 或后续版本分支 |
| PDF 产品逻辑、批注、书签和页面虚拟化 | Folio 自有产品模块 | 当前 `vendor/gpui-pdf`，稳定后并入 Folio PDF 核心目录 |

## 修改前先判断归属

1. 公开 host API 缺失、类型不一致或需要组件层兼容时，修改 `gpui-kit` Fork。
2. 绘制、图像、字体、Windows OLE、DirectWrite、D3D、VSync 和帧调度行为属于 runtime 时，修改 `gpui` Fork。
3. Markdown 文档结构、编辑规则、撤销、序列化、批注定位和视口裁剪属于 editor 时，直接修改主仓库 `vendor/gpui-kit-markdown-editor`。
4. 终端的宿主输入、尺寸同步和 GPUI Kit 适配属于 xterm adapter 时，修改 xterm Fork。
5. 应用工作区上下文、持久化、面板协调和产品交互属于 Folio 时，修改主仓库 `src/`。

当依赖源码可编辑且行为属于依赖生命周期时，不在主仓库增加 wrapper、全局 installer、运行时注入或 monkey patch。先把定义和调用放回拥有它的 Fork，再由 Folio 消费公开接口。

## 每次补丁的标准流程

### 1. 从上游建立可追踪基线

Fork clone 应同时保留两个远端。

```powershell
git clone https://github.com/ybh1273280347/gpui.git
Set-Location .\gpui
git remote add upstream https://github.com/zed-industries/zed.git
git fetch upstream --tags
git switch -c folio/v0.3.0 <upstream-commit-or-tag>
```

`gpui-kit` 和 xterm 使用相同的流程。`origin` 指向 Folio Fork，`upstream` 指向原始项目。不要从 Folio 主仓库的 `vendor/` 目录重新初始化一个没有上游历史的仓库。`gpui-kit-markdown-editor` 作为 Folio 自有深度定制编辑器已收编到 `vendor/gpui-kit-markdown-editor`，随主仓库直接提交维护。

### 2. 一次只解决一个边界

先在版本基线分支上创建职责明确的补丁分支。

```powershell
git switch -c fix/runtime-capture
git add crates/gpui/src crates/gpui_platform_windows/src
git commit -m "fix(runtime): 保持 Folio 文档捕获边界"
git push -u origin fix/runtime-capture
```

推荐使用以下提交类型。

- `fix(runtime)` 处理 GPUI runtime 公共 API 和生命周期
- `fix(windows)` 处理 Windows 输入、DirectWrite 和平台事件
- `fix(editor-host)` 处理 GPUI Kit host 兼容入口
- `fix(adapter)` 处理 editor 或 xterm 的宿主适配
- `chore(sync)` 只更新上游基线或依赖 revision

每笔提交都应该能回答三个问题。它基于哪个上游 commit，它拥有哪个行为，它由哪个消费者验证。

### 3. 在 Fork 中验证并推送

先运行被修改 crate 的定向检查，再推送 Folio 分支。

```powershell
cargo check --locked -p gpui -j 2
cargo check --locked -p gpui_platform_windows -j 2
git diff --check
git push origin folio/v0.3.0
```

`gpui-kit` host 改动至少运行以下检查。

```powershell
cargo check --locked -p gpui-base --features gpui-pre -j 2
```

不要只在主仓库的 Cargo cache 中修改源码。Cargo cache 只能用于编译验证，不能作为提交来源。

### 4. 主仓库只记录 Git revision

修改 Fork 后，在 Folio 主仓库更新 `Cargo.toml` 的 Git URL 和短 revision，然后让 Cargo 更新 `Cargo.lock`。

```toml
gpui-kit = { git = "https://github.com/ybh1273280347/gpui-kit.git", rev = "<commit>", ... }
gpui_xterm = { git = "https://github.com/ybh1273280347/gpui_xterm.git", rev = "<commit>" }
gpui-kit-markdown-editor = { path = "vendor/gpui-kit-markdown-editor", default-features = false }
```

GPUI runtime 是 workspace 家族。`gpui`、platform、renderer、scheduler、shared string、util、HTTP client、refineable、宏和 sum tree 必须指向同一个 GPUI Fork revision。不能只更新 `gpui` 一个 crate。

更新后检查锁文件的 `source` 是否指向同一个 Git URL 和 revision。

```powershell
cargo check --locked --bin folio-gpui-prototype -j 2
```

主仓库不再使用 xterm 的本地 `path` 依赖；`gpui-kit-markdown-editor` 已收编为本地 `vendor/gpui-kit-markdown-editor` 路径依赖。发行脚本通过 Cargo package metadata 或仓库中明确保存的许可证文件取得第三方许可证，不能重新依赖被删除的旧 GPUI / xterm 本地源码目录。

### 5. 记录可回滚点

提交主仓库前保留以下信息。

- Fork 分支名
- 上游基线 commit 或 tag
- Folio patch 提交列表
- Cargo.toml 中使用的 revision
- Cargo.lock 中的完整 commit SHA
- 定向编译结果
- 尚未完成的桌面行为验收

如果新 revision 破坏行为，先把主仓库 revision 回退到上一个已验证 commit。不要把旧源码复制回 `vendor/` 作为临时修复。

## 明确禁止的操作

- 在 `vendor/gpui-pre` 或 `vendor/gpui-pre-windows` 上直接添加新的 Folio runtime patch
- 把 Git Fork checkout 复制成新的本地快照后继续开发
- 把编辑器或 PDF 产品逻辑写进 `gpui-base`
- 只修改 `gpui` 而不更新完整 runtime workspace family
- 只修改 `Cargo.toml` 不更新 `Cargo.lock`
- 把 `gpui_xterm` 重新改回本地 `path` 依赖，或把 `gpui-kit-markdown-editor` 迁回外部 Git Fork 依赖
- 在应用层增加 wrapper 来绕过可以在 Fork 生命周期中直接修复的行为
- 在没有上游远端和基线 commit 的仓库里提交 Folio patch

## CI 红线

`scripts/verify-gpui-fork-policy.ps1` 检查依赖来源、锁文件 revision、维护文档和旧快照路径。`.github/workflows/gpui-fork-policy.yml` 在相关 PR 和分支推送中运行它，并执行锁定的 Folio 编译检查。

本地可以先运行同一份检查。

```powershell
pwsh -NoProfile -File .\scripts\verify-gpui-fork-policy.ps1
```

如果确实需要修改旧快照，只能先修改维护方案和 CI 规则，再单独提交原因、迁移目标和删除时间。普通功能 PR 不允许绕过这些红线。

