# folio-ui

`folio-ui` 是 Folio 的共享 GPUI 控件库，供主应用与仓库内自有文档视图共同使用。这里的组件只处理可复用的视觉、布局和交互原语，不读取 Workspace、文档缓冲、数据库行或具体面板状态。

当前使用方包括主应用中的顶部项目/标签选择、偏好设置、文件树、知识库筛选、回收站、Markdown Frontmatter、数据库弹层、AI 面板，以及 `vendor/gpui-pdf` 的页签与导航。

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
    ├── dropdown_search.rs
    ├── scrollbar.rs
    └── selection_indicator.rs
```

| 控件 | 文件 | 用途 |
| --- | --- | --- |
| `SharedSelectionIndicator` | `src/selection_indicator.rs` | 在多个标签、选项或行之间复用并滑动同一个选中背景 |
| `DropdownSearch` | `src/dropdown_search.rs` | 包装 `gpui-kit::Select`，统一可搜索下拉弹层的搜索框 |
| `DropdownSearchField` | `src/dropdown_search.rs` | 供自管筛选和结果列表的弹层复用搜索框外壳 |
| `Scrollbar` / `StickyViewport` | `src/scrollbar.rs` | 共享叠放滚动条与宽内容吸底横向条 |

## 共享叠放滚动条

`folio_ui::Scrollbar` 挂在不占布局宽度的 `16px` 边缘热区上，只负责拖动、轨道点击翻页与绘制；滚轮、键盘、焦点与选区仍由 GPUI 原生滚动容器处理。

- 纵向静止：`4px` 宽，距边缘与轨道两端 `3px`，`rounded_full`，ink `35%`。
- 横向静止：`6px` 厚，始终显示同样 `6px` 厚、ink `6%` 的浅灰轨道和 ink `35%` 的滑块，外观对齐普通横向滚动条。
- 悬停热区：`8px` 宽/厚，ink `50%`，轨道 ink `6%`；拖拽时 ink `60%`；尺寸与透明度过渡约 `150ms`。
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

下拉、弹出选择器和可搜索选择菜单顶部的搜索输入统一使用 `DropdownSearch` 或 `DropdownSearchField`。二者共用 `gpui_kit::component::select::dropdown_search_input_style` 的视觉契约：

- 高度 `28px`，默认字号 `12px`，圆角 `6px`，水平内边距 `8px`。
- 左侧 `13px` 搜索图标，图标与文字间距 `8px`，输入非空时显示清除按钮。
- 边框、圆角、内边距、背景和垂直居中由外层搜索壳统一持有；图标与无边框 `Input` 作为同一行居中排列，避免文字、图标和边框分属两层时产生偏移。
- 共享壳显式使用主题界面字体和常规字重，避免从设置页、编辑器或其他弹层父级继承不同字体度量后产生基线偏移。
- 背景、边框、文字和焦点状态沿用当前 `gpui-kit` 主题令牌，聚焦时外壳边框切换到主题焦点色。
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

## 选择指南

- 需要完整下拉行为且已有 `SelectState`：使用 `DropdownSearch`。
- 弹层有自定义结果行、创建项、多选或独立筛选状态：保留功能模块自己的列表与事件处理，只在顶部使用 `DropdownSearchField`。
- 需要在多个行之间移动同一个选中背景：使用 `SharedSelectionIndicator`。
- 文件树、侧栏筛选、查找替换等常驻搜索框继续使用 `src/ui/input.rs` 的 `SearchField`，它们不属于下拉搜索。

## 依赖边界

- `folio-ui` 可以依赖 `gpui` 与 `gpui-kit`，但不得反向依赖主应用模块、Workspace 或具体文档视图。
- `vendor/gpui-pdf` 通过相对路径依赖 `folio-ui`，因此这里不能引入会依赖 `gpui-pdf` 的循环依赖。
- `vendor/gpui-kit-markdown-editor` 保持仅依赖 `gpui-kit` 公开宿主层与 `folio-ui` 共享控件（不反向依赖主应用模块/Workspace）。代码块语言选择器直接消费同一个 `gpui_kit::component::select::dropdown_search_input_style`，宽表格横向条复用 `folio_ui::Scrollbar` / `StickyViewport`。
- 主应用已有统一出口 `src/ui/mod.rs`；文档或面板需要复用共享控件时，优先通过该出口或直接使用 `folio_ui` 的公开类型。

## 扩展新组件

1. 在 `crates/folio-ui/src/` 新建独立模块，例如 `segmented_control.rs`。
2. 在 `src/lib.rs` 只添加 `mod` 与公开 `pub use`，不把实现继续堆进入口文件。
3. 组件只接收完成工作所需的实体、回调和样式参数，不读取业务全局状态。
4. 在本文档补充用途、API、视觉或交互约束、调用方职责和使用边界。
5. 如果属于前端通用规范，同时在 `FrontExperience.md` 引用。
6. 运行对应调用方的定向编译检查，不新增只验证常量或框架行为的测试。

## 验证

改动共享控件或调用点后运行：

```powershell
cargo check --offline --bin folio-gpui-prototype
```

涉及 PDF 等独立 crate 的公开 API 变更时，再运行对应的定向检查。
