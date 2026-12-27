const { test } = require('node:test');
const assert = require('node:assert/strict');

const validation = import('../../web/src/api/configValidation.ts');

test('settings accept GitHub repository roots and reject other or incomplete URLs', async () => {
  const { githubRepo } = await validation;
  for (const value of ['Example/Source', ' HTTP://GITHUB.COM/Example/Source.git/ ',
    'https://github.com/Example/Source?tab=readme#usage']) {
    assert.equal(githubRepo(value), 'Example/Source');
  }
  for (const value of ['https://example.invalid/owner/demo', 'https://github.com@other.invalid/acme/demo',
    'https://github.com/acme/demo/issues/47', 'https://github.com/acme/../demo',
    'https://github.com/acme/demo\n?x', 'unknown-alias', 'acme/..']) {
    assert.equal(githubRepo(value), undefined);
  }
});

test('repository channel links handle saved URLs and only resolve aliases with an unambiguous checkout', async () => {
  const { githubRepoLink, isLocalRepoAlias } = await validation;
  const config = { repositories: { 'local-demo': '/first', 'acme/demo': '/first', 'other/demo': '/second' } };
  assert.equal(isLocalRepoAlias('local-demo', config.repositories), true);
  assert.equal(isLocalRepoAlias('toString', config.repositories), false);
  assert.equal(githubRepoLink('local-demo', config), 'https://github.com/acme/demo');
  assert.equal(githubRepoLink('https://github.com/acme/demo.git', config), 'https://github.com/acme/demo');
  assert.equal(githubRepoLink('https://example.invalid/acme/demo', config), undefined);
  assert.equal(githubRepoLink('local-demo', { repositories: { ...config.repositories, 'acme/other': '/first' } }), undefined);
});

test('commit email uses the same single-address syntax as the email input', async () => {
  const { isGitEmail } = await validation;
  for (const email of [' 123+qa@users.noreply.github.com ', 'qa@internal']) assert.equal(isGitEmail(email), true);
  for (const email of ['', 'qa-not-an-email', 'QA <qa@example.com>', 'qa@-example.com', 'qa@example..com',
    'qa@example.com,other@example.com']) assert.equal(isGitEmail(email), false);
});
