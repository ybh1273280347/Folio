import { Type } from '@sinclair/typebox';
import { toolResult } from './tool-result.mjs';

// Keep an object at the root for providers that reject top-level schema unions.
export function batchTool(tool, maxItems = 20) {
  const single = tool.parameters;
  return {
    ...tool,
    description: tool.description + ` 多个独立目标合并为一次调用，传 items 数组（最多 ${maxItems} 项，每项沿用单条参数），不要混用顶层单条字段。按输入顺序核对 results，只重试失败项。`,
    parameters: Type.Object({
      ...Type.Partial(single).properties,
      items: Type.Optional(Type.Array(single, { minItems: 1, maxItems })),
    }, { additionalProperties: false }),
    execute(id, params, signal, ...rest) {
      const missing = !('items' in params) && single.required?.find(key => !(key in params));
      if (missing) {
        return toolResult({ status: 'error', error: { code: 'invalid_request', message: `Missing ${missing} or items.` } });
      }
      if ('items' in params && (Object.keys(params).length !== 1 || !Array.isArray(params.items)
          || !params.items.length || params.items.length > maxItems)) {
        return toolResult({ status: 'error', error: { code: 'invalid_request', message: `Expected only items (1–${maxItems}).` } });
      }
      return tool.execute(id, params, signal, ...rest);
    },
  };
}
