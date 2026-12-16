/** Crash-safe append-only partial stream log and Windows-safe atomic file replacement. */
import fs from 'node:fs';

const RETRYABLE_FS_CODES = new Set(['EPERM', 'EBUSY', 'EACCES']);
const SLEEP_BUFFER = new Int32Array(new SharedArrayBuffer(4));

function sleepSync(delayMs) {
  if (delayMs > 0) Atomics.wait(SLEEP_BUFFER, 0, 0, delayMs);
}

export function replaceFileSync(temporary, target, options = {}) {
  const { attempts = 6, baseDelayMs = 15, fsImpl = fs, sleep = sleepSync } = options;
  for (let attempt = 1; ; attempt += 1) {
    try {
      fsImpl.renameSync(temporary, target);
      return;
    } catch (error) {
      if (!RETRYABLE_FS_CODES.has(error?.code) || attempt >= attempts) throw error;
      sleep(baseDelayMs * attempt);
    }
  }
}

export function partialLogPath(sessionFile) {
  return sessionFile ? `${sessionFile}.partial.jsonl` : undefined;
}

function legacyPartialPaths(sessionFile) {
  if (!sessionFile) return [];
  const legacy = `${sessionFile}.partial.json`;
  return [`${legacy}.tmp`, legacy];
}

function removeFileBestEffort(file, fsImpl = fs, logError = console.error) {
  if (!file) return;
  try {
    fsImpl.rmSync(file, { force: true });
  } catch (error) {
    logError(`[partial-log] failed to remove ${file}: ${error.message}`);
  }
}

export function removePartialFiles(sessionFile, options = {}) {
  if (!sessionFile) return;
  const { fsImpl = fs, logError = console.error } = options;
  for (const file of [partialLogPath(sessionFile), ...legacyPartialPaths(sessionFile)]) {
    removeFileBestEffort(file, fsImpl, logError);
  }
}

function sanitizePartialForLog(partial) {
  const content = Array.isArray(partial?.content)
    ? partial.content.map(part => (part?.type === 'text' || part?.type === 'thinking' ? part : null))
    : [];
  return { ...partial, content };
}

function normalizeSnapshot(snapshot) {
  if (!snapshot || typeof snapshot.parentId !== 'string'
    || snapshot.partial?.role !== 'assistant'
    || !Array.isArray(snapshot.partial.content)) {
    return undefined;
  }
  return {
    parentId: snapshot.parentId,
    partial: {
      ...snapshot.partial,
      content: snapshot.partial.content.map(part => (part ? { ...part } : null)),
    },
  };
}

function applyDelta(state, entry) {
  if (!state || typeof entry.index !== 'number' || entry.index < 0
    || typeof entry.delta !== 'string' || !entry.delta) {
    return;
  }
  const content = state.partial.content;
  while (content.length <= entry.index) content.push(null);
  if (entry.kind === 'text') {
    const existing = content[entry.index];
    if (existing?.type === 'text') {
      existing.text = `${existing.text ?? ''}${entry.delta}`;
    } else {
      content[entry.index] = { type: 'text', text: entry.delta };
    }
  } else if (entry.kind === 'thinking') {
    const existing = content[entry.index];
    if (existing?.type === 'thinking') {
      existing.thinking = `${existing.thinking ?? ''}${entry.delta}`;
    } else {
      content[entry.index] = { type: 'thinking', thinking: entry.delta };
    }
  }
}

export function replayPartialLog(raw) {
  let state;
  for (const line of raw.split(/\r?\n/)) {
    if (!line.trim()) continue;
    let entry;
    try {
      entry = JSON.parse(line);
    } catch (error) {
      if (error instanceof SyntaxError) continue;
      throw error;
    }
    if (entry?.type === 'snapshot') {
      const normalized = normalizeSnapshot(entry);
      if (normalized) state = normalized;
    } else if (entry?.type === 'delta') {
      applyDelta(state, entry);
    }
  }
  return state;
}

function readLegacyPartialSnapshot(file, fsImpl = fs) {
  if (!fsImpl.existsSync(file)) return undefined;
  const raw = fsImpl.readFileSync(file, 'utf8');
  try {
    return normalizeSnapshot(JSON.parse(raw));
  } catch (error) {
    if (error instanceof SyntaxError) return undefined;
    throw error;
  }
}

export function readInterruptedPartialSnapshot(sessionFile, options = {}) {
  if (!sessionFile) return undefined;
  const { fsImpl = fs } = options;
  const logFile = partialLogPath(sessionFile);
  if (logFile && fsImpl.existsSync(logFile)) {
    const replayed = replayPartialLog(fsImpl.readFileSync(logFile, 'utf8'));
    if (replayed) return replayed;
  }
  for (const legacy of legacyPartialPaths(sessionFile)) {
    const snapshot = readLegacyPartialSnapshot(legacy, fsImpl);
    if (snapshot) return snapshot;
  }
  return undefined;
}

export function restoreInterruptedPartial(manager, options = {}) {
  const sessionFile = manager.getSessionFile();
  if (!sessionFile) return;
  const snapshot = readInterruptedPartialSnapshot(sessionFile, options);
  if (snapshot) {
    const { parentId, partial } = snapshot;
    const content = partial.content.filter(part => part && (part.type === 'text' || part.type === 'thinking'));
    if (manager.getLeafId() === parentId && content.some(part => part.type === 'text' && part.text.trim())) {
      manager.appendMessage({ ...partial, content, stopReason: 'aborted' });
    }
  }
  removePartialFiles(sessionFile, options);
}

const IGNORED_EVENTS = new Set([
  'start',
  'done',
  'error',
  'text_start',
  'thinking_start',
  'toolcall_start',
  'toolcall_delta',
  'toolcall_end',
]);

export class PartialStreamLog {
  #fs;
  #logError;
  #sleep;
  #fd;
  #file;
  #parentId;
  #disabledKey;

  constructor(options = {}) {
    this.#fs = options.fsImpl ?? fs;
    this.#logError = options.logError ?? console.error;
    this.#sleep = options.sleep ?? sleepSync;
  }

  record(sessionFile, parentId, assistantMessageEvent, partial) {
    if (!sessionFile || typeof parentId !== 'string' || !assistantMessageEvent || !partial) return;
    const type = assistantMessageEvent.type;
    if (IGNORED_EVENTS.has(type)) return;
    if ((type === 'text_delta' || type === 'thinking_delta') && !assistantMessageEvent.delta) return;

    const file = partialLogPath(sessionFile);
    const turnKey = `${file}\0${parentId}`;
    if (this.#disabledKey === turnKey) return;

    try {
      if (this.#fd === undefined || this.#file !== file || this.#parentId !== parentId) {
        this.close();
        this.#fd = this.#openAppendWithRetry(file);
        this.#file = file;
        this.#parentId = parentId;
        this.#disabledKey = undefined;
        // The opening snapshot already reflects the current assistantMessageEvent.
        this.#appendLine({ type: 'snapshot', parentId, partial: sanitizePartialForLog(partial) });
        return;
      }

      if (type === 'text_delta' || type === 'thinking_delta') {
        const index = assistantMessageEvent.contentIndex;
        if (typeof index === 'number' && index >= 0) {
          this.#appendLine({
            type: 'delta',
            index,
            kind: type === 'text_delta' ? 'text' : 'thinking',
            delta: assistantMessageEvent.delta,
          });
          return;
        }
      }

      if (type === 'text_end' || type === 'thinking_end') {
        this.#appendLine({ type: 'snapshot', parentId, partial: sanitizePartialForLog(partial) });
      }
    } catch (error) {
      this.#disabledKey = turnKey;
      this.close();
      this.#logError(`[partial-log] disabled for turn after write failure (${file}): ${error.message}`);
    }
  }

  close() {
    if (this.#fd === undefined) return;
    const fd = this.#fd;
    this.#fd = undefined;
    this.#file = undefined;
    this.#parentId = undefined;
    try {
      this.#fs.closeSync(fd);
    } catch (error) {
      this.#logError(`[partial-log] failed to close fd: ${error.message}`);
    }
  }

  clear(sessionFile, expectedParentId) {
    if (expectedParentId !== undefined && this.#parentId !== undefined && this.#parentId !== expectedParentId) {
      return;
    }
    this.close();
    this.#disabledKey = undefined;
    removePartialFiles(sessionFile, { fsImpl: this.#fs, logError: this.#logError });
  }

  #openAppendWithRetry(file) {
    for (let attempt = 1; ; attempt += 1) {
      try {
        return this.#fs.openSync(file, 'a');
      } catch (error) {
        if (!RETRYABLE_FS_CODES.has(error?.code) || attempt >= 3) throw error;
        this.#sleep(10 * attempt);
      }
    }
  }

  #appendLine(entry) {
    this.#fs.writeSync(this.#fd, `${JSON.stringify(entry)}\n`);
  }
}
