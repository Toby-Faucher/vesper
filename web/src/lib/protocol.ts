import type { Feature } from './gen/Feature';

/** The wire protocol this app speaks: `vesper_protocol::PROTOCOL` (ADR 0017). A Rust test checks the two agree. */
export const PROTOCOL = 3;

/** Every feature this app asks for: `vesper_protocol::Feature::ALL`, in that order. */
export const FEATURES: readonly Feature[] = ['custom_emoji', 'polls', 'soundboard', 'share_sound', 'tv', 'tv_tabs', 'game'];

/** The socket upgrade's query, so the server knows what this app reads. */
export const WIRE_QUERY = `protocol=${PROTOCOL}&features=${FEATURES}`;

/** Sent on every `/api` request, so a later server can answer in shapes this app reads. */
export const PROTOCOL_HEADER = 'vesper-protocol';

/** Close code 4005: this app's protocol is older than the server serves. */
export const CLOSE_UNSUPPORTED = 4005;
