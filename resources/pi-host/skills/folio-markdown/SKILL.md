---
name: folio-markdown
description: 当用户明确提出它们现在在Folio进行Markdown写作时触发
disable-model-invocation: false
---

# Folio Markdown 写作提示

> 给 AI：在 Folio 中编写 `.md` 文档时遵循以下约定。Folio 是 GFM + 自定义扩展的所见即所得编辑器；下面只讲「支持什么、怎么写、避开哪些坑」。

## 基础格式

标准 CommonMark / GFM 均可用：标题、列表、引用、`**粗体**`、`*斜体*`、行内 `` `code` ``、`~~删除线~~`、裸 URL 自动链接、任务列表 `- [ ]` / `- [x]`，以及 Folio 已实现的上下标。

```markdown
正文 **粗体** *斜体* ~~删除线~~ 和行内 `code`。
- [x] 已完成
- [ ] 待办
上标：x<sup>2</sup>；下标：H<sub>2</sub>O。
```

脚注语法目前只保留源码，尚未显示脚注编号、脚注区域或跳转关系。需要可靠显示的脚注不要写成 `[^1]`；完整设计见仓库中的 `FOLIO_FOOTNOTES.md`。

Markdown 中的 HTML 只支持有限标签，不执行脚本，也不把 HTML 当作浏览器页面处理。可用的常用标签包括 `<strong> <b> <em> <i> <u> <ins> <var> <s> <del> <strike> <mark> <code> <kbd> <samp> <tt> <a> <sup> <sub> <br>` 和 `<details>/<summary>`。`<span>` 只建议用于 `style="color: ..."`，图片使用 Markdown 的 `![alt](path)` 写法。现有 `<div>` 容器和 HTML 表格可以保留，但不要用它们、`style`、`align` 或任意 CSS 做普通文档排版。

## 字体颜色与荧光高亮

Folio 支持行内**字体前景色**与**荧光笔背景高亮**，可与 `**粗体**`、`*斜体*`、`<u>下划线</u>` 等组合使用，并会在导出 PDF 时保留颜色。

- **字体颜色**：用 `<span style="color: #rrggbb">文字</span>`（也兼容 `#rgb`、标准 CSS 颜色名如 `red` / `blue` 及 `<font color="#rrggbb">`，保存/序列化时统一规范为 `<span style="color: #rrggbb">...</span>`）。
- **默认常用字体色号**（编辑器快捷栏预设，支持用户在快捷栏增删改，上限 10 个）：
  - 红：`#dc2626`
  - 橙：`#ea580c`
  - 绿：`#16a34a`
  - 青：`#0d9488`
  - 蓝：`#2563eb`
  - 紫：`#7c3aed`
- **荧光笔背景高亮**：用 `<mark>文字</mark>`（默认浅黄 `#fef08a`）或 `<mark color="#rrggbb">文字</mark>`（也兼容 `style="background-color: #rrggbb"`）。**不要写 `==文字==`**，`==` 在 Folio 中按字面量显示。
- **内置 5 种荧光高亮色号**（同时用于阅读批注颜色）：
  - 黄色 `yellow`（默认 `<mark>`）：`#fef08a`
  - 绿色 `green`：`#bbf7d0`
  - 蓝色 `blue`：`#bae6fd`
  - 粉色 `pink`：`#fbcfe8`
  - 橙色 `orange`：`#fed7aa`

```markdown
<span style="color: #dc2626">红色警示文字</span>，或 <span style="color: #2563eb">**蓝色加粗**</span>。
默认 <mark>黄色荧光高亮</mark>，或指定 <mark color="#bae6fd">蓝色荧光背景</mark>。
组合：<mark color="#fef08a"><span style="color: #dc2626">**黄底红字加粗**</span></mark>。
```

- `<span>` 只有 `style="color: ..."` 会生效；`font-size`、`margin`、`text-align` 等其他 CSS 不会被渲染。
- 若需要给文档加带评论的阅读批注，请使用 `folio_annotation_create` 工具（见 `folio-annotations` 技能），不要手写 `<mark>` 冒充批注。

## 数学公式

行内用 `$...$` 或 `\(...\)`，块级用 `$$...$$` 或 `\[...\]`。围栏内侧的空格合法且会保留（`$ x^2 $` 不是错误）。

```markdown
行内：$E=mc^2$ 或 \( a^2+b^2=c^2 \)。
块级：
$$
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
$$
```

- **块级公式让围栏独占整行**（`$$` / 公式 / `$$` 三行）。紧贴正文写在一行会被强改写成独立块。
- **金额、货币符号必须转义**：写 `\$5`、`\$20`。裸 `$` 会开启行内公式；只有未闭合的 `$` 才保持字面文本，成对的 `$...$` 会被吃掉。
- **代码里的公式不渲染**：想展示 `$...$` 字面量，就放进行内代码或围栏代码块。
- 空公式（`$$ $$`）不识别；排版失败会显示 `公式 · 公式排版失败：原因` 而不是报错中断。
- 从别处复制来的 `\\(...\\)` / `\\[...\\]`（双反斜杠）也能识别，会自动规整。

## 提示块（Alerts）

引用块首行写 marker，**marker 必须独占首行**（同一行再写文字会退化成普通引用块）：

```markdown
> [!NOTE]
> 这是正文，可以多行、列表。
```

- 标准 5 种：`NOTE`、`TIP`、`IMPORTANT`、`WARNING`、`CAUTION`。
- Folio 另支持更多 badge（大小写不敏感）：`info, abstract, summary, tldr, success, check, done, question, help, faq, todo, danger, error, failure, fail, missing, bug, example, quote, cite` 等。
- 想带标题、或要折叠，用 `+`（默认展开）/ `-`（默认折叠）后缀，标题写在 marker 同行：

```markdown
> [!NOTE]+ 展开的默认标题
> 内容。

> [!TIP]- 点击展开
> 折叠起来的补充说明。
```

折叠名可自定义（如 `> [!CUSTOM]- 我的块`）。折叠只是视图状态，PDF 导出始终显示完整正文——不要靠折叠隐藏信息。

## 折叠区域 details

用原生 `<details>` / `<summary>`；summary 与正文之间**留一个空行**：

```markdown
<details>
<summary>更多细节</summary>

正文内容。

</details>
```

## emoji

文档里**直接写 Unicode emoji**（😄 ❤️ 🚀 🔥 👍）。`:smile` 只是输入时唤起候选的搜索串，选中后会替换掉，**不会**在文档里留下 `:name:`；写 `:smile:` 得不到 emoji。

## 表格

GFM 管道表格，支持左/中/右对齐（`:---` / `:---:` / `---:`），单元格可编辑。单元格内两种公式写法都保留：`$ x $` 与 `\( \frac{1}{2} \)`。

```markdown
| 变量 | 定义 | 取值 |
| :--- | :---: | ---: |
| $ x $ | \( \frac{1}{2} \) | 42 |
```

## 代码块

围栏写法 ```lang ... ```，语言 token 会被保留并用于语法高亮（tree-sitter）。代码块内不解析公式。

````markdown
```python
def f(x):
    return x**2   # 这里的 $ x $ 不会渲染成公式
```
````

## 链接与图片

`Ctrl + 左键` 点击链接才跳转（普通左键进入编辑）。支持：

```markdown
[同目录](./other.md)
[工作区根相对](/guide.md)        # 从项目根目录解析
[带锚点](./guide.md#快速开始)
[外部](https://example.com)      # 系统浏览器打开
![图片](<shot.png>)              # 图片名用尖括号包裹
```

锚点里的 `%20` 不会被解码，写锚点时用原样文字。

## 标题

正文的 `# 标题` 是正常的 H1。Folio 顶部还有一个独立的「标题输入框」，默认值取自文件名、回车会重命名文件——**它不写入正文，也不与正文 H1 联动**。不要把文件名当正文标题写进 `#`。

## 常见坑速查

| 别这样 | 改成 | 原因 |
| :--- | :--- | :--- |
| 价格 `$5` | `\$5` | 裸 `$` 会被当成公式围栏 |
| `:smile:` | 😄 | emoji 是 Unicode，不是 `:name:` |
| `==重点==` | `<mark>重点</mark>` 或 `<mark color="#fef08a">重点</mark>` | Folio 不解析 `==...==` |
| `<div style="color:red">` / `font-size` | `<span style="color: #dc2626">...</span>` | 仅 `<span style="color: ...">` 生效，不做其他 CSS 排版 |
| `> [!note] 标题` | `> [!NOTE]+ 标题` | alert marker 必须独占首行，带标题用 `+`/`-` |
| `$$a+b$$` 紧贴正文 | 三行独占块 | 块级公式围栏要单独成行 |
| 用 HTML 做排版或对齐 | 用 Markdown 语法 | Folio 只处理有限 HTML 标签，不支持任意 CSS 布局 |
| `` `$ x $` `` 想当公式 | 去掉代码标记 | 代码内不识别公式 |
| 靠折叠隐藏内容 | 内容照常写 | 折叠是视图状态，导出时全部可见 |
