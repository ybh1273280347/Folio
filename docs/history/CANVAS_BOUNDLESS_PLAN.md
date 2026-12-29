# Folio 新一代画布定稿方案（基于 Boundless 二开）

> 状态：已定稿  
> 分支：`feat/folio-canvas-boundless`  
> 上游参考：`https://github.com/tsingliuwin/boundless.git`（协议：AGPL-3.0）

## 1. 目标与边界

- **替换自维护画布内核**：不再维护原有 `src/canvas` 手写引擎，基于 `tsingliuwin/boundless`（Rust + GPUI 0.3）抽取纯白板引擎，封装为工作区独立 crate `crates/folio-canvas`。
- **移除思维导图自动排版**：不再保留树形视图（`CanvasViewMode::Tree` / `TreeLayoutMode`）、`parentId` 层级树与自动排布，聚焦自由无限白板 + 知识卡片体验。
- **保留 Folio 核心能力**：
  - 完整保留 Folio 笔记双链、反链索引（`.folio/metadata.sqlite3` 的 `canvas_links`）、知识图谱/文档数据库联动、Markdown/PDF「发送到画布」与拖拽摘录、卡片右上角悬停预览与点击跳转原文。
  - AI 工具接入暂不随本轮交付，完整规划已沉淀至后续需求文档 [CANVAS_AI_ROADMAP.md](../development/roadmap/CANVAS_AI_ROADMAP.md)。
  - UI 与交互严格遵从 [FrontExperience.md](../development/guidelines/FrontExperience.md) 的 Folio 设计语言并对齐 Excalidraw 的核心操作心智，彻底剥离 Boundless 的独立窗口壳层（顶栏、资源管理器、独立设置页、rig AI 面板、自动更新、`gpui-component 1.1`）。
- **协议与字体打包**：
  - 接受 AGPL-3.0 协议，在 `resources/licenses/BOUNDLESS-LICENSE-AGPL-3.0.txt` 登记协议副本。
  - 打包 `Excalifont.ttf`、`Xiaolai-Regular.ttf` 与 `Xiaolai-OFL.txt` 至 `resources/fonts/`，在应用启动及 SVG/PDF 导出链路中注册。

## 2. 模块归属与依赖方向

```text
crates/folio-canvas/          # 纯画布引擎（不依赖主包 workspace）
├── Cargo.toml
└── src/
    ├── lib.rs                # 公开契约导出
    ├── anchor.rs             # KnowledgeAnchor / NormalizedRect
    ├── scene/
    │   ├── mod.rs            # Scene / SceneFile (type="folio-canvas", version=2) / z-order / 路径重定位
    │   └── element.rs        # Element / ElementKind(几何/线/箭头/手绘/多边形/图片/文本/NoteCard) / ElementStyle
    ├── render/
    │   ├── mod.rs            # 字体别名、文本测量、控制点与选框几何、点阵网格
    │   ├── rough.rs          # rough 手绘线条、排线/密排/实心/渐变填充与箭头
    │   ├── wash.rs           # 水彩填充（支持样式面板「彩」填充）
    │   └── cache.rs          # 渲染缓存
    ├── ink/                  # 压感收集、平滑与轮廓生成
    ├── camera.rs             # 世界↔屏幕坐标变换、光标锚定缩放、适应视图
    ├── history.rs            # 事务撤销/重做栈
    ├── text.rs               # 文本与绑定标签内联编辑状态
    ├── tools.rs              # ActiveTool 与指针拖拽状态机
    ├── ops.rs                # 结构化增量操作 CanvasOp 与事务校验
    ├── export.rs             # 整图/选区 SVG、PNG（resvg）、PDF（krilla）导出
    ├── platform.rs           # Windows WM_POINTER 压感与即时光标刷新
    └── view/                 # 画布绘制、命中检测、交互处理与 Folio 风格悬浮控件

src/canvas/                   # Folio 主包薄适配层
├── mod.rs                    # CanvasPane 装配（主题、i18n、MathEngine 摘录悬停预览、快捷键）
└── index.rs                  # 扫描 SceneFile 中 NoteCard 与文件引用，同步 SQLite canvas_links
```

- **解耦历史跨模块引用**：[src/graph/pane/geometry.rs](../../src/graph/pane/geometry.rs) 原引用的 `crate::canvas::interaction::Camera` 迁为 `graph` 模块自有轻量 `GraphCamera`。
- **架构约束**：遵守 [tests/architecture_boundaries.rs](../../tests/architecture_boundaries.rs)，`crates/folio-canvas` 与 `src/canvas` 不反向依赖 `workspace`。

## 3. 文件格式（`.canvas` 新版统一 JSON）

- 沿用 `.canvas` 扩展名，**不兼容旧版 JSON Canvas 1.0 数据**。
- 顶层结构：
  ```json
  {
    "type": "folio-canvas",
    "version": 2,
    "camera": { "x": 0.0, "y": 0.0, "zoom": 1.0 },
    "show_grid": false,
    "background": null,
    "elements": []
  }
  ```
- **已裁剪项**：无 `pages`（多页 Slide/放映）、无 `texture`（纸张纹理）、无思维导图树元数据。
- **一等元素 `ElementKind`**：
  - 图形与绘制：`Rectangle`、`Ellipse`、`Diamond`、`Polygon`、`Line`、`Arrow`（支持起止点吸附绑定到图形或卡片）、`Freedraw`、`Image`（相对画布目录路径）、`Text`（支持 `container_id` 绑定标签）。
  - 知识引用卡片：`NoteCard { anchor: KnowledgeAnchor, note: Option<String>, file: Option<String> }`。
  - 外部链接卡片：`LinkCard { url: String, title: Option<String>, note: Option<String> }`。
  - 元素附加链接：`Element.link: Option<ElementLink>`（支持任意元素挂载外部 URL 或项目文档锚点，右上角图标悬停预览、点击跳转，文档链接同步写入 `canvas_links`）。

## 4. UI 与交互规范（Folio 风格 + Excalidraw 对齐）

全部使用 `folio-ui`、`SPACING`、`RADIUS` 与 `src/theme.rs` 令牌，跟随浅色/深色主题与应用语言自动切换：

1. **零常驻顶栏与侧轨**：内容区直顶标签栏下方，默认底板使用 `palette.island_canvas()`。
2. **标签栏右侧槽位（主标签 & 分屏阅读栏一致）**：保留 3 个高频入口（`26×26`）：网格开关、导出菜单（SVG / PNG / PDF，支持整图或选区）、复制源码。
3. **顶部居中悬浮工具胶囊**（柔和投影 + 发丝边）：
   `工具锁定(🔒)` | `抓手(H)` · `选择(V)` · `矩形(R)` · `菱形(D)` · `椭圆(O)` · `箭头(A)` · `直线(L)` · `画笔(P)` · `文本(T)` · `笔记卡片(N)` · `橡皮擦(E)` | `更多(⋮)`（悬停即展开二级浮窗：插入图片 / 插入外部链接卡片）。
   - 绘制完成后默认自动回退选择态（开启工具锁定时保持连续绘制）。
   - 橡皮擦支持拖拽标灰预览与反悔：中途按 `Esc` 或切换工具不执行删除，按住 `Alt` 扫过取消标记，松手一次性提交单步撤销。
4. **左侧按需样式浮板**（选中元素或激活绘图/文本工具时显示，带中/英分组标题，**无纸张纹理设置**）：
   - 描边（5 预设色 + 当前色块/无描边）
   - 背景（透明棋盘格 + 4 柔和预设色 + 当前色块）
   - 填充（3 图标）：条纹（Hachure）/ 网格（CrossHatch）/ 实心背景（Solid）
   - 线宽（细 / 中 / 粗）
   - 线型（实线 / 虚线 / 点线；连接线额外支持直线 / 曲线）
   - 手绘感（工整 `0.0` 默认 / 手绘 / 狂野）
   - 边角（直角 / 圆角，默认圆角）
   - 不透明度（`0–100` 滑块）
   - 层级（置底 / 下移一层 / 上移一层 / 置顶）
   - 操作（创建副本 / 删除 / 挂载链接）
   - 文本与笔刷上下文分组：常规字体自动读取设置中的 `interface_font` 与 `cjk_fallback_font`，手写体使用打包的 `Excalifont` + `Xiaolai`。
5. **卡片与链接统一交互（防误触）**：
   - 文档卡片、摘录卡片、外部链接卡片及挂载了链接的元素，**仅右上角图标响应悬停预览与点击跳转**；卡片标题栏与正文仅负责选中、拖拽与双击编辑。
   - 在画布空白处粘贴 `http(s)://` 自动生成外部链接卡片；选中单个非卡片元素时粘贴 `http(s)://` 直接挂载为该元素的外部链接。
6. **直觉手势**：
   - **右键拖拽 / `抓手(H)` / `Space + 左键` / 中键**：平移画布；
   - **左键点击/空白拖拽**：选择态点选与矩形框选；
   - **滚轮/触控板**：光标锚定缩放与平移；
   - **拖入摘录**：接收 Markdown / PDF 的 `CanvasExcerptDrag` 直接落点生成 `NoteCard`。
7. **右下角标准视口胶囊**：`[ −  N%  + | 100% ]`（点击百分比适应视图，点击 `100%` 复位）。

## 5. 分阶段交付与提交节奏

优先完成 **Phase 1 ~ Phase 3.5**（人类交互、Excalidraw 对齐视觉与卡片链接体验、双链反链、导出），构建可运行桌面测试版供用户体验验收；体验通过后合并回 `main`。**Phase 4（AI 工具接入）**延后至后续迭代，详规见 [CANVAS_AI_ROADMAP.md](../development/roadmap/CANVAS_AI_ROADMAP.md)。

- **Commit 0**：`docs(canvas): 添加基于 Boundless 二开的画布定稿方案`
- **Phase 1**：`feat(canvas): 创建 folio-canvas 内核并移植 Boundless 场景与渲染引擎`
  - 创建 `crates/folio-canvas`、打包并注册字体与协议、解耦 `src/graph` 的 `Camera`、实现 `NoteCard` 与箭头吸附与核心单测。
- **Phase 2**：`feat(canvas): 实现 Folio 风格画布视图与完整交互体验`
  - 替换 `CanvasPane`（顶部居中悬浮工具胶囊、左侧样式浮板、右下角视口胶囊、右键平移、手绘压感、文本与标签内联编辑、`NoteCard` 卡片/悬停 Markdown+公式预览/双击跳转/拖放摘录、主标签与分屏同步）。
- **Phase 3**：`feat(canvas): 接通新版画布双链反链索引与 SVG/PNG/PDF 导出`
  - 切换 `src/canvas/index.rs`、`src/workspace/documents/canvas_links.rs` 与标签栏右侧导出/网格入口；通过定向测试并构建桌面测试版交付体验验收。
- **Phase 4（体验通过后）**：`feat(canvas): 接入新版画布 Pi AI 工具并清理遗留代码`
  - 升级 `pi-host/tools/workspace/canvas-tools.mjs` 与 `src/workspace/tools/canvas.rs`（移除导图布局工具，接入新白板原语与 `NoteCard` 事务编辑 + 单步撤销），清理遗留代码与 i18n。
