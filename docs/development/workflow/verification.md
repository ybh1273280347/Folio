# 按改动范围验证

在仓库根目录选取相关命令。需要运行桌面程序时先看[构建与打包](build.md)。

## 编译与模块边界

```powershell
# 桌面编译检查
cargo check --locked --bin folio-gpui-prototype
cargo test --locked --test architecture_boundaries

# 文件、项目会话、设置迁移、公式、翻译和 Markdown 网页卡片
cargo test --locked --bin folio-gpui-prototype -- files:: model:: storage:: math:: translate:: markdown::embeds::
```

日常定向测试使用默认 `cargo test`。根目录 `Cargo.toml` 对 `readrs` 和三个图像依赖单独开启优化，避免 MinGW 链接 `readrs.dll` 时触发 `export ordinal too large`。升级这些依赖后，用默认配置运行一项主程序测试即可验证链接，`cargo check` 不覆盖此步骤。

## 编辑器与文档

修改 Markdown 内核时运行 `pwsh -NoProfile -File ./scripts/verify-markdown-editor.ps1`。性能改动加上 `-Benchmark`，同时检查长文档连续输入期间每次发布的快照。详见[编辑器内核防回归](../modules/MARKDOWN_SOURCE.md#编辑器内核防回归)。

```powershell
cargo test --manifest-path crates/folio-latex-core/Cargo.toml --target-dir target
cargo test --locked --bin folio-gpui-prototype annotations::tests
cargo test --locked --test fold_callouts
cargo test --locked --bin folio-gpui-prototype appearance_tests
cargo test --locked --bin folio-gpui-prototype char_count_tests
cargo test --locked --bin folio-gpui-prototype workspace::documents::
cargo test --locked --bin folio-gpui-prototype drawio::file::tests
cargo test --locked --bin folio-gpui-prototype canvas
```

## 属性、数据库、图谱与 AI

```powershell
cargo test --manifest-path crates/folio-properties/Cargo.toml --target-dir target --lib
cargo test --locked --bin folio-gpui-prototype -- markdown::frontmatter:: database::
cargo test --manifest-path crates/folio-graph/Cargo.toml --target-dir target --lib
cargo test --locked --bin folio-gpui-prototype graph::
node --test pi-host/test/graph-tools.test.mjs
node --test pi-host/test/canvas-tools.test.mjs
node --test pi-host/test/database-tools.test.mjs
node --test pi-host/test/drawio-plugin.test.mjs
cargo test --manifest-path crates/folio-rag/Cargo.toml --target-dir target
cargo test --manifest-path crates/folio-ai-tools/Cargo.toml --target-dir target
cargo test --locked --bin folio-gpui-prototype ai::rpc::tests
node --test pi-host/test/batch-tools.test.mjs pi-host/test/web-tools.test.mjs pi-host/test/startup-opt.test.mjs pi-host/test/startup-profile.test.mjs
```

独立 crate 可以用 `cargo test --manifest-path crates/<name>/Cargo.toml --target-dir target` 运行。宿主协议和工具的完整测试使用 `npm test --prefix pi-host`，流式协议、启动分段与原生工具基准分别使用 `node scripts/pi-host-stream-benchmark.mjs`、`node scripts/pi-host-startup-benchmark.mjs` 和 `node scripts/pi-native-tools-benchmark.mjs`。

## 桌面验收

共享文档保存、批注写回和大纲交互见[桌面验收步骤与样例](../acceptance/DOCUMENT_LIFECYCLE_ACCEPTANCE.md)。涉及 WebView、文件选区或 PDF 的改动，自动化通过后用独立的 `FOLIO_USER_DATA` 和临时文件走一次相关桌面入口。安装包和编译缓存留在本地，只提交运行所需资源、依赖清单和可复用的验证样例。
