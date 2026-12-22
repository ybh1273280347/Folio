# Folio Markdown 源码与编辑事务

## 正文从哪里来

打开文件时，`import::parse_document` 保留原始 UTF-8 正文。数学公式、分栏和 details 预处理形成的坐标通过 `ProjectionOffsets` 逆序映射回原文。编辑时，`BlockEditorModel::transact` 在一次提交中记录块操作、源码变化、选区和历史。原有的输入规则、块身份、可视选区和 GPUI 布局继续使用编辑投影。

| 操作 | 负责人 |
| --- | --- |
| 按字节定位块、处理块间空白、复用连续原文 | [source.rs](../vendor/gpui-kit-markdown-editor/src/source.rs) |
| 将行内编辑、格式标记、表格单元格和代码映射到原文 | [source_edit.rs](../vendor/gpui-kit-markdown-editor/src/source_edit.rs) |
| 按段落身份复用列表、引用和折叠提示的正文，定位回车后的空段落 | [source_structure.rs](../vendor/gpui-kit-markdown-editor/src/source_structure.rs) |
| 为新增块或需要重写的局部结构生成语法 | [serialize.rs](../vendor/gpui-kit-markdown-editor/src/serialize.rs) |
| 保留合并输入前和完成后两版 Rope，恢复原始字节 | [undo.rs](../vendor/gpui-kit-markdown-editor/src/undo.rs) |
| 提供不可变源码快照 | [host.rs](../vendor/gpui-kit-markdown-editor/src/host.rs) |
| 当前草稿、保存过的版本与磁盘冲突 | [buffer.rs](../src/workspace/documents/buffer.rs) |

可视编辑器和源码编辑器在 GPUI 事件中发布当前文本。工作区与编辑窗格共享不可变字符串。另一分栏接收快照，保留自己的选区、滚动位置和渲染模型。源码编辑器有自己的输入历史。切回可视模式时若源码已修改，会重新解析。读取草稿、保存与编译不调用 Markdown 块生成器。

## 干预边界

- 编辑未触及的顶层块保留原文。块移动沿用原片段，需要改动邻接关系时由结构操作补分隔符。
- 在原有格式中输入时按原始定界符定位。引用式链接按文档中的定义解析。改动简写链接的显示文字时显式保留原键，例如把 `[主页]` 改为 `[首页][主页]`。
- 回车、缩进、提升和移动列表项时按编辑前的段落 ID 找回原文，按新层级生成列表前缀。引用与 Alert 保留原有正文和提示头。合并段落时，若下划线强调紧贴文字会失效，接缝处改用星号保留强调。每项包含多个独立段落的列表、混合复杂子块的引用、HTML 表格结构编辑等无法逐段定位的操作仍可重建所涉及的语法单元。
- 读取同一版本重复使用快照。发布新版本需要把 Rope 展开为连续字符串。首次解析和结构重排会构建位置索引，普通输入只更新受影响的路径。现有源码模式和可视模式的撤销栈仍独立。
- 历史文件的反斜杠可能属于合法公式。恢复既有污染应根据版本历史逐项对照。

## 复验

[日常编辑样本](fixtures/markdown-source-references.md) 覆盖引用链接、脚注、任务项、跨列表拖动、普通方括号、折叠提示和段落合并。保存后对比原文，再重开检查链接目标和结构。

在仓库根目录运行以下命令。性能样本用同一台机器、同一构建配置比较。计时范围是模型导入、输入与取快照，不包含桌面绘制和磁盘 I/O。

```pwsh
cargo test --locked --bin folio-gpui-prototype -- markdown::pane::tests:: edit_link_span_updates workspace::documents::buffer:: workspace::documents::save_batch::
cargo run --locked --profile test --example markdown_source_bench
```

桌面验收使用[独立样本](fixtures/markdown-source.md)的副本。首段最前输入一个字后立即切源码，确认其余字节保持不变。展开提示并编辑正文，修改表格，执行撤销与重做。等待自动保存后重开，对照原文。普通方括号保留为文字，原公式仍能渲染。检查双栏编辑时另一侧更新情况。

[第二组样本](fixtures/markdown-source-advanced.md) 包含两处脚注引用、同名代码、混合表格、公式和任务列表。将脚注 old 改名为 n，代码中的同名文字必须保持原样。撤销一次必须同时还原两处引用和定义。

## 基线与复测

Windows 本地 test profile，五千段含方括号和强调的正文，从首段开头连续输入 101 次。下表各阶段均使用同一基准程序。单次读数受机器负载影响，最终对比交替运行基线和候选各五次，列出五次对应指标的中位数。

| 版本 | 首次快照 | 输入 P95 | 快照 P95 | 插字和撤销保真 |
| --- | ---: | ---: | ---: | --- |
| c891817c 基线 | 30.796 ms | 3.283 ms | 144.0 µs | 均失败 |
| a462cebc 候选 | 0.061 ms | 3.055 ms | 70.5 µs | 均通过 |

各阶段单次观察记录如下，单位为毫秒。

| 版本 | 首次快照 | 输入 P95 |
| --- | ---: | ---: |
| c891817c | 30.784 | 3.283 |
| b40be0b5 | 0.104 | 3.902 |
| 4b3d0549 | 0.074 | 3.519 |
| 7c1cebbf | 0.070 | 3.228 |
| 2ae79593 | 0.293 | 4.017 |
| c5c8806d | 0.072 | 3.330 |
| f6a0d4d4 | 0.110 | 3.795 |
| cde4f5ae | 0.097 | 4.638 |
| aa6da8c4 | 0.077 | 4.032 |
| a462cebc | 0.085 | 5.281 |
| 01f6f4ee | 0.070 | 3.474 |
| e92b9b30 | 0.079 | 4.783 |

首版省掉了首次整树生成 Markdown 的成本，但混合段落连续输入仍反复定位相同的源码边界。复用上一次无样式字母或数字插入的确切位置后，最终五轮输入 P95 为 2.926–3.740 ms，基线为 3.112–3.476 ms，区间重叠。不能据此推断所有按键和桌面帧延迟均有改善。正式构建、长段落随机定位、结构编辑和双窗格仍需单独测量。
