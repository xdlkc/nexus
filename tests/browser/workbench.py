"""Run after cargo build and the web build: python3 tests/browser/workbench.py -v.

Requires Python Playwright and Chrome or Playwright Chromium. Each test runs the
real Nexus HTTP server with a fresh temporary SQLite database, no credentials,
adapters or workers. Only the browser sees the synthetic repo and ticket data.
"""
import base64
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time
import unittest
from urllib.parse import parse_qs, urlparse
from urllib.request import urlopen

from playwright.sync_api import expect, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
NEXUS = Path(os.environ.get("NEXUS_E2E_BIN", ROOT / "target/debug/nexus"))
ALPHA, BETA = "alpha/shop", "beta/shop"
LONG = "an-organization-with-a-very-long-name/shop"
NOW = "2026-12-27T10:00:00Z"


def setUpModule():
    global playwright, browser
    playwright = sync_playwright().start()
    executable = os.environ.get("CHROME_BIN") or shutil.which("google-chrome") or shutil.which("chromium")
    browser = playwright.chromium.launch(executable_path=executable)
    print("Chromium", browser.version, flush=True)


def tearDownModule():
    browser.close()
    playwright.stop()


def button(root, name):
    return root.get_by_role("button", name=name, exact=True)


def ticket(key, status):
    assignment = {"id": "asg-" + key, "status": "running"}
    data = dict(id=key, title="任务 " + key, repo=ALPHA, short_name=key, status="open",
                origin_thread_key="github:issue:alpha/shop#" + key.split("-")[-1],
                created_at=NOW, updated_at=NOW, assignments=[assignment], follows=[],
                subscriptions=[], inputs=[])
    if status != "running":
        assignment.update(status="ended", latest_report=dict(status="ready", at=NOW, summary="交付 " + key))
    if status == "completed":
        data.update(status="closed", ended={"outcome": "completed", "at": NOW})
    return data


class BrowserCase(unittest.TestCase):
    def prepare(self, directory):
        pass

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            addr = "127.0.0.1:" + str(sock.getsockname()[1])
        self.url = "http://" + addr
        config = dict(state_dir=tmp.name, worktree_root=tmp.name + "/worktrees", http_addr=addr,
                      accept_mode="off", max_concurrent_workers=1, default_repo=ALPHA,
                      feishu=dict(source_id="test", chat_ids=[], bot_name="奈克斯", lark_bin="none"),
                      github=dict(source_id="test", repos=[], bot_login="none", gh_bin="none", followed_pr_threads=[]),
                      repositories={}, allowed_actors=[], allowed_bots=[], proactive_rules=[],
                      router_llm=dict(provider="test", model="test", think_effort="medium", max_turns=1))
        (Path(tmp.name) / "config.json").write_text(json.dumps(config))
        self.prepare(Path(tmp.name))
        proc = subprocess.Popen([NEXUS, "start", "--state-dir", tmp.name], cwd=ROOT,
                                env={"HOME": tmp.name, "PATH": tmp.name}, stdout=subprocess.DEVNULL)
        self.addCleanup(proc.wait, 5)
        self.addCleanup(proc.terminate)
        for _ in range(100):
            self.assertIsNone(proc.poll(), "Nexus exited during startup")
            try:
                with urlopen(self.url, timeout=1) as response:
                    self.assertIn(b"/assets/", response.read(), "Build web/dist first")
                break
            except OSError:
                time.sleep(.03)
        else:
            self.fail("Nexus did not start")
        self.errors, self.posts, self.tickets = [], [], {}
        self.revision = "rev-1"
        self.diff_lines = 1
        width, height = self.size
        self.mobile = width < 1024
        context = browser.new_context(viewport=dict(width=width, height=height),
                                      is_mobile=self.mobile, has_touch=self.mobile, reduced_motion="reduce")
        self.addCleanup(context.close)
        self.page = context.new_page()
        self.page.set_default_timeout(5000)
        self.page.on("pageerror", lambda error: self.errors.append(str(error)))
        self.task = self.page.get_by_label("发送新任务")
        self.repo = self.page.get_by_label("任务仓库")
        self.plans = self.page.locator("dialog[aria-labelledby=plans-title]")

    def tearDown(self):
        self.assertEqual(self.errors, [])

    def start(self, route="#workspace"):
        self.page.goto(self.url + "/" + route)
        expect(self.page.locator(".toolbar")).to_be_visible()


class Workbench:
    def setUp(self):
        super().setUp()
        self.page.route("**/api/**", self.route)

    def route(self, route):
        req = route.request
        url = urlparse(req.url)
        path = url.path
        if req.method == "POST":
            self.posts.append((path, req.post_data_json))
            if path == "/api/triggers" or (self.diff_lines > 1 and path == "/api/tickets/tkt-1/rework"):
                return route.fulfill(json={"ok": True})
            if not path.startswith("/api/plans") or req.post_data_json.get("action") == "dispatch":
                self.errors.append("Unexpected write " + path)
                return route.abort()
        if path == "/api/overview":
            overview = route.fetch().json()
            overview["config"]["github"]["repos"] = [ALPHA, BETA, LONG]
            overview["state"]["tickets"] = self.tickets
            overview["briefing"] = {
                key: dict(kind="review", revision="a" * 64, at=NOW, can_answer=False)
                for key, t in self.tickets.items() if t["status"] == "open" and t["assignments"][0]["status"] == "ended"
            }
            for key, row in overview["briefing"].items():
                if self.tickets[key]["assignments"][0]["latest_report"]["status"] == "waiting":
                    row.update(kind="question", can_answer=True)
            return route.fulfill(json=overview)
        if path == "/api/worker/models":
            return route.fulfill(json={"harnesses": {"codex": {
                "default_provider": "test", "providers": {"test": ["standard", "chosen"]},
                "default_model": "standard", "default_think_effort": "medium"}}})
        if path == "/api/worker/trace":
            key = parse_qs(url.query)["ticket_id"][0]
            return route.fulfill(json=dict(ok=True, ticket_id=key, steps=[], live=None))
        if path.startswith("/api/tickets/"):
            key, endpoint = path.split("/")[-2:]
            base = dict(ok=True, ticket_id=key, assignment_id="asg-" + key)
            if endpoint == "dependencies":
                return route.fulfill(json=dict(**base, repo=ALPHA, candidate_ids=list(self.tickets),
                                               prerequisites=[], children=[], progress={"total": 0}))
            if endpoint == "checkpoints":
                return route.fulfill(json=dict(**base, checkpoints=[], head_oid="abcdef01", clean=False))
            if endpoint == "diff":
                lines = [dict(old_line=None, new_line=5+i, text="drawChart()") for i in range(self.diff_lines)]
                file = dict(path="chart.ts", binary=False, untracked=False, additions=len(lines), deletions=0,
                            hunks=[dict(header=f"@@ -4,0 +5,{len(lines)} @@", lines=lines)])
                return route.fulfill(json=dict(**base, base_oid="abcdef00", head_oid="abcdef01",
                                               files=[file], truncated=False, revision=self.revision))
        route.continue_()

    def rail(self):
        if self.mobile:
            button(self.page, "打开频道").click()
            return self.page.locator("dialog.nav-sheet")
        return self.page.locator(".workspace > .rail")

    def nav(self, name):
        self.rail().get_by_role("link", name=name).click()

    def tool(self, name):
        if self.mobile:
            button(self.page, "工具").click()
            button(self.page.get_by_role("dialog"), name).click()
        else:
            button(self.page, name).click()

    def settings(self):
        if self.mobile:
            self.page.get_by_role("link", name="设置", exact=True).click()
        else:
            self.nav("设置与治理")
        expect(self.page.locator(".workspace.admin")).to_be_visible()

    def traverse(self, direction, allow, message):
        answers = []
        def handle(dialog):
            answers.append(dialog.message)
            dialog.accept() if allow else dialog.dismiss()
        self.page.once("dialog", handle)
        self.page.evaluate("history." + direction + "()")
        for _ in range(50):
            if answers:
                break
            self.page.wait_for_timeout(30)
        self.assertEqual(len(answers), 1)
        self.assertIn(message, answers[0])
        if not allow:
            expect(self.page).to_have_url(self.url + "/#workspace")

    def test_34_repo_drafts_and_history(self):
        self.start()
        self.nav(ALPHA)
        self.task.fill("请为第一个仓库修复测试")
        self.page.locator(".composer .engine").click()
        self.page.get_by_label("执行引擎", exact=True).select_option("codex")
        self.page.get_by_label("执行模型").select_option("chosen")
        self.page.get_by_label("推理深度").select_option("high")
        self.nav(BETA)
        expect(self.task).to_have_value("")
        expect(self.repo).to_have_value(BETA)
        expect(self.page.get_by_label("执行引擎", exact=True)).to_have_value("")
        self.task.fill("第二个任务")
        self.page.go_back()
        expect(self.repo).to_have_value(ALPHA)
        expect(self.task).to_have_value("请为第一个仓库修复测试")
        expect(self.page.get_by_label("执行模型")).to_have_value("chosen")
        expect(self.page.get_by_label("推理深度")).to_have_value("high")
        self.nav("交接简报")
        button(self.page, "新建任务").click()
        self.repo.select_option(BETA)
        expect(self.task).to_have_value("第二个任务")
        self.page.keyboard.press("Escape")
        self.page.go_back()
        expect(self.repo).to_have_value(ALPHA)
        self.task.press("Enter")
        expect(self.task).to_have_value("")
        path, payload = self.posts[0]
        self.assertEqual((path, payload["meta"]["repo"], payload["text"]),
                         ("/api/triggers", ALPHA, "请为第一个仓库修复测试"))
        self.assertEqual(payload["inline_target"]["model"], "chosen")
        self.assertEqual(payload["inline_target"]["think_effort"], "high")
        self.nav(BETA)
        expect(self.task).to_have_value("第二个任务")
        self.nav(ALPHA)
        expect(self.task).to_have_value("")

    def test_34_manual_destination_on_non_repo_history(self):
        self.start("#workspace/general")
        self.repo.select_option(BETA)
        self.task.fill("同文任务")
        self.nav(ALPHA)
        expect(self.task).to_have_value("")
        self.task.fill("同文任务")
        self.page.go_back()
        expect(self.repo).to_have_value(BETA)
        self.task.press("Enter")
        expect(self.task).to_have_value("")
        self.assertEqual(self.posts[0][1]["meta"]["repo"], BETA)
        self.page.go_forward()
        expect(self.repo).to_have_value(ALPHA)
        expect(self.task).to_have_value("同文任务")

    def load_screenshot(self):
        png = self.page.evaluate("""() => {
          const canvas = document.createElement('canvas');
          canvas.width = 390; canvas.height = 844;
          return canvas.toDataURL().split(',')[1];
        }""")
        self.page.get_by_label("选择本机截图").set_input_files(
            dict(name="screen.png", mimeType="image/png", buffer=base64.b64decode(png)))
        expect(self.page.get_by_text("390 × 844")).to_be_visible()

    def test_35_annotation_back_forward_and_discard(self):
        self.start("#workspace/general")
        self.nav("交接简报")
        self.nav("正在执行")
        self.page.go_back()
        self.tool("看图提改")
        self.load_screenshot()
        self.page.get_by_label("页面名称").fill("订单")
        self.page.locator("dialog canvas").click(position={"x": 60, "y": 60})
        self.page.get_by_label("位置名称").fill("折线图")
        self.page.get_by_label("希望怎么改").fill("调整颜色")
        mark = self.page.locator("button[aria-label='标记 1 折线图']")
        style = mark.get_attribute("style")
        for direction in ("back", "forward"):
            self.traverse(direction, False, "批注还没有导出")
            expect(self.page.get_by_text("390 × 844")).to_be_visible()
            expect(self.page.get_by_label("页面名称")).to_have_value("订单")
            expect(self.page.get_by_label("位置名称")).to_have_value("折线图")
            expect(self.page.get_by_label("希望怎么改")).to_have_value("调整颜色")
            expect(mark).to_have_attribute("style", style)
        self.traverse("back", True, "批注还没有导出")
        expect(self.page.get_by_role("dialog")).to_have_count(0)
        expect(self.page).to_have_url(self.url + "/#workspace/general")
        self.page.go_forward()
        self.tool("看图提改")
        expect(self.page.get_by_text("780 × 440")).to_be_visible()
        expect(self.page.get_by_text("0 / 8 处")).to_be_visible()
        self.assertEqual(self.posts, [])

    def test_36_full_repo_names_and_receipt(self):
        self.start()
        rail = self.rail()
        for name in (ALPHA, BETA, LONG):
            link = rail.get_by_role("link", name=name, exact=True)
            expect(link).to_have_text(name)
            self.assertTrue(link.evaluate("e => e.scrollWidth <= e.clientWidth && e.querySelector('span').scrollWidth <= e.querySelector('span').clientWidth"))
        rail.get_by_role("link", name=BETA, exact=True).click()
        self.task.fill("核对仓库全名")
        button(self.page, "发送给奈克斯").click()
        expect(self.page.get_by_role("status")).to_contain_text("#beta/shop")
        self.assertEqual(self.posts[0][1]["meta"]["repo"], BETA)

    def test_46_open_reviews_and_channel_filters(self):
        self.tickets = {f"tkt-{i}": ticket(f"tkt-{i}", "completed") for i in range(10)}
        self.start("#workspace/general")
        filters = self.page.get_by_role("group", name="话题筛选")
        cards = self.page.locator("article.conversation")
        expect(cards).to_have_count(10)
        button(filters, "待验收").click()
        expect(cards).to_have_count(0)
        expect(self.page.get_by_text("没有匹配的话题")).to_be_visible()
        self.tickets.update({"tkt-10": ticket("tkt-10", "ready"), "tkt-11": ticket("tkt-11", "running")})
        button(self.page, "立即同步").click()
        expect(cards).to_have_count(1)
        expect(cards).to_contain_text("tkt-10")
        expect(button(cards, "起草验收回复")).to_be_visible()
        button(filters, "全部").click()
        expect(cards).to_have_count(12)
        for name, labels in [("正在执行", ["全部", "进行中"]), ("待办与审批", ["全部", "待验收", "待拍板"])]:
            self.nav(name)
            expect(filters.get_by_role("button")).to_have_text(labels)
            expect(button(filters, "全部")).to_have_attribute("aria-pressed", "true")
            expect(cards).to_have_count(1)
        button(filters, "待拍板").click()
        expect(cards).to_have_count(0)
        self.page.go_back()
        expect(cards).to_have_count(1)
        expect(cards).to_contain_text("tkt-11")

    def test_48_settings_roundtrip_and_progress_discard(self):
        self.start()
        button(self.page, "新建任务").click()
        self.repo.select_option(BETA)
        self.task.fill("查完配置再发")
        self.page.keyboard.press("Escape")
        self.settings()
        self.page.go_back()
        button(self.page, "新建任务").click()
        expect(self.repo).to_have_value(BETA)
        expect(self.task).to_have_value("查完配置再发")
        self.page.keyboard.press("Escape")
        self.settings()
        self.page.get_by_role("link", name="返回工作台").click()
        self.tool("拆开跟进")
        button(self.plans, "保存这 3 件").click()
        button(self.plans, "改期与进展").first.click()
        note = self.plans.get_by_label("进展与成果")
        note.fill("第一件的进展")
        self.traverse("back", False, "未保存的修改")
        expect(note).to_have_value("第一件的进展")
        button(self.plans, "保存这一件").click()
        expect(self.plans.get_by_text("第一件的进展")).to_be_visible()
        button(self.plans, "改期与进展").nth(1).click()
        expect(note).to_have_value("")
        note.fill("不保留第二件")
        self.traverse("back", True, "未保存的修改")
        expect(self.page.locator(".workspace.admin")).to_be_visible()
        self.page.go_forward()
        self.tool("打开托付")
        self.plans.get_by_role("button", name=re.compile("周五产品演示")).click()
        button(self.plans, "改期与进展").nth(1).click()
        expect(note).to_have_value("")
        button(self.plans, "返回").click()
        expect(self.plans.get_by_text("第一件的进展")).to_be_visible()
        self.assertEqual(len(self.posts), 2)
        button(self.plans, "关闭多件托付").click()
        self.nav(ALPHA)
        self.task.fill("频道任务草稿")
        self.settings()
        self.page.go_back()
        expect(self.task).to_have_value("频道任务草稿")

    def test_49_ticket_editors_across_tabs(self):
        self.tickets = {key: ticket(key, "ready") for key in ["tkt-1", "tkt-2"]}
        self.start()
        thread = self.page.locator('aside[aria-label="话题详情"]')
        review = thread.get_by_label("逐行修改意见")
        child = thread.get_by_label("子工单任务")
        row = thread.get_by_title("添加修改意见 · chart.ts:5")
        discuss = thread.get_by_role("button", name=re.compile("讨论"))
        button(self.page, "查看变更").first.click()
        row.click()
        review.fill("请调整折线图颜色")
        discuss.click()
        button(thread, "新建子工单").click()
        child.fill("子任务草稿")
        choice = thread.get_by_role("checkbox")
        choice.check()
        button(thread, "执行步骤").click()
        button(thread, "变更").click()
        expect(row).to_have_attribute("aria-pressed", "true")
        expect(review).to_have_value("请调整折线图颜色")
        row.click()
        expect(review).to_have_value("请调整折线图颜色")
        discuss.click()
        expect(child).to_have_value("子任务草稿")
        expect(choice).to_be_checked()
        self.revision = "rev-2"
        button(thread, "变更").click()
        expect(thread.get_by_text(re.compile("原位置已失效"))).to_be_visible()
        expect(review).to_have_value("请调整折线图颜色")
        expect(button(thread, "发回修改")).to_be_disabled()
        row.click()
        expect(button(thread, "发回修改")).to_be_enabled()
        button(thread, "关闭话题").click()
        button(self.page, "查看变更").last.click()
        expect(row).to_be_visible()
        expect(review).to_have_count(0)
        discuss.click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("")
        expect(choice).not_to_be_checked()
        self.assertEqual(self.posts, [])

    def test_49_child_retry_survives_tab_switch(self):
        self.tickets = {"tkt-1": ticket("tkt-1", "ready")}
        attempts = []

        def create(route):
            attempts.append(route.request.post_data_json)
            if len(attempts) == 1:
                return route.fulfill(status=503, json={"ok": False, "error": "未收到回执"})
            route.fulfill(json={"ok": True, "child_id": "tkt-3"})

        self.page.route("**/api/tickets/tkt-1/children", create)
        self.start()
        button(self.page, "查看变更").click()
        thread = self.page.locator('aside[aria-label="话题详情"]')
        discuss = thread.get_by_role("button", name=re.compile("讨论"))
        discuss.click()
        button(thread, "新建子工单").click()
        child = thread.get_by_label("子工单任务")
        child.fill("校验重试")
        button(thread, "创建子工单").click()
        expect(thread.get_by_text("未收到回执")).to_be_visible()
        button(thread, "执行步骤").click()
        discuss.click()
        expect(child).to_have_value("校验重试")
        button(thread, "创建子工单").click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("")
        self.assertEqual(len(attempts), 2)
        self.assertTrue(attempts[0]["idempotency_key"])
        self.assertEqual(attempts[0], attempts[1])

    def test_79_ticket_drafts_survive_settings(self):
        self.tickets = {key: ticket(key, "ready") for key in ["tkt-1", "tkt-2"]}
        self.diff_lines = 12
        p = self.page
        if not self.mobile:
            p.set_viewport_size(dict(width=1280, height=768))
        children = []

        def create(route):
            children.append(route.request.post_data_json)
            route.fulfill(json={"ok": True, "child_id": "tkt-3"})

        p.route("**/api/tickets/tkt-1/children", create)
        self.start()
        thread = p.locator('aside[aria-label="话题详情"]')
        first = p.get_by_role("article", name="任务 tkt-1")
        second = p.get_by_role("article", name="任务 tkt-2")
        review = thread.get_by_label("逐行修改意见")
        row = thread.get_by_title("添加修改意见 · chart.ts:6")
        discuss = thread.get_by_role("button", name=re.compile("讨论"))
        child = thread.get_by_label("子工单任务")
        choice = thread.get_by_role("checkbox")
        close = button(thread, "关闭话题")
        button(first, "查看变更").click()
        row.click()
        review.fill("调整图例")
        discuss.click()
        button(thread, "新建子工单").click()
        child.fill("检查图例")
        choice.check()
        close.click()
        self.settings()
        p.go_back()
        button(second, "查看变更").click()
        expect(row).to_have_attribute("aria-pressed", "false")
        expect(review).to_have_count(0)
        discuss.click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("")
        expect(choice).not_to_be_checked()
        close.click()
        button(first, "查看变更").click()
        expect(row).to_have_attribute("aria-pressed", "true")
        expect(review).to_have_value("调整图例")
        review.fill("调整图例颜色")
        discuss.click()
        expect(child).to_have_value("检查图例")
        expect(choice).to_be_checked()
        child.fill("检查图例对比度")
        close.click()
        self.settings()
        self.revision = "rev-2"
        p.go_back()
        button(first, "查看变更").click()
        expect(thread.get_by_text(re.compile("原位置已失效"))).to_be_visible()
        expect(review).to_have_value("调整图例颜色")
        expect(button(thread, "发回修改")).to_be_disabled()
        self.assertEqual((self.posts, children), ([], []))
        row.click()
        button(thread, "发回修改").click()
        expect(review).to_have_count(0)
        self.assertEqual(len(self.posts), 1)
        self.assertEqual(self.posts[0][1]["revision"], "rev-2")
        discuss.click()
        expect(child).to_have_value("检查图例对比度")
        button(thread, "创建子工单").click()
        expect(button(thread, "新建子工单")).to_be_visible()
        self.assertEqual(len(children), 1)
        self.assertEqual(children[0]["prerequisite_ids"], ["tkt-2"])
        close.click()
        self.settings()
        p.go_back()
        button(first, "查看变更").click()
        expect(row).to_be_visible()
        expect(review).to_have_count(0)
        discuss.click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("")
        expect(choice).not_to_be_checked()

    def test_79_discard_one_ticket_editor_at_a_time(self):
        self.tickets = {"tkt-1": ticket("tkt-1", "ready")}
        self.start()
        p = self.page
        thread = p.locator('aside[aria-label="话题详情"]')
        child = thread.get_by_label("子工单任务")
        review = thread.get_by_label("逐行修改意见")
        button(p, "查看话题").click()
        button(thread, "新建子工单").click()
        child.fill("保留到明确放弃")
        button(thread, "收起").click()
        button(thread, "变更").click()
        thread.get_by_title("添加修改意见 · chart.ts:5").click()
        review.fill("先放弃这条意见")
        button(thread, "取消修改意见").click()
        button(thread, "关闭话题").click()
        self.settings()
        p.go_back()
        button(p, "查看变更").click()
        expect(thread.get_by_title("添加修改意见 · chart.ts:5")).to_be_visible()
        expect(review).to_have_count(0)
        thread.get_by_role("button", name=re.compile("讨论")).click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("保留到明确放弃")
        discard = button(thread, "放弃子工单草稿")
        p.once("dialog", lambda dialog: dialog.dismiss())
        discard.click()
        expect(child).to_have_value("保留到明确放弃")
        p.once("dialog", lambda dialog: dialog.accept())
        discard.click()
        button(thread, "新建子工单").click()
        expect(child).to_have_value("")
        self.assertEqual(self.posts, [])

    def test_80_retest_history_and_close(self):
        p = self.page
        # Use the real local retest book and format receipts for both repositories.
        self.assertTrue(p.request.post(self.url + "/api/config", data={"github_repos": [ALPHA, BETA]}).ok)

        def save(route):
            self.posts.append(("/api/retest/format", route.request.post_data_json))
            route.continue_()

        p.route("**/api/retest/format", save)
        self.start("#workspace/general")
        self.nav("交接简报")
        self.settings()
        p.go_back()
        self.tool("试写复测稿")
        repo = p.get_by_label("适用仓库")
        pattern = p.get_by_label("复测稿格式")
        close = button(p, "关闭复测草稿")
        saved = "写给核验同事 {{任务}} 的更新"
        changed = "未保存新样稿 {{任务}} 的更新"
        repo.select_option(BETA)
        pattern.fill(saved)
        button(p, "只记格式").click()
        expect(p.get_by_text(re.compile("已记住格式 v1"))).to_be_visible()
        pattern.fill(changed)
        prompts = []

        def cancel(dialog):
            prompts.append(dialog.message)
            dialog.dismiss()

        p.once("dialog", cancel)
        close.click()
        self.assertEqual(len(prompts), 1)
        self.assertIn("未保存的修改", prompts[0])
        expect(pattern).to_have_value(changed)
        for direction in ("back", "forward"):
            self.traverse(direction, False, prompts[0])
            expect(repo).to_have_value(BETA)
            expect(pattern).to_have_value(changed)
            changed += "！"
            pattern.fill(changed)
        self.traverse("back", True, prompts[0])
        expect(p).to_have_url(self.url + "/#workspace/general")
        expect(close).to_have_count(0)
        p.on("dialog", cancel)
        p.go_forward()
        self.tool("复测草稿")
        repo.select_option(BETA)
        expect(pattern).to_have_value(saved)
        pattern.fill(changed)
        button(p, "只记格式").click()
        expect(p.get_by_text(re.compile("已记住格式 v2"))).to_be_visible()
        p.go_forward()
        expect(p.locator(".workspace.admin")).to_be_visible()
        p.go_back()
        self.tool("复测草稿")
        repo.select_option(BETA)
        expect(pattern).to_have_value(changed)
        close.click()
        expect(close).to_have_count(0)
        self.assertEqual(len(prompts), 1)
        self.assertEqual(self.posts, [("/api/retest/format", {
            "repo": BETA, "format": {"pattern": text, "enabled": False, "version": version},
        }) for version, text in enumerate([saved, changed])])

    def test_50_aside_replace_and_resume(self):
        self.start()
        self.tool("只问一下")
        button(self.page, "上次怎么定的？").click()
        button(self.page, "带回这一句").click()
        answer = self.page.get_by_label("给当前工单的答复")
        carried = "保留 24 小时，只允许原账号下载。"
        choice = "B. 退出后立即清理"
        expect(answer).to_have_value(carried)
        button(self.page, choice).click()
        expect(answer).to_have_value(choice)
        button(self.page, "保留为补充").click()
        expect(answer).to_have_value(choice + "\n" + carried)
        button(self.page, "替换带回内容").click()
        expect(answer).to_have_value(choice)
        answer.fill(choice + "\n先通知用户")
        button(self.page, "返回旁问").click()
        button(self.page, "继续编辑").click()
        button(self.page, "A. 保留 24 小时").click()
        button(self.page, choice).click()
        expect(answer).to_have_value(choice + "\n先通知用户")
        expect(self.page.get_by_text("最终预览")).to_be_visible()
        button(self.page, "模拟确认答复").click()
        expect(self.page.locator("dialog[aria-labelledby=answer-title] blockquote")).to_have_text(choice + "\n先通知用户")
        self.assertEqual(self.posts, [])

    def test_50_edited_decision_needs_explicit_choice(self):
        self.start()
        self.tool("只问一下")
        button(self.page, "上次怎么定的？").click()
        button(self.page, "带回这一句").click()
        answer = self.page.get_by_label("给当前工单的答复")
        answer.fill("只允许原账号下载。")
        button(self.page, "返回旁问").click()
        button(self.page, "继续编辑").click()
        button(self.page, "B. 退出后立即清理").click()
        expect(button(self.page, "模拟确认答复")).to_be_disabled()
        expect(answer).to_have_value("只允许原账号下载。")
        button(self.page, "保留为补充").click()
        expect(answer).to_have_value("B. 退出后立即清理\n只允许原账号下载。")
        expect(button(self.page, "模拟确认答复")).to_be_enabled()

    def test_51_convert_after_source_edit(self):
        self.start()
        for changed in [True, False]:
            button(self.page, "新建任务").click()
            expect(self.task).to_have_value("")
            self.task.fill("整理日志，修复导出")
            button(self.page, "拆成多件").click()
            count = 3 if changed else 2
            if changed:
                self.plans.locator("#plan-source").fill("整理日志，修复导出，补充测试")
            button(self.plans, f"保存这 {count} 件").click()
            expect(self.plans.get_by_role("status")).to_contain_text("没有派发工单")
            button(self.plans, "关闭多件托付").click()
            expect(self.page.get_by_role("dialog")).to_have_count(0)
            self.assertEqual(len(self.posts[-1][1]["items"]), count)
        button(self.page, "新建任务").click()
        expect(self.task).to_have_value("")
        expect(button(self.page, "发送给奈克斯")).to_be_disabled()
        self.task.fill("独立任务，保留原文")
        button(self.page, "拆成多件").click()
        button(self.plans, "全部托付").click()
        button(self.plans, "新建托付").click()
        button(self.plans, "保存这 3 件").click()
        expect(self.plans.get_by_role("status")).to_contain_text("没有派发工单")
        button(self.plans, "关闭多件托付").click()
        expect(self.task).to_have_value("独立任务，保留原文")
        self.assertEqual([path for path, _ in self.posts], ["/api/plans"] * 3)

    def test_52_rename_archive_restore(self):
        self.start()
        self.tool("拆开跟进")
        for i in range(2):
            if i:
                button(self.plans, "新建托付").click()
            button(self.plans, "保存这 3 件").click()
            expect(self.plans.get_by_role("status")).to_contain_text("没有派发工单")
            button(self.plans, "全部托付").click()
        search = self.plans.get_by_label("查找托付")
        search.fill("周五")
        entries = self.plans.get_by_role("button", name=re.compile("周五产品演示"))
        expect(entries).to_have_count(2)
        titles = entries.all_text_contents()
        self.assertNotEqual(titles[0], titles[1])
        for text in titles:
            self.assertIn("示例原话", text)
            self.assertIn("有相同原话", text)
            self.assertIn("更新于", text)
        entries.first.click()
        button(self.plans, "改名").click()
        self.plans.get_by_label("托付名称").fill("周五演示 · 旧版")
        button(self.plans, "保存名称").click()
        expect(self.plans.get_by_role("heading", name="周五演示 · 旧版")).to_be_visible()
        button(self.plans, "归档").click()
        expect(button(self.plans, "恢复托付")).to_be_visible()
        button(self.plans, "全部托付").click()
        expect(search).to_have_value("周五")
        expect(entries).to_have_count(1)
        renamed = self.plans.get_by_role("button", name=re.compile("周五演示 · 旧版"))
        expect(renamed).to_have_count(0)
        self.page.reload()
        self.tool("打开托付")
        button(self.plans, "已归档").click()
        renamed.click()
        button(self.plans, "恢复托付").click()
        expect(button(self.plans, "归档")).to_be_visible()
        button(self.plans, "全部托付").click()
        expect(button(self.plans, "已归档")).to_have_attribute("aria-pressed", "true")
        button(self.plans, "未归档").click()
        expect(renamed).to_have_count(1)
        expect(entries).to_have_count(1)
        with urlopen(self.url + "/api/overview?toolchain=false") as response:
            self.assertEqual(json.load(response)["plans"]["remaining"], 6)

    def test_53_invalid_eighth_item_focus(self):
        self.start()
        self.tool("拆开跟进")
        self.plans.locator("#plan-source").fill("甲，乙，丙，丁，戊，己，庚，辛")
        last = self.plans.get_by_label("第 8 件", exact=True)
        last.fill("文" * 1020)
        save = button(self.plans, "保存这 8 件")
        save.click()
        expect(last).to_be_focused()
        expect(last).to_be_in_viewport()
        expect(last).to_have_attribute("aria-invalid", "true")
        hint = self.plans.locator("#" + last.get_attribute("aria-describedby"))
        expect(hint).to_have_text(re.compile("第 8 件.*1020 字.*1 到 1000 字"))
        expect(hint).to_be_in_viewport()
        second = self.plans.get_by_label("第 2 件", exact=True)
        second.fill("")
        save.click()
        expect(second).to_be_focused()
        expect(second).to_be_in_viewport()
        expect(last).to_have_value("文" * 1020)
        expect(self.plans.get_by_label("第 7 件", exact=True)).to_have_value("庚")
        expect(self.plans.locator('[aria-invalid="true"]')).to_have_count(2)
        self.assertEqual(self.posts, [])

    def keyboard_review(self):
        self.start()
        self.tool("看图提改")
        self.load_screenshot()
        p = self.page
        board = p.get_by_role("button", name=re.compile("截图画布"))
        crosshair = p.locator('button[aria-label^="截图画布"] + svg.lucide')

        def center():
            expect(crosshair).to_be_in_viewport(ratio=.95)
            return crosshair.evaluate("""el => {
              const r = el.getBoundingClientRect(), v = el.parentElement.parentElement;
              const frame = v.getBoundingClientRect();
              if (r.top < frame.top - 1 || r.bottom > frame.top + v.clientHeight + 1 ||
                  r.left < frame.left - 1 || r.right > frame.left + v.clientWidth + 1)
                throw Error('crosshair clipped by scrollport');
              return [r.x + r.width / 2, r.y + r.height / 2];
            }""")

        def mark(number, coordinates):
            before = center()
            p.keyboard.press("Enter")
            expect(p.get_by_text(coordinates, exact=True)).to_be_visible()
            dot = p.locator("dialog svg circle[fill='#be123c']").nth(number - 1)
            expect(dot).to_be_in_viewport()
            after = dot.evaluate("""e => {
              const r=e.getBoundingClientRect(); return [r.x+r.width/2, r.y+r.height/2];
            }""")
            for a, b in zip(before, after):
                self.assertAlmostEqual(a, b, delta=1)

        p.get_by_label("页面名称").press("Shift+Tab")
        expect(board).to_be_focused()
        center()
        return board, center, mark

    def test_54_crosshair_tracks_long_image_and_zoom(self):
        p = self.page
        board, center, mark = self.keyboard_review()
        p.keyboard.press("ArrowRight")
        mark(1, "205, 422")
        p.keyboard.press("Shift+Tab")
        expect(button(p, "放大 2×")).to_be_focused()
        p.keyboard.press("Enter")
        expect(button(p, "适应宽度")).to_be_visible()
        center()
        p.keyboard.press("Tab")
        expect(board).to_be_focused()
        for key in ["ArrowDown"] * 25 + ["ArrowRight"] * 18 + ["Shift+ArrowLeft"]:
            p.keyboard.press(key)
        mark(2, "384, 672")
        for key in ["ArrowUp"] * 65 + ["ArrowLeft"] * 38:
            p.keyboard.press(key)
        mark(3, "4, 22")

    def test_59_return_focus_on_exit_and_nested_dialogs(self):
        if not self.mobile:
            self.page.set_viewport_size(dict(width=1440, height=900))
        self.start()
        p = self.page
        for name, close in [("新建任务", "关闭新建任务"), ("拆开跟进", "关闭多件托付"),
                            ("看图提改", "关闭看图提改"), ("只问一下", "关闭旁问"),
                            ("试写复测稿", "关闭复测草稿")]:
            opener = button(p, name)
            opener.press("Enter")
            expect(button(p, close)).to_be_visible()
            p.keyboard.press("Escape")
            expect(opener).to_be_focused()
            p.keyboard.press("Tab")
            self.assertFalse(p.evaluate("document.activeElement.matches('body, .skip-link')"))
            opener.press("Enter")
            button(p, close).press("Enter")
            expect(opener).to_be_focused()
        button(p, "只问一下").press("Enter")
        button(p, "上次怎么定的？").press("Enter")
        button(p, "带回这一句").press("Enter")
        expect(p.get_by_label("给当前工单的答复")).to_be_visible()
        p.keyboard.press("Escape")
        expect(button(p, "继续编辑")).to_be_focused()
        p.keyboard.press("Escape")
        expect(button(p, "只问一下")).to_be_focused()
        if self.mobile:
            # Selecting a tool replaces the entire launcher dialog.
            button(p, "工具").press("Enter")
            button(p.get_by_role("dialog"), "看图提改").press("Enter")
            expect(button(p, "关闭看图提改")).to_be_visible()
            p.keyboard.press("Escape")
            expect(button(p, "工具")).to_be_focused()
        self.assertEqual(self.posts, [])

    def test_59_replaced_plan_launcher(self):
        self.start()
        p = self.page
        button(p, "拆开跟进").press("Enter")
        button(self.plans, "保存这 3 件").click()
        # The empty brief and its opener are replaced by the queue and tool rail.
        expect(p.locator(".tool-rail [data-tool=plans]")).to_contain_text("打开托付")
        button(self.plans, "关闭多件托付").click()
        expect(button(p, "工具" if self.mobile else "打开托付")).to_be_focused()

    def test_60_model_combobox_accessibility_tree(self):
        self.start("#admin/settings/models")
        p = self.page
        trigger = button(p, "执行引擎")
        expect(trigger).to_contain_text("codex")
        expect(trigger).to_have_attribute("aria-expanded", "false")
        trigger.press("Enter")
        box = p.get_by_role("combobox", name="搜索选项")
        choices = p.get_by_role("listbox", name="候选项")
        expect(box).to_be_focused()
        expect(trigger).to_have_attribute("aria-expanded", "true")
        expect(box).to_have_attribute("aria-controls", choices.get_attribute("id"))
        expect(choices.get_by_role("option")).to_have_count(6)

        cdp = p.context.new_cdp_session(p)

        def snapshot(name):
            selected = choices.get_by_role("option", selected=True)
            expect(selected).to_have_count(1)
            expect(selected).to_contain_text(name)
            expect(box).to_have_attribute("aria-activedescendant", selected.get_attribute("id"))
            expect(box).to_be_focused()
            tree = choices.aria_snapshot()
            self.assertRegex(tree, 'option "' + name + r'.*\[selected\]')
            # Check Chromium's computed AX relationships, independently of
            # both DOM attributes and Playwright's selected-option snapshot.
            nodes = cdp.send("Accessibility.getFullAXTree")["nodes"]
            combo = next(n for n in nodes if n["role"]["value"] == "combobox"
                         and n.get("name", {}).get("value") == "搜索选项")
            props = {prop["name"]: prop["value"] for prop in combo["properties"]}
            self.assertTrue(props["focused"]["value"] and props["expanded"]["value"])
            target = props["activedescendant"]["relatedNodes"][0]["backendDOMNodeId"]
            option = next(n for n in nodes if n.get("backendDOMNodeId") == target)
            self.assertEqual(option["role"]["value"], "option")
            self.assertIn(name, option["name"]["value"])
            self.assertTrue(any(prop["name"] == "selected" and prop["value"]["value"]
                                for prop in option["properties"]))
            return tree

        before = snapshot("codex")
        p.keyboard.press("ArrowDown")
        self.assertNotEqual(before, snapshot("claude-code"))
        expect(trigger).to_contain_text("codex")
        p.keyboard.press("Enter")
        expect(trigger).to_be_focused()
        expect(trigger).to_have_attribute("aria-expanded", "false")
        expect(trigger).to_contain_text("claude-code")
        expect(trigger).to_have_accessible_description(re.compile("当前值 claude-code"))
        trigger.press("Enter")
        snapshot("claude-code")
        box.fill("pi-")
        expect(choices.get_by_role("option")).to_have_count(2)
        snapshot("pi-native")
        box.press("ArrowUp")
        snapshot("pi-rpc")
        box.fill("no-such-engine")
        expect(choices.get_by_role("option")).to_have_count(0)
        self.assertIsNone(box.get_attribute("aria-activedescendant"))
        box.press("Escape")
        expect(trigger).to_be_focused()
        expect(trigger).to_contain_text("claude-code")
        provider = button(p, "服务商").first
        provider.press("Enter")
        box.fill("test-custom")
        snapshot("使用自定义值")
        box.press("Enter")
        expect(provider).to_be_focused()
        expect(provider).to_contain_text("test-custom")
        self.assertEqual(self.posts, [])

    def test_61_first_task_and_tool_walkthroughs(self):
        self.start()
        p = self.page
        expect(p.get_by_role("heading", name="交接简报")).to_be_visible()
        expect(p.get_by_role("heading", name="快捷工具")).to_be_visible()
        expect(p.get_by_role("heading", name="团队派发演练")).to_be_visible()
        expect(self.task).to_have_count(0)
        button(p, "模拟合并 A").click()
        button(p, "模拟合并 B").click()
        expect(p.get_by_text("两份都已合并，可以开始验收")).to_be_visible()
        button(p, "新建任务").click()
        self.repo.select_option(ALPHA)
        self.task.fill("请检查导出按钮")
        button(p, "发送给奈克斯").click()
        expect(p).to_have_url(self.url + "/#workspace/general")
        expect(self.task).to_have_value("")
        self.assertEqual(self.posts[0][1]["text"], "请检查导出按钮")
        self.task.fill("修复导出，写演示稿")
        button(p, "拆成多件").click()
        expect(button(self.plans, "保存这 2 件")).to_be_visible()
        button(self.plans, "关闭多件托付").click()
        self.tickets = {"tkt-1": ticket("tkt-1", "ready")}
        button(p, "立即同步").click()
        expect(p.locator(".conversation")).to_have_count(1)
        self.nav("交接简报")
        expect(p.get_by_role("region", name="交接队列")).to_be_visible()
        expect(self.task).to_have_count(0)
        if self.mobile:
            expect(p.locator(".tool-rail")).to_be_hidden()
        else:
            expect(p.locator(".tool-rail")).to_be_visible()
        self.tool("团队派发演练")
        button(p, "关闭演练").click()
        self.tool("试写复测稿")
        repos = p.get_by_label("适用仓库")
        if repos.count():
            repos.select_option(label="示例演练 · 不保存")
        button(p, "模拟下次合并").click()
        expect(p.get_by_label("这份复测稿")).not_to_have_value("")
        button(p, "模拟核对完成").click()
        expect(p.get_by_text(re.compile("演练完成。只改了这份示例"))).to_be_visible()
        button(p, "关闭复测草稿").click()
        self.tool("看图提改")
        button(p, "标记「重试」").click()
        button(p, "填入示例改法").click()
        button(p, "预览清单").click()
        button(p, "模拟交回").click()
        expect(p.get_by_text(re.compile("已模拟交回 1 处批注"))).to_be_visible()
        self.assertEqual(len(self.posts), 1)


class Desktop(Workbench, BrowserCase):
    size = (1366, 820)

    def test_82_crosshair_survives_height_only_resize(self):
        p = self.page
        board, center, mark = self.keyboard_review()
        p.keyboard.press("ArrowRight")
        center()
        canvas = board.locator("canvas")
        size = canvas.evaluate("c => [c.clientWidth, c.clientHeight]")
        position = p.locator('button[aria-label^="截图画布"] + svg.lucide').get_attribute("style")
        for height in (465, 820, 390):
            p.set_viewport_size(dict(width=1366, height=height))
            expect(board).to_be_focused()
            center()
            self.assertEqual(canvas.evaluate("c => [c.clientWidth, c.clientHeight]"), size)
            expect(p.locator('button[aria-label^="截图画布"] + svg.lucide')).to_have_attribute("style", position)
            expect(p.get_by_text("0 / 8 处")).to_be_visible()
        mark(1, "205, 422")
        expect(p.get_by_text("1 / 8 处")).to_be_visible()
        self.assertEqual(self.posts, [])

    def test_57_sync_switch_across_sidebar_breakpoint(self):
        self.start("#admin/settings")
        p = self.page
        toggle = p.locator(".toolbar .toggle-sync")
        enabled = True
        for width in (320, 390, 1023, 1024, 1033, 1034, 1024, 1023):
            p.set_viewport_size(dict(width=width, height=768))
            expect(toggle).to_be_in_viewport(ratio=1)
            expect(toggle).to_have_attribute("aria-pressed", str(enabled).lower())
            expect(button(p, "立即同步")).to_be_visible()
            toggle.press("Space")
            enabled = not enabled
            expect(toggle).to_have_attribute("aria-pressed", str(enabled).lower())
            expect(toggle).to_have_text("自动同步" if enabled else "暂停同步")
        p.get_by_role("link", name="返回工作台").click()
        p.set_viewport_size(dict(width=1024, height=768))
        for control in ("收起导航", "展开导航"):
            expect(toggle).to_be_in_viewport(ratio=1)
            expect(toggle).to_have_attribute("aria-pressed", str(enabled).lower())
            button(p, control).click()


class Phone(Workbench, BrowserCase):
    size = (390, 844)

    def test_81_review_context_across_resize_and_remount(self):
        self.tickets = {"tkt-1": ticket("tkt-1", "ready")}
        self.diff_lines = 12
        p = self.page
        self.start()
        thread = p.locator('aside[aria-label="话题详情"]')
        patch = thread.locator(".review-patch")
        comment = thread.get_by_label("逐行修改意见")
        discuss = thread.get_by_role("button", name=re.compile("讨论"))
        changes = button(thread, "变更")
        close = button(thread, "关闭话题")
        rows = [thread.get_by_title(f"添加修改意见 · chart.ts:{n}", exact=True) for n in (9, 10, 11)]

        def check_context():
            expect(comment).to_have_value("核对第十行")
            expect(rows[1]).to_have_attribute("aria-pressed", "true")
            for part in [close, discuss, button(thread, "执行步骤"), changes, comment,
                         button(thread, "发回修改"), *rows]:
                expect(part).to_be_in_viewport(ratio=.98)
            self.assertGreaterEqual(patch.bounding_box()["height"], 3 * rows[1].bounding_box()["height"])
            self.assertEqual(thread.evaluate("el => [el.scrollTop, el.parentElement.scrollTop]"), [0, 0])

        p.set_viewport_size(dict(width=568, height=540))
        button(p, "查看变更").click()
        rows[1].click()
        comment.fill("核对第十行")
        for width, height in [(568, 540), (568, 541), (568, 539), (600, 559), (600, 560),
                              (600, 561), (320, 568), (390, 640), (568, 320), (480, 320),
                              (568, 567), (568, 568), (568, 569), (639, 560), (640, 560),
                              (844, 719), (844, 720), (844, 721), (667, 375), (844, 390)]:
            with self.subTest(viewport=(width, height)):
                p.set_viewport_size(dict(width=width, height=height))
                check_context()
                discuss.click()
                changes.click()
                check_context()
        close.click()
        self.assertEqual(self.posts, [])

    def test_55_landscape_thread_and_rework(self):
        self.tickets = {"tkt-1": ticket("tkt-1", "ready"), "tkt-2": ticket("tkt-2", "waiting")}
        self.tickets["tkt-2"]["assignments"][0]["latest_report"].update(status="waiting", question="请确认" * 200)
        self.diff_lines = 12
        p = self.page
        self.start()
        thread = p.locator('aside[aria-label="话题详情"]')
        close = button(thread, "关闭话题")

        def chrome_visible():
            expect(close).to_be_in_viewport(ratio=1)
            expect(button(thread, "变更")).to_be_in_viewport(ratio=1)
            self.assertEqual(p.locator("dialog.thread").evaluate("el => el.scrollTop"), 0)

        for width, height in [(844, 390), (667, 375), (568, 320)]:
            with self.subTest(viewport=(width, height)):
                p.set_viewport_size(dict(width=width, height=height))
                button(p.get_by_role("article", name="任务 tkt-2"), "查看话题").click()
                expect(thread.get_by_text("等你回答")).to_be_visible()
                expect(thread.locator(".thread-history")).to_be_visible()
                p.wait_for_function("document.querySelector('.thread-history').scrollTop > 0")
                chrome_visible()
                close.click()
                button(p, "查看变更").click()
                row = thread.get_by_title("添加修改意见 · chart.ts:10")
                row.click()
                comment = thread.get_by_label("逐行修改意见")
                comment.fill("确认这个值")
                send = button(thread, "发回修改")
                expect(send).to_be_enabled()
                chrome_visible()
                expect(row).to_have_attribute("aria-pressed", "true")
                for part in (row, comment, send):
                    expect(part).to_be_in_viewport(ratio=.98)
                patch = thread.locator(".review-patch")
                self.assertGreaterEqual(row.bounding_box()["height"], 44)
                self.assertGreaterEqual(patch.bounding_box()["height"], 3 * row.bounding_box()["height"])
                expect(thread.get_by_title("添加修改意见 · chart.ts:9")).to_be_in_viewport(ratio=.95)
                expect(thread.get_by_title("添加修改意见 · chart.ts:11")).to_be_in_viewport(ratio=.95)
                send.click()
                expect(comment).to_have_count(0)
                self.assertEqual(self.posts[-1][1]["new_line"], 10)
                self.assertEqual(self.posts[-1][1]["comment"], "确认这个值")
                close.click()

    def test_56_narrow_toolbar_with_and_without_tickets(self):
        p = self.page
        for populated in (False, True):
            if populated:
                self.tickets = {"tkt-1": ticket("tkt-1", "ready")}
                button(p, "立即同步").click()
                expect(p.locator(".brief-row")).to_have_count(1)
            else:
                self.start()
            for width in (320, 375, 390):
                p.set_viewport_size(dict(width=width, height=568))
                for step, searching in enumerate((False, True, False)):
                    self.assertEqual(p.evaluate("document.documentElement.scrollWidth"), width)
                    if searching:
                        expect(p.get_by_label("搜索当前视图")).to_be_focused()
                        names = ["关闭搜索"]
                    else:
                        expect(p.locator(".toolbar .brand")).to_be_in_viewport(ratio=1)
                        names = ["打开频道", "搜索", "立即同步", "新建任务"]
                    for name in names:
                        control = button(p, name)
                        expect(control).to_be_in_viewport(ratio=1)
                        rect = control.bounding_box()
                        self.assertGreaterEqual(rect["width"], 44)
                        self.assertGreaterEqual(rect["height"], 44)
                    if searching:
                        button(p, "关闭搜索").tap()
                    elif step == 0:
                        button(p, "搜索").tap()
                button(p, "新建任务").tap()
                expect(self.task).to_be_visible()
                button(p, "关闭新建任务").tap()

    def test_58_resize_dismisses_mobile_navigation_and_moves_focus(self):
        self.start()
        p = self.page
        for collapsed in (False, True):
            button(p, "打开频道").press("Enter")
            expect(button(p, "关闭导航")).to_be_visible()
            p.set_viewport_size(dict(width=1152, height=800))
            expect(p.locator("dialog[open]")).to_have_count(0)
            expect(p.get_by_role("navigation", name="主导航")).to_have_count(0 if collapsed else 1)
            toggle = button(p, "展开导航" if collapsed else "收起导航")
            expect(toggle).to_be_focused()
            expect(toggle).to_be_in_viewport()
            toggle.press("Enter")
            p.set_viewport_size(dict(width=390, height=844))
            expect(button(p, "打开频道")).to_be_focused()
            expect(p.get_by_role("navigation", name="主导航")).to_have_count(0)
        button(p, "打开频道").click()
        button(p, "关闭导航").click()
        expect(button(p, "打开频道")).to_be_focused()

    def test_49_landscape(self):
        self.page.set_viewport_size({"width": 844, "height": 390})
        self.test_49_ticket_editors_across_tabs()


if __name__ == "__main__":
    unittest.main()
