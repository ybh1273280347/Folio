# Folio Vendored Patches 清单

> 这份文件保留 0.12 时代的历史补丁说明。`gpui-base`、`gpui-component`、`gpui-pre` 和 `gpui-pre-windows` 的本地快照已移除。1.0 之后的维护归属、Fork revision 和同步流程以 [GPUI-1.0-MAINTENANCE.md](GPUI-1.0-MAINTENANCE.md) 为准。

按 patch 目标 crate 分组记录对 `vendor/` 下本地维护依赖的改动，便于升级对齐与审计。

## `gpui-base 0.12.0`

- **流式长代码高亮**：追加时沿同一代码围栏共享后台高亮任务。正文先显示，等待期间复用已完成行的配色，任务完成后补齐当前版本的高亮。
- **流式代码绘制复用**：长代码按完整逻辑行复用配色和排版。批量到达的高亮从尾部起分帧更新，新增文字仍在当前帧显示。整块共用同一份选区、点击命中与源码偏移。
- **流式 Markdown 尾块解析**：列首的未闭合围栏在字面量正文继续增长时直接更新代码，可能闭合时交回常规解析。增量解析识别链接和脚注定义引起的跨块依赖，并更新被影响的前文。补充流式行内闭合尾编辑（如 `**wor**` → `**world**`）的共享前缀尾块增量更新（`keep_prefix`），保留前序已解析块与高度缓存且不中断在途后台解析。
- **Markdown 荧光高亮**：段落投影传递持久标记的叶节点字节范围。普通文本按整形字形和实际折行取高亮边界，混排使用共享行框并合并同色连续片段。深色模式绘制时按主题底色调暗荧光填充，保留存储的标记颜色。编辑视图与完整文档导出共用绘制，编辑选区仍由编辑器收集。
- **Markdown 源码编辑器后台全文换行**：为 Folio 的 Markdown 源码编辑器提供后台全文换行。宽度变化时保留现有索引，按实际字体与编辑区几何异步重排；长逻辑行的视口局部整形由 `gpui-base 0.12.0` 原生 `InputLine::unshaped` 承接，原文偏移和折行行号映射保留完整。
- **Textarea 对齐扩展**：放开非代码编辑器多行输入框（`Textarea`）的 `set_text_align` 限制，并在空文本状态下按 `text_align` 与 `content_width` 对齐光标水平位置，供知识画布居中编辑使用。
- **富文本编辑对齐**：可编辑文本叶节点在布局时记录文字对齐方式，光标定位和指针命中按每条视觉行的绘制偏移计算，供 HTML 表格的居中和右对齐单元格使用。
- **行内对象自适应与可滚动表格下限**：为 `InlineElement` 增加 `with_fit_to_width` 钩子，允许自定义行内对象（如超宽行内公式）按可用行宽重新排版并等比缩放；在 `horizontal_scroll_area` 中补充横向 `Scrollbar`，并在 `measure_table_columns_with_floors` 中将单个不可折行自定义行内对象的宽度计入可滚动表格的列宽下限。
- **已勾选任务列表删除线**：在 `BlockNode::ListItem` 渲染（`render_list_item_row` 及同项续行块）中，对 `checked == Some(true)` 的任务项在既有柔化前景色基础上叠加 `line_through()` 删除线样式；编辑区、AI 渲染与 PDF 导出共用同一渲染路径，不改动源 Markdown。
- **待办框点击保留视口**：鼠标切换勾选状态后取消编辑事务请求的光标跟随滚动，避免视口跳回原光标所在位置。
- **透明行号列**：在 `TextElement::paint` 中当 `editor_gutter_background` 为 `None` 时不再用 `editor_background` 填充行号列（正文已由 `text_mask` 裁剪在行号列外），避免透明/壁纸模式下行号列出现浅灰底色及行底色重复叠加。
- **CJK 标点强调解析兼容**：在 `text/format/markdown.rs` 的 `parse` 中新增 `fix_cjk_emphasis` AST 后处理（在 `markdown::to_mdast` 之后执行，自动避开代码块、行内代码、数学公式、HTML、链接和显式反斜杠转义），使既有文档或 AI 输出的 `**定理：**在`、`在**（定理）**` 等含中文/Unicode 标点的 `**`/`~~` 正确解析为强调，避免被当作字面星号并在保存时被转义为 `\*\*`。
- **关闭 vendored crate 编译警告**：在 vendored crate 的 Cargo 清单中关闭该 crate 的编译警告。
- **与 `gpui-kit-markdown-editor` 协同项**（详见下节协同说明）：列表分组与容器留白、行内代码与标记底色淡化、行内图片选区与等比缩放。
- **按需投影的块间距**：`FlowPosition::from_prev` 接收前一个可见块的类型，供块编辑器在不投影离屏块的情况下计算间距。
- **上标、下标与内联 HTML 标记**：同步 GPUI Kit 上游对 `<sup>`、`<sub>`、`<code>`、`<kbd>`、`<samp>`、`<tt>`、`<a href>`、`<ins>` 与 `<var>` 的解析。上标和下标使用独立的 `TextMark` 脚本标记、缩小字号和基线偏移，编辑器导出保持为 HTML 标记。
- **外部纯文本拖入预览与落点插入**：在 `InputBaseState` 与 `TextElement` 增加 `external_drop_cursor`，在外部 `ExternalText` 拖拽悬停时按指针命中位置实时绘制主题色光标预览（支持未聚焦输入框），释放后聚焦并原子插入文本（单行剥离换行，可一步撤销）。
- **长 Markdown 线性分块解析**：在 `text/format/markdown.rs` 中对超过 16 KiB 的 Markdown 文档在安全顶层边界（空行后列首非列表项，避开代码围栏、数学围栏与跨空行 HTML 块）分块调用 `markdown::to_mdast` 并回移 `Position` 坐标，遇到链接或脚注定义时自动回退全文解析，并通过 `editor_host::parse_mdast` 复用于 `<details>`、反链索引与 AI 引文解析，消除 `markdown-rs 1.0.0` 的超线性解析瓶颈；`starts_persistent_html` 按字节切片匹配 HTML 标签前缀，避免多字节 UTF-8 字符落在 `<` 后索引边界时 panic。
- **滚动容器平滑鼠标滚轮（`ScrollBounce::smooth_wheel`）**：为 `ScrollBounce` 增加基于单调三次 Hermite 曲线的离散滚轮平滑插值（含首帧即时推进以消除 1 帧延迟、连续同向速度继承、反向即时响应，并在触控板像素滚动、滚动条拖拽或 `reduce_motion` 下即时让渡），由 `gpui-component::Scrollable` 在桌面端垂直/双向滚动区默认启用；滚轮事件内改由已捕获的 `cx.notify(view)` 触发首帧重绘，避免事件分发阶段调用 `window.request_animation_frame()` 触发 `current_view()` 空栈 panic。
- **AI 流式文本过渡原语（`TextViewMotion` 扩展）**：为 `TextViewMotion` 增加 `with_blur_in`（正文前 60% 时间内多采样微偏移柔和模糊消散，之后零开销回归普通绘制）、`with_code_decode`（代码块前沿 7 字符隐藏真实字形并保留精确字槽宽度，居中叠画确定性宽/窄/CJK 匹配替身与 OKLCH 主题染色）和 `with_reduced_motion_fade`（减弱动态效果下改用 150ms 简单淡入）；`TextViewState::render` 改用 `window.request_animation_frame()` 并在所有段结束后立即停帧实现空闲零轮询。

## `gpui-kit-markdown-editor`

- **宽表格与公式吸底横向滚动条**：移除逐表格常显横向条，改为在 `BlockEditor` 根节点叠加共享 `folio_ui::Scrollbar::sticky_horizontal`。`StickyViewport` 在 `EditorRoot` 每帧汇总真实表格、HTML 表格与公式的横向 `ScrollHandle` 与视口内 bounds，选出可见面积最大的溢出宽块；只要宽块仍在视口内，就在视口底部向上 `2px` 处绘制横向条，悬空压住内容时切换为不透明实心滑块加 `2px` 背景色 ring，回到宽块底部或悬停/拖拽时恢复半透明样式。纵向滚动也触发显示并在 `800ms` 后 `200ms` 淡出。
- **打字时的视口底部留白**：`BlockEditor::with_caret_bottom_margin` 提前触发向下的光标跟随滚动，Folio 的 Markdown 可视编辑器复用文末预留空间。主动导航继续按实际视口定位。

- **YAML Front Matter**：导入保留 BOM、围栏、YAML 末尾换行和正文前的分隔空行。编辑器序列化复用原始边界，Folio 大纲与标签同步也使用同一分割入口。加载或重置文档时初始光标跳过开头的 Front Matter 落在正文首块，且不会将 Front Matter 转为整块选中高亮。预览卡片（`render_frontmatter_surface`）双击不再进入 YAML 源码编辑模式，仅选中该块。
- **长文档宽度变化**：正文换行宽度变化时保留块顺序、视口和屏外高度估计，可见块用当前帧的测量结果更新。编辑几何按文档快照中的叶节点索引整理本帧测得的文本、原子块和代码预览，避免逐帧重建全文顺序映射。
- **折叠块双向过渡**：Alert / Callout、`<details>`、代码块与表格在交互式编辑视图中共用 `FoldMotion`（`160ms`、`ease_in_out_cubic`）、共享 `fold_body_container` 高度裁切与共享旋转箭头，折叠控件统一按下（`MouseDown`）即触发，快速反向切换时从当前进度继续。正文按自然高度排版并测量，运动期间从编辑命中几何中移除；表格按首行表头高度为下限平滑收起/展开；长代码块从底部按钮折叠且顶栏已滚出视口上方时，通过 `FoldScrollAnchor`（同 `160ms`）将视口滚动与高度收缩同频插值并暂停反向滚动锚定，消除瞬移跳屏（手动滚轮即时接管）。Alert 的间距补偿施加在标题行下方，使标签与点击区域在过渡期间保持原位。视口裁剪在最后一帧写入最终块高。完整文档 PDF 导出与 `reduce_motion` 下直接布局。
- **完整文档视图与 PDF 导出**：
  - 增加使用同一快照、节点渲染器的完整文档视图，省略编辑选区、光标和视口裁剪，并记录分页使用的块边界。
  - 完整文档视图为每个导出块建立独立的 GPUI 元素作用域，防止块内源偏移相同的行内节点共享排版状态。
- **代码块预览与 Mermaid / 网页书签适配**：
  - 扩展 `code_preview` 支持按语言注册多个代码块预览渲染器（含无顶栏卡片模式 `add_chromeless_code_preview` 与 `open_code_preview_source`），只改变视图，保留原代码模型与序列化；源码模式复用原编辑几何，预览保留真实源码长度，完整文档导出强制预览且不带工具栏。
  - Mermaid 适配保留编辑器原有的 `code_ui` 模块、投影缓存和折叠按钮 bounds；自定义节点使用 `editor_host::BlockState`。预览点击在编辑器 entity 的 `update` 内设置焦点，避免通过 `read(cx)` 跨越可变 `App` 借用。
- **大纲缓存与定位跳转**：
  - 按结构版本缓存标题块序列。活动标题在当前帧用实测标题位置判断，屏外前缀按有序裁剪单元查找，长列表内标题归入实际分块。
  - 知识库命中选区复用主动导航，在视口四分之一高度附近显示光标；滚动后请求新一帧排版，从新位置复核光标，并按移动后的视口裁剪下一帧。
  - 将 `ViewportGlide::to` 与 AI `ScrollGlide::to` 统一为完全一致的三次 Hermite 平滑曲线（静止起步零速度、连续重定目标速度继承，`JUMP_DURATION = 480ms`），消除大纲与锚点跳转的首帧突兀跳跃及节奏过快问题。
- **批注定位与无窗口模型**：
  - 批注列表复用导航定位，通过叶块顺序和块内偏移进行纸面排序。
  - 批注的选区计数和跳转共用引用匹配，跨块引用按已保存的 Markdown 摘录匹配连续叶块；保留 inline atom 的源范围映射，并用唯一的正文高亮恢复位次已变化的批注。
  - 将已保存引文的定位开放给无窗口模型，AI 删除批注时按记录位次移除正文高亮。
  - 仅选中折叠块正文时，定位跳过摘录重建的空标题，并在同类折叠块中匹配正文。
  - `BlockEditorState::visible_highlight_end_bounds` 返回可见高亮的末尾位置和窗口坐标。画布徽标按摘录的出现序号解析位置，使用 `highlighted_end_bounds` 读取可见坐标。
- **公式预解析跳过与引用块嵌套兼容**：公式规范化遇到没有 TeX 起始定界符的文本时跳过预解析，减少 AI 流式渲染和 Markdown 导入的重复解析；规范化块级公式（`$$...$$`、`\[...\]`）时保留外层引用/Callout（`>`）与列表缩进前缀，并剥离公式体续行对应的 `>` 标记，避免公式及后续段落脱离 Callout。
- **Markdown 与 HTML 表格**：
  - 交互式渲染视图为 Markdown 和 HTML 表格提供横向滚动，并在 `FrameLayout` / `EditorRoot` / `table_ui` 中将编辑装饰约束到表格可见视口内。
  - 表格右上角工具条精简为「复制 Markdown」与「折叠/展开」两项：移除 TSV 复制按钮及 `table_tsv`，复制按钮仅输出 Markdown 表格源码并改为无文字纯图标；复制与表格折叠按钮统一收紧为 `18×18`（图标 `12×12`），降低工具条整体体积。
  - **纯 Markdown 表格展开预览事件与胶囊工具条**：在 `BlockEditorEvent` 新增 `TablePreviewRequested { markdown }`，为纯 Markdown 表格（`BlockKindData::Table`）右上角圆角胶囊工具条增加「展开预览」按钮（`IconName::Maximize2`），与现有「复制」及「折叠/展开」并列构成三按钮胶囊，点击后将表格序列化源码发给宿主打开全屏展开预览浮层。
  - HTML 表格按跨度分配固有尺寸并裁剪各单元格；完整文档在布局阶段使用页宽，保留跨行区域的分页边界，并在超宽时局部缩放矢量绘制。
  - HTML 表格单元格使用主文档的选区、输入和撤销事务；行列手柄按逻辑网格增删，保留仍占用其他格的跨格单元格及其标识；写回继续使用原生 HTML，保留外层标签、行组、标签属性和单元格内的原始 HTML 片段。
- **顶层块拖拽与空白区框选**：
  - 让 Folio 左侧六点手柄通过 `arm_top_block_drag` 接入顶层块的拖放事务，复用插入线和撤销历史；鼠标事件在捕获阶段跟踪，释放后按实际位置提交，视口外释放取消移动。
  - 顶层块与单列表项拖动期间保留原块布局并平滑淡化（`130ms` 提起过渡），显示复用静态快照 `BlockNode::render` 的实景浮起卡片（含公式/列表/代码块，按抓起偏移跟手、`360px` 高度上限与 `8` 块上限，带柔和双层阴影与纸面微透）；插入线保持左端空心圆圈与正文列对齐；松手后被移动块通过 `DragSettleShift`（`window.with_element_offset`）从卡片位置平滑滑入落点，取消或按 `Esc` 则平滑弹回原位（尊重 `reduce_motion`）。
  - 表格行/列重排同步接入同款提起淡化、实景浮起行/列卡片、带端点空心圆圈的插入线以及松手平滑回落。
  - 扩展 `move_blocks_to` / `MoveBlocks` 与 `BlockDrag` 支持连续多块整组拖拽排序（单步撤销、预览显示数量角标）；新增空白区框选（`begin_outer_marquee` / 编辑器内空白拖动自动切换 `BlockSelection::Blocks`）、视口上下边缘自动滚动，以及柔和无硬边框的块级选中底色与半透明灰框绘制。
- **捕获区间链接替换**：在 `BlockEditorModel` / `BlockEditorState` 增加 `replace_captured_with_link`，以单步可撤销事务把捕获的补全词元替换为带链接标记的行内文本，并将光标折叠在链接末尾且清除后续输入的链接标记，供 Markdown `[[` 快捷插链使用。
- **与 `gpui-base` 协同项**：
  - **列表留白与透明底色**：编辑区和 PDF 共享列表分组与相邻容器的留白；透明编辑区同时淡化行内代码的胶囊底色和标记背景。
  - **行内图片选区与实时缩放预览**：悬停或选中图片时在图片两侧（行内图片在右侧）显示圆角竖条手柄；拖拽期间通过 `ProjectionCache::set_image_override` 仅重投影当前图片所在块并增量失效 `CullState` 单块高度，不修改 AST、不选中图片文字（不触发正文浮动工具栏及选区底色），顶部居中显示轻暗半透明百分比胶囊（最高 `100%`），支持 `Esc` 取消，松手提交单次可撤销编辑并持久化为带尺寸属性的图片。
  - **独立图片标题（Caption）**：复用 `ImageNode.title`（标准 Markdown `![alt](url "标题")` / `<img ... title="标题" width="..." />`）持久化，在独立图片块下方居中渲染标题，使用主题次级文字色（`colors.muted_foreground`），字号按图片渲染宽度与正文栏宽比例动态缩放（含拖拽缩放期间的实时联动，并限制在 `[10px, body_font * 0.92]`）；支持悬停/选中图片右上角按钮、块菜单、`Ctrl+Alt+M` 快捷键或直接单击标题就地编辑（回车/失焦提交、单步撤销、`Esc` 取消、清空自动隐藏），PDF 导出（`BlockEditor::document`）共用同一居中自适应标题布局并与图片同属不可拆分页块。
  - **表格交互 UX 收口**：新增底边/右边及行间/列间 gutter 虚线 `+` 即点即增区（底边 `+` 采用跨骑底边框的居中紧凑胶囊 + 底边引导线并收紧触发热区，避免遮挡和抢占下方正文行点击）；移除左上角冗余 2×2 整表方块手柄（整表操作统一由左侧六点块手柄承担）；点击或右键行/列手柄弹出极简图标胶囊（数据行：一键删除行；列：左/中/右对齐 + 删除列），且不再选中单元格文字或弹出正文浮动工具栏；按住行/列手柄拖动 ≥ 4px 即可重排（仅显示原位淡化底纹与主题色落点线，无白卡片遮挡，列重排同步迁移对齐，`Esc` 取消，单步撤销）。
  - **光标（已恢复默认细线样式）**：移除平滑光标动效、呼吸透明与外围微光，以及已无调用的 `smooth_caret` 偏好设置；Markdown 编辑器保留主题强调色光标、整像素对齐并加宽 1 个物理像素的锐利细线及 `500ms` 开关闪烁（输入/移动时 `300ms` 保活）。

- **代码块与控件鼠标隔离**：调整 `EditorRoot` 在 `prepaint`/`paint` 中注册命中盒与 `MouseDownEvent`/`MouseMoveEvent` 监听的顺序（先于子元素，保持 `MouseUpEvent` 在后以清理拖拽态），确保子控件的 `stop_propagation()` 与遮挡命中盒先于编辑器正文生效；并为代码块工具栏 `code_ui::header` 添加 `block_mouse_except_scroll()`，防止连续点击语言下拉框等工具栏控件时误触编辑器选区。
- **上游 `0.3.0`–`0.5.1` 精选吸收**：移除与 `gpui-pre 0.3.14+` blanket `IntoElement` 冲突的重复实现；在 `frame.rs` 中适配 `gpui-kit 0.10+` 居中/右对齐表格列的内容盒布局与光标定位；在 `command.rs` 中吸收文末粘贴容器块（如引用块）后在顶层新段落续写且支持单步撤销的修复。
- **Unicode 标点强调边界对齐 CommonMark**：在 `markdown_source::delimiters_flank` 中将 `is_ascii_punctuation()` 扩展为完整的 CommonMark Unicode 标点/符号分类（`P*` / `S*`），使紧贴中文标点与正文字符的加粗/斜体/删除线（如 `定理：` 紧跟 `在`）在序列化时回落为 `<strong>`/`<em>`/`<s>`，避免重新解析后强调失效。
- **上标、下标序列化**：`markdown_source` 透传 `TextMark.script`，保证编辑器加载、保存和再次加载 `<sup>`/`<sub>` 时保留原有语义。
- **图片文件拖入 Markdown**：宿主接收文件并提供本地图片引用。块编辑器将同一批图片作为独立块一次插入，复用块手柄的主题色引导线和松手位置到文档落点的归位动画，并尊重系统的减少动画设置。
- **Notion 风格单列表项块控制与统一转换**：
  - 列表项与待办项首段行首按 `Backspace`（及顶层按 `Shift+Tab`）先剥离标志/退缩进并保留文字与子项，不直接粗暴合并前块；
  - 新增 `EditorCommand::TurnInto(BlockTurnTarget)` 无损统一转换引擎（支持单块、单个 `ListItem` 及多块选区，修复待办转无序变正文等缺口），以及单目标 `duplicate_block`、`delete_block_target`；
  - 新增视口级 `BlockHandleTarget` 命中定位（含首行锚点 bounds、叶块优先精确命中与块选区首项保活）、支持跨父容器（顶层块 + 单条 `ListItem`）的 `BlockSelection::Blocks` 整块选区与单条列表项粒度空白区框选（始终绘制块级整片圆角底色、不回退字符选区、边缘自动滚动与松手即时刷新）及 `arm_block_target_drag` / `move_list_item_to`，支持单条列表项独立手柄、菜单锁定与列表内/跨列表/顶层拖拽重排。
- **丝滑编辑动效与写作流交互（P0 + P1）**：
  - **默认光标闪烁**：原弹簧滑动光标与余弦呼吸已移除，统一对齐 `gpui-kit` 默认 `Input` 的 `500ms` 开关闪烁与 `300ms` 输入保活（失焦停帧）。
  - **镜头拉焦跳转与滚轮弹簧**：新增统一 `ViewportGlide` 驱动光标跟随（`210ms`）、大纲/批注/搜索跳转（`420ms` 镜头拉焦）与离散鼠标滚轮平滑（`180ms`），触控板像素滚动与滚动条拖拽自动让渡零对抗。
  - **方向性操作脉冲扫光**：`undo_with_spans` / `redo_with_spans` 提取事务受影响区段，在绘制层叠加 `620ms` 方向性高亮扫光（Undo 从右向左、Redo/粘贴从左向右）。
  - **两步安全删除（Armed Deletion）与块级公式删改修复**：光标紧邻行内公式/图片、链接外缘、空括号对，或**直接位于块级公式（`Custom`）行上**时，首次 `Backspace`/`Delete` 绘制柔和边框上膛提示，二次按键才删除（`Esc` 或移动光标立即解除）；下一行行首按 `Backspace` 不再误删上方块级公式（优先剥离列表/引用/标题标识，普通段首则退步到公式行而非直接删除）；删除块级原子块时将光标保留在紧邻前后叶块，彻底修复删除公式后视口跳回文档顶部的问题。
  - **表格上下边缘键盘逃离与行内对象工具栏抑制**：新增 `exit_table_above` 并重整 `BlockEditorState::vertical` 表格分支，支持从 Markdown 与 HTML 表格首行按 `Up`、末行按 `Down` 平滑脱离至表格上下方正文（位于文档首/尾时自动补空段）；`selection_window_bounds` 对单个行内原子（行内公式/图片）返回 `None`，避免单击或双击行内公式误弹正文浮动工具栏。
  - **智能配对、Tab 跳出作用域与语义选区阶梯**：支持括号/引号/行内代码自动闭合、选中包裹（含选中文本按 `$` 一键转行内公式）、闭合符跳过（兼容中文 `）`）、`[[` 与 ```` ``` ```` 双敲防冲突；`Tab` 跳出行内格式/括号作用域并重置后续样式（`Shift+Tab` 对称回入）；新增 `ExpandSelection` / `ShrinkSelection` 动作（Windows `Alt+Shift+Up/Down` 或 `Left/Right`，macOS `Ctrl+Shift+Right/Left`）沿词→括号→格式→句→段→容器→全文逐级扩缩选。
- **长文档增量引擎与视口级渲染优化**：
  - 拆分 `EditorDocument::structure_revision` 与 `revision`，并记录非结构编辑叶节点清单；纯文本输入跳过全文结构校验 `normalize` 与 `walk_leaves`，`first_caret`/`last_caret` 走 $O(1)$ 索引；`InlineText::replace`/`pieces`/`plain`/`normalize` 补齐无分配原地快路径与游标查找。
  - 增量跟踪脚注脏标记（`footnotes_dirty`）与多行公式触发门控，跳过普通文字输入时的全文档脚注扫描与根子块克隆；`TransactionBuilder::normalize` 改为仅检查结构步触及的脏容器与相邻列表窗口，并用 `leaf_count` 实现 $O(1)$ 空文档检查；`BlockId` 内部哈希表改用轻量乘法哈希且 `Snapshot::leaf_indices` 直接复用 `OrderIndex::rank`；叶导航改走 $O(1)$ 索引、`accessible_value` 改为按叶增量缓存；`ViewportGlide` 新增首帧即时推进与布局前 `advance_scroll_glide` 消除滚轮 1 帧滞后。
  - `ProjectionCache` 改为按视口按需懒投影并设 192 块 LRU 淘汰上限（同步裁剪 `NodeCache` 离屏子块缓存），`UnitDesc` 与 `FlowPosition` 直接按 `EditorDocument::kind` 构建无需预投影全文；PDF 导出路径使用临时 `NodeCache` 避免污染交互缓存。`HeightIndex` 与 `UnitDesc` 按结构版本缓存，纯文本编辑无需重建单元。
  - `BlockEditor::render` 先计算视口与钉住单元 `wanted`，按实际列表分块和折叠动画注册 fold/code/table/atom surfaces；`into_frame` 与 `EditorRoot::prepaint` 仅对可见表格构建几何；`FrameLayout` 按帧缓存 $O(V)$ `handle_targets` 消除鼠标移动分配。实时大纲从实际受影响的叶块判断是否更新，标题摘要保留行内公式和图片替代文本。
  - 消除 `parse_document` 重复解析与无 `<details` 时的 `details_tags` 全文 `to_mdast`，在导入完成后提前释放中间 `BlockNode` 树再写入 `EditorDocument`，并提供 `BlockEditorState::clear_projection_cache` 供隐藏标签页立即回收块投影缓存；`normalize_math_cow` 对纯 `$...$` 零拷贝直通；修复有序列表项双倍序列化，新增 `BlockSourceCache` 按顶层块 `block_revision` 增量拼接序列化结果。
- **可视编辑器光标闪烁**：对齐 `gpui-kit` 默认 `Input`，使用 `500ms` 开关闪烁与 `300ms` 输入保活，失焦停帧。
- **行内链接锚点与原地编辑**：在 `BlockEditorState` 增加 `HoveredLinkInfo`、`hovered_link_info`、`link_span_at_caret`、`selection_text_span`、`link_span_window_bounds` 与 `edit_link_span`（并在 `BlockEditorModel` 实现单步可撤销的 `edit_link_span` 事务），供宿主定位链接悬停浮窗、内部页面预览与双输入框编辑弹层。
- **默认排版覆盖**：在 `BlockEditorState` 增加 `set_typography_styles` 并在 `render_context` 中透传给 `TextViewStyle::with_paragraph_gap` 与 `TextViewStyle::with_heading`，使编辑视图与完整文档 PDF 导出共享一致的段距与标题层级排版。
- **折叠块与 Callout 左侧强调条圆角内缩**：在 `element.rs` 的 `<details>` 容器与 `style.rs::callout_container` 中，将左侧 `3px` 强调条改为 `left(5px)`、`top/bottom(8px)` 与 `rounded_full()` 的内缩胶囊竖条，避免在 GPUI 矩形 `overflow_hidden` 裁剪下刺穿容器 `8px` 圆角及外框 `1px` 边框。
- **外部文本双路拖入**：在 `BlockEditorState` / `EditorRoot` 增加 `ExternalTextDropTarget`、`set_external_text_drag_over` 与 `drop_external_text`。落点位于已有可编辑块内部或尾部时显示主题色光标预览并执行纯文字插入；落点位于块间空白或空文档时复用主题色横线与圆点指示器，释放后自动解析为 Markdown 块并触发 `BlockDropSettle` 落位动效。
- **Notion 风格通用多栏混排（Multi-Column）**：
  - 在 `kind.rs`/`document.rs`/`transaction.rs`/`import.rs`/`serialize.rs` 新增顶层 `Columns` / `Column { width: u16 }`（千分比精度，总和 1000）容器模型、标准 Pandoc/Quarto 围栏语法（`:::: {.columns}` / `::: {.column width="50%"}`）解析与序列化，以及事务级不变量规范化（最多 4 栏、禁止嵌套多栏、空栏自动回收、单栏自动拆包 unwrap、栏宽归一化）。
  - 在 `element.rs` 渲染横向多栏布局、栏间拖拽调宽分隔条（含实时比例胶囊、双击 160ms 平滑恢复均分、`Esc` 取消及视口防回弹锁定）、窄窗口（`< 500px` 或单栏 `< 150px`）自动竖向堆叠响应，栏内独立图片缩放与标题自适应栏宽，以及完整文档 PDF 导出整组排布；通过 `BlockEditorState::block_container_width` 向书签等自适应卡片提供容器宽度。
  - 在 `frame.rs`/`state.rs`/`command.rs` 实现 2D 分栏命中测试与 `↑/↓` 栏内保持移动、四向拖拽落点（`ColumnGap` / `BesideBlock` 左右纵向蓝线与空心圆点+预落点底色 / `ColumnSplit` 栏缝与边缘加栏）、栏内子块 `DragSettleShift` 190ms 归位滑入与 250ms 柔和落地微光、栏内块手柄定位、空栏 `Backspace` 回收拆包及块菜单「移出分栏 / 取消分栏」。
- **顶层块拖拽浮卡、悬停遮挡隔离与右边缘分栏抛光**：
  - 将 `element.rs` 拖拽浮卡从 `anchored().snap_to_window_with_margin` 改为直接按窗口坐标定位并仅按窗口视口裁剪（`WindowPositioned`），保留原块完整宽度，拖拽至屏幕右边缘外时不顶死、超出部分自然裁切；同时保持 `column_drop_target_at` 左右边缘容错、`drop_preview_zone` 虚线分栏提示与 `drop_indicator_overlay` 水平外扩裁剪。
- **表格复制工具条悬停保活**：在 `table_ui::TableCopyTools` 中通过 `.on_hover` 追踪工具条自身的悬停状态并参与 `show_copy` 判定，避免鼠标移入带 `.occlude()` 的浮动复制栏时触发编辑器底层 `clear_hover` 导致复制按钮立即消失。
  - 在 `EditorRoot::paint` 的 `MouseMoveEvent` 分发前检查 `hitbox.is_hovered(window)` 与 `grip_hitbox.is_hovered(window)`，遮挡或移出时调用 `clear_hover` / `clear_inline_hover` 清除悬停状态并收回 `LinkHovered`（同步在 `MarkdownPane::set_visible(false)` 收起链接预览），防止设置弹窗等 `.occlude()` 遮罩上方误触底层 Markdown 链接预览。

- **PDF 导出块边界定位修复**：在 `BlockEditor::document` 中为分页标记 `canvas` 补齐 `.top_0().left_0()`，避免绝对定位未锚定原点时按文档流静态位置向下偏移自身高度而破坏 `VectorPaint::Block` 分页边界。
- **长文档零闪跳滚动锚定、启发式估高与极致跟手滚轮**：
  - 在 `cull.rs` / `element.rs` 新增 `ContentTracked` 与布局前 `compute_anchor_delta`，当视口上方未测块首测或异步内容（公式/Mermaid/图片）撑高时，在 `EditorRoot::prepaint` 预绘制子元素前即同步补偿 `ScrollHandle.offset.y`、`ViewportGlide::shift` 与 `with_element_offset`，实现零 1 帧闪烁的滚动锚定；同时分离记录块间距 `gaps`，修复末尾渲染块高度单调不减缺陷。
  - 在 `cull.rs` 实现按块类型与内容量的零分配启发式估高 `estimate_unit_height`（涵盖段落折行、标题层级、代码块行数、表格、32 项列表分块、公式与 Mermaid），替代固定 `28px`；`BlockEditor::render` 按当前帧 `scroll_handle.offset()` 实时推算 0 帧滞后视口，收窄方向性 overscan 并限制单帧新进入的未测块上限（每侧 12 块），同时放宽 `ProjectionCache` LRU 至 `448 / 320`。
  - 在 `element.rs` 将 `with_live_surfaces` 改为 `Cow<'a, BlockNode>` 配合无分配 `block_needs_live_surface` 判定，纯正文/标题/列表滚动零深克隆；可见区不含代码/表格/原子/折叠块时跳过 `MarkdownExtensions` 克隆与表面注册。
  - 在 `support.rs` 将 `ViewportGlide::wheel` 升级为解析临界阻尼弹簧（$\omega = 28\text{ rad/s}$、单调初速 $\alpha = 0.5$、首帧 8ms 提前量，连滚速度连续继承且数学保证零过冲，反向立即清旧惯性，触控板直通，锚定平移 `shift` 同步联动），并在 `state.rs` 保留 `instant_wheel_scroll` 供 `reduce_motion` 场景使用；优化 `visible_highlight_end_bounds` 跳过无高亮段落的临时 `Vec` 分配。
- **图片双击预览事件**：在 `BlockEditorEvent` 新增 `ImageActivated { url, alt, title }`，于 `EditorRoot` 左键双击（`click_count == 2` 且非 `Shift`/修饰键跳链/缩放手柄）精确命中 `InlineAtom::Image` 渲染边界（含表格视口裁剪校验）时选中该图片原子并派发事件，供宿主打开可缩放平移的图片灯箱预览。
- **荧光高亮覆盖行内代码**：在 `BlockEditorState::render_context` 移除向 `inline_code_style.background` 强制回填默认底色的旧逻辑，改为把调用方 `inline_code_style.background` 的纯色填充提升至 `TextViewStyle::code_background` 与 `inline_code.background_color`（保持 `inline_code_style.background` 为 `None`），使 `gpui-base` 的 `code_background` 绘制路径在存在 `<mark>` 荧光标记时优先使用荧光色覆盖行内代码胶囊底色。
- **拖拽排序质感接入 `folio_ui::reorder_motion`**：为 `BlockDrag` 与 `TableLineDrag` 接入共享拖拽排序原语：悬停手柄统一为 `PointingHand`、拖动中为 `ClosedHand`；浮卡改用 `PointerFollower` 平滑跟手与 `lift_pop_curve` 轻快弹出（纵向块与表格行侧移并缩至 ~90%，横向表格列浮于表头上方）；插入线切换为 `DropIndicatorMotion` + `paint_drop_indicator`（主题强调色细线，中心展开并平滑滑动，原位/出界隐藏，保留多栏并排分栏虚线热区）；顶层块与栏内子块通过 `RippleField<BlockId>` + 零重排 `RippleOffsetShift`（`window.with_element_offset`）实现 $8\text{px} \times 0.7^n$、$24\text{ms} \times n$ 涟漪避让；落位与取消（含 `Esc` 及表格出界松手取消）统一改用 `spring_settle_progress`（~0.25s 微过冲弹簧）。
- **输入上屏全链路 $O(1)/O(\log N)$ 极速化**：
  - `SourceSnapshot` 改为持久化 CoW `Rope` + `Arc<OnceLock<SharedString>>` 懒物化，提供零分配字节比对（`eq_str`/`eq_snapshot`）与仅扫描头部前缀的 `frontmatter_yaml`，消除每键全文展开与宿主 `DocumentBuffer` 双次全文比对；`MarkdownPane` 接入 `ChangeSnapshot` 与阅读分屏 `120ms` 尾随防抖同步，增量校验 Canvas 反链位点并消除 `highlight_span_at_caret` 每键 `Vec` 分配与 `BlinkCursor::pause` 每键异步任务创建。
  - 修复 `EditorDocument::recent_leaf_edits` 按块去重与滑动窗口淘汰，消除每输入 65 键触发的全文档缓存击穿；增量维护 `definition_blocks`/`footnote_section` 消除 `source_edit::inline_map` 遇到 `[` 时的全文根块扫描；扩展 `SourceDocument::continuation` 支持安全中文标点、单空格与续写退格，补充纯文本 ATX 标题 `source_edit` 零解析快路径，并在合并撤销时跳过 `source_before` 克隆与原地释放旧 `source_after`。
  - `OrderIndex` 改为 128 叶分块索引并在 `attach`/`detach` 时增量维护；`SourceDocument` 改为 64 块持久化分块表 + 64 桶持久化索引并支持根级局部拆段/合并 $O(\log N)$ 拼接与增量字数差值；`ProjectionCache::snapshot` 去除每结构帧全量扫描全部叶节点构建 `leaves`/`cell_to_table`（改为 `into_frame` 按可见叶直读 `EditorDocument`）并按受影响列表分块精确失效；`HeightIndex` 改为 64 单元分块前缀索引并消费 `EditorDocument::FrameDelta` 增量更新，配合稳定 `BlockId` 节点键与无活表面列表分块零克隆渲染，将 7,035 块长文档 `Enter` 拆段耗时从 `3.95 ms` 压至 `~21 µs`（~180×）、帧耗时压至 `~390 µs`（~10×）。

## `gpui-pre 0.3.15`

- **分段文本排版**：`StyledText` 可以接收按换行分隔的稳定片段，合并排版结果供同一份全文命中测试，在同字体和宽度下复用片段整形。
- **裁剪长文本的离屏行**：绘制前按内容遮罩和字体字形边界跳过完全离屏的逻辑行，保留完整排版、选区和源码映射。
- **壁纸按显示尺寸解码**：本地图片加载器提供按物理像素居中裁切的路径。大尺寸 JPEG 使用解码器降采样，动画逐帧缩放并保留帧时序，SVG 直接光栅化到显示尺寸。工作区持有结果并负责纹理生命周期。
- **文档绘制捕获**：增加文档绘制捕获，保留字形、原始文字簇、字体、图形、图片及裁剪；捕获期间不创建 GPU 字形纹理。独立文档布局可以覆盖视口裁剪，以包含未滚动到的内容。适配 `0.3.15` 无泛型曲线 `Path`（在 `Path` 上提供 `curves()`、`bounds()`、`scale_around()`，`VectorPaint::Path` 携带 `path`/`color`/`clip`）。
- **矢量 SVG 捕获**：增加 `VectorPaint::Svg` 与 `Window::paint_svg_document`，把图表 SVG 原文连同裁剪区域记录进文档捕获，供 PDF 用 `krilla-svg` 直接写成矢量图形与可选文字；不截图、不引入第二套排版。
- **IME / 键盘活动透传**：为 `InputHandler`、`EntityInputHandler` 与 `PlatformInputHandler` 增加默认空实现的 `on_keyboard_activity` 钩子，供平台侧通知输入法按键活动以暂停光标闪烁。
- **Arena 初始块瘦身与峰值回收**：将 `element_arena` 初始 chunk 调整为 256 KB、`event_arena` 调整为 64 KB，并在 `Arena::force_clear()` 结束帧清理时将多余峰值块截断至最多保留 2 个 chunk，消除长文档或导出后的永久峰值滞留。
- **可重建 `RenderImage`**：普通图片和可重建图片共用图集 ID 分配器。PDF 页与看图器 SVG 从已解析的源重建，工作区栅格壁纸、静态看图和 ≥64 KiB 的本地单帧图片在编码源比像素小时保留原始字节。首次上传释放 BGRA。设备恢复或 PDF 导出使用同一份源数据，重建失败记录一次并停止尝试。
- **外部纯文本拖拽载荷**：新增 `ExternalText`、`TextDropEvent`、`PlatformInput::TextDrop`、`App::active_drag_value` 与 `Interactivity::on_text_drop_exit`，在窗口分发层将外部文本拖拽转为 GPUI 活跃拖拽与指针事件，与 `FileDropEvent` 生命周期隔离。

## `gpui-pre-windows 0.3.15`

- **在文件管理器中显示**：后台线程初始化 COM，以单个绝对 PIDL 调用 `SHOpenFolderAndSelectItems` 并释放 PIDL，由 Windows Shell 调度定位请求。

- **DirectWrite 字体检索**：从 DirectWrite 取得实际字体文件和集合索引，供 PDF 字体嵌入及文字复制使用。
- **文件剪贴板句柄透传**：读取文件剪贴板时将 `CF_HDROP` 句柄直接传给 `DragQueryFileW`，供资源管理器文件粘贴使用。
- **IME 按键活动通知**：在 `WM_KEYDOWN`/`WM_KEYUP` 遇到 `VK_PROCESSKEY` 以及 `WM_IME_COMPOSITION` 时调用 `on_keyboard_activity`，避免中文输入法拼写期间光标继续闪烁。
- **抓手光标映射与拖拽即时刷新**：在 `load_cursor` 中将 `CursorStyle::OpenHand` 与 `CursorStyle::ClosedHand` 映射为 Windows 系统手形光标 `IDC_HAND`；修复 `handle_cursor_changed` 仅在显隐切换时才调用 `SetCursor` 的问题，窗口悬停期间光标类型变化立即生效（解决右键/左键拖拽期间 `WM_SETCURSOR` 被抑制导致光标不切换的问题）。
- **GPU 选卡与缓冲**：默认遵循 Windows GPU 路由，跳过软件适配器，支持 `GPUI_GPU_PREFERENCE=minimum_power|high_performance`。交换链使用双缓冲，HWND 路径用 `FLIP_DISCARD`，DirectComposition 用 `FLIP_SEQUENTIAL`。深度缓冲初始为 D16，单帧 quad ≥ 32,767 时升为 D32 并用到渲染器重建。图集初始为 512 × 512。
- **按需 VSync 与回收**：`WindowsWindow` 经 `frame_waker` / `schedule_frame` 请求帧，`VSyncProvider` 用条件变量等待，空闲时以 500 ms 检查设备和窗口可见性。空闲唤醒的首帧跳过前置 `DwmFlush()` 阻塞直接失效重绘以命中最近一次 VBlank、降低离散输入（按键/点击/滚轮）延迟，连续动画帧仍由 `DwmFlush()` 锁定刷新率；`VSyncProvider::wait_for_vsync` 仅在 `DwmFlush()` 失败或连续两次异常短返回（<1 ms）时才回退 `Sleep`。绘制前消费本次 `WM_PAINT`，绘制期间到达的失效请求保留到下一帧。DirectManipulation 在触控板接触和惯性阶段持续申请帧。最小化与空闲回收避开 `draw_window` 的绘制与提交阶段，空闲约 2 秒后由平台窗口调用 `IDXGIDevice3::Trim()` 和 `HeapCompact`。
- **设备恢复**：向 UI 线程发送设备丢失通知前释放窗口表读锁。窗口收到通知后请求绘制，在下一次绘制时重建渲染器。
- **OLE 纯文本拖入识别**：在 `WindowsDragDropHandler`（`IDropTarget`）中当 `CF_HDROP` 未命中时检测 `CF_UNICODETEXT`（`TYMED_HGLOBAL`），按 UTF-16LE 读取并归一化 `\r\n -> \n`，派发 `TextDropEvent` 并按拖拽类型管理 `DROPEFFECT_COPY`/`DROPEFFECT_NONE`。

## `gpui-pdf`

- **选区胶囊入场**：选区工具条出现时以 160ms 快入慢出曲线从上方 3px 落定，透明度在 140ms 内完成；以选区位置作为动画标识，拖动改变选区时重新触发，`reduce_motion` 由 GPUI 动画自动跳过。
- **选区与批注交互**：拖选只建立文字或单次区域选区，选区工具条显式执行荧光（下挂图 2 风格选色与局部清除卡）、批注（默认带活跃荧光色）、复制、翻译、问 AI 与独立添加到画布；支持 `PageText::subtract_selection` 按字符矩形精准裁剪或拆分已有荧光，并支持 `Ctrl+Shift+H` 快捷切换/消除。正文点击向宿主传递双击状态，批注列表按记录 ID 跳转。
- **页面跳转闪烁高亮**：新增 `PdfView::flash_to_page`，用于从知识库或外部定位跳转至目标页顶部并触发 1.4 秒临时高亮边框（冷打开时由 `pending_reveal` 复用该闪烁高亮）。
- **导航栏滚动条与页码输入框修复**：为左侧缩略图栏与目录栏补充悬浮可拖拽滚动条（复用 `ScrollHandle::max_offset()` 计算几何）；修复页码跳转输入框空态缺字（`⌷` 改为光标 `|` 并高亮激活态、点击外部取消）。
- **工具栏去重与瘦身**：移除 `pdf-toolbar` 中与宿主标签栏/分屏栏重复的文件名以及与页码框重复的 `· N pages` 文本，扩展 `PdfStyle` 透传 Folio 主题色与浮层阴影，顶部工具栏、查找浮条、选区胶囊（含下挂荧光选色卡）及正文批注角标全面统一为 Lucide 图标与 Markdown 同款纸墨视觉语言。
- **悬停触发显隐滚动条**：主 PDF 滚动条与左侧导航栏滚动条默认隐藏，鼠标移入右侧滚动条感应带（`16px`）或正在拖拽滑块时显示。
- **对齐 Folio 全局设计语言的阅读区重构**：移除顶部工具栏、左悬浮胶囊与右窄轨，保留浅灰底板（`PdfStyle::canvas_bg`）+ 纸张柔和投影（`page_shadow`）；新增对齐 Canvas/Image 的右下角悬浮控制胶囊（`[ < 页码 > | − 适应页面% + | 100% ]`，默认适应页面 `FitMode::Page` 缩放并在文档尺寸加载及视口就绪后自动适配，移除适应宽度；页码热区支持鼠标滚轮/触控板逐页翻页）；左侧统一为 Markdown 同款可折叠树形大纲面板，支持在「目录大纲」与「页面缩略图」双视图间切换并随滚动高亮当前章节；鼠标交互零模式切换：文字上左键拖拽划词、`PageText::hits_text` 判定空白处左键拖拽直接矩形框选（`Alt+左键` 仍可在文字上强制框选）、右键拖拽平移页面。
- **PDF 内存与显存收紧**：预渲染页窗 `MARGIN` 为 1。每个视图一次只光栅化一张正文页，当前页优先，旧视口的任务仍占用额度。目录等跳转在预绘制时提交滚动偏移，偏移或视口变化时续帧更新页窗。正文和缩略图首传图集后可从已解析的文档重建。成功解析后释放密码解锁使用的原始字节。全文搜索时保留文本层，关闭查找后只保留视口附近、选择涉及及尚在提取的页，异步文本按文档版本发布。
- **高亮右下角画布小图标**：为 `Highlight` 增加 `has_canvas` 标记与 `PdfView::set_on_canvas_badge` 回调，在正文高亮末尾紧邻批注小气泡渲染 `LayoutGrid` 画布角标，点击直达关联的画布摘录节点。
  - PDF 选区发送到画布时传递当前页内的摘录序号，供宿主区分同页重复文本。
- **PDF 书签与三栏左侧导航重构**：将左侧导航重构为固定「全部页面」标题 + 三等分图标 Tab 栏（全部页面 `LayoutGrid` / 书签 `Bookmark` / 文档大纲 `ListTree`，默认落于全部页面并记忆上次选择），切换采用与工作区标签栏共用的 `folio-ui` 200ms 五次平滑共享元素滑动指示条；放大缩略图卡片与光栅分辨率，在卡片右上角叠加书签切换角标、左下角显示页码，并在右下角视口胶囊页码段紧邻增加当前页书签切换按钮（支持 `Ctrl+D` / `⌘D`），通过 `set_bookmarks` / `set_on_toggle_bookmark` 接入宿主持久化。
- **PDF 划词引擎与单轮廓圆角渲染（借鉴 `textglide`）**：新增 `layout.rs` 与 `silhouette.rs`，在 `hayro::Device` 文本提取中同步收集字形旋转角与紧凑矢量路径（公式大括号/根号/分数线）；实现背景水印与页边竖排印章过滤、递归 XY-Cut 分栏（支持跨栏标题/摘要）、基线优先行聚类与公式支架/算子分组、段落切分；拖拽划词保留「空白起拖框选、文字起拖划词」语义，划词途中采用行锁定 + 分栏黏性与页边界夹取，不再因划过空白或页边距断选；实时划词选区与已保存文字荧光高亮统一经障碍感知矩形归并、矢量路径贴合与扫描线多边形求并，用 GPUI `PathBuilder::fill()` 一次绘制单轮廓圆角形状（外角圆角、内角半圆角），消除重叠色差（区域框选保持矩形）；复制文本自动合并段内换行、拼回行尾连字符并修复连字与分离重音。

## `latex-rust 3.0.3`

- **宿主字体度量与字体归属**：增加宿主字体的字形度量回调，并在数学盒模型保留字形所属字体。回退字形不使用主数学字体的脚本替换与重音度量。Folio 只消费盒模型，不调用该库的图片输出后端。

## `pdfcraft-fonts 0.16.1`

- **Type 3 补字轮廓缓存**：在 `script::japanese_glyph_from` 增加有界进程内缓存（按字体字节指针、长度与字符索引，上限 4096 条），避免每次 PDF 正文重写为同一字符重复解析 TTF 并 3 次细分 Bézier 轮廓。

## 宿主字体与 PDF 出口约定

- 字体沿用 `resources/fonts`，中文公式缺字时才读取系统微软雅黑。
- Markdown PDF 使用 `krilla` 写入上述绘制操作；整篇 `.tex` 编译保持 `latexmk` 流程。
