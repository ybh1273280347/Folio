import { execFile } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const host = process.env.FOLIO_BENCH_HOST ?? fileURLToPath(new URL('../pi-host/host.mjs', import.meta.url));
const script = path.join(path.dirname(host), 'tools/web/fetch.py');
const python = process.env.FOLIO_FETCH_PYTHON ?? path.join(path.dirname(host), '.venv/Scripts/python.exe');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-fetch-'));
const pdf = fs.readFileSync(new URL('../tests/fixtures/annotations.pdf', import.meta.url));
const server = http.createServer((request, response) => {
  if (request.url === '/download') {
    response.setHeader('Content-Type', 'application/octet-stream');
    response.end(pdf);
  } else {
    response.setHeader('Content-Type', 'text/html; charset=utf-8');
    response.end('<html><head><title>Folio</title></head><body><main><article><h1>Folio benchmark</h1><p>'
      + 'Local document for checking Markdown extraction. '.repeat(50) + '</p></article></main></body></html>');
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
try {
  const results = {};
  for (const kind of process.argv.includes('--dynamic') ? ['dynamic'] : ['html', 'pdf']) {
    results[kind] = [];
    for (let round = 0; round < 3; round++) {
      const url = `http://127.0.0.1:${server.address().port}/${kind === 'pdf' ? 'download' : 'article'}`;
      const started = performance.now();
      const { stdout } = await promisify(execFile)(python, [script, '--url', url, '--output', root,
        '--mode', kind === 'dynamic' ? 'dynamic' : 'http'], {
        windowsHide: true, timeout: 60000, env: { ...process.env, PYTHONIOENCODING: 'utf-8', NO_PROXY: '127.0.0.1' },
      });
      results[kind].push(performance.now() - started);
      const result = JSON.parse(stdout);
      if (kind === 'pdf' ? result.kind !== 'pdf' || !fs.readFileSync(result.pdf_path).equals(pdf)
        : result.kind !== 'html' || !result.markdown.includes('Folio benchmark')) throw new Error(stdout);
    }
  }
  console.log(JSON.stringify(results));
} finally {
  server.closeAllConnections();
  server.close();
  fs.rmSync(root, { recursive: true, force: true });
}
