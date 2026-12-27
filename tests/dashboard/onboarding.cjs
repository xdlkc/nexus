const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync, existsSync } = require('node:fs');
const { join, dirname } = require('node:path');

const channels = ['全部话题', '待办与审批', '正在执行', '打开频道', '团队派发演练', '只问一下'];
const plans = ['新建任务', '拆成多件', '拆开跟进', '打开托付'];
const retest = ['试写复测稿', '复测草稿'];
const visual = ['看图提改'];
const all = [...channels, ...plans, ...retest, ...visual];
const guides = {
  'docs/007-briefing.md': all,
  'docs/008-retest-drafts.md': retest,
  'docs/009-visual-review.md': visual,
  'docs/010-work-plans.md': plans,
};

test('both READMEs and onboarding guides use the live channel, composer and tool entry points', () => {
  const root = join(__dirname, '../..');
  const files = { ...guides, 'README.md': all, 'README.zh-CN.md': all };
  for (const [name, labels] of Object.entries(files)) {
    const body = readFileSync(join(root, name), 'utf8');
    assert.doesNotMatch(body, /综合大厅|待我决策与验收|试试团队派发|简报下方主输入框|简报顶部|点顶部的|左栏搜索|试试[「『]只问一下|通用频道|Slack-style channel view/, name);
    for (const label of ['交接简报', '快捷工具', ...labels]) {
      assert.ok(body.includes(label), name + ' missing ' + label);
    }
    assert.match(body, /底部「工具」|\*\*工具\*\*/, name);
    if (name.startsWith('README')) {
      for (const guide of Object.keys(guides)) assert.ok(body.includes('(' + guide + ')'), guide);
    }
    for (const [, link] of body.matchAll(/\]\(([^#:)]+\.md)(?:#[^)]+)?\)/g)) {
      assert.ok(existsSync(join(root, dirname(name), link)), name + ' → ' + link);
    }
  }
});
