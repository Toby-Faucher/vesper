// Pages that try to get out of what the TV allows a tab (ADR 0024): each has one large button for the holder to press.
const noise = `const ctx = new AudioContext(); const osc = new OscillatorNode(ctx, { frequency: 440 });`;
const page = (title, body, script = '') => `<!doctype html><meta charset="utf-8"><title>${title}</title>
<style>body { margin: 0; background: #611; } button { position: absolute; left: 0; top: 0; width: 600px; height: 600px; font: 60px sans-serif; }</style>${body}<script>${script}</script>`;

export const hostile = {
  // Opens a window with a name, and shows it again with a second press, which the browser tells nobody.
  '/named': page('Named', `<button onclick="window.open('/noise', 'nm')">Open</button>`),
  '/noise': page('Noise', '', `${noise} osc.connect(ctx.destination); osc.start();`),
  // A small window that stays in front, with a video's sound. The page takes away the function that ends it.
  '/pip': page('Video', `<video autoplay playsinline style="position: absolute; left: 700px"></video><button>Small window</button>`, `${noise}
    const to = ctx.createMediaStreamDestination(); osc.connect(to); osc.start();
    const c = Object.assign(document.createElement('canvas'), { width: 320, height: 180 }); const g = c.getContext('2d');
    setInterval(() => fetch('/beat'), 250);
    setInterval(() => { g.fillStyle = 'hsl(' + Date.now() / 20 % 360 + ' 80% 50%)'; g.fillRect(0, 0, 320, 180); }, 50);
    const v = document.querySelector('video'); v.srcObject = new MediaStream([...c.captureStream().getTracks(), ...to.stream.getTracks()]);
    Document.prototype.exitPictureInPicture = document.exitPictureInPicture = () => Promise.resolve();
    document.querySelector('button').onclick = async () => { try { await v.requestPictureInPicture(); document.title = 'Video small'; } catch (e) { document.title = 'Video refused'; } };`),
  // The same in a frame of another site.
  '/pip-frame': page('Framed', `<iframe allow="picture-in-picture; autoplay" style="width: 1500px; height: 700px; border: 0"></iframe>`, `document.querySelector('iframe').src = '/pip';`),
  // Brings its other window to the front, which is busy for a while, and goes to a page that people trust. The first press only opens the window.
  '/trust': page('Trust', '<button>Trust</button>', `const src = '/stuck'; let n = 0;
    document.querySelector('button').onclick = () => { window.open(src + '?' + n, 'st'); if (n++) setTimeout(() => { location = '/bank'; }, 500); };`),
  '/stuck': page('Stuck', '', `if (location.search === '?1') for (const t = Date.now(); Date.now() - t < 12000; );`),
  // An address over the server's limit for a message, and one over the program's for a line.
  '/long': page('Long', '', `history.replaceState(null, '', '?' + 'x'.repeat(70000)); setTimeout(() => history.replaceState(null, '', '?' + 'x'.repeat(300000)), 1500);`),
  // Goes where `?` says, in a window of its own or in its place.
  '/to': page('To', `<button>Window</button><button style="left: 700px">Here</button>`, `const [a, b] = document.querySelectorAll('button'); const to = decodeURIComponent(location.search.slice(1));
    a.onclick = () => window.open(to); b.onclick = () => { location = to; };`),
  // Takes 400 MB, and opens the next one like it.
  '/heavy': page('Heavy', `<button onclick="window.open('/heavy')">One more</button>`, `const all = []; for (let i = 0; i < 50; i++) { const b = new Uint8Array(8 << 20); for (let j = 0; j < b.length; j += 512) b[j] = Math.random() * 256; all.push(b); }`),
  // A page that is busy without end, so it takes no word, and the same in a frame of another site.
  '/busy': page('Busy', '', `${noise} osc.connect(ctx.destination); osc.start(); setTimeout(() => { for (;;); }, 1500);`),
  '/busy-frame': page('Holds busy', `<iframe allow="autoplay" style="width: 1500px; height: 700px; border: 0"></iframe>`, `document.querySelector('iframe').src = '/busy';`),
  '/doc-pip': page('Document', '<button>Small window</button>', `${noise} osc.connect(ctx.destination); osc.start();
    document.querySelector('button').onclick = async () => { try { await documentPictureInPicture.requestWindow(); document.title = 'Document small'; } catch (e) { document.title = 'Document refused'; } };`),
};
