const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => { api = await import('../../web/src/signup/model.ts'); });

const person = (id, name, device, slot, status = 'confirmed') => ({ id, name, choice: { device, slot }, status });
const sheet = {
  rules: { title: '导出复测', groups: [{ device: '安卓', quota: 2 }, { device: 'iOS', quota: 1 }] },
  preview: { demo: false },
  share: 'private-link',
  prompt: 'internal text',
  people: [
    person(1, '晚场同事', '安卓', '2027-01-05 15:00'),
    person(2, '候补甲', 'iOS', '2027-01-04 10:00', 'waiting'),
    person(3, '早场同事', 'iOS', '2027-01-04 10:00'),
    person(4, '候补乙', '安卓', '2027-01-04 10:00', 'reserved'),
  ],
};

test('schedule preserves quota and sorts local times without a client timezone conversion', () => {
  assert.equal(api.dateLabel('2027-01-04 10:00'), '1 月 4 日 周一');
  assert.equal(api.interval('2027-01-04 12:30'), '12:30 – 13:00');
  const { target, booked, waiting } = api.totals(sheet);
  assert.equal(target, 3);
  assert.deepEqual(booked.map(p => p.id), [3, 1]);
  assert.deepEqual(waiting.map(p => p.id), [2, 4]);
  assert.deepEqual(api.schedule(sheet, 'slot').map(row => row.key), ['2027-01-04 10:00', '2027-01-05 15:00']);
  assert.deepEqual(api.schedule(sheet, 'device').map(row => row.key), ['安卓', 'iOS']);
});

test('hand-off package and both exports contain only confirmed people', () => {
  const text = api.packageText(sheet);
  assert.match(text, /已约 2\/3 人/);
  const bySlot = api.scheduleCsv(sheet, 'slot');
  const byDevice = api.scheduleCsv(sheet, 'device');
  for (const out of [text, bySlot, byDevice]) {
    assert.match(out, /早场同事/);
    assert.match(out, /晚场同事/);
    assert.doesNotMatch(out, /候补|private-link|internal text/);
  }
  assert.ok(bySlot.indexOf('早场同事') < bySlot.indexOf('晚场同事'));
  assert.ok(byDevice.indexOf('早场同事') > byDevice.indexOf('晚场同事'));
});

test('CSV quotes commas, embedded quotes and formula-like names', () => {
  const csv = api.scheduleCsv({ ...sheet, people: [person(1, '=x,"名"', '安卓', '2027-01-04 10:00')] }, 'device');
  assert.ok(csv.startsWith('\ufeff'));
  assert.ok(csv.endsWith('"\'=x,""名"""'));
});
