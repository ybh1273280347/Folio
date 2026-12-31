/** Route workspace tool calls across JSONL, including cancellations from the SDK. */
import { randomUUID } from 'node:crypto';
import { ToolFailure } from '../tool-result.mjs';

export const cancelled = () => ({ status: 'cancelled', error: { code: 'cancelled', message: '操作已取消。' } });

function classifyFailure(result, operation, retryableForError) {
  if (result.status !== 'error' || result.results || typeof result.error.retryable === 'boolean') return result;
  return {
    ...result,
    error: { ...result.error, retryable: retryableForError(operation, result.error) },
  };
}

export class WorkspaceToolBridge {
  #pending = new Map();
  constructor(send, channel, {
    timeoutMs = 30_000,
    timeouts = {},
    timeoutMessage = `${channel} 工具请求超时。`,
    retryableForError = () => false,
  } = {}) {
    this.send = send;
    this.channel = channel;
    this.timeoutMs = timeoutMs;
    this.timeouts = timeouts;
    this.timeoutMessage = timeoutMessage;
    this.retryableForError = retryableForError;
  }

  request(owner, operation, params, signal) {
    if (signal?.aborted) return Promise.resolve(cancelled());
    return new Promise(resolve => {
      const id = randomUUID();
      const writing = (this.channel === 'native_local' && (operation === 'save_source' || (operation === 'apply_edits' && !params.dryRun)))
        || (this.channel === 'history' && operation === 'restore' && !params?.dry_run);
      let timer;
      let cancellation;
      const finish = result => {
        clearTimeout(timer);
        signal?.removeEventListener('abort', abort);
        this.#pending.delete(id);
        resolve(result.status === 'cancelled' && cancellation ? cancellation : result);
      };
      const cancel = result => {
        if (cancellation) return;
        cancellation = result;
        clearTimeout(timer);
        this.send({ type: 'workspace_tool_cancel', channel: this.channel, id, ...owner });
        // A write can still be rolling back, or have committed files to report.
        if (!writing) finish(result);
      };
      const abort = () => cancel(cancelled());
      this.#pending.set(id, { ...owner, operation, finish, abort, writing });
      signal?.addEventListener('abort', abort, { once: true });
      const timeoutMs = this.timeouts[operation] ?? this.timeoutMs;
      timer = setTimeout(() => {
        const failure = new ToolFailure('workspace_tool_timeout', this.timeoutMessage,
          this.retryableForError(operation, { code: 'workspace_tool_timeout' }));
        cancel(failure.toResult());
      }, timeoutMs);
      this.send({ type: 'workspace_tool_request', channel: this.channel, id, ...owner, operation, params });
    });
  }

  respond(command) {
    const pending = this.#pending.get(command.id);
    // Late replies cannot reach a different project or a replacement conversation.
    if (!pending) return;
    if (pending.projectKey !== command.projectKey || pending.sessionId !== command.sessionId) {
      throw new Error('工具应答的会话归属不匹配');
    }
    pending.finish(classifyFailure(command.result, pending.operation, this.retryableForError));
  }

  dispose(owner) {
    for (const pending of this.#pending.values()) {
      if (pending.projectKey !== owner.projectKey || pending.sessionId !== owner.sessionId) continue;
      if (pending.writing) pending.abort();
      else pending.finish(cancelled());
    }
  }

  disconnect() {
    for (const pending of this.#pending.values()) pending.finish(cancelled());
  }
}
