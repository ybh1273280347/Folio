/** 临时 Python 片段复用 Pi 的命令生命周期和输出处理。 */
import { spawn } from 'node:child_process';
import { constants } from 'node:fs';
import { access as fsAccess } from 'node:fs/promises';
import { Type } from '@sinclair/typebox';
import { loadPiSdk, piSdkUrl } from '../../sessions/pi-sdk.mjs';

const [{ createBashToolDefinition }, { getShellEnv, killProcessTree, trackDetachedChildPid, untrackDetachedChildPid }, { waitForChildProcess }] = await Promise.all([
  loadPiSdk(),
  import(new URL('./utils/shell.js', piSdkUrl)),
  import(new URL('./utils/child-process.js', piSdkUrl)),
]);

const MAX_TIMEOUT_MS = 2_147_483_647;

function createPythonOperations() {
  return {
    exec: async (source, cwd, { onData, signal, timeout, env }) => {
      if (timeout !== undefined && (!Number.isFinite(timeout) || timeout <= 0 || timeout * 1000 > MAX_TIMEOUT_MS)) {
        throw new Error('Invalid timeout: must be a positive finite number of seconds');
      }
      if (signal?.aborted) throw new Error('aborted');
      try {
        await fsAccess(cwd, constants.F_OK);
      } catch {
        throw new Error(`Working directory does not exist: ${cwd}\nCannot execute Python commands.`);
      }
      const child = spawn('python', ['-X', 'utf8', '-u', '-'], {
        cwd,
        detached: process.platform !== 'win32',
        env: env ?? getShellEnv(),
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true,
      });
      child.stdin?.on('error', () => {});
      child.stdin?.end(source);
      if (child.pid) trackDetachedChildPid(child.pid);
      let timedOut = false;
      let timeoutHandle;
      const onAbort = () => {
        if (child.pid) killProcessTree(child.pid);
      };
      try {
        if (timeout !== undefined) {
          timeoutHandle = setTimeout(() => {
            timedOut = true;
            if (child.pid) killProcessTree(child.pid);
          }, timeout * 1000);
        }
        child.stdout?.on('data', onData);
        child.stderr?.on('data', onData);
        if (signal) {
          if (signal.aborted) onAbort();
          else signal.addEventListener('abort', onAbort, { once: true });
        }
        const exitCode = await waitForChildProcess(child);
        if (signal?.aborted) throw new Error('aborted');
        if (timedOut) throw new Error(`timeout:${timeout}`);
        return { exitCode };
      } finally {
        if (timeoutHandle) clearTimeout(timeoutHandle);
        if (signal) signal.removeEventListener('abort', onAbort);
        if (child.pid) untrackDetachedChildPid(child.pid);
      }
    },
  };
}

export function pythonTool(cwd) {
  const tool = createBashToolDefinition(cwd, {
    operations: createPythonOperations(),
    spawnHook: context => {
      // 进程继承本机 Python 环境，Folio 的网关配置只留在宿主内。
      delete context.env.FOLIO_AI_SETTINGS;
      return context;
    },
  });
  return {
    ...tool,
    name: 'run_python',
    label: 'Run Python',
    promptSnippet: 'Run temporary Python source directly in the current Folio project',
    promptGuidelines: undefined,
    description: 'Run a temporary, non-interactive Python snippet in the current project using python on PATH. Pass raw multiline Python as source. It is sent directly to Python over stdin without shell parsing or a script file. Use this tool for one-off Python work. Returns combined stdout and stderr and the exit code.',
    parameters: Type.Object({
      source: Type.String({ minLength: 1, description: 'Raw Python source code, without Markdown fences' }),
      timeout: Type.Optional(Type.Number({ exclusiveMinimum: 0, description: 'Timeout in seconds. Defaults to 30.' })),
    }, { additionalProperties: false }),
    execute: (id, { source, timeout = 30 }, signal, onUpdate, ctx) =>
      tool.execute(id, { command: source, timeout }, signal, onUpdate, ctx),
  };
}
