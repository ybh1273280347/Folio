---
title: 长文档滚动性能与防抖验收样例
tags:
  - performance
  - scroll-test
---

# 长文档滚动性能与零闪跳锚定验收文档

本文档包含 80 个章节，混排长段落、多级标题、代码块、表格、长列表、块级/行内 LaTeX 公式、Mermaid 图表与折叠 Callout，用于端到端验收长文档滚动跟手性与高度稳定度。

## 第 1 节：视口裁剪与高度锚定场景 #1

这是第 1 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_1` 以及行内公式 $\alpha_{1} = \frac{1}{1 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 1.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 2 节：视口裁剪与高度锚定场景 #2

这是第 2 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_2` 以及行内公式 $\alpha_{2} = \frac{1}{2 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 2.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 3 节：视口裁剪与高度锚定场景 #3

这是第 3 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_3` 以及行内公式 $\alpha_{3} = \frac{1}{3 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 3.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 4 节：视口裁剪与高度锚定场景 #4

这是第 4 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_4` 以及行内公式 $\alpha_{4} = \frac{1}{4 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 4.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_4_1: f32 = (4 as f32 * 1.618 + 1 as f32).sin();
let sample_4_2: f32 = (4 as f32 * 1.618 + 2 as f32).sin();
let sample_4_3: f32 = (4 as f32 * 1.618 + 3 as f32).sin();
let sample_4_4: f32 = (4 as f32 * 1.618 + 4 as f32).sin();
let sample_4_5: f32 = (4 as f32 * 1.618 + 5 as f32).sin();
let sample_4_6: f32 = (4 as f32 * 1.618 + 6 as f32).sin();
let sample_4_7: f32 = (4 as f32 * 1.618 + 7 as f32).sin();
let sample_4_8: f32 = (4 as f32 * 1.618 + 8 as f32).sin();
let sample_4_9: f32 = (4 as f32 * 1.618 + 9 as f32).sin();
let sample_4_10: f32 = (4 as f32 * 1.618 + 10 as f32).sin();
let sample_4_11: f32 = (4 as f32 * 1.618 + 11 as f32).sin();
let sample_4_12: f32 = (4 as f32 * 1.618 + 12 as f32).sin();
let sample_4_13: f32 = (4 as f32 * 1.618 + 13 as f32).sin();
let sample_4_14: f32 = (4 as f32 * 1.618 + 14 as f32).sin();
let sample_4_15: f32 = (4 as f32 * 1.618 + 15 as f32).sin();
let sample_4_16: f32 = (4 as f32 * 1.618 + 16 as f32).sin();
let sample_4_17: f32 = (4 as f32 * 1.618 + 17 as f32).sin();
let sample_4_18: f32 = (4 as f32 * 1.618 + 18 as f32).sin();
let sample_4_19: f32 = (4 as f32 * 1.618 + 19 as f32).sin();
let sample_4_20: f32 = (4 as f32 * 1.618 + 20 as f32).sin();
let sample_4_21: f32 = (4 as f32 * 1.618 + 21 as f32).sin();
let sample_4_22: f32 = (4 as f32 * 1.618 + 22 as f32).sin();
```

## 第 5 节：视口裁剪与高度锚定场景 #5

这是第 5 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_5` 以及行内公式 $\alpha_{5} = \frac{1}{5 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 5.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{5}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 5} \\
\Delta y_{5} &= \int_{0}^{1} \sqrt{t^2 + 5}\,dt
\end{aligned}
$$

## 第 6 节：视口裁剪与高度锚定场景 #6

这是第 6 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_6` 以及行内公式 $\alpha_{6} = \frac{1}{6 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 6.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 6 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 6 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 6 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 6 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 6 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 6 | < 4ms | 锚定稳定 |

## 第 7 节：视口裁剪与高度锚定场景 #7

这是第 7 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_7` 以及行内公式 $\alpha_{7} = \frac{1}{7 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 7.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 8 节：视口裁剪与高度锚定场景 #8

这是第 8 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_8` 以及行内公式 $\alpha_{8} = \frac{1}{8 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 8.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_8_1: f32 = (8 as f32 * 1.618 + 1 as f32).sin();
let sample_8_2: f32 = (8 as f32 * 1.618 + 2 as f32).sin();
let sample_8_3: f32 = (8 as f32 * 1.618 + 3 as f32).sin();
let sample_8_4: f32 = (8 as f32 * 1.618 + 4 as f32).sin();
let sample_8_5: f32 = (8 as f32 * 1.618 + 5 as f32).sin();
let sample_8_6: f32 = (8 as f32 * 1.618 + 6 as f32).sin();
let sample_8_7: f32 = (8 as f32 * 1.618 + 7 as f32).sin();
let sample_8_8: f32 = (8 as f32 * 1.618 + 8 as f32).sin();
let sample_8_9: f32 = (8 as f32 * 1.618 + 9 as f32).sin();
let sample_8_10: f32 = (8 as f32 * 1.618 + 10 as f32).sin();
let sample_8_11: f32 = (8 as f32 * 1.618 + 11 as f32).sin();
let sample_8_12: f32 = (8 as f32 * 1.618 + 12 as f32).sin();
let sample_8_13: f32 = (8 as f32 * 1.618 + 13 as f32).sin();
let sample_8_14: f32 = (8 as f32 * 1.618 + 14 as f32).sin();
let sample_8_15: f32 = (8 as f32 * 1.618 + 15 as f32).sin();
let sample_8_16: f32 = (8 as f32 * 1.618 + 16 as f32).sin();
let sample_8_17: f32 = (8 as f32 * 1.618 + 17 as f32).sin();
let sample_8_18: f32 = (8 as f32 * 1.618 + 18 as f32).sin();
let sample_8_19: f32 = (8 as f32 * 1.618 + 19 as f32).sin();
let sample_8_20: f32 = (8 as f32 * 1.618 + 20 as f32).sin();
let sample_8_21: f32 = (8 as f32 * 1.618 + 21 as f32).sin();
let sample_8_22: f32 = (8 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A8[Wheel Event 8] --> B8[Instant Offset]
    B8 --> C8[0-Lag Culling]
    C8 --> D8[Taffy Layout]
    D8 --> E8[Pre-Prepaint Anchor]
    E8 --> F8[Zero-Flash Paint]
```

## 第 9 节：视口裁剪与高度锚定场景 #9

这是第 9 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_9` 以及行内公式 $\alpha_{9} = \frac{1}{9 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 9.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 10 节：视口裁剪与高度锚定场景 #10

这是第 10 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_10` 以及行内公式 $\alpha_{10} = \frac{1}{10 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 10.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{10}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 10} \\
\Delta y_{10} &= \int_{0}^{1} \sqrt{t^2 + 10}\,dt
\end{aligned}
$$

> [!NOTE]+ 折叠说明 #10
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 10.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 10.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 11 节：视口裁剪与高度锚定场景 #11

这是第 11 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_11` 以及行内公式 $\alpha_{11} = \frac{1}{11 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 11.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 12 节：视口裁剪与高度锚定场景 #12

这是第 12 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_12` 以及行内公式 $\alpha_{12} = \frac{1}{12 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 12.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_12_1: f32 = (12 as f32 * 1.618 + 1 as f32).sin();
let sample_12_2: f32 = (12 as f32 * 1.618 + 2 as f32).sin();
let sample_12_3: f32 = (12 as f32 * 1.618 + 3 as f32).sin();
let sample_12_4: f32 = (12 as f32 * 1.618 + 4 as f32).sin();
let sample_12_5: f32 = (12 as f32 * 1.618 + 5 as f32).sin();
let sample_12_6: f32 = (12 as f32 * 1.618 + 6 as f32).sin();
let sample_12_7: f32 = (12 as f32 * 1.618 + 7 as f32).sin();
let sample_12_8: f32 = (12 as f32 * 1.618 + 8 as f32).sin();
let sample_12_9: f32 = (12 as f32 * 1.618 + 9 as f32).sin();
let sample_12_10: f32 = (12 as f32 * 1.618 + 10 as f32).sin();
let sample_12_11: f32 = (12 as f32 * 1.618 + 11 as f32).sin();
let sample_12_12: f32 = (12 as f32 * 1.618 + 12 as f32).sin();
let sample_12_13: f32 = (12 as f32 * 1.618 + 13 as f32).sin();
let sample_12_14: f32 = (12 as f32 * 1.618 + 14 as f32).sin();
let sample_12_15: f32 = (12 as f32 * 1.618 + 15 as f32).sin();
let sample_12_16: f32 = (12 as f32 * 1.618 + 16 as f32).sin();
let sample_12_17: f32 = (12 as f32 * 1.618 + 17 as f32).sin();
let sample_12_18: f32 = (12 as f32 * 1.618 + 18 as f32).sin();
let sample_12_19: f32 = (12 as f32 * 1.618 + 19 as f32).sin();
let sample_12_20: f32 = (12 as f32 * 1.618 + 20 as f32).sin();
let sample_12_21: f32 = (12 as f32 * 1.618 + 21 as f32).sin();
let sample_12_22: f32 = (12 as f32 * 1.618 + 22 as f32).sin();
```

| 维度 | 阶段 12 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 12 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 12 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 12 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 12 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 12 | < 4ms | 锚定稳定 |

## 第 13 节：视口裁剪与高度锚定场景 #13

这是第 13 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_13` 以及行内公式 $\alpha_{13} = \frac{1}{13 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 13.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 14 节：视口裁剪与高度锚定场景 #14

这是第 14 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_14` 以及行内公式 $\alpha_{14} = \frac{1}{14 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 14.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 15 节：视口裁剪与高度锚定场景 #15

这是第 15 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_15` 以及行内公式 $\alpha_{15} = \frac{1}{15 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 15.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{15}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 15} \\
\Delta y_{15} &= \int_{0}^{1} \sqrt{t^2 + 15}\,dt
\end{aligned}
$$

## 第 16 节：视口裁剪与高度锚定场景 #16

这是第 16 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_16` 以及行内公式 $\alpha_{16} = \frac{1}{16 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 16.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_16_1: f32 = (16 as f32 * 1.618 + 1 as f32).sin();
let sample_16_2: f32 = (16 as f32 * 1.618 + 2 as f32).sin();
let sample_16_3: f32 = (16 as f32 * 1.618 + 3 as f32).sin();
let sample_16_4: f32 = (16 as f32 * 1.618 + 4 as f32).sin();
let sample_16_5: f32 = (16 as f32 * 1.618 + 5 as f32).sin();
let sample_16_6: f32 = (16 as f32 * 1.618 + 6 as f32).sin();
let sample_16_7: f32 = (16 as f32 * 1.618 + 7 as f32).sin();
let sample_16_8: f32 = (16 as f32 * 1.618 + 8 as f32).sin();
let sample_16_9: f32 = (16 as f32 * 1.618 + 9 as f32).sin();
let sample_16_10: f32 = (16 as f32 * 1.618 + 10 as f32).sin();
let sample_16_11: f32 = (16 as f32 * 1.618 + 11 as f32).sin();
let sample_16_12: f32 = (16 as f32 * 1.618 + 12 as f32).sin();
let sample_16_13: f32 = (16 as f32 * 1.618 + 13 as f32).sin();
let sample_16_14: f32 = (16 as f32 * 1.618 + 14 as f32).sin();
let sample_16_15: f32 = (16 as f32 * 1.618 + 15 as f32).sin();
let sample_16_16: f32 = (16 as f32 * 1.618 + 16 as f32).sin();
let sample_16_17: f32 = (16 as f32 * 1.618 + 17 as f32).sin();
let sample_16_18: f32 = (16 as f32 * 1.618 + 18 as f32).sin();
let sample_16_19: f32 = (16 as f32 * 1.618 + 19 as f32).sin();
let sample_16_20: f32 = (16 as f32 * 1.618 + 20 as f32).sin();
let sample_16_21: f32 = (16 as f32 * 1.618 + 21 as f32).sin();
let sample_16_22: f32 = (16 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A16[Wheel Event 16] --> B16[Instant Offset]
    B16 --> C16[0-Lag Culling]
    C16 --> D16[Taffy Layout]
    D16 --> E16[Pre-Prepaint Anchor]
    E16 --> F16[Zero-Flash Paint]
```

## 第 17 节：视口裁剪与高度锚定场景 #17

这是第 17 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_17` 以及行内公式 $\alpha_{17} = \frac{1}{17 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 17.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 18 节：视口裁剪与高度锚定场景 #18

这是第 18 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_18` 以及行内公式 $\alpha_{18} = \frac{1}{18 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 18.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 18 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 18 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 18 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 18 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 18 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 18 | < 4ms | 锚定稳定 |

## 第 19 节：视口裁剪与高度锚定场景 #19

这是第 19 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_19` 以及行内公式 $\alpha_{19} = \frac{1}{19 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 19.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 20 节：视口裁剪与高度锚定场景 #20

这是第 20 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_20` 以及行内公式 $\alpha_{20} = \frac{1}{20 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 20.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_20_1: f32 = (20 as f32 * 1.618 + 1 as f32).sin();
let sample_20_2: f32 = (20 as f32 * 1.618 + 2 as f32).sin();
let sample_20_3: f32 = (20 as f32 * 1.618 + 3 as f32).sin();
let sample_20_4: f32 = (20 as f32 * 1.618 + 4 as f32).sin();
let sample_20_5: f32 = (20 as f32 * 1.618 + 5 as f32).sin();
let sample_20_6: f32 = (20 as f32 * 1.618 + 6 as f32).sin();
let sample_20_7: f32 = (20 as f32 * 1.618 + 7 as f32).sin();
let sample_20_8: f32 = (20 as f32 * 1.618 + 8 as f32).sin();
let sample_20_9: f32 = (20 as f32 * 1.618 + 9 as f32).sin();
let sample_20_10: f32 = (20 as f32 * 1.618 + 10 as f32).sin();
let sample_20_11: f32 = (20 as f32 * 1.618 + 11 as f32).sin();
let sample_20_12: f32 = (20 as f32 * 1.618 + 12 as f32).sin();
let sample_20_13: f32 = (20 as f32 * 1.618 + 13 as f32).sin();
let sample_20_14: f32 = (20 as f32 * 1.618 + 14 as f32).sin();
let sample_20_15: f32 = (20 as f32 * 1.618 + 15 as f32).sin();
let sample_20_16: f32 = (20 as f32 * 1.618 + 16 as f32).sin();
let sample_20_17: f32 = (20 as f32 * 1.618 + 17 as f32).sin();
let sample_20_18: f32 = (20 as f32 * 1.618 + 18 as f32).sin();
let sample_20_19: f32 = (20 as f32 * 1.618 + 19 as f32).sin();
let sample_20_20: f32 = (20 as f32 * 1.618 + 20 as f32).sin();
let sample_20_21: f32 = (20 as f32 * 1.618 + 21 as f32).sin();
let sample_20_22: f32 = (20 as f32 * 1.618 + 22 as f32).sin();
```

$$
\begin{aligned}
H_{20}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 20} \\
\Delta y_{20} &= \int_{0}^{1} \sqrt{t^2 + 20}\,dt
\end{aligned}
$$

> [!NOTE]+ 折叠说明 #20
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 20.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 20.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 21 节：视口裁剪与高度锚定场景 #21

这是第 21 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_21` 以及行内公式 $\alpha_{21} = \frac{1}{21 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 21.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 22 节：视口裁剪与高度锚定场景 #22

这是第 22 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_22` 以及行内公式 $\alpha_{22} = \frac{1}{22 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 22.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 23 节：视口裁剪与高度锚定场景 #23

这是第 23 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_23` 以及行内公式 $\alpha_{23} = \frac{1}{23 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 23.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 24 节：视口裁剪与高度锚定场景 #24

这是第 24 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_24` 以及行内公式 $\alpha_{24} = \frac{1}{24 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 24.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_24_1: f32 = (24 as f32 * 1.618 + 1 as f32).sin();
let sample_24_2: f32 = (24 as f32 * 1.618 + 2 as f32).sin();
let sample_24_3: f32 = (24 as f32 * 1.618 + 3 as f32).sin();
let sample_24_4: f32 = (24 as f32 * 1.618 + 4 as f32).sin();
let sample_24_5: f32 = (24 as f32 * 1.618 + 5 as f32).sin();
let sample_24_6: f32 = (24 as f32 * 1.618 + 6 as f32).sin();
let sample_24_7: f32 = (24 as f32 * 1.618 + 7 as f32).sin();
let sample_24_8: f32 = (24 as f32 * 1.618 + 8 as f32).sin();
let sample_24_9: f32 = (24 as f32 * 1.618 + 9 as f32).sin();
let sample_24_10: f32 = (24 as f32 * 1.618 + 10 as f32).sin();
let sample_24_11: f32 = (24 as f32 * 1.618 + 11 as f32).sin();
let sample_24_12: f32 = (24 as f32 * 1.618 + 12 as f32).sin();
let sample_24_13: f32 = (24 as f32 * 1.618 + 13 as f32).sin();
let sample_24_14: f32 = (24 as f32 * 1.618 + 14 as f32).sin();
let sample_24_15: f32 = (24 as f32 * 1.618 + 15 as f32).sin();
let sample_24_16: f32 = (24 as f32 * 1.618 + 16 as f32).sin();
let sample_24_17: f32 = (24 as f32 * 1.618 + 17 as f32).sin();
let sample_24_18: f32 = (24 as f32 * 1.618 + 18 as f32).sin();
let sample_24_19: f32 = (24 as f32 * 1.618 + 19 as f32).sin();
let sample_24_20: f32 = (24 as f32 * 1.618 + 20 as f32).sin();
let sample_24_21: f32 = (24 as f32 * 1.618 + 21 as f32).sin();
let sample_24_22: f32 = (24 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A24[Wheel Event 24] --> B24[Instant Offset]
    B24 --> C24[0-Lag Culling]
    C24 --> D24[Taffy Layout]
    D24 --> E24[Pre-Prepaint Anchor]
    E24 --> F24[Zero-Flash Paint]
```

| 维度 | 阶段 24 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 24 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 24 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 24 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 24 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 24 | < 4ms | 锚定稳定 |

## 第 25 节：视口裁剪与高度锚定场景 #25

这是第 25 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_25` 以及行内公式 $\alpha_{25} = \frac{1}{25 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 25.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{25}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 25} \\
\Delta y_{25} &= \int_{0}^{1} \sqrt{t^2 + 25}\,dt
\end{aligned}
$$

## 第 26 节：视口裁剪与高度锚定场景 #26

这是第 26 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_26` 以及行内公式 $\alpha_{26} = \frac{1}{26 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 26.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 27 节：视口裁剪与高度锚定场景 #27

这是第 27 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_27` 以及行内公式 $\alpha_{27} = \frac{1}{27 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 27.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 28 节：视口裁剪与高度锚定场景 #28

这是第 28 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_28` 以及行内公式 $\alpha_{28} = \frac{1}{28 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 28.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_28_1: f32 = (28 as f32 * 1.618 + 1 as f32).sin();
let sample_28_2: f32 = (28 as f32 * 1.618 + 2 as f32).sin();
let sample_28_3: f32 = (28 as f32 * 1.618 + 3 as f32).sin();
let sample_28_4: f32 = (28 as f32 * 1.618 + 4 as f32).sin();
let sample_28_5: f32 = (28 as f32 * 1.618 + 5 as f32).sin();
let sample_28_6: f32 = (28 as f32 * 1.618 + 6 as f32).sin();
let sample_28_7: f32 = (28 as f32 * 1.618 + 7 as f32).sin();
let sample_28_8: f32 = (28 as f32 * 1.618 + 8 as f32).sin();
let sample_28_9: f32 = (28 as f32 * 1.618 + 9 as f32).sin();
let sample_28_10: f32 = (28 as f32 * 1.618 + 10 as f32).sin();
let sample_28_11: f32 = (28 as f32 * 1.618 + 11 as f32).sin();
let sample_28_12: f32 = (28 as f32 * 1.618 + 12 as f32).sin();
let sample_28_13: f32 = (28 as f32 * 1.618 + 13 as f32).sin();
let sample_28_14: f32 = (28 as f32 * 1.618 + 14 as f32).sin();
let sample_28_15: f32 = (28 as f32 * 1.618 + 15 as f32).sin();
let sample_28_16: f32 = (28 as f32 * 1.618 + 16 as f32).sin();
let sample_28_17: f32 = (28 as f32 * 1.618 + 17 as f32).sin();
let sample_28_18: f32 = (28 as f32 * 1.618 + 18 as f32).sin();
let sample_28_19: f32 = (28 as f32 * 1.618 + 19 as f32).sin();
let sample_28_20: f32 = (28 as f32 * 1.618 + 20 as f32).sin();
let sample_28_21: f32 = (28 as f32 * 1.618 + 21 as f32).sin();
let sample_28_22: f32 = (28 as f32 * 1.618 + 22 as f32).sin();
```

## 第 29 节：视口裁剪与高度锚定场景 #29

这是第 29 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_29` 以及行内公式 $\alpha_{29} = \frac{1}{29 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 29.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 30 节：视口裁剪与高度锚定场景 #30

这是第 30 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_30` 以及行内公式 $\alpha_{30} = \frac{1}{30 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 30.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{30}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 30} \\
\Delta y_{30} &= \int_{0}^{1} \sqrt{t^2 + 30}\,dt
\end{aligned}
$$

| 维度 | 阶段 30 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 30 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 30 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 30 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 30 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 30 | < 4ms | 锚定稳定 |

> [!NOTE]+ 折叠说明 #30
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 30.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 30.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 31 节：视口裁剪与高度锚定场景 #31

这是第 31 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_31` 以及行内公式 $\alpha_{31} = \frac{1}{31 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 31.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 32 节：视口裁剪与高度锚定场景 #32

这是第 32 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_32` 以及行内公式 $\alpha_{32} = \frac{1}{32 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 32.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_32_1: f32 = (32 as f32 * 1.618 + 1 as f32).sin();
let sample_32_2: f32 = (32 as f32 * 1.618 + 2 as f32).sin();
let sample_32_3: f32 = (32 as f32 * 1.618 + 3 as f32).sin();
let sample_32_4: f32 = (32 as f32 * 1.618 + 4 as f32).sin();
let sample_32_5: f32 = (32 as f32 * 1.618 + 5 as f32).sin();
let sample_32_6: f32 = (32 as f32 * 1.618 + 6 as f32).sin();
let sample_32_7: f32 = (32 as f32 * 1.618 + 7 as f32).sin();
let sample_32_8: f32 = (32 as f32 * 1.618 + 8 as f32).sin();
let sample_32_9: f32 = (32 as f32 * 1.618 + 9 as f32).sin();
let sample_32_10: f32 = (32 as f32 * 1.618 + 10 as f32).sin();
let sample_32_11: f32 = (32 as f32 * 1.618 + 11 as f32).sin();
let sample_32_12: f32 = (32 as f32 * 1.618 + 12 as f32).sin();
let sample_32_13: f32 = (32 as f32 * 1.618 + 13 as f32).sin();
let sample_32_14: f32 = (32 as f32 * 1.618 + 14 as f32).sin();
let sample_32_15: f32 = (32 as f32 * 1.618 + 15 as f32).sin();
let sample_32_16: f32 = (32 as f32 * 1.618 + 16 as f32).sin();
let sample_32_17: f32 = (32 as f32 * 1.618 + 17 as f32).sin();
let sample_32_18: f32 = (32 as f32 * 1.618 + 18 as f32).sin();
let sample_32_19: f32 = (32 as f32 * 1.618 + 19 as f32).sin();
let sample_32_20: f32 = (32 as f32 * 1.618 + 20 as f32).sin();
let sample_32_21: f32 = (32 as f32 * 1.618 + 21 as f32).sin();
let sample_32_22: f32 = (32 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A32[Wheel Event 32] --> B32[Instant Offset]
    B32 --> C32[0-Lag Culling]
    C32 --> D32[Taffy Layout]
    D32 --> E32[Pre-Prepaint Anchor]
    E32 --> F32[Zero-Flash Paint]
```

## 第 33 节：视口裁剪与高度锚定场景 #33

这是第 33 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_33` 以及行内公式 $\alpha_{33} = \frac{1}{33 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 33.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 34 节：视口裁剪与高度锚定场景 #34

这是第 34 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_34` 以及行内公式 $\alpha_{34} = \frac{1}{34 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 34.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 35 节：视口裁剪与高度锚定场景 #35

这是第 35 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_35` 以及行内公式 $\alpha_{35} = \frac{1}{35 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 35.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{35}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 35} \\
\Delta y_{35} &= \int_{0}^{1} \sqrt{t^2 + 35}\,dt
\end{aligned}
$$

## 第 36 节：视口裁剪与高度锚定场景 #36

这是第 36 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_36` 以及行内公式 $\alpha_{36} = \frac{1}{36 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 36.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_36_1: f32 = (36 as f32 * 1.618 + 1 as f32).sin();
let sample_36_2: f32 = (36 as f32 * 1.618 + 2 as f32).sin();
let sample_36_3: f32 = (36 as f32 * 1.618 + 3 as f32).sin();
let sample_36_4: f32 = (36 as f32 * 1.618 + 4 as f32).sin();
let sample_36_5: f32 = (36 as f32 * 1.618 + 5 as f32).sin();
let sample_36_6: f32 = (36 as f32 * 1.618 + 6 as f32).sin();
let sample_36_7: f32 = (36 as f32 * 1.618 + 7 as f32).sin();
let sample_36_8: f32 = (36 as f32 * 1.618 + 8 as f32).sin();
let sample_36_9: f32 = (36 as f32 * 1.618 + 9 as f32).sin();
let sample_36_10: f32 = (36 as f32 * 1.618 + 10 as f32).sin();
let sample_36_11: f32 = (36 as f32 * 1.618 + 11 as f32).sin();
let sample_36_12: f32 = (36 as f32 * 1.618 + 12 as f32).sin();
let sample_36_13: f32 = (36 as f32 * 1.618 + 13 as f32).sin();
let sample_36_14: f32 = (36 as f32 * 1.618 + 14 as f32).sin();
let sample_36_15: f32 = (36 as f32 * 1.618 + 15 as f32).sin();
let sample_36_16: f32 = (36 as f32 * 1.618 + 16 as f32).sin();
let sample_36_17: f32 = (36 as f32 * 1.618 + 17 as f32).sin();
let sample_36_18: f32 = (36 as f32 * 1.618 + 18 as f32).sin();
let sample_36_19: f32 = (36 as f32 * 1.618 + 19 as f32).sin();
let sample_36_20: f32 = (36 as f32 * 1.618 + 20 as f32).sin();
let sample_36_21: f32 = (36 as f32 * 1.618 + 21 as f32).sin();
let sample_36_22: f32 = (36 as f32 * 1.618 + 22 as f32).sin();
```

| 维度 | 阶段 36 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 36 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 36 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 36 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 36 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 36 | < 4ms | 锚定稳定 |

## 第 37 节：视口裁剪与高度锚定场景 #37

这是第 37 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_37` 以及行内公式 $\alpha_{37} = \frac{1}{37 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 37.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 38 节：视口裁剪与高度锚定场景 #38

这是第 38 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_38` 以及行内公式 $\alpha_{38} = \frac{1}{38 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 38.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 39 节：视口裁剪与高度锚定场景 #39

这是第 39 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_39` 以及行内公式 $\alpha_{39} = \frac{1}{39 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 39.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 40 节：视口裁剪与高度锚定场景 #40

这是第 40 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_40` 以及行内公式 $\alpha_{40} = \frac{1}{40 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 40.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_40_1: f32 = (40 as f32 * 1.618 + 1 as f32).sin();
let sample_40_2: f32 = (40 as f32 * 1.618 + 2 as f32).sin();
let sample_40_3: f32 = (40 as f32 * 1.618 + 3 as f32).sin();
let sample_40_4: f32 = (40 as f32 * 1.618 + 4 as f32).sin();
let sample_40_5: f32 = (40 as f32 * 1.618 + 5 as f32).sin();
let sample_40_6: f32 = (40 as f32 * 1.618 + 6 as f32).sin();
let sample_40_7: f32 = (40 as f32 * 1.618 + 7 as f32).sin();
let sample_40_8: f32 = (40 as f32 * 1.618 + 8 as f32).sin();
let sample_40_9: f32 = (40 as f32 * 1.618 + 9 as f32).sin();
let sample_40_10: f32 = (40 as f32 * 1.618 + 10 as f32).sin();
let sample_40_11: f32 = (40 as f32 * 1.618 + 11 as f32).sin();
let sample_40_12: f32 = (40 as f32 * 1.618 + 12 as f32).sin();
let sample_40_13: f32 = (40 as f32 * 1.618 + 13 as f32).sin();
let sample_40_14: f32 = (40 as f32 * 1.618 + 14 as f32).sin();
let sample_40_15: f32 = (40 as f32 * 1.618 + 15 as f32).sin();
let sample_40_16: f32 = (40 as f32 * 1.618 + 16 as f32).sin();
let sample_40_17: f32 = (40 as f32 * 1.618 + 17 as f32).sin();
let sample_40_18: f32 = (40 as f32 * 1.618 + 18 as f32).sin();
let sample_40_19: f32 = (40 as f32 * 1.618 + 19 as f32).sin();
let sample_40_20: f32 = (40 as f32 * 1.618 + 20 as f32).sin();
let sample_40_21: f32 = (40 as f32 * 1.618 + 21 as f32).sin();
let sample_40_22: f32 = (40 as f32 * 1.618 + 22 as f32).sin();
```

$$
\begin{aligned}
H_{40}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 40} \\
\Delta y_{40} &= \int_{0}^{1} \sqrt{t^2 + 40}\,dt
\end{aligned}
$$

```mermaid
flowchart TD
    A40[Wheel Event 40] --> B40[Instant Offset]
    B40 --> C40[0-Lag Culling]
    C40 --> D40[Taffy Layout]
    D40 --> E40[Pre-Prepaint Anchor]
    E40 --> F40[Zero-Flash Paint]
```

> [!NOTE]+ 折叠说明 #40
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 40.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 40.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 41 节：视口裁剪与高度锚定场景 #41

这是第 41 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_41` 以及行内公式 $\alpha_{41} = \frac{1}{41 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 41.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 42 节：视口裁剪与高度锚定场景 #42

这是第 42 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_42` 以及行内公式 $\alpha_{42} = \frac{1}{42 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 42.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 42 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 42 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 42 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 42 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 42 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 42 | < 4ms | 锚定稳定 |

## 第 43 节：视口裁剪与高度锚定场景 #43

这是第 43 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_43` 以及行内公式 $\alpha_{43} = \frac{1}{43 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 43.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 44 节：视口裁剪与高度锚定场景 #44

这是第 44 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_44` 以及行内公式 $\alpha_{44} = \frac{1}{44 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 44.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_44_1: f32 = (44 as f32 * 1.618 + 1 as f32).sin();
let sample_44_2: f32 = (44 as f32 * 1.618 + 2 as f32).sin();
let sample_44_3: f32 = (44 as f32 * 1.618 + 3 as f32).sin();
let sample_44_4: f32 = (44 as f32 * 1.618 + 4 as f32).sin();
let sample_44_5: f32 = (44 as f32 * 1.618 + 5 as f32).sin();
let sample_44_6: f32 = (44 as f32 * 1.618 + 6 as f32).sin();
let sample_44_7: f32 = (44 as f32 * 1.618 + 7 as f32).sin();
let sample_44_8: f32 = (44 as f32 * 1.618 + 8 as f32).sin();
let sample_44_9: f32 = (44 as f32 * 1.618 + 9 as f32).sin();
let sample_44_10: f32 = (44 as f32 * 1.618 + 10 as f32).sin();
let sample_44_11: f32 = (44 as f32 * 1.618 + 11 as f32).sin();
let sample_44_12: f32 = (44 as f32 * 1.618 + 12 as f32).sin();
let sample_44_13: f32 = (44 as f32 * 1.618 + 13 as f32).sin();
let sample_44_14: f32 = (44 as f32 * 1.618 + 14 as f32).sin();
let sample_44_15: f32 = (44 as f32 * 1.618 + 15 as f32).sin();
let sample_44_16: f32 = (44 as f32 * 1.618 + 16 as f32).sin();
let sample_44_17: f32 = (44 as f32 * 1.618 + 17 as f32).sin();
let sample_44_18: f32 = (44 as f32 * 1.618 + 18 as f32).sin();
let sample_44_19: f32 = (44 as f32 * 1.618 + 19 as f32).sin();
let sample_44_20: f32 = (44 as f32 * 1.618 + 20 as f32).sin();
let sample_44_21: f32 = (44 as f32 * 1.618 + 21 as f32).sin();
let sample_44_22: f32 = (44 as f32 * 1.618 + 22 as f32).sin();
```

## 第 45 节：视口裁剪与高度锚定场景 #45

这是第 45 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_45` 以及行内公式 $\alpha_{45} = \frac{1}{45 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 45.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{45}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 45} \\
\Delta y_{45} &= \int_{0}^{1} \sqrt{t^2 + 45}\,dt
\end{aligned}
$$

## 第 46 节：视口裁剪与高度锚定场景 #46

这是第 46 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_46` 以及行内公式 $\alpha_{46} = \frac{1}{46 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 46.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 47 节：视口裁剪与高度锚定场景 #47

这是第 47 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_47` 以及行内公式 $\alpha_{47} = \frac{1}{47 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 47.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 48 节：视口裁剪与高度锚定场景 #48

这是第 48 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_48` 以及行内公式 $\alpha_{48} = \frac{1}{48 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 48.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_48_1: f32 = (48 as f32 * 1.618 + 1 as f32).sin();
let sample_48_2: f32 = (48 as f32 * 1.618 + 2 as f32).sin();
let sample_48_3: f32 = (48 as f32 * 1.618 + 3 as f32).sin();
let sample_48_4: f32 = (48 as f32 * 1.618 + 4 as f32).sin();
let sample_48_5: f32 = (48 as f32 * 1.618 + 5 as f32).sin();
let sample_48_6: f32 = (48 as f32 * 1.618 + 6 as f32).sin();
let sample_48_7: f32 = (48 as f32 * 1.618 + 7 as f32).sin();
let sample_48_8: f32 = (48 as f32 * 1.618 + 8 as f32).sin();
let sample_48_9: f32 = (48 as f32 * 1.618 + 9 as f32).sin();
let sample_48_10: f32 = (48 as f32 * 1.618 + 10 as f32).sin();
let sample_48_11: f32 = (48 as f32 * 1.618 + 11 as f32).sin();
let sample_48_12: f32 = (48 as f32 * 1.618 + 12 as f32).sin();
let sample_48_13: f32 = (48 as f32 * 1.618 + 13 as f32).sin();
let sample_48_14: f32 = (48 as f32 * 1.618 + 14 as f32).sin();
let sample_48_15: f32 = (48 as f32 * 1.618 + 15 as f32).sin();
let sample_48_16: f32 = (48 as f32 * 1.618 + 16 as f32).sin();
let sample_48_17: f32 = (48 as f32 * 1.618 + 17 as f32).sin();
let sample_48_18: f32 = (48 as f32 * 1.618 + 18 as f32).sin();
let sample_48_19: f32 = (48 as f32 * 1.618 + 19 as f32).sin();
let sample_48_20: f32 = (48 as f32 * 1.618 + 20 as f32).sin();
let sample_48_21: f32 = (48 as f32 * 1.618 + 21 as f32).sin();
let sample_48_22: f32 = (48 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A48[Wheel Event 48] --> B48[Instant Offset]
    B48 --> C48[0-Lag Culling]
    C48 --> D48[Taffy Layout]
    D48 --> E48[Pre-Prepaint Anchor]
    E48 --> F48[Zero-Flash Paint]
```

| 维度 | 阶段 48 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 48 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 48 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 48 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 48 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 48 | < 4ms | 锚定稳定 |

## 第 49 节：视口裁剪与高度锚定场景 #49

这是第 49 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_49` 以及行内公式 $\alpha_{49} = \frac{1}{49 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 49.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 50 节：视口裁剪与高度锚定场景 #50

这是第 50 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_50` 以及行内公式 $\alpha_{50} = \frac{1}{50 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 50.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{50}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 50} \\
\Delta y_{50} &= \int_{0}^{1} \sqrt{t^2 + 50}\,dt
\end{aligned}
$$

> [!NOTE]+ 折叠说明 #50
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 50.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 50.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 51 节：视口裁剪与高度锚定场景 #51

这是第 51 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_51` 以及行内公式 $\alpha_{51} = \frac{1}{51 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 51.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 52 节：视口裁剪与高度锚定场景 #52

这是第 52 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_52` 以及行内公式 $\alpha_{52} = \frac{1}{52 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 52.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_52_1: f32 = (52 as f32 * 1.618 + 1 as f32).sin();
let sample_52_2: f32 = (52 as f32 * 1.618 + 2 as f32).sin();
let sample_52_3: f32 = (52 as f32 * 1.618 + 3 as f32).sin();
let sample_52_4: f32 = (52 as f32 * 1.618 + 4 as f32).sin();
let sample_52_5: f32 = (52 as f32 * 1.618 + 5 as f32).sin();
let sample_52_6: f32 = (52 as f32 * 1.618 + 6 as f32).sin();
let sample_52_7: f32 = (52 as f32 * 1.618 + 7 as f32).sin();
let sample_52_8: f32 = (52 as f32 * 1.618 + 8 as f32).sin();
let sample_52_9: f32 = (52 as f32 * 1.618 + 9 as f32).sin();
let sample_52_10: f32 = (52 as f32 * 1.618 + 10 as f32).sin();
let sample_52_11: f32 = (52 as f32 * 1.618 + 11 as f32).sin();
let sample_52_12: f32 = (52 as f32 * 1.618 + 12 as f32).sin();
let sample_52_13: f32 = (52 as f32 * 1.618 + 13 as f32).sin();
let sample_52_14: f32 = (52 as f32 * 1.618 + 14 as f32).sin();
let sample_52_15: f32 = (52 as f32 * 1.618 + 15 as f32).sin();
let sample_52_16: f32 = (52 as f32 * 1.618 + 16 as f32).sin();
let sample_52_17: f32 = (52 as f32 * 1.618 + 17 as f32).sin();
let sample_52_18: f32 = (52 as f32 * 1.618 + 18 as f32).sin();
let sample_52_19: f32 = (52 as f32 * 1.618 + 19 as f32).sin();
let sample_52_20: f32 = (52 as f32 * 1.618 + 20 as f32).sin();
let sample_52_21: f32 = (52 as f32 * 1.618 + 21 as f32).sin();
let sample_52_22: f32 = (52 as f32 * 1.618 + 22 as f32).sin();
```

## 第 53 节：视口裁剪与高度锚定场景 #53

这是第 53 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_53` 以及行内公式 $\alpha_{53} = \frac{1}{53 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 53.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 54 节：视口裁剪与高度锚定场景 #54

这是第 54 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_54` 以及行内公式 $\alpha_{54} = \frac{1}{54 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 54.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 54 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 54 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 54 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 54 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 54 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 54 | < 4ms | 锚定稳定 |

## 第 55 节：视口裁剪与高度锚定场景 #55

这是第 55 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_55` 以及行内公式 $\alpha_{55} = \frac{1}{55 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 55.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{55}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 55} \\
\Delta y_{55} &= \int_{0}^{1} \sqrt{t^2 + 55}\,dt
\end{aligned}
$$

## 第 56 节：视口裁剪与高度锚定场景 #56

这是第 56 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_56` 以及行内公式 $\alpha_{56} = \frac{1}{56 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 56.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_56_1: f32 = (56 as f32 * 1.618 + 1 as f32).sin();
let sample_56_2: f32 = (56 as f32 * 1.618 + 2 as f32).sin();
let sample_56_3: f32 = (56 as f32 * 1.618 + 3 as f32).sin();
let sample_56_4: f32 = (56 as f32 * 1.618 + 4 as f32).sin();
let sample_56_5: f32 = (56 as f32 * 1.618 + 5 as f32).sin();
let sample_56_6: f32 = (56 as f32 * 1.618 + 6 as f32).sin();
let sample_56_7: f32 = (56 as f32 * 1.618 + 7 as f32).sin();
let sample_56_8: f32 = (56 as f32 * 1.618 + 8 as f32).sin();
let sample_56_9: f32 = (56 as f32 * 1.618 + 9 as f32).sin();
let sample_56_10: f32 = (56 as f32 * 1.618 + 10 as f32).sin();
let sample_56_11: f32 = (56 as f32 * 1.618 + 11 as f32).sin();
let sample_56_12: f32 = (56 as f32 * 1.618 + 12 as f32).sin();
let sample_56_13: f32 = (56 as f32 * 1.618 + 13 as f32).sin();
let sample_56_14: f32 = (56 as f32 * 1.618 + 14 as f32).sin();
let sample_56_15: f32 = (56 as f32 * 1.618 + 15 as f32).sin();
let sample_56_16: f32 = (56 as f32 * 1.618 + 16 as f32).sin();
let sample_56_17: f32 = (56 as f32 * 1.618 + 17 as f32).sin();
let sample_56_18: f32 = (56 as f32 * 1.618 + 18 as f32).sin();
let sample_56_19: f32 = (56 as f32 * 1.618 + 19 as f32).sin();
let sample_56_20: f32 = (56 as f32 * 1.618 + 20 as f32).sin();
let sample_56_21: f32 = (56 as f32 * 1.618 + 21 as f32).sin();
let sample_56_22: f32 = (56 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A56[Wheel Event 56] --> B56[Instant Offset]
    B56 --> C56[0-Lag Culling]
    C56 --> D56[Taffy Layout]
    D56 --> E56[Pre-Prepaint Anchor]
    E56 --> F56[Zero-Flash Paint]
```

## 第 57 节：视口裁剪与高度锚定场景 #57

这是第 57 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_57` 以及行内公式 $\alpha_{57} = \frac{1}{57 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 57.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 58 节：视口裁剪与高度锚定场景 #58

这是第 58 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_58` 以及行内公式 $\alpha_{58} = \frac{1}{58 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 58.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 59 节：视口裁剪与高度锚定场景 #59

这是第 59 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_59` 以及行内公式 $\alpha_{59} = \frac{1}{59 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 59.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 60 节：视口裁剪与高度锚定场景 #60

这是第 60 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_60` 以及行内公式 $\alpha_{60} = \frac{1}{60 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 60.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_60_1: f32 = (60 as f32 * 1.618 + 1 as f32).sin();
let sample_60_2: f32 = (60 as f32 * 1.618 + 2 as f32).sin();
let sample_60_3: f32 = (60 as f32 * 1.618 + 3 as f32).sin();
let sample_60_4: f32 = (60 as f32 * 1.618 + 4 as f32).sin();
let sample_60_5: f32 = (60 as f32 * 1.618 + 5 as f32).sin();
let sample_60_6: f32 = (60 as f32 * 1.618 + 6 as f32).sin();
let sample_60_7: f32 = (60 as f32 * 1.618 + 7 as f32).sin();
let sample_60_8: f32 = (60 as f32 * 1.618 + 8 as f32).sin();
let sample_60_9: f32 = (60 as f32 * 1.618 + 9 as f32).sin();
let sample_60_10: f32 = (60 as f32 * 1.618 + 10 as f32).sin();
let sample_60_11: f32 = (60 as f32 * 1.618 + 11 as f32).sin();
let sample_60_12: f32 = (60 as f32 * 1.618 + 12 as f32).sin();
let sample_60_13: f32 = (60 as f32 * 1.618 + 13 as f32).sin();
let sample_60_14: f32 = (60 as f32 * 1.618 + 14 as f32).sin();
let sample_60_15: f32 = (60 as f32 * 1.618 + 15 as f32).sin();
let sample_60_16: f32 = (60 as f32 * 1.618 + 16 as f32).sin();
let sample_60_17: f32 = (60 as f32 * 1.618 + 17 as f32).sin();
let sample_60_18: f32 = (60 as f32 * 1.618 + 18 as f32).sin();
let sample_60_19: f32 = (60 as f32 * 1.618 + 19 as f32).sin();
let sample_60_20: f32 = (60 as f32 * 1.618 + 20 as f32).sin();
let sample_60_21: f32 = (60 as f32 * 1.618 + 21 as f32).sin();
let sample_60_22: f32 = (60 as f32 * 1.618 + 22 as f32).sin();
```

$$
\begin{aligned}
H_{60}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 60} \\
\Delta y_{60} &= \int_{0}^{1} \sqrt{t^2 + 60}\,dt
\end{aligned}
$$

| 维度 | 阶段 60 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 60 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 60 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 60 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 60 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 60 | < 4ms | 锚定稳定 |

> [!NOTE]+ 折叠说明 #60
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 60.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 60.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 61 节：视口裁剪与高度锚定场景 #61

这是第 61 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_61` 以及行内公式 $\alpha_{61} = \frac{1}{61 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 61.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 62 节：视口裁剪与高度锚定场景 #62

这是第 62 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_62` 以及行内公式 $\alpha_{62} = \frac{1}{62 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 62.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 63 节：视口裁剪与高度锚定场景 #63

这是第 63 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_63` 以及行内公式 $\alpha_{63} = \frac{1}{63 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 63.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 64 节：视口裁剪与高度锚定场景 #64

这是第 64 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_64` 以及行内公式 $\alpha_{64} = \frac{1}{64 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 64.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_64_1: f32 = (64 as f32 * 1.618 + 1 as f32).sin();
let sample_64_2: f32 = (64 as f32 * 1.618 + 2 as f32).sin();
let sample_64_3: f32 = (64 as f32 * 1.618 + 3 as f32).sin();
let sample_64_4: f32 = (64 as f32 * 1.618 + 4 as f32).sin();
let sample_64_5: f32 = (64 as f32 * 1.618 + 5 as f32).sin();
let sample_64_6: f32 = (64 as f32 * 1.618 + 6 as f32).sin();
let sample_64_7: f32 = (64 as f32 * 1.618 + 7 as f32).sin();
let sample_64_8: f32 = (64 as f32 * 1.618 + 8 as f32).sin();
let sample_64_9: f32 = (64 as f32 * 1.618 + 9 as f32).sin();
let sample_64_10: f32 = (64 as f32 * 1.618 + 10 as f32).sin();
let sample_64_11: f32 = (64 as f32 * 1.618 + 11 as f32).sin();
let sample_64_12: f32 = (64 as f32 * 1.618 + 12 as f32).sin();
let sample_64_13: f32 = (64 as f32 * 1.618 + 13 as f32).sin();
let sample_64_14: f32 = (64 as f32 * 1.618 + 14 as f32).sin();
let sample_64_15: f32 = (64 as f32 * 1.618 + 15 as f32).sin();
let sample_64_16: f32 = (64 as f32 * 1.618 + 16 as f32).sin();
let sample_64_17: f32 = (64 as f32 * 1.618 + 17 as f32).sin();
let sample_64_18: f32 = (64 as f32 * 1.618 + 18 as f32).sin();
let sample_64_19: f32 = (64 as f32 * 1.618 + 19 as f32).sin();
let sample_64_20: f32 = (64 as f32 * 1.618 + 20 as f32).sin();
let sample_64_21: f32 = (64 as f32 * 1.618 + 21 as f32).sin();
let sample_64_22: f32 = (64 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A64[Wheel Event 64] --> B64[Instant Offset]
    B64 --> C64[0-Lag Culling]
    C64 --> D64[Taffy Layout]
    D64 --> E64[Pre-Prepaint Anchor]
    E64 --> F64[Zero-Flash Paint]
```

## 第 65 节：视口裁剪与高度锚定场景 #65

这是第 65 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_65` 以及行内公式 $\alpha_{65} = \frac{1}{65 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 65.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{65}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 65} \\
\Delta y_{65} &= \int_{0}^{1} \sqrt{t^2 + 65}\,dt
\end{aligned}
$$

## 第 66 节：视口裁剪与高度锚定场景 #66

这是第 66 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_66` 以及行内公式 $\alpha_{66} = \frac{1}{66 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 66.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 66 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 66 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 66 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 66 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 66 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 66 | < 4ms | 锚定稳定 |

## 第 67 节：视口裁剪与高度锚定场景 #67

这是第 67 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_67` 以及行内公式 $\alpha_{67} = \frac{1}{67 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 67.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 68 节：视口裁剪与高度锚定场景 #68

这是第 68 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_68` 以及行内公式 $\alpha_{68} = \frac{1}{68 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 68.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_68_1: f32 = (68 as f32 * 1.618 + 1 as f32).sin();
let sample_68_2: f32 = (68 as f32 * 1.618 + 2 as f32).sin();
let sample_68_3: f32 = (68 as f32 * 1.618 + 3 as f32).sin();
let sample_68_4: f32 = (68 as f32 * 1.618 + 4 as f32).sin();
let sample_68_5: f32 = (68 as f32 * 1.618 + 5 as f32).sin();
let sample_68_6: f32 = (68 as f32 * 1.618 + 6 as f32).sin();
let sample_68_7: f32 = (68 as f32 * 1.618 + 7 as f32).sin();
let sample_68_8: f32 = (68 as f32 * 1.618 + 8 as f32).sin();
let sample_68_9: f32 = (68 as f32 * 1.618 + 9 as f32).sin();
let sample_68_10: f32 = (68 as f32 * 1.618 + 10 as f32).sin();
let sample_68_11: f32 = (68 as f32 * 1.618 + 11 as f32).sin();
let sample_68_12: f32 = (68 as f32 * 1.618 + 12 as f32).sin();
let sample_68_13: f32 = (68 as f32 * 1.618 + 13 as f32).sin();
let sample_68_14: f32 = (68 as f32 * 1.618 + 14 as f32).sin();
let sample_68_15: f32 = (68 as f32 * 1.618 + 15 as f32).sin();
let sample_68_16: f32 = (68 as f32 * 1.618 + 16 as f32).sin();
let sample_68_17: f32 = (68 as f32 * 1.618 + 17 as f32).sin();
let sample_68_18: f32 = (68 as f32 * 1.618 + 18 as f32).sin();
let sample_68_19: f32 = (68 as f32 * 1.618 + 19 as f32).sin();
let sample_68_20: f32 = (68 as f32 * 1.618 + 20 as f32).sin();
let sample_68_21: f32 = (68 as f32 * 1.618 + 21 as f32).sin();
let sample_68_22: f32 = (68 as f32 * 1.618 + 22 as f32).sin();
```

## 第 69 节：视口裁剪与高度锚定场景 #69

这是第 69 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_69` 以及行内公式 $\alpha_{69} = \frac{1}{69 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 69.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 70 节：视口裁剪与高度锚定场景 #70

这是第 70 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_70` 以及行内公式 $\alpha_{70} = \frac{1}{70 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 70.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{70}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 70} \\
\Delta y_{70} &= \int_{0}^{1} \sqrt{t^2 + 70}\,dt
\end{aligned}
$$

> [!NOTE]+ 折叠说明 #70
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 70.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 70.40：验证 32 项分块启发式估高与来回滚动零重建

## 第 71 节：视口裁剪与高度锚定场景 #71

这是第 71 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_71` 以及行内公式 $\alpha_{71} = \frac{1}{71 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 71.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 72 节：视口裁剪与高度锚定场景 #72

这是第 72 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_72` 以及行内公式 $\alpha_{72} = \frac{1}{72 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 72.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_72_1: f32 = (72 as f32 * 1.618 + 1 as f32).sin();
let sample_72_2: f32 = (72 as f32 * 1.618 + 2 as f32).sin();
let sample_72_3: f32 = (72 as f32 * 1.618 + 3 as f32).sin();
let sample_72_4: f32 = (72 as f32 * 1.618 + 4 as f32).sin();
let sample_72_5: f32 = (72 as f32 * 1.618 + 5 as f32).sin();
let sample_72_6: f32 = (72 as f32 * 1.618 + 6 as f32).sin();
let sample_72_7: f32 = (72 as f32 * 1.618 + 7 as f32).sin();
let sample_72_8: f32 = (72 as f32 * 1.618 + 8 as f32).sin();
let sample_72_9: f32 = (72 as f32 * 1.618 + 9 as f32).sin();
let sample_72_10: f32 = (72 as f32 * 1.618 + 10 as f32).sin();
let sample_72_11: f32 = (72 as f32 * 1.618 + 11 as f32).sin();
let sample_72_12: f32 = (72 as f32 * 1.618 + 12 as f32).sin();
let sample_72_13: f32 = (72 as f32 * 1.618 + 13 as f32).sin();
let sample_72_14: f32 = (72 as f32 * 1.618 + 14 as f32).sin();
let sample_72_15: f32 = (72 as f32 * 1.618 + 15 as f32).sin();
let sample_72_16: f32 = (72 as f32 * 1.618 + 16 as f32).sin();
let sample_72_17: f32 = (72 as f32 * 1.618 + 17 as f32).sin();
let sample_72_18: f32 = (72 as f32 * 1.618 + 18 as f32).sin();
let sample_72_19: f32 = (72 as f32 * 1.618 + 19 as f32).sin();
let sample_72_20: f32 = (72 as f32 * 1.618 + 20 as f32).sin();
let sample_72_21: f32 = (72 as f32 * 1.618 + 21 as f32).sin();
let sample_72_22: f32 = (72 as f32 * 1.618 + 22 as f32).sin();
```

```mermaid
flowchart TD
    A72[Wheel Event 72] --> B72[Instant Offset]
    B72 --> C72[0-Lag Culling]
    C72 --> D72[Taffy Layout]
    D72 --> E72[Pre-Prepaint Anchor]
    E72 --> F72[Zero-Flash Paint]
```

| 维度 | 阶段 72 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 72 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 72 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 72 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 72 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 72 | < 4ms | 锚定稳定 |

## 第 73 节：视口裁剪与高度锚定场景 #73

这是第 73 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_73` 以及行内公式 $\alpha_{73} = \frac{1}{73 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 73.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 74 节：视口裁剪与高度锚定场景 #74

这是第 74 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_74` 以及行内公式 $\alpha_{74} = \frac{1}{74 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 74.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 75 节：视口裁剪与高度锚定场景 #75

这是第 75 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_75` 以及行内公式 $\alpha_{75} = \frac{1}{75 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 75.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

$$
\begin{aligned}
H_{75}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 75} \\
\Delta y_{75} &= \int_{0}^{1} \sqrt{t^2 + 75}\,dt
\end{aligned}
$$

## 第 76 节：视口裁剪与高度锚定场景 #76

这是第 76 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_76` 以及行内公式 $\alpha_{76} = \frac{1}{76 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 76.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_76_1: f32 = (76 as f32 * 1.618 + 1 as f32).sin();
let sample_76_2: f32 = (76 as f32 * 1.618 + 2 as f32).sin();
let sample_76_3: f32 = (76 as f32 * 1.618 + 3 as f32).sin();
let sample_76_4: f32 = (76 as f32 * 1.618 + 4 as f32).sin();
let sample_76_5: f32 = (76 as f32 * 1.618 + 5 as f32).sin();
let sample_76_6: f32 = (76 as f32 * 1.618 + 6 as f32).sin();
let sample_76_7: f32 = (76 as f32 * 1.618 + 7 as f32).sin();
let sample_76_8: f32 = (76 as f32 * 1.618 + 8 as f32).sin();
let sample_76_9: f32 = (76 as f32 * 1.618 + 9 as f32).sin();
let sample_76_10: f32 = (76 as f32 * 1.618 + 10 as f32).sin();
let sample_76_11: f32 = (76 as f32 * 1.618 + 11 as f32).sin();
let sample_76_12: f32 = (76 as f32 * 1.618 + 12 as f32).sin();
let sample_76_13: f32 = (76 as f32 * 1.618 + 13 as f32).sin();
let sample_76_14: f32 = (76 as f32 * 1.618 + 14 as f32).sin();
let sample_76_15: f32 = (76 as f32 * 1.618 + 15 as f32).sin();
let sample_76_16: f32 = (76 as f32 * 1.618 + 16 as f32).sin();
let sample_76_17: f32 = (76 as f32 * 1.618 + 17 as f32).sin();
let sample_76_18: f32 = (76 as f32 * 1.618 + 18 as f32).sin();
let sample_76_19: f32 = (76 as f32 * 1.618 + 19 as f32).sin();
let sample_76_20: f32 = (76 as f32 * 1.618 + 20 as f32).sin();
let sample_76_21: f32 = (76 as f32 * 1.618 + 21 as f32).sin();
let sample_76_22: f32 = (76 as f32 * 1.618 + 22 as f32).sin();
```

## 第 77 节：视口裁剪与高度锚定场景 #77

这是第 77 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_77` 以及行内公式 $\alpha_{77} = \frac{1}{77 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 77.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 78 节：视口裁剪与高度锚定场景 #78

这是第 78 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_78` 以及行内公式 $\alpha_{78} = \frac{1}{78 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 78.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

| 维度 | 阶段 78 | 目标指标 | 备注 |
| :--- | :---: | :---: | ---: |
| 指标 1 | Batch 78 | < 4ms | 锚定稳定 |
| 指标 2 | Batch 78 | < 4ms | 锚定稳定 |
| 指标 3 | Batch 78 | < 4ms | 锚定稳定 |
| 指标 4 | Batch 78 | < 4ms | 锚定稳定 |
| 指标 5 | Batch 78 | < 4ms | 锚定稳定 |

## 第 79 节：视口裁剪与高度锚定场景 #79

这是第 79 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_79` 以及行内公式 $\alpha_{79} = \frac{1}{79 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 79.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

## 第 80 节：视口裁剪与高度锚定场景 #80

这是第 80 节的中文长段落正文，包含 **加粗关键结论**、*斜体补充说明*、行内代码 `height_index_prefix_80` 以及行内公式 $\alpha_{80} = \frac{1}{80 + 1}$。在连续快速上下滚动、从大纲跳到中后段再反向向上滚轮浏览时，视口上方进入未测块或异步内容落地均不应导致当前阅读行上下跳动。

Paragraph 80.2 tests multi-line English wrapping alongside CJK text under narrow and wide pane widths, verifying that heuristic initial heights prevent cold-layout block avalanches and keep frame times well within the 120Hz/144Hz budget.

```rust
let sample_80_1: f32 = (80 as f32 * 1.618 + 1 as f32).sin();
let sample_80_2: f32 = (80 as f32 * 1.618 + 2 as f32).sin();
let sample_80_3: f32 = (80 as f32 * 1.618 + 3 as f32).sin();
let sample_80_4: f32 = (80 as f32 * 1.618 + 4 as f32).sin();
let sample_80_5: f32 = (80 as f32 * 1.618 + 5 as f32).sin();
let sample_80_6: f32 = (80 as f32 * 1.618 + 6 as f32).sin();
let sample_80_7: f32 = (80 as f32 * 1.618 + 7 as f32).sin();
let sample_80_8: f32 = (80 as f32 * 1.618 + 8 as f32).sin();
let sample_80_9: f32 = (80 as f32 * 1.618 + 9 as f32).sin();
let sample_80_10: f32 = (80 as f32 * 1.618 + 10 as f32).sin();
let sample_80_11: f32 = (80 as f32 * 1.618 + 11 as f32).sin();
let sample_80_12: f32 = (80 as f32 * 1.618 + 12 as f32).sin();
let sample_80_13: f32 = (80 as f32 * 1.618 + 13 as f32).sin();
let sample_80_14: f32 = (80 as f32 * 1.618 + 14 as f32).sin();
let sample_80_15: f32 = (80 as f32 * 1.618 + 15 as f32).sin();
let sample_80_16: f32 = (80 as f32 * 1.618 + 16 as f32).sin();
let sample_80_17: f32 = (80 as f32 * 1.618 + 17 as f32).sin();
let sample_80_18: f32 = (80 as f32 * 1.618 + 18 as f32).sin();
let sample_80_19: f32 = (80 as f32 * 1.618 + 19 as f32).sin();
let sample_80_20: f32 = (80 as f32 * 1.618 + 20 as f32).sin();
let sample_80_21: f32 = (80 as f32 * 1.618 + 21 as f32).sin();
let sample_80_22: f32 = (80 as f32 * 1.618 + 22 as f32).sin();
```

$$
\begin{aligned}
H_{80}(x) &= \sum_{k=1}^{n} \frac{w_k \cdot x^k}{k! + 80} \\
\Delta y_{80} &= \int_{0}^{1} \sqrt{t^2 + 80}\,dt
\end{aligned}
$$

```mermaid
flowchart TD
    A80[Wheel Event 80] --> B80[Instant Offset]
    B80 --> C80[0-Lag Culling]
    C80 --> D80[Taffy Layout]
    D80 --> E80[Pre-Prepaint Anchor]
    E80 --> F80[Zero-Flash Paint]
```

> [!NOTE]+ 折叠说明 #80
> 展开或收起折叠块时，末尾块高度应能正常收缩，不残留旧高度。

- 长列表测试项 80.1：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.2：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.3：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.4：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.5：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.6：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.7：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.8：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.9：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.10：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.11：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.12：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.13：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.14：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.15：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.16：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.17：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.18：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.19：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.20：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.21：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.22：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.23：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.24：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.25：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.26：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.27：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.28：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.29：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.30：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.31：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.32：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.33：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.34：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.35：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.36：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.37：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.38：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.39：验证 32 项分块启发式估高与来回滚动零重建
- 长列表测试项 80.40：验证 32 项分块启发式估高与来回滚动零重建

