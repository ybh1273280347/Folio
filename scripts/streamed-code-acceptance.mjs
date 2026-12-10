import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const executable = resolve(process.argv[2] ?? 'target/release/folio-gpui-prototype.exe');
const root = mkdtempSync(join(tmpdir(), 'folio-streamed-code-'));
const profile = join(root, 'profile');
const agent = join(root, 'agent');
const project = join(root, 'project');
mkdirSync(profile);
mkdirSync(agent);
mkdirSync(project);

const lines = Array.from({ length: 4000 }, (_, i) =>
  `let value_${i} = parse_input(${i}, "中文字符串，用来检查折行和跨段复制");\n`);
const code = `// STREAM START\n${lines.join('')}// STREAM COMPLETE`;
writeFileSync(join(root, 'expected-code.txt'), code);

const model = {
  id: 'streamed-code-fixture',
  name: 'streamed-code-fixture',
  input: ['text'],
  reasoning: false,
  contextWindow: 200000,
  maxTokens: 32768,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
};
const server = createServer(async (request, response) => {
  if (request.url === '/v1/models') {
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify({ data: [model] }));
    return;
  }
  for await (const _chunk of request) {}
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  const event = (delta, finish_reason = null) => {
    response.write(`data: ${JSON.stringify({ id: 'folio-fixture', choices: [{ index: 0, delta, finish_reason }] })}\n\n`);
  };
  event({ content: 'The [guide] becomes a link when the stream finishes.\n\n```rust\n// STREAM START\n' });
  for (let start = 0; start < lines.length && !response.destroyed; start += 8) {
    event({ content: lines.slice(start, start + 8).join('') });
    await delay(35);
  }
  if (!response.destroyed) {
    event({ content: '// STREAM COMPLETE\n```\n\n[guide]: https://example.com/folio-stream\n' });
    event({}, 'stop');
    response.end('data: [DONE]\n\n');
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const baseUrl = `http://127.0.0.1:${server.address().port}`;
const writeJson = (file, data) => writeFileSync(file, JSON.stringify(data));
writeJson(join(profile, 'preferences.json'), { ai: { baseUrl, titleModelId: '' } });
writeJson(join(profile, 'projects.json'), {
  projects: [{ id: 'fixture', name: 'Streamed code', folder: project, mainFile: '', engine: 'xelatex' }],
  activeId: 'fixture',
});
writeJson(join(agent, 'models.json'), { providers: { magpie: {
  baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'fixture', models: [model],
} } });
writeJson(join(agent, 'settings.json'), { defaultProvider: 'magpie', defaultModel: model.id });

console.log(`Folio test profile: ${root}`);
console.log('Ctrl+Shift+A → send "streamed code". Copy the code while it is still growing, then copy it again when the stream ends.');
console.log('The final clipboard should match expected-code.txt, and the guide at the top should become a link.');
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
