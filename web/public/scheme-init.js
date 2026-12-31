// Runs before the first paint, from index.html: the same rules as src/lib/ui/scheme.ts. `t` is the themes that are dark or
// light by nature (src/lib/ui/theme.ts) and their page colour.
try {
  var s = localStorage.getItem('vesper.scheme'),
    t = { ink: ['dark', '#12100f'] }[localStorage.getItem('vesper.theme')],
    l = s === 'light' || (s === 'system' && matchMedia('(prefers-color-scheme: light)').matches),
    d = document.documentElement;
  d.setAttribute('data-scheme', t ? t[0] : l ? 'light' : 'dark');
  document.querySelector('meta[name=theme-color]').setAttribute('content', t ? t[1] : l ? '#e9e6e1' : '#0b0a09');
} catch (e) {}
