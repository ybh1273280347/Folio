import { Type } from '@sinclair/typebox';
import { toolResult } from '../tool-result.mjs';
import { cancelled } from './bridge.mjs';

export function trashTools(request, confirm) {
  return [{
    name: 'folio_move_to_trash',
    label: '批量移入废纸篓',
    description: '将当前 Folio 文件树中的文件批量移入可恢复的废纸篓。paths 可混合指定 1 到 50 个文件或文件夹，使用项目相对路径和正斜杠。文件夹递归处理 Folio 支持的文件，保留目录和其他文件，重叠范围只处理一次。不接受项目根目录、通配符或未保存的文件。完全访问时免确认。',
    parameters: Type.Object({
      paths: Type.Array(Type.String({ minLength: 1, pattern: '^[^\\r\\n]+$' }),
        { minItems: 1, maxItems: 50, uniqueItems: true }),
    }, { additionalProperties: false }),
    async execute(toolCallId, { paths }, signal) {
      const message = '文件夹内的子目录也会处理。保留所有目录和 Folio 不支持的文件。\n\n' + paths.join('\n');
      const ok = await confirm('将以下路径中的 Folio 文件移入废纸篓？', message, { toolCallId, signal, trashApproval: true });
      if (!ok || signal?.aborted) return toolResult(cancelled());
      return toolResult(await request('move_to_trash', { paths }, signal));
    },
  }];
}
