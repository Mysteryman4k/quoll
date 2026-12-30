// Draws the biggest of these files (in Base64) as a small PNG picture. This happens
// in the page's own process, so a harmful file never reaches the toolbar.
(async files => {
  let best = null, drawing = null;
  for (const file of files) {
    try {
      const bytes = Uint8Array.from(atob(file), c => c.charCodeAt(0));
      if (/^\uFEFF?\s*</.test(new TextDecoder().decode(bytes.slice(0, 50)))) {
        drawing ??= new Blob([bytes], { type: 'image/svg+xml' });
        continue;
      }
      const picture = await createImageBitmap(new Blob([bytes]));
      if (!best || picture.width > best.width) best = picture;
    } catch {}   // not a picture
  }
  // An SVG drawing is sharp at any size, but some pages do not let it be shown. As an
  // image it cannot run scripts or load anything.
  if (drawing && (!best || best.width < 48)) {
    const image = new Image();
    image.src = URL.createObjectURL(drawing);
    try {
      await image.decode();
      const grow = 96 / Math.max(image.width, image.height);
      best = await createImageBitmap(image, { resizeWidth: Math.round(image.width * grow), resizeHeight: Math.round(image.height * grow) });
    } catch {}
    URL.revokeObjectURL(image.src);
  }
  if (!best || best.width <= 16) return '';
  const longest = Math.max(best.width, best.height), side = Math.min(96, longest), scale = side / longest;
  const canvas = new OffscreenCanvas(side, side), pen = canvas.getContext('2d');
  pen.imageSmoothingQuality = 'high';
  const [width, height] = [best.width * scale, best.height * scale];
  pen.drawImage(best, (side - width) / 2, (side - height) / 2, width, height);
  const png = new Uint8Array(await (await canvas.convertToBlob({ type: 'image/png' })).arrayBuffer());
  let text = '';
  for (const byte of png) text += String.fromCharCode(byte);
  return btoa(text);
})
