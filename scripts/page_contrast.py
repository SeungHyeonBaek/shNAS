"""Text too faint to read, found in the page itself: the colour of each text against what lies behind it."""

SCRIPT = """root => {
 const canvas = document.createElement('canvas').getContext('2d', {willReadFrequently: true});
 const rgba = value => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = value; canvas.fillRect(0, 0, 1, 1); const d = canvas.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
 const over = (top, below) => [0, 1, 2].map(i => top[i] * top[3] + below[i] * (1 - top[3])).concat(1);
 const light = c => { const v = c.slice(0, 3).map(x => (x /= 255) <= .04045 ? x / 12.92 : ((x + .055) / 1.055) ** 2.4); return .2126 * v[0] + .7152 * v[1] + .0722 * v[2]; };
 const faint = new Map();
 for (const node of document.querySelectorAll(root + ' *')) {
  const own = [...node.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
  if (!own || node.closest('[disabled],[aria-disabled=true],svg,option,.sr-only') || !node.checkVisibility({opacityProperty: true, visibilityProperty: true})) continue;
  const behind = []; let picture = false, opacity = 1;
  for (let at = node; at; at = at.parentElement) {
   const style = getComputedStyle(at); opacity *= Number(style.opacity);
   if (style.backgroundImage !== 'none') { picture = true; break; }
   const colour = rgba(style.backgroundColor); if (colour[3]) behind.push(colour); if (colour[3] === 1) break;
  }
  if (picture || opacity < 1) continue;
  const back = behind.reduceRight((below, top) => over(top, below), [255, 255, 255, 1]);
  const front = over(rgba(getComputedStyle(node).color), back), a = light(front), b = light(back);
  const ratio = (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
  if (ratio < 3) faint.set(node.className + '|' + node.tagName, node.textContent.trim().slice(0, 40) + ' ' + ratio.toFixed(2));
 }
 return [...faint].map(([where, what]) => where + ': ' + what);
}"""


def faint_text(page, root='body'):
    """What is below 3:1, the least that large text needs; empty when all of it can be read."""
    return page.evaluate(SCRIPT, root)
