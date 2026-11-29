import type { ApiErrorCode } from './gen/ApiErrorCode';
import { PROTOCOL, PROTOCOL_HEADER } from './protocol';

export class ApiFailure extends Error {
  constructor(
    public status: number,
    public code: ApiErrorCode,
    public detail = '', // the server's English message: only for telling apart two causes of one code
  ) {
    super(`${status} ${code}`);
  }
}

/** JSON request to the server's `/api`. Rejects with ApiFailure on an error status; 204 resolves undefined. */
export async function api<T>(method: 'GET' | 'POST' | 'PATCH' | 'PUT' | 'DELETE', path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const r = await fetch(path, {
    method,
    signal,
    credentials: 'same-origin',
    // A Blob goes as the raw body (a profile picture); anything else as JSON.
    headers: { [PROTOCOL_HEADER]: `${PROTOCOL}`, ...(body !== undefined && { 'content-type': body instanceof Blob ? body.type : 'application/json' }) },
    body: body === undefined ? undefined : body instanceof Blob ? body : JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => undefined);
    throw new ApiFailure(r.status, typeof e?.code === 'string' ? (e.code as ApiErrorCode) : 'internal', typeof e?.message === 'string' ? e.message : '');
  }
  return r.status === 204 ? (undefined as T) : r.json();
}

/** Plain text for an API error code. */
export const API_MESSAGES: Record<ApiErrorCode, string> = {
  bad_request: 'The server did not accept that. Check what you typed.',
  unauthorized: 'You are signed out. Sign in again.',
  forbidden: 'You are not allowed to do that.',
  not_found: 'That was not found.',
  conflict: 'That name is already taken.',
  rate_limited: 'Too many tries. Wait a minute and try again.',
  too_large: 'That is too large.',
  quota_full: 'The server is out of space for uploads.',
  invite_invalid: 'This invite link does not work. Ask the person who sent it for a new one.',
  reset_invalid: 'This reset link does not work. It may be used, replaced or more than a day old. Ask the owner or a moderator for a new one.',
  internal: 'Something went wrong on the server. Try again.',
};

/** A message for any error from `api`: ApiFailure codes map through the table, anything else is a network failure. */
export function errorText(e: unknown): string {
  return e instanceof ApiFailure ? (API_MESSAGES[e.code] ?? API_MESSAGES.internal) : 'Could not reach the server. Check your connection.';
}
