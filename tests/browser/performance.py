"""Use NEXUS_E2E_BIN=target/release/nexus python3 tests/browser/performance.py -v
to measure a release build. No routes are intercepted or throttled.
"""
import json
import sqlite3
from statistics import median
import time
import unittest
from urllib.request import Request, urlopen

from playwright.sync_api import expect
from workbench import ALPHA, NOW, BrowserCase, button, setUpModule, tearDownModule


def completed(i):
    key = f"task-{i:04d}"
    target = dict(harness="codex", provider="test", model="test", think_effort="medium")
    report = dict(status="ready", summary="已修复页面显示问题并完成相关测试和验证。", at=NOW)
    assignment = dict(id="asg-" + key, ticket_id=key, target=target, status="ended", worktree_dir="",
                      started_at=NOW, ended_at=NOW, latest_report=report)
    mandate = dict(policy_version="v1", strength="explicit", source_id="web", sender_id="test",
                   matched_rule_ids=[], granted_at=NOW)
    return dict(id=key, title="任务 " + key, short_name=key, repo=ALPHA, origin_trigger_id=key,
                origin_thread_key="web:general:" + key, mandate=mandate, channels=[], subscriptions=[],
                context_subscriptions=[], inputs=[], follows=[], assignments=[assignment], created_at=NOW,
                ended=dict(outcome="completed", by_person_stop=False, reason="done", at=NOW))


class Performance(BrowserCase):
    size = (1440, 900)

    def prepare(self, directory):
        count = 1000 if self._testMethodName.startswith("test_42") else 2000
        tickets = [completed(i) for i in range(1, count + 1)]
        state = dict(policy_version="v1", worktree_root=str(directory / "worktrees"), next_seq=count + 1,
                     triggers={}, external_index={}, threads={}, tickets={t["id"]: t for t in tickets},
                     decisions={}, outbox={}, effects=[])
        conn = sqlite3.connect(directory / "nexus.db")
        with conn:
            conn.execute("CREATE TABLE engine_state(id INTEGER PRIMARY KEY, state_json TEXT, updated_at TEXT)")
            conn.execute("INSERT INTO engine_state VALUES (1, ?, ?)", (json.dumps(state), NOW))
        conn.close()

    def setUp(self):
        super().setUp()
        self.page.set_default_timeout(30000)
        self.page.add_init_script("""
          window.longTasks = [];
          new PerformanceObserver(list => {
            for (const e of list.getEntries()) longTasks.push([e.startTime, e.duration]);
          }).observe({type: 'longtask'});
        """)

    def test_42_idle_overview(self):
        p = self.page
        self.start()
        expect(p.locator(".brief-row").first).to_be_visible()
        p.wait_for_timeout(300)
        p.evaluate("""() => {
          window.longTasks = [];
          window.edits = 0;
          new MutationObserver(entries => edits += entries.length)
            .observe(document.querySelector('.briefing'), {childList:true, subtree:true, characterData:true});
        }""")
        p.wait_for_timeout(9500)
        samples, tasks, edits = p.evaluate("""() => [
          performance.getEntriesByType('resource').filter(e => e.name.includes('/api/overview?'))
            .map(e => [e.responseStatus, e.encodedBodySize]), longTasks, edits]""")
        times, bodies = [], []
        for _ in range(12):
            start = time.perf_counter()
            with urlopen(self.url + "/api/overview?toolchain=false") as response:
                bodies.append(response.read())
            times.append(1000 * (time.perf_counter() - start))
        print(f"1000 overview [status, bytes] {samples}, idle tasks {tasks}, "
              f"unconditional median {median(times[1:]):.2f} ms", flush=True)
        self.assertEqual(len(set(bodies)), 1)
        self.assertEqual(samples[0], [200, len(bodies[0])])
        self.assertGreaterEqual(len(samples), 4)
        self.assertTrue(all(s == [304, 0] for s in samples[1:]))
        self.assertEqual(edits, 0)
        self.assertEqual(tasks, [])

        def report(summary):
            payload = dict(ticket_id="task-0001", assignment_id="asg-task-0001", status="ready", summary=summary)
            req = Request(self.url + "/api/worker/report", data=json.dumps(payload).encode(),
                          headers={"Content-Type": "application/json"})
            with urlopen(req) as res:
                self.assertTrue(json.load(res)["ok"])

        report("自动同步的新汇报")
        expect(p.get_by_text("自动同步的新汇报", exact=True)).to_be_visible(timeout=5000)
        button(p, "自动同步").click()
        report("手动同步的新汇报")
        button(p, "立即同步").click()
        expect(p.get_by_text("手动同步的新汇报", exact=True)).to_be_visible(timeout=2000)

    def test_43_topic_input_and_search(self):
        p = self.page
        self.start("#workspace/general")
        p.locator(".toolbar .toggle-sync").click(timeout=30000)
        expect(p.locator(".conversation").last).to_be_in_viewport()
        dom = p.evaluate("document.querySelectorAll('*').length")
        self.task.focus()
        p.wait_for_timeout(300)
        p.evaluate("longTasks.length = 0")
        self.task.press_sequentially("sample", delay=100)
        p.wait_for_timeout(150)
        tasks = p.evaluate("longTasks")
        expect(self.task).to_be_focused()
        expect(self.task).to_have_value("sample")
        search = p.locator("input[name=filter]")
        search.focus()
        p.evaluate("""() => {
          window.clears = [];
          document.addEventListener('input', e => {
            if (e.target.name !== 'filter' || e.target.value) return;
            const start = performance.now();
            requestAnimationFrame(() => requestAnimationFrame(() => clears.push(performance.now() - start)));
          }, true);
        }""")
        for i in range(3):
            search.press("z")
            expect(p.locator(".conversation")).to_have_count(0)
            search.press("Backspace")
            p.wait_for_function("n => clears.length === n", arg=i+1)
            expect(search).to_be_focused()
        clears = p.evaluate("clears")
        print(f"2000 DOM {dom}, 'sample' tasks {tasks}, clear ms {clears} median {median(clears):.1f}", flush=True)
        self.assertLess(dom, 4000)
        self.assertEqual(tasks, [])
        self.assertLess(median(clears), 150)
        feed = p.locator(".stream")
        cards = feed.locator(".conversation")
        expect(cards).to_have_count(25)
        expect(cards.last).to_be_in_viewport()
        expect(cards.last).to_contain_text("task-2000")
        previous = button(feed, "较早话题")
        previous.press("Enter")
        expect(previous).to_be_focused()
        expect(cards.last).to_contain_text("task-1975")
        expect(cards.last).to_be_in_viewport()
        feed.get_by_label("话题页码").select_option("79")
        expect(cards.first).to_contain_text("task-0001")
        feed.evaluate("el => el.scrollTop = 123")
        self.task.press("x")
        self.assertEqual(feed.evaluate("el => el.scrollTop"), 123)
        search.fill("task-1123")
        expect(cards).to_have_count(1)
        expect(cards).to_contain_text("task-1123")
        search.fill("")
        expect(cards.last).to_contain_text("task-2000")
        expect(cards.last).to_be_in_viewport()
        expect(search).to_be_focused()

        p.locator('.rail a[href="#workspace"]').click()
        expect(p.locator(".brief-row")).to_have_count(25)
        expect(p.get_by_text("将 2000 项已交付或合并的结果标为已读")).to_be_visible()
        search.fill("task-1123")
        expect(p.locator(".brief-row")).to_have_count(1)
        search.fill("")
        expect(p.locator(".brief-row")).to_have_count(25)
        p.locator('.rail a[href="#admin"]').click()
        expect(p.locator("tbody tr")).to_have_count(25)
        p.get_by_label("搜索工单", exact=True).fill("task-1123")
        expect(p.locator("tbody tr")).to_have_count(1)
        expect(p.locator("tbody tr")).to_contain_text("task-1123")


if __name__ == "__main__":
    unittest.main()
