# Folio 所见即所得脚注交接

## 目标

本任务的目标是把脚注接入 Folio 的 Markdown 所见即所得编辑器。

用户需要在编辑器正文中看到脚注编号，在文末看到脚注内容，点击编号可以跳到脚注，点击返回标记可以回到对应正文引用，并且能够直接编辑脚注正文。保存后仍然生成稳定的 Markdown 脚注语法。

目标入口是仓库维护的 `gpui-kit-markdown-editor` 和 Folio Markdown 编辑面板。只读 Markdown 渲染、AI 消息、批注卡片和其他 `TextView` 路径不属于本任务范围。

## 当前已有能力

当前代码已经具备这些基础能力。

- Markdown 解析库可以产生 `FootnoteReference` 和 `FootnoteDefinition` 节点。
- `gpui-base` 的 `LinkMark.identifier` 可以保留脚注标识。
- 编辑器导入时会保留脚注引用和定义的源码片段。
- 编辑器 round-trip 测试覆盖脚注源码保存、多段脚注和嵌套容器。
- 选区源码映射已经覆盖脚注引用语法。
- 流式 Markdown 解析已经知道脚注定义会影响前文解析。

当前所见即所得编辑器仍把脚注视为源码片段。脚注没有进入编辑器块模型，也没有显示编号、文末区域和双向导航。

## 本轮错误方向及回滚结果

本轮曾经把 GPUI Kit 0.13 的只读 `gpui-base TextView` 脚注实现迁入 `vendor/gpui-base`，并修改了只读 TextView 的滚动和测试路径。这条路线与用户目标无关，已经全部回滚。

本轮曾经修改的文件已经恢复到任务开始时的状态。

- `FOLIO_FOOTNOTES.md`
- `src/markdown/pane.rs`
- `vendor/FOLIO-PATCHES.md`
- `vendor/gpui-base/src/text/document.rs`
- `vendor/gpui-base/src/text/format/html.rs`
- `vendor/gpui-base/src/text/format/markdown.rs`
- `vendor/gpui-base/src/text/inline.rs`
- `vendor/gpui-base/src/text/node.rs`
- `vendor/gpui-base/src/text/state.rs`

当前分支是 `codex/feat-footnotes-textview`。本轮没有提交，也没有推送。

## 正确的代码入口

### 导入

`vendor/gpui-kit-markdown-editor/src/import.rs` 的 `preserve_source_extensions` 注册了 `SourceAtom`。

- `Node::FootnoteReference` 目前进入 inline source atom。
- `Node::FootnoteDefinition` 目前进入 block source atom。
- 这段逻辑保证源码不丢失，也阻止脚注进入正常编辑块模型。

脚注实现应该直接修改这个编辑器拥有的导入边界。保留原始源码范围，同时把脚注语义导入编辑模型。

### 编辑器模型

主要入口如下。

- `vendor/gpui-kit-markdown-editor/src/kind.rs` 定义 `BlockKindData`。
- `vendor/gpui-kit-markdown-editor/src/document.rs` 管理稳定 `BlockId`、父子关系、revision 和文档顺序。
- `vendor/gpui-kit-markdown-editor/src/direct.rs` 把编辑模型投影为 `BlockNode`。
- `vendor/gpui-kit-markdown-editor/src/serialize.rs` 把编辑模型写回 Markdown。
- `vendor/gpui-kit-markdown-editor/src/host.rs` 管理顶层块增量序列化。
- `vendor/gpui-kit-markdown-editor/src/state.rs` 管理编辑状态、投影和导航状态。
- `vendor/gpui-kit-markdown-editor/src/element.rs` 管理可视块、布局和滚动。
- `vendor/gpui-kit-markdown-editor/src/command.rs` 管理编辑、删除、插入、撤销和块结构操作。

### Folio 面板

- `src/markdown/pane.rs` 创建和管理 `BlockEditorState`，负责保存、源码模式和文档跳转。
- `src/markdown/pane/view.rs` 组合可视编辑器和面板布局。
- `src/markdown/pdf.rs` 是 PDF 输出接入点。编辑器脚注模型稳定后，再决定是否把脚注区域接入完整文档 PDF 布局。

## 建议实现顺序

### 第一阶段建立脚注模型

增加脚注引用、脚注定义和引用关系的数据。

- 脚注稳定源码标识。
- 脚注显示编号。
- 一个脚注的多个正文引用。
- 引用在正文中的源码范围。
- 定义在源码中的范围。
- 定义内部的多个段落和子块。
- 脚注区域的逻辑位置。

显示编号按正文首次引用顺序计算。源码标识保持稳定。未引用定义继续保留源码，但不生成显示脚注块。

### 第二阶段接入编辑器投影

- 正文中的脚注引用投影为上标编号。
- 脚注定义从原始顶层位置移到文末派生区域。
- 脚注区域中的段落、列表、引用、公式、图片和链接复用现有编辑器块与行内内容。
- 正文和脚注区域都参与正常高度计算、视口裁剪和编辑选区。
- 投影缓存按脚注引用和定义的受影响范围失效。

脚注区域需要保留编辑模型中的稳定 `BlockId`，这样正文编号变化时可以重用没有变化的脚注内容。

### 第三阶段接入序列化

- 正文编号序列化回原始 `[^id]`。
- 脚注定义序列化回 `[^id]: ...`。
- 多段脚注保留段落结构。
- 引用块、列表和折叠块保留容器前缀。
- 修改脚注正文时只重写受影响的脚注顶层块。
- 未解析脚注继续保留原始源码。
- `BlockSourceCache` 需要识别脚注定义的派生显示顺序与源码顺序之间的差异。

### 第四阶段接入交互

- 点击正文编号定位到脚注定义。
- 点击脚注返回标记定位到对应正文引用。
- 一个脚注有多个引用时，每个返回标记定位到具体发生位置。
- 脚注编号变化后，已有导航目标按稳定源码标识重新解析。
- 删除正文引用时保留脚注定义，除非产品规则明确要求删除。
- 删除脚注定义时显示明确的未解析状态，同时保留正文源码。
- 键盘光标移动、复制、搜索和批注定位需要使用脚注的实际源码范围。

### 第五阶段接入完整导出

编辑器脚注模型通过行为验证后，再把同一编号和脚注顺序接入 `src/markdown/pdf.rs` 的完整文档布局。PDF 不应直接使用可视编辑器当前视口的裁剪结果。

## 上游参考的正确用法

GPUI Kit 0.13 的脚注实现可以参考编号顺序、文末脚注列表、多个返回链接、上标链接和脚注目标命名。

它的主要实现位置是 `gpui-base` 的 Markdown `TextView`。它没有提供 Folio 所需的可编辑块模型、编辑事务、源码增量序列化和脚注块命令。上游代码适合作为渲染和导航语义参考，编辑器需要在 `gpui-kit-markdown-editor` 自己的模型边界实现。

## 验证要求

先添加编辑器模型级行为测试，再做一次应用入口测试。

- 首次引用顺序编号。
- 重复引用复用编号。
- 未引用定义不显示。
- 多段脚注 round-trip。
- 容器中的脚注 round-trip。
- 修改脚注正文后只影响对应源码。
- 正文编号点击定位脚注。
- 返回标记区分多个正文引用。
- 编辑后重新计算编号。
- 脚注内容参与普通编辑选区和复制。
- 纯源码保存后重新打开结构一致。

之前测试运行时出现过 `%1 不是有效的 Win32 应用程序`。当时 Cargo 尝试启动 `target/debug/build/.../out/` 下的测试可执行文件，该文件异常膨胀到约 2.09 GiB。生产代码编译和测试编译可以分别验证，运行失败需要先检查测试产物路径和构建环境，不要把它当成脚注业务错误。
