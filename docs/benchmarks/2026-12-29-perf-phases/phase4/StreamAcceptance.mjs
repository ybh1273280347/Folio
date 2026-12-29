// Offline AI streaming acceptance harness (no API key required).
// Usage: node StreamAcceptance.mjs [path/to/folio-gpui-prototype.exe]
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';

const here = dirname(fileURLToPath(import.meta.url));
const executable = resolve(process.argv[2] ?? join(here, 'folio-gpui-prototype.exe'));
const samplesProject = join(here, 'samples');
const root = mkdtempSync(join(tmpdir(), 'folio-phase4-ai-'));
const profile = join(root, 'profile');
const agent = join(root, 'agent');
mkdirSync(profile);
mkdirSync(agent);

const thinkingParagraphs = Array.from({ length: 65 }, (_, i) =>
  `第 ${i + 1} 步思考：检验长思考流超过 8 KiB 后的分段后台塑形复用与 160px 视口裁剪，确保追加新 token 不重排已完成前缀段落（矩阵对偶界限分析 #${i + 1}）。\n`
);

const answerSections = Array.from({ length: 18 }, (_, i) => [
  `## 推导步骤 ${i + 1}\n\n`,
  `结合行内代码 \`step_${i + 1}\` 与公式 \\(f_{${i + 1}}(x) = x^T A_{${i + 1}} x + b_{${i + 1}}^T x\\) 分析收敛性：\n\n`,
  `\\[\n\\mathcal{L}_{${i + 1}}(x, \\lambda) = f_{${i + 1}}(x) + \\sum_{j=1}^{m} \\lambda_j g_j(x) \\le \\frac{1}{2} \\|x - x^*\\|_2^2\n\\]\n\n`,
  `| 迭代 | 残差 | 步长 |\n| --- | --- | --- |\n| ${i + 1} | 1e-${(i % 6) + 1} | 0.01 |\n\n`,
].join(''));
answerSections.push(
  '## 总结\n\n最终结论：**在连续流式输出加粗尾段中文与行内公式 $x_k \\to x^*$ 期间，前缀稳定块检查点保持命中且帧耗时稳定流畅**，验收完成。\n'
);

const model = {
  id: 'phase4-streaming-fixture',
  name: 'phase4-streaming-fixture',
  input: ['text'],
  reasoning: true,
  contextWindow: 200000,
  maxTokens: 32768,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
};

let turnCounter = 0;
const server = createServer(async (request, response) => {
  if (request.url === '/v1/models') {
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify({ data: [model] }));
    return;
  }
  for await (const _chunk of request) {}
  turnCounter += 1;
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  const send = (delta, finish_reason = null) => {
    response.write(`data: ${JSON.stringify({ id: `p4-${turnCounter}`, choices: [{ index: 0, delta, finish_reason }] })}\n\n`);
  };
  for (const line of thinkingParagraphs) {
    if (response.destroyed) break;
    send({ reasoning_content: line });
    await delay(12);
  }
  for (const sec of answerSections) {
    for (let offset = 0; offset < sec.length && !response.destroyed; offset += 24) {
      send({ content: sec.slice(offset, offset + 24) });
      await delay(14);
    }
  }
  if (!response.destroyed) {
    send({}, 'stop');
    response.end('data: [DONE]\n\n');
  }
});

server.listen(0, '127.0.0.1');
await once(server, 'listening');
const baseUrl = `http://127.0.0.1:${server.address().port}`;
const writeJson = (file, data) => writeFileSync(file, JSON.stringify(data));
writeJson(join(profile, 'preferences.json'), { ai: { baseUrl, titleModelId: '' } });
writeJson(join(profile, 'projects.json'), {
  projects: [{ id: 'phase4', name: 'Phase 4 Samples', folder: samplesProject, mainFile: '', engine: 'xelatex' }],
  activeId: 'phase4',
});
writeJson(join(agent, 'models.json'), {
  providers: {
    magpie: { baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'fixture', models: [model] },
  },
});
writeJson(join(agent, 'settings.json'), { defaultProvider: 'magpie', defaultModel: model.id });

console.log(`Phase 4 offline AI acceptance profile: ${root}`);
console.log('Press Ctrl+Shift+A, send any message (e.g. "测试流式公式与思考流") to stream ~10KB thinking + ~12KB math/table/bold answer.');
try {
  const app = spawn(executable, {
    stdio: 'inherit',
    env: { ...process.env, FOLIO_USER_DATA: profile, PI_CODING_AGENT_DIR: agent },
  });
  const [code] = await once(app, 'exit');
  process.exitCode = code ?? 1;
} finally {
  server.closeAllConnections();
  server.close();
}
