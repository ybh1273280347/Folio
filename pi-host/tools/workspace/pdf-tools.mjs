/** Folio native PDF structural toolbox (`pdfc-ops` / `pdfc-core`): info, metadata, merge, split, page edits, and security. */
import { Type } from '@sinclair/typebox';
import { toolResult } from '../tool-result.mjs';

const relPath = Type.String({ minLength: 1 });
const splitMode = Type.Union(['extract', 'every', 'ranges'].map(v => Type.Literal(v)));
const pageEditAction = Type.Union(['rotate', 'delete', 'reorder'].map(v => Type.Literal(v)));
const securityAction = Type.Union(['encrypt', 'decrypt'].map(v => Type.Literal(v)));

export function pdfTools(request) {
  return [
    {
      name: 'folio_pdf_info',
      label: '读取 PDF 属性与元数据',
      description:
        '读取项目内 PDF 文件的页数、版本、首页尺寸（pt）、文件大小、加密状态及内置 /Info 元数据（标题、作者、主题、关键词等）。优先使用此工具而不是调用 Python 脚本读取 PDF 元信息。',
      parameters: Type.Object(
        {
          path: Type.String({ minLength: 1, description: 'PDF 文件的项目相对路径。' }),
          password: Type.Optional(Type.String({ description: '若 PDF 已加密，提供打开密码。' })),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('info', params, signal)),
    },
    {
      name: 'folio_pdf_metadata_update',
      label: '修改 PDF 元数据并另存',
      description:
        '修改 PDF 的标题、作者、主题或关键词（同步更新 /Info 与 XMP），默认输出到同目录的新副本，不覆写原文件。仅传入需要修改的字段，省略字段保持原值。',
      parameters: Type.Object(
        {
          path: relPath,
          output_path: Type.Optional(Type.String({ minLength: 1, description: '可选输出相对路径；省略则自动生成 *-meta.pdf 副本。' })),
          password: Type.Optional(Type.String({ description: '若原 PDF 已加密，提供密码。' })),
          title: Type.Optional(Type.String()),
          author: Type.Optional(Type.String()),
          subject: Type.Optional(Type.String()),
          keywords: Type.Optional(Type.String()),
          overwrite: Type.Optional(Type.Boolean({ description: '是否允许覆盖已有输出路径，默认 false。' })),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('metadata_update', params, signal)),
    },
    {
      name: 'folio_pdf_merge',
      label: '合并多个 PDF',
      description:
        '按给定顺序将 2 个及以上项目内 PDF 合并为一个新 PDF 文件，不修改源文件。优先使用此原生工具而非 Python/qpdf。',
      parameters: Type.Object(
        {
          paths: Type.Array(relPath, { minItems: 2, description: '按合并顺序排列的 PDF 相对路径列表。' }),
          output_path: Type.String({ minLength: 1, description: '合并结果的项目相对输出路径（例如 merged.pdf）。' }),
          overwrite: Type.Optional(Type.Boolean({ description: '输出文件已存在时是否允许覆盖，默认 false。' })),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('merge', params, signal)),
    },
    {
      name: 'folio_pdf_split',
      label: '拆分或抽取 PDF 页面',
      description:
        '非破坏性地拆分或抽取 PDF 页面：mode="extract" 按 range 表达式（如 "1-3,5,end-1-end,odd,even"）抽取到单个新文件；mode="every" 按每 every 页拆成多份；mode="ranges" 按 ranges 数组拆成多份。',
      parameters: Type.Object(
        {
          path: relPath,
          mode: splitMode,
          range: Type.Optional(Type.String({ minLength: 1, description: 'mode="extract" 时必填，页码表达式（1 开始）。' })),
          every: Type.Optional(Type.Integer({ minimum: 1, description: 'mode="every" 时必填，每份包含的页数。' })),
          ranges: Type.Optional(Type.Array(relPath, { minItems: 1, description: 'mode="ranges" 时必填，多段页码表达式数组。' })),
          output_path: Type.Optional(Type.String({ minLength: 1, description: 'extract 时为输出文件路径；every/ranges 时为输出目录路径。省略则输出到源文件同目录。' })),
          password: Type.Optional(Type.String()),
          overwrite: Type.Optional(Type.Boolean()),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('split', params, signal)),
    },
    {
      name: 'folio_pdf_edit_pages',
      label: '旋转 / 删除 / 重排 PDF 页面',
      description:
        '对 PDF 页面执行旋转（action="rotate"，degrees 为 90/180/270，range 省略则旋转全部页面）、删除（action="delete"，需提供 range）或重排（action="reorder"，range 如 "3,1,2,4-end" 或 "reverse"），生成新副本而不改写原文件。',
      parameters: Type.Object(
        {
          path: relPath,
          action: pageEditAction,
          range: Type.Optional(Type.String({ description: '页码范围表达式（1 开始）。delete/reorder 时必填；rotate 时省略表示全部页。' })),
          degrees: Type.Optional(Type.Integer({ description: '仅 action="rotate" 使用，顺时针旋转角度（90 / 180 / 270），默认 90。' })),
          output_path: Type.Optional(Type.String({ minLength: 1 })),
          password: Type.Optional(Type.String()),
          overwrite: Type.Optional(Type.Boolean()),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('edit_pages', params, signal)),
    },
    {
      name: 'folio_pdf_security',
      label: '加密或解除密码另存 PDF',
      description:
        '使用 AES-256 加密生成受密码保护的 PDF 副本（action="encrypt"），或使用密码解除加密另存为无密码副本（action="decrypt"）。',
      parameters: Type.Object(
        {
          path: relPath,
          action: securityAction,
          open_password: Type.Optional(Type.String({ description: '原 PDF 的打开密码（decrypt 时必填；encrypt 已加密文件时必填）。' })),
          user_password: Type.Optional(Type.String({ description: 'encrypt 时设置的新打开密码。' })),
          owner_password: Type.Optional(Type.String({ description: 'encrypt 时可选的权限密码，留空则同 user_password。' })),
          output_path: Type.Optional(Type.String({ minLength: 1 })),
          overwrite: Type.Optional(Type.Boolean()),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('security', params, signal)),
    },
    {
      name: 'folio_pdf_export_annotations',
      label: '导出含标准批注的 PDF 副本',
      description:
        '将 Folio 为指定 PDF 保存的荧光高亮、区域框选和批注（.folio/pdf-marks.json）烘培写入标准 PDF /Annots 注释层，另存为可对外分享的新副本，不修改原 PDF。',
      parameters: Type.Object(
        {
          path: relPath,
          output_path: Type.Optional(Type.String({ minLength: 1, description: '可选输出相对路径；省略则自动生成 *-annotated.pdf 副本。' })),
          password: Type.Optional(Type.String({ description: '若原 PDF 已加密，提供打开密码。' })),
          overwrite: Type.Optional(Type.Boolean()),
        },
        { additionalProperties: false },
      ),
      execute: async (_id, params, signal) => toolResult(await request('export_annotations', params, signal)),
    },
  ];
}
