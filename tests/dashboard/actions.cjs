// Run from the repository root with node --test tests/dashboard/*.cjs.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');
const script = readFileSync('src/dashboard.html', 'utf8').match(/<script>([\s\S]*)<\/script>/)[1];

function dashboard(fetch) {
  const notices = [];
  const editor = { value: 'notes' };
  const context = vm.createContext({
    fetch, notices,
    document: {
      addEventListener() {},
      getElementById() { return editor; },
    },
  });
  vm.runInContext(script, context);
  vm.runInContext('memoryDirty = true; showToast = msg => notices.push(msg); fetchOverview = () => {};', context);
  return { context, editor, notices, dirty: () => vm.runInContext('memoryDirty', context) };
}

test('write errors never show success or discard an unsaved draft', async () => {
  for (const reply of [
    { ok: false, status: 500, json: async () => ({ error: 'write failed' }) },
    { ok: true, status: 200, json: async () => ({ ok: false }) },
    { ok: true, status: 200, json: async () => { throw Error('invalid JSON'); } },
  ]) {
    const { context, notices, dirty } = dashboard(async () => reply);
    await context.saveMemory();
    await context.stopTicket('sample');
    await context.setAcceptMode('off');
    assert.equal(dirty(), true);
    assert.equal(notices.length, 3);
    for (const notice of notices) assert.match(notice, /失败/);
  }
});

test('typing during a save leaves the latest draft dirty', async () => {
  let finish;
  const { context, editor, dirty } = dashboard(() => new Promise(resolve => { finish = resolve; }));
  const request = context.saveMemory();
  editor.value = 'new draft';
  finish({ ok: true, json: async () => ({ ok: true }) });
  await request;
  assert.equal(dirty(), true);
  assert.equal(editor.value, 'new draft');
});
