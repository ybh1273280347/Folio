# 重复公式请求的缓存开销

[NSH v0.11.1](https://github.com/longbridge/nsh/releases/tag/v0.11.1) 中的 [#7816](https://github.com/longbridge/nsh/pull/7816) 在流式更新之间复用公式排版和失败结果。Folio 的 `src/math/mod.rs` 已有 512 项缓存、后台请求去重和导出期间的保留机制。Markdown、AI 回复和批注共用这条路径。

原来的每次查询都在构造带版本前缀的字符串，再把 SHA-256 的每个字节格式化成十六进制。现在直接输入定长的数学字体标识、显示模式和回退字体 ID，再输入原始 TeX。缓存和工作线程传递 32 字节摘要。键只在当前进程内使用，缩放和主题仍在绘制阶段生效。

## Windows 本机 Release 对照

基线为 `6489909f` 加基准提交 `d4533089`。同一台机器、同一条命令，每批 128 个不同的求和分式，行内和块级各半。首批预热，后续 300 批按整批耗时排序，单位为微秒。

| FormulaCache::request | 原 p50 | 新 p50 | 原 p95 | 新 p95 |
|---|---:|---:|---:|---:|
| 重复请求仍在排队的公式 | 274.8 | 10.7 | 360.9 | 10.8 |
| 已缓存失败结果 | 309.4 | 16.7 | 435.0 | 17.2 |

第二组预置失败结果，计入错误字符串克隆。两组都执行真实查找，第一组检查只入队 128 次。优化版另在计时后检查缩放复用，以及显示模式、数学字体和回退字体分别触发新请求。

```powershell
cargo test --release --locked --bin folio-gpui-prototype -- math::tests:: math::layout::tests:: --include-ignored --nocapture --test-threads=1
```

计时不含外层互斥锁、成功布局的 Arc 克隆、后台排版和 GPUI 绘制。两组中位数每批节省约 0.26 和 0.29 毫秒，不能据此推算帧率或首次排版耗时。

## 其他候选

- [#7814](https://github.com/longbridge/nsh/pull/7814) 将超长行的可见内容限制到前一万个字符，超出部分的光标与命中位置也会改变。采用前需单独决定编辑语义。
- [#7661](https://github.com/longbridge/nsh/pull/7661) 修复像素取整引起的虚拟列表反复布局。Folio 的 `CullState::finish_frame` 也从相邻块位置计算高度。尚未确认有相同的持续重排，保留现有高度计算。后续可在不同缩放比例下记录 Ctrl+End 后的静止帧数和高度变化。
- [#7370](https://github.com/longbridge/nsh/pull/7370) 优化数据表整列复制时对数据和显示顺序的重复访问。未在 Folio 数据库模块找到对应的整列复制循环。
