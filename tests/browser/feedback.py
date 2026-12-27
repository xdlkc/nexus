"""After cargo build and the web build, run python3 tests/browser/feedback.py -v.

Real HTTP and SQLite, no intercepted requests. Set NEXUS_SCREENSHOTS to save
the current viewport at each checkpoint. The seeded ticket has no outbound
channel and the test server has no external CLI tools or credentials.
"""
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import re
import sqlite3
import unittest

from playwright.sync_api import expect
from workbench import ALPHA, NOW, BrowserCase, button, setUpModule, tearDownModule
from performance import completed


class Feedback:
    def prepare(self, directory):
        if self._testMethodName not in ("test_linked_ticket", "test_source_reply"):
            return
        target = completed(41)
        key = target["id"]
        thread = "feishu:topic:chat:1"
        trigger = dict(id=key, source_id="feishu", source_kind="feishu", external_id="1",
                       thread_key=thread, actor_id="小周", actor_is_bot=False, addressed_agent=True,
                       text="导出超时后点了重试，下载列表里出现两份同名的文件。", at=NOW)
        target.update(origin_thread_key=thread, subscriptions=[thread], title="修复导出重试后的重复下载",
                      follows=[dict(own=True, thread_key=f"github:pr:{ALPHA}#41",
                                    closed=dict(outcome="merged", at=NOW))])
        target["ended"]["outcome"] = "merged"
        other = completed(42)
        state = dict(policy_version="v1", worktree_root=str(directory / "worktrees"), next_seq=100,
                     triggers={key: trigger}, external_index={}, threads={},
                     tickets={key: target, other["id"]: other}, decisions={}, outbox={}, effects=[])
        if self._testMethodName == "test_source_reply":
            # Model the next sync with one newer reply, plus a private message elsewhere.
            at = (datetime.now(timezone.utc) + timedelta(minutes=1)).isoformat()
            state["triggers"]["next"] = dict(trigger, id="next", external_id="2", at=at, text="已试过，只收到一份")
            state["triggers"]["other"] = dict(trigger, id="other", external_id="3", at=at,
                                              thread_key="feishu:topic:other:1", text="另一群的消息")
        conn = sqlite3.connect(directory / "nexus.db")
        with conn:
            conn.execute("CREATE TABLE engine_state(id INTEGER PRIMARY KEY, state_json TEXT, updated_at TEXT)")
            conn.execute("INSERT INTO engine_state VALUES (1, ?, ?)", (json.dumps(state), NOW))
        conn.close()

    def setUp(self):
        super().setUp()
        self.page.on("console", lambda msg: self.errors.append(msg.text) if msg.type == "error" else None)
        self.dialog = self.page.get_by_role("dialog", name="反馈回访")
        self.start()

    def click(self, label):
        b = button(self.dialog, label)
        b.tap() if self.mobile else b.click()

    def api(self, path="feedback"):
        response = self.page.request.get(self.url + "/api/" + path)
        self.assertTrue(response.ok)
        return response.json()

    def shot(self, name, check_text=True):
        p = self.page
        if not self.mobile:
            p.mouse.move(0, 0)
        p.evaluate("document.fonts.ready")
        failures = p.evaluate("""check => {
          const dialog = document.querySelector('dialog[open]');
          const problems = [];
          const nodes = [document.documentElement, ...document.querySelectorAll(
              '.feedback, .fb-body, .fb-layout, .fb-layout aside, .fb-form, .fb-actions, .fb-progress')];
          for (const e of nodes) {
            if (e.clientWidth && e.scrollWidth > e.clientWidth + 1) problems.push(e.className + ' overflow');
          }
          if (dialog) for (const e of dialog.querySelectorAll('button, input, textarea, select, summary')) {
            const r = e.getBoundingClientRect(), area = dialog.getBoundingClientRect();
            if (!r.width || !r.height) continue;
            if (r.left < area.left - 1 || r.right > area.right + 1) problems.push(e.outerHTML);
            if (check && e.tagName === 'TEXTAREA' && e.scrollHeight > e.clientHeight + 1)
              problems.push('clipped text ' + e.outerHTML);
            const x = r.x + r.width/2, y = r.y + r.height/2;
            const container = e.closest('.fb-body, aside') || dialog;
            const clip = container.getBoundingClientRect();
            if (y < clip.top || y >= clip.bottom) continue;
            if (!e.contains(document.elementFromPoint(x, y))) problems.push('covered ' + e.outerHTML);
          }
          return problems;
        }""", check_text)
        self.assertEqual(failures, [], name)
        if out := os.environ.get("NEXUS_SCREENSHOTS"):
            Path(out).mkdir(parents=True, exist_ok=True)
            screen = "mobile" if self.mobile else "desktop"
            p.screenshot(path=Path(out) / f"r06-{screen}-{name}.png")

    def open_tool(self):
        if self.mobile:
            button(self.page, "工具").tap()
            button(self.page.get_by_role("dialog", name="快捷工具"), "反馈回访").tap()
        else:
            self.page.locator(".briefing [data-tool=feedback]").click()

    def record(self):
        self.open_tool()
        expect(self.dialog.get_by_label("可用版本")).to_have_value("v2.8.1")
        self.click("记一条")
        self.dialog.get_by_label("回访对象").fill("产品试用群 · 林同学")
        self.dialog.get_by_label("反馈原话").fill("手机在弱网下重试，会下载两份报表。")
        self.click("记录反馈")
        expect(self.dialog.get_by_label("可用版本")).to_have_value("")

    def verify(self):
        self.dialog.get_by_label("可用版本").fill("v3.4.2")
        self.dialog.get_by_label("复测记录").fill("预发环境实际下载一份，内部编号 QA-176。")
        expect(button(self.dialog, "确认可用，生成回访稿")).to_be_disabled()
        self.dialog.get_by_label("请对方怎么试").fill("请在手机上断网后重试一次导出，看看下载列表里有几份文件。")
        self.click("确认可用，生成回访稿")
        copy = self.dialog.get_by_label("回访稿", exact=True).input_value()
        self.assertIn("v3.4.2", copy)
        self.assertNotIn("QA-176", copy)
        self.assertNotIn("试用群", copy)
        return copy

    def test_rehearsal(self):
        before = self.api("state")
        if self.mobile:
            button(self.page, "收起演练").tap()
        self.shot("entry")
        self.open_tool()
        expect(self.dialog.get_by_label("可用版本")).to_have_value("v2.8.1")
        self.shot("main")
        self.click("确认可用，生成回访稿")
        expect(button(self.dialog, "复制回访稿")).to_be_visible()
        self.shot("detail")
        self.click("模拟已联系")
        self.click("仍有问题")
        self.click("填入示例回复")
        self.shot("reply")
        self.click("记录回复")
        self.click("准备交回原工单")
        self.click("带入这句回复")
        self.assertIn("切回前台", self.dialog.get_by_label("续办内容").input_value())
        self.click("模拟确认续办")
        expect(self.dialog.get_by_text("已模拟续办")).to_be_visible()
        if self.mobile:
            self.dialog.get_by_role("button", name=re.compile("切换反馈")).tap()
        self.dialog.get_by_role("button", name=re.compile("钉钉")).click()
        self.click("已解决")
        self.click("填入示例回复")
        self.click("记录回复")
        expect(self.dialog.get_by_text("对方确认已解决")).to_be_visible()
        self.shot("resolved")
        self.click("重新演练")
        expect(self.dialog.get_by_label("可用版本")).to_have_value("v2.8.1")
        self.assertEqual(self.api()["items"], [])
        self.assertEqual(before, self.api("state"))

    def test_local_feedback(self):
        self.record()
        p = self.page
        p.context.grant_permissions(["clipboard-read", "clipboard-write"], origin=self.url)
        text = self.verify() + "\n谢谢！"
        self.dialog.get_by_label("回访稿", exact=True).fill(text)
        self.click("保存改稿")
        expect(self.dialog.get_by_text("已保存回访稿。")).to_be_visible()
        self.click("复制回访稿")
        expect(self.dialog.get_by_text("已复制，请到原话题联系对方。")).to_be_visible()
        self.assertEqual(p.evaluate("navigator.clipboard.readText()"), text)
        self.assertEqual(self.api()["items"][0]["stage"], "verified")
        self.click("关闭反馈回访")
        p.reload()
        button(p, "1 条反馈待跟进").click()
        expect(self.dialog.get_by_label("回访稿", exact=True)).to_have_value(text)
        self.click("我已联系对方")
        self.click("已解决")
        self.dialog.get_by_label("对方的回复").fill("刚试过，只有一个文件。")
        self.click("记录回复")
        self.click("问题又出现了")
        self.dialog.get_by_label("对方的回复").fill("换到安卓后又出现了两份。")
        self.click("记录回复")
        self.click("核对新版本")
        expect(self.dialog.get_by_label("可用版本")).to_have_value("")
        self.dialog.get_by_label("可用版本").fill("v3.4.3")
        self.dialog.get_by_label("复测记录").fill("安卓弱网和切后台都只下载一份。")
        self.click("确认可用，生成回访稿")
        self.dialog.get_by_text("查看回访记录（2 轮）").click()
        expect(self.dialog.get_by_text("刚试过", exact=False)).to_be_visible()
        self.shot("history")
        self.assertEqual(self.api("state")["tickets"], {})
        self.assertEqual(self.api("state")["outbox"], {})

    def test_edit_and_long_text(self):
        self.record()
        self.click("修改反馈")
        origin = "feedback-" + "A" * 70
        quote = "重试后多出同名文件。" + "a" * 1300
        self.dialog.get_by_label("回访对象").fill(origin)
        self.dialog.get_by_label("反馈原话").fill(quote)
        self.click("保存修改")
        expect(self.dialog.locator("blockquote")).to_have_text(quote)
        current = self.api()["items"][0]
        self.assertEqual(current["origin"], origin)
        self.assertEqual(current["revision"], 2)
        self.assertTrue(self.dialog.evaluate("""d => [d, ...d.querySelectorAll('.fb-body, .fb-list, blockquote, .fb-origin')]
            .every(e => !e.clientWidth || e.scrollWidth <= e.clientWidth + 1)"""))
        self.verify()
        self.click("重新核对")
        self.dialog.get_by_label("可用版本").fill("v3.4.3")
        self.click("确认可用，生成回访稿")
        self.assertIn("v3.4.3", self.dialog.get_by_label("回访稿", exact=True).input_value())
        self.assertEqual(len(self.api("feedback/" + current["id"])["detail"]["item"]["rounds"]), 1)

    def test_stale_draft(self):
        self.record()
        self.verify()
        box = self.dialog.get_by_label("回访稿", exact=True)
        box.fill("保留这句未保存的修改")
        p = self.page
        p.once("dialog", lambda dialog: dialog.dismiss())
        p.keyboard.press("Escape")
        expect(box).to_have_value("保留这句未保存的修改")
        item = self.api()["items"][0]
        result = p.request.post(self.url + "/api/feedback/" + item["id"],
                                data={"revision": item["revision"], "action": {"kind": "save", "body": "另一端已修改"}})
        self.assertTrue(result.ok)
        expect(button(self.dialog, "重新载入")).to_be_visible(timeout=10000)
        expect(box).to_have_value("保留这句未保存的修改")
        expect(button(self.dialog, "我已联系对方")).to_be_disabled()
        expect(button(self.dialog, "保存改稿")).to_be_disabled()
        p.once("dialog", lambda dialog: dialog.accept())
        self.click("重新载入")
        expect(box).to_have_value("另一端已修改")

    def test_source_reply(self):
        card = self.page.get_by_role("article", name="修复导出重试后的重复下载")
        button(card, "反馈回访").click()
        self.click("记录反馈")
        self.verify()
        self.click("我已联系对方")
        self.dialog.get_by_text("从原话题选取对方的回复（1）").click()
        expect(self.dialog.get_by_text("另一群的消息")).to_have_count(0)
        self.shot("source")
        self.dialog.get_by_role("button", name=re.compile("点此带入")).click()
        expect(self.dialog.get_by_label("对方的回复")).to_have_value("已试过，只收到一份")
        expect(button(self.dialog, "记录回复")).to_be_disabled()
        self.click("已解决")
        self.click("记录回复")
        expect(self.dialog.get_by_text("对方确认已解决")).to_be_visible()
        self.assertEqual(self.api()["items"][0]["stage"], "resolved")
        self.assertEqual(self.api("state")["outbox"], {})

    def test_linked_ticket(self):
        p = self.page
        before = self.api("state")
        key = "task-0041"
        card = p.get_by_role("article", name="修复导出重试后的重复下载")
        button(card, "反馈回访").click()
        expect(self.dialog.get_by_label("反馈原话")).to_have_value(before["triggers"][key]["text"])
        expect(self.dialog.get_by_label("关联工单")).to_have_value(key)
        self.dialog.get_by_label("回访对象").fill("飞书 · 运营群的小周")
        self.click("记录反馈")
        expect(self.dialog.get_by_role("link", name="#41")).to_have_attribute("href", f"https://github.com/{ALPHA}/pull/41")
        self.verify()
        self.click("我已联系对方")
        self.click("仍有问题")
        self.dialog.get_by_label("对方的回复").fill("客户代号 M9，切到后台重试又多了一份。")
        self.click("记录回复")
        self.click("准备交回原工单")
        self.assertNotIn("M9", self.dialog.get_by_label("续办内容").input_value())
        self.click("带入这句回复")
        box = self.dialog.get_by_label("续办内容")
        text = box.input_value().replace("客户代号 M9，", "")
        box.fill(text)
        box.blur()
        self.shot("handoff")
        self.assertEqual(before, self.api("state"))
        self.click("确认交回并续办")
        expect(self.dialog.get_by_text("已交回原工单", exact=True)).to_be_visible()
        after = self.api("state")
        self.assertEqual(after["tickets"][key]["inputs"][-1]["kind"]["text"], text)
        self.assertEqual(len(after["tickets"][key]["assignments"]), 2)
        self.assertEqual(after["tickets"]["task-0042"], before["tickets"]["task-0042"])
        self.assertNotIn("M9", json.dumps(after))
        self.assertEqual(self.api()["items"][0]["stage"], "returned")


class Desktop(Feedback, BrowserCase):
    size = (1440, 900)


class Phone(Feedback, BrowserCase):
    size = (390, 844)


if __name__ == "__main__":
    unittest.main()
