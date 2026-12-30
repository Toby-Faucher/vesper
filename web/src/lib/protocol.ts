import type { Feature } from './gen/Feature';

/** The wire protocol this app speaks: `vesper_protocol::PROTOCOL` (ADR 0017). A Rust test checks the two agree. */
export const PROTOCOL = 3;

/** Every feature this app asks for: `vesper_protocol::Feature::ALL`, in that order. */
export const FEATURES: readonly Feature[] = ['custom_emoji', 'polls', 'soundboard', 'share_sound', 'tv', 'tv_tabs', 'game', 'share_h264'];

/** The one kind of H.264 a share may be in (ADR 0027): Constrained Baseline, packetization mode 1. */
export const isShareH264 = (c: { mimeType: string; sdpFmtpLine?: string }): boolean =>
  /h264/i.test(c.mimeType) && /(?=.*packetization-mode=1).*profile-level-id=42e0/i.test(c.sdpFmtpLine ?? '');

// `share_h264` says this browser shows it. Asked of the receiver: Firefox's mediaCapabilities says no where it can.
const wanted = (f: Feature) => f !== 'share_h264' || !!globalThis.RTCRtpReceiver?.getCapabilities?.('video')?.codecs.some(isShareH264);

/** The socket upgrade's query, so the server knows what this app reads. */
export const wireQuery = () => `protocol=${PROTOCOL}&features=${FEATURES.filter(wanted)}`;

/** Sent on every `/api` request, so a later server can answer in shapes this app reads. */
export const PROTOCOL_HEADER = 'vesper-protocol';

/** Close code 4005: this app's protocol is older than the server serves. */
export const CLOSE_UNSUPPORTED = 4005;
