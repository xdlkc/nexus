// Run with Node 24. Import the same TypeScript helpers the Decisions tab uses.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const signals = import('../../web/src/api/signals.ts');

async function draft() {
  const { newDraft } = await signals;
  return {
    ...newDraft('org/widget'),
    goal: '  Prevent duplicate exports  ',
    acceptance_criteria: 'Two retries produce one file\r\n   \n A new ID creates a new file ',
    non_goals: 'Change file formats',
  };
}

const approved = (id) => Response.json({ ok: true, decision_id: id, ticket_id: 'tkt-7' });

test('assumptions must be confirmed again whenever the reviewer edits them', async t => {
  const { editDraft, approvalError, resolveSignal } = await signals;
  const post = t.mock.method(globalThis, 'fetch', async () => approved('dec-1'));
  const original = await draft();
  assert.equal(approvalError(original), null);
  const pending = editDraft(original, { assumptions: 'Clients send IDs' });
  assert.match(approvalError(pending), /确认/);
  await assert.rejects(resolveSignal('dec-1', 'approve', pending), /确认/);
  assert.equal(post.mock.callCount(), 0);
  const reviewed = editDraft(pending, { assumptions_confirmed: true });
  assert.equal(approvalError(reviewed), null);
  assert.match(approvalError(editDraft(reviewed, { assumptions: 'IDs are unique' })), /确认/);
  assert.equal(approvalError(editDraft(reviewed, { assumptions: ' \n ' })), null);
});

test('empty criteria, goal, or repository block approval but never prevent dismissal', async t => {
  const { resolveSignal, newDraft } = await signals;
  const post = t.mock.method(globalThis, 'fetch', async () =>
    Response.json({ ok: true, decision_id: 'dec-1', ticket_id: null }));
  for (const changes of [
    { acceptance_criteria: '' }, { acceptance_criteria: ' \n \t\r\n' },
    { acceptance_criteria: '待定' }, { acceptance_criteria: '???' }, { goal: 'TBD' }, { goal: ' ' }, { repo: '' },
  ]) {
    await assert.rejects(resolveSignal('dec-1', 'approve', { ...await draft(), ...changes }));
  }
  assert.equal(post.mock.callCount(), 0);
  await resolveSignal('dec-1', 'dismiss', newDraft(''));
  assert.deepEqual(JSON.parse(post.mock.calls[0].arguments[1].body), { action: 'dismiss' });
});

test('duplicate submission sends only one request per decision and uses the reviewed brief', async t => {
  const { resolveSignal } = await signals;
  const { promise, resolve } = Promise.withResolvers();
  const post = t.mock.method(globalThis, 'fetch', async () => promise);
  const review = { ...await draft(), assumptions: ' IDs persist \n', assumptions_confirmed: true };
  const first = resolveSignal('dec-1', 'approve', review);
  const duplicate = resolveSignal('dec-1', 'approve', review);
  assert.equal(post.mock.callCount(), 1);
  const [url, options] = post.mock.calls[0].arguments;
  assert.equal(url, '/api/signals/dec-1/resolve');
  assert.equal(options.method, 'POST');
  assert.deepEqual(JSON.parse(options.body), {
    action: 'approve', repo: 'org/widget', assumptions_confirmed: true,
    spec: {
      goal: 'Prevent duplicate exports',
      assumptions: ['IDs persist'],
      acceptance_criteria: ['Two retries produce one file', 'A new ID creates a new file'],
      non_goals: ['Change file formats'],
    },
  });
  resolve(approved('dec-1'));
  assert.equal((await first).ticket_id, 'tkt-7');
  assert.equal(await duplicate, await first);
});

test('failed and unacknowledged approvals preserve the full draft and allow a retry', async t => {
  const { resolveSignal } = await signals;
  const review = { ...await draft(), assumptions: '  Idempotent storage', assumptions_confirmed: true };
  const before = structuredClone(review);
  const replies = [
    Response.json({ ok: false, error: 'save failed' }, { status: 500 }),
    Response.json({ ok: true, decision_id: 'dec-1' }),
    approved('dec-2'),
    new Response('invalid json'),
    approved('dec-1'),
  ];
  const post = t.mock.method(globalThis, 'fetch', async () => replies.shift());
  for (let i = 0; i < 4; i++) {
    await assert.rejects(resolveSignal('dec-1', 'approve', review));
    assert.deepEqual(review, before);
  }
  const result = await resolveSignal('dec-1', 'approve', review);
  assert.equal(result.ticket_id, 'tkt-7');
  assert.equal(post.mock.callCount(), 5);
  assert.equal(post.mock.calls[0].arguments[1].body, post.mock.calls[4].arguments[1].body);
});
