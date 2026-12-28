/** `report` without the RTP stats of the m-lines in `mids` (share sound), so the call's figures stay a voice's. */
export function withoutSound(report: RTCStatsReport, mids: ReadonlySet<string>): RTCStatsReport {
  if (!mids.size) return report;
  type Rtp = { type: string; id: string; mid?: string; localId?: string };
  const all = [...(report as unknown as Map<string, Rtp>)];
  const out = new Set(all.filter(([, s]) => s.mid !== undefined && mids.has(s.mid) && /^(in|out)bound-rtp$/.test(s.type)).map(([id]) => id));
  // What the other end says about a stream has no mid, but the id of ours.
  return new Map(all.filter(([id, s]) => !out.has(id) && !(s.localId && out.has(s.localId)))) as unknown as RTCStatsReport;
}
