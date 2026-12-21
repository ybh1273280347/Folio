import { Type } from '@sinclair/typebox';
import { toolResult } from '../tool-result.mjs';
import { cancelled } from './bridge.mjs';

export function trashTools(request, confirm) {
  return [{
    name: 'folio_move_to_trash',
    label: '批量移入废纸篓',
    description: '将当前 Folio 文件树中的文件批量移入可恢复的废纸篓。完全访问时免确认。paths 使用项目相对路径和正斜杠，不接受目录、通配符或未保存的文件。',
    parameters: Type.Object({
      paths: Type.Array(Type.String({ minLength: 1, pattern: '^[^\\r\\n]+$' }),
        { minItems: 1, maxItems: 50, uniqueItems: true }),
    }, { additionalProperties: false }),
    async execute(toolCallId, { paths }, signal) {
      const ok = await confirm('将 ' + paths.length + ' 个文件移入废纸篓？', paths.join('\n'), { toolCallId, signal, trashApproval: true });
      if (!ok || signal?.aborted) return toolResult(cancelled());
      return toolResult(await request('move_to_trash', { paths }, signal));
    },
  }];
}
