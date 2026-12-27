import type { BriefRow } from './briefing';
import { postAction } from './client.ts';

export interface Size { width: number; height: number }
export interface Pin { x: number; y: number; target: string; comment: string }
export interface Review extends Size { page: string; pins: Pin[] }
export const maxPins = 8;

export function validSize({ width, height }: Size) {
  return [width, height].every(n => Number.isInteger(n) && n > 0 && n <= 8192) && width * height <= 16_000_000;
}

// The element's bounding box already accounts for scrolling and zoom. Use
// image pixels, not viewport pixels or percentages rounded on every resize.
export function pixel(image: Size, rect: Size & { left: number; top: number }, clientX: number, clientY: number) {
  if (!rect.width || !rect.height || !validSize(image)) return null;
  const x = clientX - rect.left;
  const y = clientY - rect.top;
  if (!(x >= 0 && y >= 0 && x <= rect.width && y <= rect.height)) return null;
  return {
    x: Math.min(image.width - 1, Math.floor(x * image.width / rect.width)),
    y: Math.min(image.height - 1, Math.floor(y * image.height / rect.height)),
  };
}

// Keep the numbered badges off the actual controls. Recompute only the
// presentation offsets for the screen or export, never the saved coordinates.
export function markers(image: Size, pins: Pin[], box: Size, radius: number) {
  const dots = pins.map(p => ({
    x: (p.x + .5) * box.width / image.width,
    y: (p.y + .5) * box.height / image.height,
  }));
  const placed: { x: number; y: number }[] = [];
  return dots.map(dot => {
    const fit = (pos: number, size: number) => Math.min(Math.max(radius, pos), Math.max(radius, size - radius));
    // Near a corner several directions can collapse onto the same point.
    // Try wider rings before settling for an overlap on a very small image.
    const directions = [[2, -2], [-2, -2], [2, 2], [-2, 2], [3, 0], [-3, 0], [0, -3], [0, 3]];
    function candidates(ring: number) {
      return directions.map(([dx, dy]) => ({
        x: fit(dot.x + dx * radius * ring, box.width),
        y: fit(dot.y + dy * radius * ring, box.height),
      }));
    }
    const free = (b: typeof dot) =>
      dots.every(p => Math.hypot(p.x - b.x, p.y - b.y) > radius * 1.75)
      && placed.every(p => Math.hypot(p.x - b.x, p.y - b.y) > radius * 2.1);
    const near = candidates(1);
    let badge = near.find(free);
    for (let ring = 2; !badge && ring <= maxPins; ring++) badge = candidates(ring).find(free);
    badge ??= near[0];
    placed.push(badge);
    return { dot, badge };
  });
}

function line(text: string) {
  return text.replace(/\s+/gu, ' ').trim();
}

// Rebuild from an allowlist. The canvas, file, name and local edits never
// belong in the request or the durable human follow-up.
export function cleanReview(review: Review): Review {
  return {
    page: line(review.page), width: review.width, height: review.height,
    pins: review.pins.map(p => ({ x: p.x, y: p.y, target: line(p.target), comment: line(p.comment) })),
  };
}

function valid(text: string, limit: number) {
  return !!text && [...text].length <= limit && !/\p{Cc}/u.test(text);
}

export function reviewIssue(input: Review): string {
  const review = cleanReview(input);
  if (!validSize(review)) return '截图尺寸无效';
  if (!valid(review.page, 80)) return '请填写页面名称，限 80 字';
  if (!review.pins.length) return '点一下图中想改的位置';
  if (review.pins.length > maxPins) return '每张图最多标记 8 处';
  for (const [i, p] of review.pins.entries()) {
    if (!Number.isInteger(p.x) || !Number.isInteger(p.y) || p.x < 0 || p.y < 0 ||
        p.x >= review.width || p.y >= review.height) return `请重新定位第 ${i + 1} 处`;
    if (!valid(p.target, 50) || !valid(p.comment, 240)) return `请补全第 ${i + 1} 处，位置名称限 50 字，改法限 240 字`;
  }
  return '';
}

export function reviewMessage(input: Review) {
  const issue = reviewIssue(input);
  if (issue) throw new Error(issue);
  const { page, width, height, pins } = cleanReview(input);
  return [
    `看图提改 · ${page}`,
    `原图 ${width} × ${height} px，坐标从左上角起算。未附截图，请按编号修改并逐项说明验证结果。`,
    ...pins.map((p, i) => `#${i + 1}  ${p.target}（${p.x}, ${p.y}）  ${p.comment}`),
  ].join('\n');
}

export function currentDelivery(target: BriefRow, current?: BriefRow) {
  return !!(target.can_annotate && target.can_follow_up && current?.can_annotate && current.can_follow_up
    && target.key === current.key && target.revision === current.revision);
}

export async function submitReview(target: BriefRow, current: BriefRow | undefined,
  source: 'sample' | 'local', input: Review, preview: string) {
  if (source !== 'local' || !currentDelivery(target, current)) throw new Error('请选择当前可续办的交付和自己的截图');
  const review = cleanReview(input);
  if (reviewMessage(review) !== preview) throw new Error('批注有变化，请重新预览');
  const result = await postAction(`/api/tickets/${encodeURIComponent(target.key)}/visual-review`, {
    revision: target.revision, review, preview,
  });
  if (result.ticket_id !== target.key || result.revision !== target.revision) {
    throw new Error('未收到这份交付的确认，请刷新后核对话题');
  }
}
