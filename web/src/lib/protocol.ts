import type { Feature } from './gen/Feature';

/** The wire protocol this app speaks: `vesper_protocol::PROTOCOL` (ADR 0017). A Rust test checks the two agree. */
export const PROTOCOL = 3;

/** Every feature this app asks for: `vesper_protocol::Feature::ALL`, in that order. */
export const FEATURES: readonly Feature[] = ['custom_emoji', 'polls', 'soundboard'];

/** The query the socket upgrade carries, so the server knows what this app reads. */
export const wireQuery = () => `protocol=${PROTOCOL}&features=${FEATURES.join(',')}`;

/** Sent on every `/api` request, so a later server can answer in shapes this app reads. */
export const PROTOCOL_HEADER = { 'vesper-protocol': String(PROTOCOL) } as const;

/** Close code 4005: this app's protocol is older than the server serves. */
export const CLOSE_UNSUPPORTED = 4005;
