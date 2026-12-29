# folio-ui

`folio-ui` 是 Folio 的共享 GPUI 控件库，供主应用与仓库内自有文档视图共同使用。这里的组件只处理可复用的视觉、布局和交互原语，不读取 Workspace、文档缓冲、数据库行或具体面板状态。

当前使用方包括主应用中的顶部项目/标签选择、偏好设置、文件树、知识库筛选、回收站、Markdown Frontmatter、数据库弹层、AI 面板，以及主程序 `src/pdf/` 的页签与导航。

## 间距 token

应用界面间距统一使用 `folio_ui::SPACING`。基础网格为 4px，调用点按元素关系选择语义角色，不直接写入新的数字间距：

| Token | 值 | 关系 |
| --- | ---: | --- |
| `inline_tight` | 4px | 同一语义单元：图标与文字、标题与辅助说明 |
| `inline` / `stack_tight` | 8px | 同组操作、紧凑堆叠、紧凑内边距 |
| `stack` / `inset` | 12px | 组内行距、常规输入内边距 |
| `inset_surface` / `group_tight` | 16px | 卡片与浮层内边距、子组间隔 |
| `group` | 24px | 同级卡片、设置组、弹窗内容边距 |
| `section` | 32px | 独立区段、页面级分区间隔 |
| `page` | 48px | 长页面底部和空状态留白 |
| `canvas` | 64px | 欢迎页与画布级大留白 |

嵌套布局由父容器负责子项 `gap`，子项只负责自身内部 `padding`；有背景、边框或独立交互面的容器才拥有自己的内边距。外层关系间距必须大于容器内部微间距，形成“外松内紧”的共同区域。1px 边框、焦点环、命中区、滚动条内缩、动画位移、图标尺寸和文档排版节奏不属于间距 token。

## 模块结构

每个控件拥有独立源文件，`lib.rs` 只保留模块声明和公开导出，便于继续扩展：

```text
crates/folio-ui/
├── Cargo.toml
├── README.md
└── src/
    ├── lib.rs
    ├── disclosure.rs
    ├── motion.rs
    ├── dropdown_search.rs
    ├── reorder_motion.rs
    ├── scrollbar.rs
    ├── question_badge.rs
    ├── selection_indicator.rs
    └── toggle_switch.rs
```

| 控件 | 文件 | 用途 |
| --- | --- | --- |
| `motion` | `src/motion.rs` | 共享动效时长、缓动曲线和可中断的过渡状态。文件树和数据库分组通过 `FoldClip` 取折叠高度进度，自行管理可见行 |
| `sample_disclosure` / `fold_chevron` / `disclosure_body` | `src/disclosure.rs` | Markdown、LaTeX 与 PDF 大纲共用的折叠动效。每个父节点用稳定键采样一次，箭头和子树共享进度，收起完成后再卸载子树 |
| `question_badge` | `src/question_badge.rs` | PDF、Markdown 和 AI 回答共用的问题序号徽标。调用方传入从 1 开始的全局序号和相对坐标，负责绑定点击行为 |
| `SharedSelectionIndicator` | `src/selection_indicator.rs` | 在多个标签、选项或行之间复用并滑动同一个选中背景 |
| `DropdownSearch` | `src/dropdown_search.rs` | 包装 `gpui-kit::Select`，统一可搜索下拉弹层的搜索框 |
| `DropdownSearchField` | `src/dropdown_search.rs` | 供自管筛选和结果列表的弹层复用搜索框外壳 |
| `Scrollbar` / `StickyViewport` | `src/scrollbar.rs` | 共享叠放滚动条与宽内容吸底横向条 |
| `reorder_motion` | `src/reorder_motion.rs` | 共享拖拽排序物理与动效原语（弹簧、轻弹抬起、平滑跟手、涟漪避让、淡色插入线与光标/出界常量） |
| `ToggleSwitch` | `src/toggle_switch.rs` | 共享胶囊开关，带 macOS 风格弹簧位移与运动拉伸动效，支持 `Regular` / `Compact` 两档尺寸 |

## 共享叠放滚动条

`folio_ui::Scrollbar` 挂在不占布局宽度的 `16px` 边缘热区上，只负责拖动、轨道点击翻页与绘制；滚轮、键盘、焦点与选区仍由 GPUI 原生滚动容器处理。

- 静止：`4px` 宽，距边缘与轨道两端 `3px`，`rounded_full`，ink `35%`。
- 横向静止时始终显示同厚度的 `ink 6%` 浅灰轨道，滑块 ink `35%`，与普通横向滚动条一致。
- 悬停热区：`8px` 宽，ink `50%`，轨道 ink `6%`；拖拽时 ink `60%`；尺寸与透明度过渡约 `150ms`。
- 纵向默认隐藏，滚动后显示并在 `800ms` 后以 `200ms` 淡出；悬停或拖拽保持可见。
- 滑块长度最小 `32px`、最大轨道 `40%`，长度变化按 `1 - e^(-14 * dt)` 缓动；轨道点击平滑翻页约 `90%` 视口（`260ms`）。
- `.popover()` 使用 `10px` 通道并把滑块居中，供菜单/弹层使用；外层内容需预留通道内边距。
- `ScrollbarTheme` 取当前主题的 ink 与 background。
- `Scrollbar::sticky_horizontal(&StickyViewport)` 由 `StickyViewport::finish_frame` 选出当前视口中可见面积最大的横向溢出宽块；只要宽块仍在视口内就常驻叠放在视口底部向上 `2px`，并用该宽块的水平边界（对齐编辑器内容/限制行宽）作为轨道范围与热区。外观与普通横向滚动条一致，不再使用特殊实心/ring 样式。`StickyViewport::enter()` / `current_sticky_viewport()` 上下文让表格、HTML 表格与公式渲染器注册各自 `ScrollHandle` 与 bounds。
- 仅在可见性、宽度/透明度、长度或翻页动画运行时调用 `request_animation_frame`，静止隐藏时不空转重绘。

## 共享选中指示器

`SharedSelectionIndicator<K>` 把“哪个项目被选中”和“选中背景画在哪里”分开。调用方在每一行放置 `marker()`，再在行外层使用 `layer(selected, color)` 绘制唯一的共享背景。

```rust
use folio_ui::SharedSelectionIndicator;
use gpui::px;

struct Tabs {
    active: Tab,
    selection: SharedSelectionIndicator<Tab>,
}

fn render_tab(&self, tab: Tab) -> impl IntoElement {
    div()
        .relative()
        .child(self.selection.marker())
        .child(self.selection.layer(self.active.clone(), accent).radius(px(6.)))
        .child(tab_label(tab))
}
```

行为约定：

- 选中项变化时，指示器从当前采样位置平滑过渡到新目标，默认时长为 `SELECTION_ANIMATION_DURATION`（`200ms`），使用五次缓动曲线。
- 连续切换会从正在移动中的实际位置反向或改道，不从上一个逻辑目标跳变。
- `scope(...)` 用于隔离不同列表；跨作用域不会播放滑动动画。
- 系统开启“减少动态效果”时直接落到目标位置。
- `reset()` 清除当前采样状态，适合列表重建或布局整体切换。
- 通过 `radius`、`border`、`shadow`、`enabled` 和 `map_bounds` 调整视觉或把目标边界映射到最终绘制区域。

`SharedSelectionIndicatorLayer` 同样从 crate 根导出，但常规调用应使用 `SharedSelectionIndicator::layer`。

## 下拉搜索框

下拉、弹出选择器和可搜索选择菜单顶部的搜索输入统一使用 `DropdownSearch` 或 `DropdownSearchField`。二者共用本模块的 `dropdown_search_input_style`。

- 高度 `28px`，默认字号 `12px`，水平留白由弹层提供。
- 左侧 `13px` 搜索图标，图标与文字间距 `8px`，输入非空时显示清除按钮。
- 搜索区与列表共用弹层背景和圆角，图标与无边框 `Input` 在同一行居中排列。
- 共享壳显式使用主题界面字体和常规字重，避免从设置页、编辑器或其他弹层父级继承不同字体度量后产生基线偏移。
- 搜索区底部始终使用主题强调色 `ring`，调用方无需再绘制分割线。
- 聚焦与清除行为由 `InputState` 驱动，组件不持有业务查询状态。

### `DropdownSearch`

适用于已经使用 `gpui-kit::SelectState` 的下拉，例如偏好设置中的字体选择器。它复用 `Select` 的筛选、键盘操作和弹层定位，只统一弹层内的搜索框外观。

```rust
use folio_ui::DropdownSearch;
use gpui::px;

DropdownSearch::new(&self.font_selector)
    .search_placeholder("搜索字体…")
    .menu_width(px(240.))
    .disabled(false)
```

`DropdownSearch` 实现 `Styled` 与 `Sizable`，触发器的宽高、圆角、背景和字号继续通过常规 GPUI 样式链设置。它还提供：

- `placeholder`
- `search_placeholder`
- `menu_width`
- `menu_max_h`
- `highlight_matches`
- `disabled`

### `DropdownSearchField`

适用于自己拥有搜索输入和结果列表的弹层，例如数据库选项、标签、文件夹选择器，Frontmatter 选择器，项目菜单，AI 历史和模型选择弹层。

```rust
use folio_ui::DropdownSearchField;

DropdownSearchField::new(&self.option_search_input)
```

调用方负责：

- 创建并持有 `InputState`，设置占位文案与初始焦点。
- 订阅输入变化，筛选或提交结果列表。
- 管理弹层位置、键盘导航和关闭行为。

组件持有搜索框外壳、垂直居中、搜索图标与清除按钮。已有排版需要覆盖字号或字体时，可链式调用 `text_size` 和 `font_family`；尺寸、圆角、边框、内边距和对齐方式保持统一。

## 共享拖拽排序动效原语（`reorder_motion`）

`crates/folio-ui/src/reorder_motion.rs` 为项目内所有支持拖拽排序的列表、横排和块级容器提供统一的差异化动效与物理契约，由 `folio-markdown-editor`（块与表格行/列排序）和 `database`（表格列头排序）共同消费：

- **光标常量**：`REORDER_HOVER_CURSOR`（`PointingHand`）与 `REORDER_DRAG_CURSOR`（`ClosedHand`）。
- **差异化曲线**：
  - `PointerFollower`：指数响应平滑跟手，模拟人手拖动而非生硬绑定像素。
  - `lift_pop_curve`：`155ms` 轻快弹出曲线，与落位弹簧分离；纵向浮卡配合 `VERTICAL_LIFT_SIDE_OFFSET_PX` 侧移与 `VERTICAL_LIFT_SCALE`（`0.90`）收缩，横向浮卡配合 `HORIZONTAL_LIFT_TOP_OFFSET_PX` 浮于行上方。
  - `Spring1D` / `spring_settle_progress`：约 `0.25s` 稳定、微过冲（~3%）的解析阻尼弹簧，用于落位与取消弹回。
- **涟漪避让（`RippleField<K>`）**：以插入线为原点向外计数 $n$（紧邻 $n=0$），位移为 $A \times 0.7^n$（`RipplePreset::Icon` 10px、`RipplePreset::Card` 8px），启动延迟 $24\text{ms} \times n$，所有相邻项均通过独立 `Spring1D` 避让与归位；调用方应通过相对偏移或 `window.with_element_offset` 施加位移，避免每帧触发父布局重排。
- **插入线（`DropIndicatorMotion` + `paint_drop_indicator`）**：使用主题强调色的 `2px` 细线；出现时从中心轻轻展开，切换间隙时平滑滑动，原位置或出界（`is_outside_cancel_bounds`）时隐藏并收起。
- 全部状态机在 `reduce_motion` 开启时自动跳过过渡与过冲，并在收敛后停止请求动画帧。

## 选择指南

- 需要完整下拉行为且已有 `SelectState`：使用 `DropdownSearch`。
- 弹层有自定义结果行、创建项、多选或独立筛选状态：保留功能模块自己的列表与事件处理，只在顶部使用 `DropdownSearchField`。
- 需要在多个行之间移动同一个选中背景：使用 `SharedSelectionIndicator`。
- 文件树、侧栏筛选、查找替换等常驻搜索框继续使用 `src/ui/input.rs` 的 `SearchField`，它们不属于下拉搜索。

## 依赖边界

- `folio-ui` 可以依赖 `gpui` 与 `gpui-kit`，但不得反向依赖主应用模块、Workspace 或具体文档视图。
- `crates/folio-markdown-editor` 保持仅依赖 `gpui-kit` 公开宿主层与 `folio-ui` 共享控件（不反向依赖主应用模块/Workspace）。代码块语言选择器复用 `folio_ui::DropdownSearch`，宽表格横向条复用 `folio_ui::Scrollbar` / `StickyViewport`。
- 主应用已有统一出口 `src/ui/mod.rs`；文档或面板需要复用共享控件时，优先通过该出口或直接使用 `folio_ui` 的公开类型。

## 扩展新组件

1. 在 `crates/folio-ui/src/` 新建独立模块，例如 `segmented_control.rs`。
2. 在 `src/lib.rs` 只添加 `mod` 与公开 `pub use`，不把实现继续堆进入口文件。
3. 组件只接收完成工作所需的实体、回调和样式参数，不读取业务全局状态。
4. 在本文档补充用途、API、视觉或交互约束、调用方职责和使用边界。
5. 如果属于前端通用规范，同时在 `docs/development/guidelines/FrontExperience.md` 引用。
6. 运行对应调用方的定向编译检查，不新增只验证常量或框架行为的测试。

## 验证

改动共享控件或调用点后运行：

```powershell
cargo check --offline --bin folio-gpui-prototype
```

涉及 PDF 等独立 crate 的公开 API 变更时，再运行对应的定向检查。
