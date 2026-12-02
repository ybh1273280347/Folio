/** Encode the model reply and the separately persisted Pi details. */
export function toolResult(result, details = result) {
  return {
    content: [{ type: 'text', text: JSON.stringify(result) }],
    details,
    // Empty web search and extraction results are successful outcomes.
    isError: result.status !== 'ok' && result.status !== 'empty',
  };
}

/** A model-facing failure with an explicit retry decision. */
export class ToolFailure extends Error {
  constructor(type, message, retryable = false, httpStatus) {
    super(message);
    this.detail = { type, message, retryable, ...(httpStatus === undefined ? {} : { http_status: httpStatus }) };
  }

  toResult(field = 'code') {
    const { type, ...detail } = this.detail;
    return { status: type === 'cancelled' ? 'cancelled' : 'error', error: { [field]: type, ...detail } };
  }
}
