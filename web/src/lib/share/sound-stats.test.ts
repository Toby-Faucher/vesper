import { expect, it } from 'vitest';
import { withoutSound } from './sound-stats';

it('leaves out the share sound streams and what the other end says about them', () => {
  const stats = [
    { id: 'o1', type: 'outbound-rtp', mid: '0' }, { id: 'o2', type: 'outbound-rtp', mid: '2' },
    { id: 'r1', type: 'remote-inbound-rtp', localId: 'o1' }, { id: 'r2', type: 'remote-inbound-rtp', localId: 'o2' },
    { id: 'i1', type: 'inbound-rtp', mid: '3' }, { id: 'i2', type: 'inbound-rtp', mid: '5' }, { id: 't', type: 'transport' },
  ];
  const report = new Map(stats.map((s) => [s.id, s])) as unknown as RTCStatsReport;
  const ids = (m: RTCStatsReport) => [...(m as unknown as Map<string, unknown>).keys()];
  expect(ids(withoutSound(report, new Set(['2', '5'])))).toEqual(['o1', 'r1', 'i1', 't']);
  expect(withoutSound(report, new Set())).toBe(report);
});
