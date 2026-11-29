<script lang="ts">
  import { voice } from '../../voice.svelte';
  // The amber face of the empty states (3.0 motion, idea 4): it blinks every 5 s and turns to look at the pointer.
  // Decorative. Never moving while you are in a call (the call screen is cheap): no blink, no turn.
  // The math is the tuned one from the motion mockups, unchanged: the face is a sphere (centre C, radius R). Each feature
  // (eyes, mouth points) has a fixed longitude and latitude on it. The pointer sets a target yaw and pitch through tanh
  // (smooth, saturating); a critically damped spring (x'' = -k(x - t) - 2*sqrt(k) x') eases toward it with no overshoot;
  // the points are rotated (yaw about Y, then pitch about X) and projected orthographically. Foreshortening: an eye's
  // width and height scale with how much its surface normal faces you. The shading highlight slides with the turn, and
  // the halo shifts the other way, for depth. The loop runs only while the face moves, and stops when it is still.
  let { size = 76 }: { size?: number } = $props();
  const id = $props.id();
  const still = $derived(voice.joined);

  let svg = $state<SVGSVGElement>();
  $effect(() => {
    if (!svg || still) return;
    const moon = svg;
    const C = { x: 38, y: 38 }, R = 24;
    const [halo, head] = moon.querySelectorAll('circle');
    const grad = moon.querySelector('radialGradient')!;
    const mouth = moon.querySelector('.mouth')!;
    const eyeEls = [...moon.querySelectorAll('.eye')];
    // a point on the visible face (dx, dy from C) -> unit-sphere coordinates (x, y, z)
    const onSphere = (dx: number, dy: number) => { const x = dx / R, y = dy / R; return { x, y, z: Math.sqrt(Math.max(0, 1 - x * x - y * y)) }; };
    const eyes = eyeEls.map(e => ({ e, p: onSphere(+e.getAttribute('cx')! - C.x, +e.getAttribute('cy')! - C.y), rx: +e.getAttribute('rx')!, ry: +e.getAttribute('ry')! }));
    const mouthPts = [[30, 45], [38, 51], [46, 45]].map(([x, y]) => onSphere(x - C.x, y - C.y));
    const MAX_YAW = 0.62, MAX_PITCH = 0.42; // radians (about 36 and 24 degrees)
    type P = { x: number; y: number; z: number };
    const project = (p: P, yaw: number, pitch: number) => {
      // yaw about Y
      const x1 = p.x * Math.cos(yaw) + p.z * Math.sin(yaw);
      const z1 = -p.x * Math.sin(yaw) + p.z * Math.cos(yaw);
      // pitch about X (positive = looks down, toward +y in SVG)
      const y2 = p.y * Math.cos(pitch) + z1 * Math.sin(pitch);
      const z2 = -p.y * Math.sin(pitch) + z1 * Math.cos(pitch);
      return { x: C.x + R * x1, y: C.y + R * y2, z: z2 };
    };
    const f = (n: number) => n.toFixed(2);
    const draw = (yaw: number, pitch: number) => {
      for (const { e, p, rx, ry } of eyes) {
        const q = project(p, yaw, pitch);
        const face = Math.max(0.2, q.z); // 1 = facing you, 0 = edge-on
        e.setAttribute('cx', f(q.x)); e.setAttribute('cy', f(q.y));
        // turning sideways narrows the eye, tilting narrows its height
        e.setAttribute('rx', f(rx * (0.55 + 0.45 * face * Math.cos(yaw) / Math.max(0.3, Math.cos(yaw)))));
        e.setAttribute('ry', f(ry * (0.6 + 0.4 * Math.cos(pitch))));
        (e as SVGElement).style.opacity = q.z < 0.05 ? '0' : '1';
      }
      const [a, b, c] = mouthPts.map(p => project(p, yaw, pitch));
      mouth.setAttribute('d', `M${f(a.x)} ${f(a.y)} Q${f(b.x)} ${f(b.y)} ${f(c.x)} ${f(c.y)}`);
      // the sphere's silhouette is still a circle; shift it a hair so the turn has weight
      head.setAttribute('cx', f(C.x + 1.6 * Math.sin(yaw)));
      head.setAttribute('cy', f(C.y + 1.2 * Math.sin(pitch)));
      halo.setAttribute('cx', f(38 - 2.2 * Math.sin(yaw)));
      halo.setAttribute('cy', f(40 - 1.6 * Math.sin(pitch)));
      grad.setAttribute('cx', f(40 + 22 * Math.sin(yaw)) + '%');
      grad.setAttribute('cy', f(35 + 18 * Math.sin(pitch)) + '%');
    };
    const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
    const K = 90; // spring stiffness; damping 2*sqrt(K) = critical
    const s = { yaw: 0, pitch: 0, vy: 0, vp: 0, ty: 0, tp: 0 };
    let raf = 0, last = 0;
    const step = (now: number) => {
      const dt = Math.min(0.05, (now - last) / 1000 || 0.016); last = now;
      const d = 2 * Math.sqrt(K);
      s.vy += (-K * (s.yaw - s.ty) - d * s.vy) * dt; s.yaw += s.vy * dt;
      s.vp += (-K * (s.pitch - s.tp) - d * s.vp) * dt; s.pitch += s.vp * dt;
      draw(s.yaw, s.pitch);
      const still = Math.abs(s.yaw - s.ty) + Math.abs(s.pitch - s.tp) + Math.abs(s.vy) + Math.abs(s.vp) < 1e-3;
      raf = still ? 0 : requestAnimationFrame(step);
    };
    const move = (ev: PointerEvent) => {
      const r = head.getBoundingClientRect();
      const dx = ev.clientX - (r.left + r.width / 2), dy = ev.clientY - (r.top + r.height / 2);
      const k = 180; // px for the turn to reach ~76% of its maximum
      s.ty = MAX_YAW * Math.tanh(dx / k);
      s.tp = MAX_PITCH * Math.tanh(dy / k);
      if (reduce) { s.yaw = s.ty; s.pitch = s.tp; draw(s.yaw, s.pitch); return; }
      if (!raf) { last = performance.now(); raf = requestAnimationFrame(step); }
    };
    // drift back to centre when the pointer leaves the window
    const leave = () => { s.ty = 0; s.tp = 0; if (!raf && !reduce) { last = performance.now(); raf = requestAnimationFrame(step); } };
    addEventListener('pointermove', move, { passive: true });
    document.addEventListener('pointerleave', leave);
    return () => {
      removeEventListener('pointermove', move);
      document.removeEventListener('pointerleave', leave);
      cancelAnimationFrame(raf);
      draw(0, 0); // a call starts or the face goes: back to facing you
    };
  });
</script>

<svg bind:this={svg} class="face" class:still width={size} height={size} viewBox="0 0 76 76" aria-hidden="true">
  <defs><radialGradient id="{id}-g" cx="40%" cy="35%" r="70%"><stop offset="0" stop-color="var(--face-hi)" /><stop offset="1" stop-color="var(--face-lo)" /></radialGradient></defs>
  <circle cx="38" cy="40" r="30" fill="var(--face-halo)" />
  <circle cx="38" cy="38" r="24" fill="url(#{id}-g)" />
  <ellipse class="eye" cx="30" cy="35" rx="2.6" ry="3.4" fill="var(--face-ink)" />
  <ellipse class="eye" cx="46" cy="35" rx="2.6" ry="3.4" fill="var(--face-ink)" />
  <path class="mouth" d="M30 45 Q38 51 46 45" stroke="var(--face-ink)" stroke-width="2.6" fill="none" stroke-linecap="round" />
</svg>

<style>
  .face { flex-shrink: 0; }
  /* No transition on the mouth or the eyes' place: the spring moves them together each frame. */
  .eye { transform-box: fill-box; transform-origin: center; animation: blink 5s infinite; }
  .still .eye { animation: none; }
  @keyframes blink { 0%, 92%, 100% { transform: scaleY(1); } 95% { transform: scaleY(0.1); } }
  @media (prefers-reduced-motion: reduce) { .eye { animation: none; } }
</style>
