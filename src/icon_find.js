// Lists the addresses of the page's best icons, best first. The engine itself only
// gives the small one, 16 pixels wide.
(() => {
  const inBase64 = url => {
    const [, text] = /^data:image\/svg[^,]*,(.*)$/s.exec(/;base64,/.test(url) ? '' : url) ?? [];
    if (!text) return url;
    try { return 'data:image/svg+xml;base64,' + btoa(unescape(encodeURIComponent(decodeURIComponent(text)))); } catch { return url; }
  };
  const found = [{ url: new URL('/favicon.ico', location.href).href, cost: 2000 }];
  // Sites that show news in their icon, such as unread mail, draw it themselves.
  const drawn = [...document.querySelectorAll('link[rel~=icon]')].at(-1)?.href;
  if (/^data:image\/(png|x-icon|vnd.microsoft.icon);base64,/.test(drawn) && drawn.length < 90000) return JSON.stringify([drawn]);
  for (const link of document.querySelectorAll('link[rel]')) {
    const rel = link.rel.toLowerCase(), touch = rel.startsWith('apple-touch-icon');
    if (!touch && !rel.split(/\s+/).includes('icon')) continue;
    if (link.media && !matchMedia(link.media).matches) continue;
    if (/svg/.test(link.type) || /^data:image\/svg|\.svg([?#]|$)/i.test(link.href)) {
      found.push({ url: inBase64(link.href), cost: 505 });
      continue;
    }
    const size = parseInt(link.sizes.value) || 0;
    const cost = size >= 48 ? Math.abs(size - 96) + (touch ? 40 : 0) : size ? 1000 - size : touch ? 500 : 510;
    found.push({ url: link.href, cost });
  }
  const allowed = found.filter(({ url }) => url.startsWith('https:') || url.startsWith('data:image/') || url.startsWith(location.origin + '/'));
  allowed.sort((a, b) => a.cost - b.cost);
  // A size that is given can be trusted. Otherwise the biggest of three is used.
  return JSON.stringify(allowed.slice(0, allowed[0]?.cost < 500 ? 1 : 3).map(icon => icon.url));
})()
