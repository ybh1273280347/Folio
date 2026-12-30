# Folio AI 工具批量能力审计

基线为 `a9d4131e`。范围覆盖 [Pi 宿主注册表](../../../pi-host/host.mjs)、[工具参数](../../../pi-host/tools/)、[工作区执行入口](../../../src/workspace/tools/) 和内置本地工具的替代路径。外部 MCP 工具由各自服务提供。优先级依据重复调用场景和可复用工作量，未采集用户会话或调用频率。

## 优先实施的 11 个工具

| 批次 | 工具 | 基线限制 | 目标及验收重点 |
| --- | --- | --- | --- |
| 1 文献 | folio_pdf_read | 单文件、单连续区间 | 多文件和离散页码，同一文件复用解析，限制总页数，核对页号与 OCR 缓存来源 |
| 1 文献 | folio_pdf_info | 一个输入 | 分文件返回元数据，缺失文件不影响其他项 |
| 1 文献 | folio_pdf_metadata_update | 一份输出 | 各自设置字段和输出，保护源文件，检查输出冲突及覆盖规则 |
| 2 联网 | exa_search | 单查询 | 分查询保留学术模式、域名过滤与证据 |
| 2 联网 | baidu_qianfan_search | 单查询 | 分查询保留时效和来源限制 |
| 2 联网 | web_fetch | 单 URL | 批量 HTTP、动态网页与 PDF，保留每项页码和模式，合并相同请求 |
| 3 标签 | folio_file_tags_update | 多文件共用一套增删规则 | 每组文件可应用不同增删、创建和颜色规则，保留无关标签 |
| 3 标签 | folio_tags_manage | 一项全局操作 | 组合改名、改色和删除，保留审批与撤销语义 |
| 4 关联 | folio_graph_neighbors | 一个中心文件 | 同一图谱快照查多个中心，保留深度和附件选项 |
| 4 关联 | folio_graph_path | 一对端点 | 同一快照查询多对路径，逐项保留方向 |
| 4 关联 | folio_annotations_list | 一个文件 | 跨文件列出批注，保留文件归属、局部 ID 和纯荧光过滤 |

## 共同约定

- 沿用工具名、通道和单条格式。批量传非空 `items`，每项使用原有单条字段，不与顶层单条字段混用。一批只有一次模型工具调用。工具描述和相关技能引导模型合并独立任务。
- 独立项目按输入顺序返回 `results`。全部成功为 `ok`，部分成功为 `partial`，全部失败为 `error`。空搜索结果属于成功。调用方按项检查错误，只重试需要重试的项目。格式错误、取消、项目失效或整批审批失败可以终止整批。
- 每种工具负责自己的执行策略。限制批量大小和内容预算，截断必须可见。联网限制并发并传递取消信号，不能假设减少模型轮次就能减少供应商计费次数。写入沿用原有项目边界、覆盖和审批规则，已落盘的独立文件不承诺跨文件事务。
- 标签变更先汇总预览，审批覆盖实际提交的变更。全局定义和文件关联可能相互影响，不能把彼此依赖的操作当成并行写入。保留版本复核和失败语义。
- 每批独立提交，先跑针对性宿主和执行端检查。最终使用快速构建、隔离项目及本地可控模型验收桌面调用、落盘、错误与旧参数兼容性。模拟网络结果和真实外部服务验证分开记录。

## 已覆盖的能力

| 工具 | 当前能力 |
| --- | --- |
| batch_search、quick_outline、read_slices、apply_edits | 多查询、多文件结构、行区间及多文件编辑。Pi 内置 read、edit、write 继续保留单文件入口 |
| folio_tex_compile、folio_move_to_trash | 多路径和目录处理 |
| folio_database_query、folio_database_get_properties、folio_database_set_properties | 查询多行、批量读写属性及完整标签集合，区别于选择性增删标签 |
| folio_tags_list、folio_files_query | 空间标签列表、多路径及多条件文件查询 |
| folio_kb_search、folio_kb_reindex | 多子查询融合、批量 PDF 精修和索引 |
| folio_pdf_merge、folio_drawio_edit_cells | 多输入合并、单图多元素操作 |
| folio_annotation_create、folio_annotation_update、folio_annotation_delete | 同文件多条批注写入，跨文件写入暂缓 |

## 暂缓范围

| 工具 | 原因 |
| --- | --- |
| folio_ocr_parse | 云任务成本、排队、取消及多来源产物需单独设计，项目 PDF 已有批量精修 |
| folio_pdf_split、folio_pdf_edit_pages、folio_pdf_security | 已能按页段操作或涉及密码，多源多输出冲突和变换顺序需另行设计 |
| folio_drawio_read、folio_drawio_create、folio_drawio_update | 完整 XML 体积大，需单独设计多图返回和覆盖规则 |
| folio_drawio_get_selection、folio_graph_overview、folio_kb_status | 当前选区或整个项目已有明确作用域 |
| folio_database_create_base | 单库已支持多视图，批量建库优先级低 |
| run_python、内置命令执行 | 已能在一次脚本中组织任务，保留现有审批、退出码和取消语义 |
| folio_canvas_read、folio_canvas_get_selection、folio_canvas_create、folio_canvas_apply_ops、folio_canvas_layout | 工作区返回 canvas_ai_pending_phase4，随画布功能接通后评估 |
