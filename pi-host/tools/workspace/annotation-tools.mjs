/** Folio owns annotation placement and persistence; the SDK only transports requests. */
import { Type } from '@sinclair/typebox';
import { toolResult } from '../tool-result.mjs';
import { batchTool } from '../batch.mjs';

export function annotationTools(request) {
  const path = Type.String({ minLength: 1, description: '当前活动项目内的 Markdown 或 PDF 路径，可用相对路径或项目内绝对路径。' });
  const id = Type.Integer({ minimum: 1, description: '目标文件最近一次 folio_annotations_list 返回的批注 ID。' });
  const execute = operation => async (_id, params, signal) => toolResult(await request(operation, params, signal));
  const mutation = item => Type.Object({
    path,
    items: Type.Optional(Type.Array(item, { minItems: 1, description: '同一文件的全部操作，按顺序执行。单条可直接传入各字段，不能与 items 混用。' })),
    ...Type.Partial(item).properties,
  }, { additionalProperties: false });
  const placement = Type.Object({
    quote: Type.String({ minLength: 1 }),
    comment: Type.String({ minLength: 1 }),
    page: Type.Optional(Type.Integer({ minimum: 1, description: '实际 PDF 文件页码，从 1 开始。' })),
    occurrence: Type.Optional(Type.Integer({ minimum: 1, description: '原文匹配序号，从 1 开始；唯一匹配时省略。' })),
  }, { additionalProperties: false });
  return [
    batchTool({ name: 'folio_annotations_list', label: '查看 Folio 批注',
      description: '读取当前项目文档已有的 Folio 批注。PDF 纯荧光标记不在批注列表中。',
      parameters: Type.Object({ path }, { additionalProperties: false }), execute: execute('list') }),
    { name: 'folio_annotation_create', label: '添加 Folio 批注',
      description: '为已阅读的 Markdown 或文字 PDF 添加批注。同一文件多条批注必须合并到一次调用的 items 数组中，可跨 PDF 页。单条也可直接传 quote 和 comment，不能与 items 混用。results 按输入顺序返回，部分失败时只处理失败项。Markdown 会高亮原文，PDF 保留已有荧光。quote 必须来自可读原文，Markdown 限单个普通文字块，PDF 每条必须给实际文件页码 page。不支持坐标、扫描页、公式和图片区域。多处匹配时先查看候选再指定 occurrence，不覆盖已有不同评论。项目切走时请用户切回，失败不得声称已完成。',
      parameters: mutation(placement), execute: execute('create') },
    { name: 'folio_annotation_update', label: '修改 Folio 批注',
      description: '按 ID 替换 Markdown 或 PDF 批注评论。同一文件多条修改必须一次传入 items，每项包含 id 和 comment。空字符串清空评论并保留高亮。results 按输入顺序返回，部分失败时只处理失败项。',
      parameters: mutation(Type.Object({ id, comment: Type.String() }, { additionalProperties: false })), execute: execute('update') },
    { name: 'folio_annotation_delete', label: '删除 Folio 批注',
      description: '先列出目标文件的批注并确认位置，再按 ID 删除。同一文件多条删除必须一次传入 items，每项包含 id。Markdown 同时移除正文高亮，PDF 保留荧光。results 按输入顺序返回，部分失败时只处理失败项。',
      parameters: mutation(Type.Object({ id }, { additionalProperties: false })), execute: execute('delete') },
  ];
}
