# GPUI Kit 1.0 维护边界

这份文档记录 Folio 从 GPUI Kit 0.12 迁移到 1.0 后的源码归属、Fork 关系和同步入口。1.0 的正式基线是 `gpui-kit v1.0.0`，其中匹配的 GPUI 引擎版本是 `gpui v0.3.0`。

## 结论

Folio 不再把所有 `vendor/` 目录当成同一种依赖维护。

| 代码 | 归属 | 1.0 之后的维护方式 |
| --- | --- | --- |
| `gpui-kit`、`gpui-base`、`gpui-component`、assets 与宏 | 上游共享代码，Folio 只保留少量兼容补丁 | 使用 [Folio gpui-kit Fork](https://github.com/ybh1273280347/gpui-kit)。上游同步先更新基线，再重放 Folio 兼容提交。 |
| `gpui` runtime | Folio 必须维护的核心 Fork | 定制提交统一合入 [Folio gpui Fork 的 folio/v0.3.0 分支](https://github.com/ybh1273280347/gpui/tree/folio/v0.3.0)。绘制捕获、矢量 SVG、字形与图片记录、外部文本拖入、Windows 文本系统和帧调度属于这个 Fork 的生命周期边界。 |
| `gpui-pre-windows` 的 Folio 改动 | `gpui` runtime 的 Windows 平台实现 | 随 GPUI Fork 的平台代码一起提交。不要再在 Folio 主仓库保留一个独立的旧 `gpui-pre-windows` 快照。 |
| `folio-markdown-editor` | Folio 自有编辑器 | 已从 [Folio editor Fork](https://github.com/ybh1273280347/gpui-kit-markdown-editor) 的 `folio/1.0`（收编基线提交 `d8b28b3`）收编为内部工作区 crate `crates/folio-markdown-editor`（库名保留 `markdown_editor`），随主仓库直接维护。它承载真实 Markdown 文档模型、编辑事务、投影、视口裁剪、表格、脚注、批注定位和 Folio 交互，只消费 `gpui-kit` 的公开 host API 与 `folio-ui`。 |
| `src/pdf/`（原 `gpui-pdf`） | Folio 自有产品模块 | 已并入主程序 `src/pdf/`（移除未启用的表单模块），选区、批注、导航、书签、页面虚拟化和 Folio 视觉语言均由 Folio 直接维护，不再作为独立 vendor crate。 |
| `gpui-xterm` | 外部独立组件，Folio 有宿主适配 | 使用 [Folio xterm Fork](https://github.com/ybh1273280347/gpui_xterm) 的 `folio/1.0` 分支，当前提交是 `72e33d1`。通过上游 commit 加 Folio adapter 提交维护，升级只处理终端协议、GPUI Kit API 和宿主输入边界。 |
| `latex-rust` | 外部独立组件 | 与 GPUI Kit 同步无关，按自身上游版本维护。 |

## 为什么 0.12 的同步成本会失控

0.12 时代的本地改动同时落在三个不同层次。

1. `gpui-base` 里混入了 Markdown 解析、文本标记、流式绘制、导出捕获、输入框后台换行和外部文本拖入。
2. `gpui-pre` 与 `gpui-pre-windows` 里混入了 GPUI runtime、Windows D3D、DirectWrite、IME、VSync、设备恢复和图像资源生命周期。
3. Markdown 编辑器与 PDF 模块又直接依赖这些非公开扩展，因此上游版本变化会同时触发 crate API、渲染行为、平台行为和导出行为的连锁冲突。

这种结构把真正属于 Folio 的功能伪装成上游 crate 的局部修改。每次同步都必须先恢复整套隐含契约，再判断哪些变化来自上游，摩擦会随版本分叉累积。

## 1.0 的目标结构

```text
Folio application
├── gpui-kit Fork, 1.0 family and small host compatibility patch
├── gpui Fork, 0.3.0 runtime and Folio rendering/platform patch queue
├── folio-markdown-editor, internal Folio-owned document editor (crates/folio-markdown-editor)
├── src/pdf/, Folio-owned PDF pane and renderer module
└── gpui-xterm Fork, independent component with a small host adapter
```

`gpui-kit` Fork 只保存与公开 host API 相关的少量兼容代码。当前提交补回了外部编辑器需要的 `TextMark.color`、轻量 block index 的 `FlowPosition::from_prev` 和 inline atom bounds 查询。它没有把 Folio 的长文档优化、PDF 捕获或应用交互重新放回共享 Base。

`gpui` Fork 负责无法通过 Kit 或编辑器层替代的运行时能力。它需要以独立提交维护 `VectorPaint`、`Window::capture_vectors`、文档遮罩、矢量 SVG、图片与 glyph 记录、外部文本拖入、Windows DirectWrite 字体数据、字体回退配置和帧调度补丁。绘制捕获是这次迁移的第一优先级，因为 Markdown PDF、公式和 Mermaid 都以它为出口。

## 同步工作流

每次上游更新按以下顺序推进。

1. 在每个 Fork 添加 `upstream`，从上游 tag 或指定 commit 建立新的 `folio/<version>` 分支。
2. 在 `gpui-kit` 与 `gpui` Fork 中建立对应的正式版本基线分支。
3. 先提交各 Fork 的上游基线同步，再按职责拆分 Folio patch。每个提交只解决一个边界，例如 renderer capture、Windows text input、editor host compatibility 或组件宿主适配。
4. 在 Folio 主仓库只更新各 Fork 的 Git revision。Cargo 不再通过本地 path 依赖替代这些 Fork。
5. 先运行 crate 级编译和 host API 测试，再运行 Folio 的 Markdown 编辑、PDF 导出和 Windows 输入定向验证。
6. 保留上一个可运行 revision。新 revision 的行为验收完成后才删除旧的同步分支。

Fork 的提交关系应保持为以下形式。

```text
upstream tag
    │
    └── Folio baseline branch
            ├── fix(runtime): ...
            ├── fix(windows): ...
            └── fix(editor-host): ...
```

这样下一次同步只需要解决 upstream baseline 与 Folio patch 提交之间的冲突，不需要从一个混合快照重新猜测源码来源。

## 当前验证状态

主仓库当前固定使用以下来源与 Git revision。

- `gpui-kit` Fork `47ee7c45`（`folio/v1.2.0`，上游 [v1.2.0](https://github.com/longbridge/gpui-kit/releases/tag/v1.2.0) `418ca938`，上一版 `c86b958f`）
- `gpui` runtime Fork `c42be9a4`
- `folio-markdown-editor` 内部 crate：`crates/folio-markdown-editor`（收编自 `folio/1.0` `@ d8b28b3`）
- xterm Fork `72e33d1`

1.2.0 在上游标签上重放 Folio 补丁。流式解析使用上游共享链接定义，保留尾部替换与 CJK 强调修复。同步测量使用全文替换。注入语言查询使用上游注册表缓存，编译仍走 Folio 的 tree-sitter-highlight 配置。独立的 `gpui-webview` 继续使用 crates.io 1.0.0。

### 1.0 历史验证记录

`cargo check --locked --bin folio-gpui-prototype -j 2` 已通过，验证范围覆盖 GPUI workspace、GPUI Kit 1.0、Markdown editor、xterm、PDF 和 Folio application 的编译链接。`gpui` Fork 已把矢量绘制捕获、路径边界、图片字节复制、外部文本事件、Windows OLE 文本读取和 DirectWrite 字体导出放回 runtime 生命周期。`gpui-kit` Fork 已提供 Markdown AST、编辑器 host、输入框兼容入口、内联对象兼容入口和平滑光标设置入口。

本次兼容补丁将可编辑脚注交给 host 的 AST 插件，保留只读视图的原生编号路径；同时恢复 HTML 前景色标记、CJK 标点强调，并让流式引用定义参与整篇解析。Fork 的 557 项文本测试、Folio 全量常规测试和流式行为基准通过。桌面交互、PDF 实际导出、Windows 外部文本拖入和 DirectWrite 字体导出尚未完成运行时验收。输入框后台换行与部分流式视觉扩展目前保留 1.0 的兼容入口，仍需按 Folio 代表文档做行为确认。

## 禁止回退的做法

- 不把新的 Folio runtime patch 复制回 `vendor/gpui-pre` 快照。
- 不在应用层添加 wrapper 去绕过一个可以直接在 GPUI Fork 生命周期中修复的行为。
- 不把 Markdown 编辑器或 PDF 的产品逻辑继续写进共享 `gpui-base`。
- 不用 Cargo 本地 path patch 代替已经创建的 GitHub Fork revision。

