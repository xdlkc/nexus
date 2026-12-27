const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api, images;
before(async () => {
  api = await import('../../web/src/api/visualReview.ts');
  images = await import('../../web/src/components/visualImage.ts');
});

const row = { key: 'tkt-7', revision: 'a'.repeat(64), can_follow_up: true, can_annotate: true };
const review = { page: '导出记录', width: 390, height: 844, pins: [
  { x: 0, y: 0, target: '标题', comment: '放大' },
  { x: 389, y: 843, target: '重试', comment: '右对齐' },
] };
const preview = '看图提改 · 导出记录\n原图 390 × 844 px，坐标从左上角起算。未附截图，请按编号修改并逐项说明验证结果。\n#1  标题（0, 0）  放大\n#2  重试（389, 843）  右对齐';

test('screen edges, touch scaling, scroll and zoom all map to source pixels', () => {
  const rect = { left: 20, top: 30, width: 195, height: 422 };
  assert.deepEqual(api.pixel(review, rect, 20, 30), { x: 0, y: 0 });
  assert.deepEqual(api.pixel(review, rect, 215, 452), { x: 389, y: 843 });
  assert.deepEqual(api.pixel(review, rect, 70, 240), { x: 100, y: 420 });
  assert.deepEqual(api.pixel(review, { ...review, left: -30, top: -180 }, 70, 240), { x: 100, y: 420 });
  for (const [x, y] of [[19, 100], [300, 452], [20, 453], [NaN, 40]]) assert.equal(api.pixel(review, rect, x, y), null);
  assert.equal(api.pixel(review, { ...rect, width: 0 }, 20, 30), null);
});

test('a height-only board resize reveals the cursor without rescaling image coordinates', t => {
  const original = globalThis.ResizeObserver;
  t.after(() => {
    if (original) globalThis.ResizeObserver = original;
    else delete globalThis.ResizeObserver;
  });
  const canvas = {}, viewport = {}, observed = new Set();
  let notify, size, reveals = 0;
  globalThis.ResizeObserver = class {
    constructor(callback) { notify = callback; }
    observe(node) { observed.add(node); }
    disconnect() { observed.clear(); }
  };
  const disconnect = images.observeBoard(canvas, viewport, next => { size = next; }, () => reveals++);
  assert.ok(observed.has(canvas) && observed.has(viewport));
  const image = { target: canvas, contentRect: { width: 585, height: 1266 } };
  const frame = { target: viewport, contentRect: { width: 617, height: 426 } };
  notify([frame, image]);
  assert.equal(size, image.contentRect);
  const before = reveals;
  notify([{ target: viewport, contentRect: { width: 617, height: 242 } }]);
  assert.equal(reveals, before + 1);
  assert.equal(size, image.contentRect);
  disconnect();
  assert.equal(observed.size, 0);
});

test('markers move labels away from the chosen pixel without changing the review', () => {
  const adjacent = [{ x: 189, y: 200 }, { x: 190, y: 200 }];
  const pins = [...review.pins, ...adjacent];
  for (const width of [292, 584, 1152]) {
    const box = { width, height: 844 * width / 390 };
    const placed = api.markers(review, pins, box, 14);
    for (const [i, { dot, badge }] of placed.entries()) {
      assert.ok(badge.x >= 14 && badge.x <= width - 14 && badge.y >= 14 && badge.y <= box.height - 14);
      assert.ok(Math.hypot(dot.x - badge.x, dot.y - badge.y) > 14);
      assert.equal(Math.floor(dot.x * review.width / width), pins[i].x);
    }
    assert.notDeepEqual(placed[2].badge, placed[3].badge);
  }
  assert.equal(api.reviewMessage(review), preview);
});

test('eight nearby pins stay individually readable in phone and exported image corners', () => {
  const size = { width: 780, height: 440 };
  for (const [width, height, radius] of [[292, 165, 14], [1152, 650, 23]]) {
    for (const [x, y] of [[0, 0], [772, 0], [0, 432], [772, 432]]) {
      const pins = Array.from({ length: 8 }, (_, i) => ({ x: x + i, y: y + i }));
      const positions = api.markers(size, pins, { width, height }, radius);
      for (const [i, { badge }] of positions.entries()) {
        for (const { badge: other } of positions.slice(i + 1)) {
          assert.ok(Math.hypot(other.x - badge.x, other.y - badge.y) > 2 * radius);
        }
      }
    }
  }
});

test('local preview uses the same numbering as Rust and renumbers after deletion', t => {
  t.mock.method(globalThis, 'fetch', () => assert.fail('local preview must stay local'));
  assert.equal(images.sampleLabel(640, 176), '重试按钮');
  assert.equal(images.sampleLabel(253, 201), '失败原因');
  assert.equal(api.reviewMessage({ ...review, page: ' 导出记录 ' }), preview);
  const changed = { ...review, pins: [{ ...review.pins[1], comment: ' 右对齐\n\t并加粗 ' }] };
  assert.match(api.reviewMessage(changed), /#1  重试（389, 843）  右对齐 并加粗$/);
  assert.doesNotMatch(api.reviewMessage(changed), /标题|#2/);
  assert.equal(api.reviewMessage(review), preview);
});

test('missing or excessive fields, malformed positions and oversize images cannot be submitted', async t => {
  t.mock.method(globalThis, 'fetch', () => assert.fail('invalid input'));
  const pin = patch => ({ pins: [{ ...review.pins[0], ...patch }] });
  for (const patch of [{ width: 0 }, { height: 8193 }, { width: 4000, height: 4001 },
    { page: '  ' }, { page: '🎉'.repeat(81) }, { pins: [] }, { pins: Array(9).fill(review.pins[0]) },
    pin({ y: -1 }), pin({ x: 390 }), pin({ y: 844 }), pin({ x: .5 }), pin({ target: ' ' }),
    pin({ target: 'a'.repeat(51) }), pin({ comment: 'x\0y' }), pin({ comment: '🎉'.repeat(241) })]) {
    const bad = { ...review, ...patch };
    assert.throws(() => api.reviewMessage(bad));
    await assert.rejects(api.submitReview(row, row, 'local', bad, preview));
  }
  assert.equal(api.reviewIssue({ ...review, ...pin({ comment: '🎉'.repeat(240) }) }), '');
});

test('local picker rejects unsupported formats and closes oversize decoded frames', async t => {
  t.mock.method(globalThis, 'fetch', () => assert.fail('no image requests'));
  for (const file of [{ type: 'image/svg+xml', size: 1 }, { type: 'image/jpeg', size: 0 },
    { type: 'image/webp', size: 12 * 1024 * 1024 + 1 }]) {
    await assert.rejects(images.localPicture(file), /12 MB/);
  }
  const original = globalThis.createImageBitmap;
  t.after(() => {
    if (original) globalThis.createImageBitmap = original;
    else delete globalThis.createImageBitmap;
  });
  let closed = false;
  globalThis.createImageBitmap = async () => ({ width: 5000, height: 5000, close: () => { closed = true; } });
  const file = { type: 'image/png', size: 1 };
  await assert.rejects(images.localPicture(file), /1600 万/);
  assert.equal(closed, true);
  globalThis.createImageBitmap = async () => { throw Error('decode error'); };
  await assert.rejects(images.localPicture(file), /无法读取/);
});

test('sample, stale, retargeted and changed reviews never post even with a real ticket', async t => {
  t.mock.method(globalThis, 'fetch', () => assert.fail('no dispatch'));
  await assert.rejects(api.submitReview(row, row, 'sample', review, preview));
  for (const next of [undefined, { ...row, key: 'other' }, { ...row, revision: 'b'.repeat(64) },
    { ...row, can_follow_up: false }, { ...row, can_annotate: false }]) {
    await assert.rejects(api.submitReview(row, next, 'local', review, preview));
  }
  await assert.rejects(api.submitReview(row, row, 'local', review, preview + 'changed'), /重新预览/);
});

test('a single POST allows only the preview and precise public fields, no image or filename', async t => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    calls.push([path, init.method, JSON.parse(init.body)]);
    return Response.json({ ok: true, ticket_id: row.key, revision: row.revision });
  });
  const withPrivateData = { ...review, image: 'data:image/png', filename: 'private.png', canvas: {},
    pins: review.pins.map(p => ({ ...p, notes: 'discarded draft', metadata: {} })) };
  await api.submitReview(row, row, 'local', withPrivateData, preview);
  assert.deepEqual(calls, [['/api/tickets/tkt-7/visual-review', 'POST', { revision: row.revision, review, preview }]]);
});

test('a conflict, missing acknowledgement or receipt for another version cannot claim success', async t => {
  const replies = [
    Response.json({ error: '交付变化' }, { status: 409 }),
    Response.json({ ok: false }),
    Response.json({ ok: true, ticket_id: 'tkt-8', revision: row.revision }),
    Response.json({ ok: true, ticket_id: row.key, revision: 'b'.repeat(64) }),
  ];
  t.mock.method(globalThis, 'fetch', async () => replies.shift());
  await assert.rejects(api.submitReview(row, row, 'local', review, preview), /交付变化/);
  while (replies.length) await assert.rejects(api.submitReview(row, row, 'local', review, preview), /确认/);
  assert.equal(api.reviewMessage(review), preview);
});
