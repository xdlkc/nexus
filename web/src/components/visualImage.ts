import { cleanReview, markers, validSize, type Review, type Size } from '../api/visualReview.ts';

export interface Picture {
  source: 'sample' | 'local';
  canvas: HTMLCanvasElement;
}

// The image scales with width, while the scrollport is capped by viewport
// height. Only image measurements belong in the marker coordinate system.
export function observeBoard(canvas: HTMLCanvasElement, viewport: HTMLElement,
  resize: (size: Size) => void, reveal: () => void) {
  const observer = new ResizeObserver(entries => {
    for (const entry of entries) {
      if (entry.target === canvas) resize(entry.contentRect);
      else if (entry.target === viewport) reveal();
    }
  });
  observer.observe(canvas);
  observer.observe(viewport);
  return () => observer.disconnect();
}

function context(width: number, height: number) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('浏览器无法绘制图片，请复制文字');
  return ctx;
}

export async function localPicture(file: File): Promise<Picture> {
  if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type) || !file.size || file.size > 12 * 1024 * 1024) {
    throw new Error('请选择 12 MB 以内的 PNG、JPEG 或 WebP 截图');
  }
  // Freeze one decoded frame, including its orientation. No URLs or original metadata.
  const bitmap = await createImageBitmap(file).catch(() => { throw new Error('无法读取这张图，请换一张有效截图'); });
  try {
    if (!validSize(bitmap)) throw new Error('长边需在 8192 像素内，整张图不超过 1600 万像素');
    const ctx = context(bitmap.width, bitmap.height);
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, bitmap.width, bitmap.height);
    ctx.drawImage(bitmap, 0, 0);
    return { source: 'local', canvas: ctx.canvas };
  } finally {
    bitmap.close();
  }
}

const font = (size: number, bold = false) => `${bold ? 600 : 400} ${size}px system-ui, sans-serif`;

// A fixed, illustrative interface with known controls. Never infer labels for a user's image.
export function samplePicture(): Picture {
  const ctx = context(780, 440);
  function box(x: number, y: number, w: number, h: number, r: number, color: string) {
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, r);
    ctx.fill();
  }
  function text(s: string, x: number, y: number, size: number, color: string, bold = false) {
    ctx.fillStyle = color;
    ctx.font = font(size, bold);
    ctx.fillText(s, x, y);
  }
  box(0, 0, 780, 440, 0, '#f0f3fb');
  text('导出记录', 36, 66, 36, '#192341', true);
  text('今天 · 2 份', 614, 63, 26, '#617295');
  for (const [i, name] of ['十二月订单.xlsx', '库存清单.csv'].entries()) {
    const y = 102 + i * 162;
    box(28, y, 724, 144, 20, '#fff');
    box(54, y + 36, 70, 72, 16, '#e1f9f2');
    box(71, y + 53, 36, 36, 5, '#07826a');
    for (let k = 1; k <= 2; k++) box(73, y + 53 + 12 * k, 32, 2, 0, '#e1f9f2');
    box(85, y + 53, 2, 35, 0, '#e1f9f2');
    text(name, 148, y + 59, 30, '#1b2846', true);
    text(i ? '已完成 · 1.2 MB' : '导出失败 · 连接超时', 148, y + 106, 26, i ? '#287467' : '#c13445');
    box(572, y + 38, 148, 68, 16, i ? '#eef1fb' : '#4f46e5');
    text(i ? '下载' : '重试', 616, y + 82, 30, i ? '#4338ca' : '#fff', true);
  }
  return { source: 'sample', canvas: ctx.canvas };
}

export function sampleLabel(x: number, y: number) {
  if (y < 102) return x > 550 ? '日期和数量' : '导出记录标题';
  if (x > 550) return y < 256 ? '重试按钮' : '下载按钮';
  if (x < 135) return '文件图标';
  if (y < 256) return y < 175 ? '订单文件名' : '失败原因';
  return y < 337 ? '库存文件名' : '下载状态';
}

// Measure complete graphemes so wrapped captions keep emoji and combining marks.
function wrap(ctx: CanvasRenderingContext2D, text: string, width: number) {
  const lines: string[] = [];
  let line = '';
  let used = 0;
  for (const { segment } of new Intl.Segmenter('zh').segment(text)) {
    const advance = ctx.measureText(segment).width;
    if (used + advance > width && line) {
      lines.push(line);
      line = '';
      used = 0;
    }
    line += segment;
    used += advance;
  }
  lines.push(line);
  return lines;
}

export async function downloadPicture(picture: Picture, input: Review) {
  const { width, height, page, pins } = cleanReview(input);
  const scale = Math.min(1152 / width, 3200 / height);
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  const measure = context(1, 1);
  measure.font = font(32, true);
  const title = wrap(measure, page, 1136);
  const top = 104 + title.length * 44;
  const notes = pins.map(p => {
    measure.font = font(26, true);
    const label = wrap(measure, `${p.target}（${p.x}, ${p.y}）`, 1048);
    measure.font = font(26);
    return { label, lines: wrap(measure, p.comment, 1048) };
  });
  const legend = notes.reduce((n, item) => n + (item.label.length + item.lines.length) * 39 + 38, 0);
  const ctx = context(1248, top + h + legend + 88);
  ctx.fillStyle = '#f1f5f9';
  ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  ctx.fillStyle = '#4f46e5';
  ctx.font = font(23, true);
  ctx.fillText(`NEXUS   /   ${picture.source === 'sample' ? '示例批注' : '看图提改'}     ·     ${pins.length} 处     ·     原图 ${width} × ${height} px`, 48, 52);
  ctx.fillStyle = '#0f172a';
  ctx.font = font(32, true);
  title.forEach((line, i) => ctx.fillText(line, 48, 108 + i * 44));
  const left = (1248 - w) / 2;
  ctx.drawImage(picture.canvas, left, top, w, h);

  function badge(x: number, y: number, number: number) {
    ctx.beginPath();
    ctx.arc(x, y, 23, 0, Math.PI * 2);
    ctx.fillStyle = '#be123c';
    ctx.fill();
    ctx.lineWidth = 4;
    ctx.strokeStyle = '#fff';
    ctx.stroke();
    ctx.fillStyle = '#fff';
    ctx.font = font(25, true);
    ctx.fillText(String(number), x - 7, y + 9);
  }
  const positions = markers(input, pins, { width: w, height: h }, 23);
  for (const { dot, badge: b } of positions) {
    ctx.beginPath();
    ctx.moveTo(left + dot.x, top + dot.y);
    ctx.lineTo(left + b.x, top + b.y);
    ctx.lineWidth = 8;
    ctx.strokeStyle = '#fff';
    ctx.stroke();
    ctx.lineWidth = 4;
    ctx.strokeStyle = '#be123c';
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(left + dot.x, top + dot.y, 7, 0, Math.PI * 2);
    ctx.strokeStyle = '#fff';
    ctx.stroke();
    ctx.fillStyle = '#be123c';
    ctx.fill();
  }
  positions.forEach(({ badge: b }, i) => badge(left + b.x, top + b.y, i + 1));
  let y = top + h + 84;
  notes.forEach(({ label, lines }, i) => {
    badge(72, y - 9, i + 1);
    ctx.fillStyle = '#0f172a';
    ctx.font = font(26, true);
    for (const line of label) { ctx.fillText(line, 118, y); y += 39; }
    ctx.fillStyle = '#334155';
    ctx.font = font(26);
    for (const line of lines) { ctx.fillText(line, 118, y); y += 39; }
    y += 38;
  });
  const blob = await new Promise<Blob | null>(resolve => ctx.canvas.toBlob(resolve, 'image/png'));
  if (!blob) throw new Error('图片生成失败，请复制文字');
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = 'nexus-visual-review.png';
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30_000);
}
