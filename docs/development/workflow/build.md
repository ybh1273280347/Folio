# Windows 构建与打包

以下命令均在仓库根目录执行。首次使用先准备所需环境，日常改动直接跳到[快速构建](#快速构建)。

## 环境

1. **操作系统**：Windows 10 / 11（x86_64）。
2. **Rust 工具链**：`edition = 2024` 需 Rust 1.85+；构建脚本把链接器设为 `gcc`，因此必须安装 **GNU 工具链（`stable-x86_64-pc-windows-gnu`）与 MinGW-w64**（`gcc` 在 `PATH` 中），MSVC 工具链不适用。
3. **WebView2 Runtime**：HTML 预览与离线 draw.io 绘图面板依赖系统 WebView2（Win11 通常已内置），打包脚本会一并带上 `WebView2Loader.dll`。
4. **TeX Live**（可选）：整篇 `.tex` 编译需要本机 TeX Live；可选安装 `texlab` 增强补全、悬停与跳转（未安装时使用内置纯 Rust 内核）。纯 Markdown 编辑、预览与 PDF 导出无需安装。
5. **AI 助手**（可选功能、打包必需）：系统 `node >= 22.19.0` 在 `PATH` 中，`uv` 可用（`uv venv --python 3.12` 准备隔离的网页抓取环境）；运行时须保留系统 Node 与创建虚拟环境用的 Python 基础解释器。先运行 `scripts/setup-ai.ps1`，否则 AI 面板会提示宿主依赖未安装，`package.ps1` 也会拒绝打包。
6. **文档选页渲染**（可选）：Word / PPT 的选页预览需要本机 Microsoft Office；运行 `scripts/install-document-renderers.ps1` 把脚本装入 Magpie 技能库（默认 `%USERPROFILE%\.config\magpie\library\skills`）。
7. **本地知识库**（可选）：向量和重排需要自行准备兼容 `llama-server` 与 Qwen3-Embedding / Reranker GGUF 模型。扫描 PDF 精修和聊天文档 OCR 直连 PaddleOCR-VL Jobs API，可在「设置 → API 服务」配置 Token，也可沿用本机 Pi 的 PaddleOCR AI Studio Token。仓库只内置 tokenizer 与许可证，不打包模型权重。纯关键词检索和 PDF 快速解析无需配置这些服务。
8. **draw.io 资源**使用仓库内置的 `resources/drawio/`。升级流程见[渲染与导出](../../../ARCHITECTURE.md#修改渲染或导出)。

```powershell
# 安装 AI 宿主依赖（AI 面板或打包前必须）；-InstallBrowser 安装动态抓取用的 Chromium
.\scripts\setup-ai.ps1
# 可选：安装 PDF/Word/PPT 选页渲染脚本到本机 Magpie 技能库
.\scripts\install-document-renderers.ps1
```

## 快速构建

```powershell
# Windows GNU 日常开发和端到端验收默认使用快速构建（首次需编译依赖）
pwsh -NoProfile -File .\scripts\fast-release.ps1 -Run

# 准备独立验收包时只构建，不启动
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

**端到端验收**默认使用 `target\fast-release\folio-gpui-prototype.exe`。准备独立验收包时，一并复制同目录的 `WebView2Loader.dll`，并按验收场景附上所需资源和样例。快速构建脚本仅为主程序关闭 ThinLTO 并使用 Rust 自带的 LLD，直接运行 `cargo run --profile fast-release` 不包含这两项优化。

构建参数、缓存与复测数据见[编译耗时](../../benchmarks/fast-release.md)。按改动范围选择[验证命令](verification.md)。

## 正式发布

性能测量使用 `cargo build --release` 的产物。正式发行包和发行包验收使用 `scripts/package.ps1`。打包脚本不会运行测试。

```powershell
# 验证正式版行为或性能时以 Release 运行（产物 target\release\folio-gpui-prototype.exe）
cargo run --release

# 一键：编译 + 打包 + 建桌面快捷方式 + 注册文件关联 + 启动
.\编译并更新桌面.cmd

# 生成发行包并更新稳定目录（可加 -Launch 启动、-SkipBuild 跳过编译）
pwsh -NoProfile -File .\scripts\package.ps1

# 启动稳定目录中的 Folio（参数透传，如 --open <path>）
.\启动 Folio.cmd
```

`scripts/package.ps1` 会把可执行文件、`WebView2Loader.dll`、图标、字体与许可证打包到带时间戳的 `dist\releases\Folio-<时间>\`，同时更新稳定目录 `dist\Folio\`，并在桌面创建“Folio GPUI”快捷方式。它还会把 `pi-host/`（含 `node_modules`、`.venv` 与内置技能）和 `drawio/` 离线资源复制到发布与稳定目录，因此打包前必须先跑 `setup-ai.ps1` 并确保 `resources/drawio/` 存在（缺失则拒绝打包）；`-KeepRunning` 可在 Folio 仍运行时跳过关闭检查。文件关联只注册当前用户，可用 `scripts/register-file-associations.ps1 -Unregister` 撤销。
