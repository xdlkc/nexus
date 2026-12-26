// Exercise the production TypeScript helpers and the Settings panel with local data.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');
const component = {};
let api, poll;

before(async () => {
  api = await import('../../web/src/api/budgets.ts');
  const views = await import('../../web/src/ticketViews.ts');
  const filename = web.resolve('./src/components/BudgetGovernor.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  compileFunction(outputText, ['exports', 'require'], { filename })(component, name => {
    if (name === '../api/budgets') return api;
    if (name === '../api/usePolling') return { usePolling: () => poll };
    if (name === '../ticketViews') return views;
    return web(name);
  });
});

const policy = {
  global_daily_cap: 100, repo_daily_cap: 10, ticket_credit_cap: 20,
  max_attempts: 4, max_ticket_age_seconds: null, native_max_turns: 8,
  target_weights: { 'pi-native': 2, 'codex:mock/test:high': 5 },
};
const allocation = (used, cap) => ({ used, cap, remaining: cap === null ? null : Math.max(0, cap - used) });
const snapshot = {
  ok: true, unit: 'estimated_credits',
  usage: {
    policy, day_start_ms: Date.parse('2026-01-02T00:00:00Z'),
    global: allocation(80, 100),
    repositories: [{ repo: 'acme/widget', credits: allocation(10, 10) }],
    top_tickets: [{ ticket_id: 'tkt-1', attempts: 4, credits: allocation(17, 20) }],
  },
  breakers: [{ ticket_id: 'tkt-2', reason: 'Ticket age limit <reached>' }],
};

function render(data, error) {
  poll = { data, error };
  return renderToStaticMarkup(createElement(component.BudgetGovernor, {
    autoRefresh: true, tickets: { 'tkt-1': { title: 'Inspect widget' } },
  }));
}

test('threshold warnings start at 80%, distinguish exhaustion and handle a zero cap', () => {
  assert.deepEqual(api.utilization(allocation(79, 100)), { percent: 79, level: 'normal' });
  assert.deepEqual(api.utilization(allocation(4, 5)), { percent: 80, level: 'warning' });
  assert.deepEqual(api.utilization(allocation(999, 1000)), { percent: 99, level: 'warning' });
  for (const row of [allocation(0, 0), allocation(5, 5), allocation(6, 5)]) {
    assert.deepEqual(api.utilization(row), { percent: 100, level: 'exhausted' });
  }
  assert.deepEqual(api.utilization(allocation(99, null)), { percent: null, level: 'unlimited' });
});

test('Settings labels estimated credits and surfaces remaining allocations and circuit breakers', () => {
  const html = render(snapshot);
  assert.match(html, /预估执行积分.*实际费用以服务商账单为准/);
  assert.match(html, /00:00 UTC/);
  assert.match(html, /2026-01-02 UTC.*80 \/ 100 · 剩余 20 · 80% · 接近上限/);
  assert.match(html, /acme\/widget.*10 \/ 10 · 剩余 0 · 100% · 已耗尽/);
  assert.match(html, /累计用量.*tkt-1 · Inspect widget.*已尝试 4 \/ 4 次 · 已达次数上限/);
  assert.match(html, /预算熔断.*tkt-2.*Ticket age limit &lt;reached&gt;/);
  assert.doesNotMatch(html, /<reached>|NaN|Infinity/);
});

test('disabled accounting and read failures are distinct from zero utilization', async t => {
  const off = { ...snapshot, breakers: [], usage: { ...snapshot.usage,
    policy: null, global: allocation(0, null), repositories: [], top_tickets: [],
  } };
  assert.match(render(off), /未启用.*设置预算.*历史积分保留/);
  assert.doesNotMatch(render(off), /已耗尽|role="meter"/);
  const failed = render(null, 'offline');
  assert.match(failed, /role="alert".*offline/);
  assert.doesNotMatch(failed, /未启用|设置预算/);
  const signal = new AbortController().signal;
  const responses = [Response.json(snapshot), Response.json({ ok: true }), Response.json({ ok: false })];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/budgets/usage');
    assert.equal(options.signal, signal);
    return responses.shift();
  });
  assert.deepEqual(await api.getBudgetUsage('budgets', signal), snapshot);
  await assert.rejects(api.getBudgetUsage('budgets', signal));
  await assert.rejects(api.getBudgetUsage('budgets', signal));
});

test('blank limits, zero caps and target weights round-trip without silently dropping invalid edits', () => {
  const form = new FormData();
  form.set('enabled', 'on');
  for (const [key] of api.budgetFields) form.set(key, String(policy[key] ?? ''));
  for (const [key, value] of Object.entries(policy.target_weights)) {
    form.append('target', key);
    form.append('weight', String(value));
  }
  assert.deepEqual(api.readBudgetPolicy(form), policy);
  form.set('global_daily_cap', '0');
  assert.equal(api.readBudgetPolicy(form).global_daily_cap, 0);
  for (const value of ['0', '2.5', '-1', '4294967296', '']) {
    form.set('native_max_turns', value);
    assert.throws(() => api.readBudgetPolicy(form));
  }
  form.set('native_max_turns', '1');
  form.append('target', 'pi-native');
  form.append('weight', '3');
  assert.throws(() => api.readBudgetPolicy(form), /重复/);
  form.delete('enabled');
  assert.equal(api.readBudgetPolicy(form), null);
});

test('unsuccessful or mismatched policy updates never confirm a save or mutate the retry draft', async t => {
  const draft = structuredClone(policy);
  const replies = [
    Response.json({ ok: false, error: 'write failed' }, { status: 500 }),
    Response.json({ ok: false }), new Response('invalid JSON'), Response.json({ ok: true }),
    Response.json({ ok: true, policy: { ...policy, max_attempts: 10 } }),
    Response.json({ ok: true, policy: { ...policy, target_weights: {} } }),
    Response.json({ ok: true, policy }), Response.json({ ok: true, policy: null }),
  ];
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/settings/budgets');
    assert.equal(options.method, 'POST');
    sent.push(JSON.parse(options.body));
    return replies.shift();
  });
  while (replies.length > 2) {
    await assert.rejects(api.saveBudgetPolicy(draft));
    assert.deepEqual(draft, policy);
  }
  await api.saveBudgetPolicy(draft);
  assert.ok(sent.length > 1);
  for (const body of sent) assert.deepEqual(body, { policy });
  await api.saveBudgetPolicy(null);
  assert.deepEqual(sent.at(-1), { policy: null });
});
