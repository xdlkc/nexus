"""Real signup flows. Build Nexus and web first, then run python3 tests/browser/signup.py.

Optional SIGNUP_ARTIFACTS saves the viewport captures. AXE_PATH points at a local
axe.min.js for WCAG checks. All sheets live in a temporary SQLite database.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tempfile
import time
import unittest
from urllib.request import urlopen

from playwright.sync_api import expect, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/nexus"
ADMIN = "127.0.0.1:18721"
JOIN = "127.0.0.1:18722"
OUT = os.getenv("SIGNUP_ARTIFACTS")
AXE = os.getenv("AXE_PATH")


@contextmanager
def server(directory):
    config = dict(state_dir=directory, worktree_root=directory + "/worktrees", http_addr=ADMIN,
                  accept_mode="off", max_concurrent_workers=1,
                  feishu=dict(source_id="test", chat_ids=[], bot_name="奈克斯", lark_bin="none"),
                  github=dict(source_id="test", repos=[], bot_login="none", gh_bin="none", followed_pr_threads=[]),
                  repositories={}, allowed_actors=[], allowed_bots=[], proactive_rules=[],
                  router_llm=dict(provider="test", model="test", think_effort="medium", max_turns=1))
    Path(directory, "config.json").write_text(json.dumps(config))
    proc = subprocess.Popen([BIN, "start", "--state-dir", directory, "--signup-addr", JOIN],
                            cwd=ROOT, env={"HOME": directory, "PATH": directory})
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError("Nexus exited")
            try:
                with urlopen("http://" + ADMIN + "/", timeout=1) as response:
                    assert b"/assets/" in response.read()
                break
            except OSError:
                time.sleep(.04)
        else:
            raise RuntimeError("Nexus did not start")
        yield
    finally:
        proc.terminate()
        proc.wait(10)


def button(page, name):
    return page.get_by_role("button", name=name, exact=True)


def check(page, name, save=True):
    page.wait_for_timeout(220)
    if OUT and save:
        page.screenshot(path=Path(OUT, "r08-" + name + ".png"))
    problems = page.evaluate("""() => {
      const root = document.querySelector('dialog[open]') || document.documentElement;
      const items = [root, ...root.querySelectorAll('button, input, a, label, section, fieldset, pre, .su-row')];
      const errors = [];
      for (const el of items) {
        let r = el.getBoundingClientRect();
        if (!r.width || !r.height) continue;
        if (r.left < -1 || r.right > innerWidth+1 || el.scrollWidth > el.clientWidth+2 && el.clientWidth > 0)
          errors.push([el.tagName, el.className, el.textContent.slice(0, 20), r.left, r.right, el.scrollWidth, el.clientWidth]);
        if (r.top < 0 || r.bottom >= innerHeight || !el.matches('button, input, a')) continue;
        const x = r.left + r.width / 2, y = r.top + r.height / 2;
        const parent = el.closest('dialog');
        if (parent && (y < parent.getBoundingClientRect().top || y > parent.getBoundingClientRect().bottom)) continue;
        if (!el.contains(document.elementFromPoint(x, y))) errors.push(['blocked', el.className, el.textContent]);
      }
      return errors;
    }""")
    assert not problems, (name, problems)
    if AXE:
        if not page.evaluate("!!window.axe"):
            page.add_script_tag(path=AXE)
        issues = page.evaluate("""async () => (await axe.run({
            runOnly: {type:'tag',values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']}
        })).violations.map(i => [i.id, i.nodes.map(n => [n.target, n.failureSummary])])""")
        assert not issues, (name, issues)
    print("PASS", name, page.viewport_size, flush=True)


def run(browser, directory):
    errors, traffic = [], []

    def page(width=1440, height=900):
        mobile = width <= 600
        ctx = browser.new_context(viewport=dict(width=width, height=height), device_scale_factor=1,
                                  is_mobile=mobile, has_touch=mobile, reduced_motion="reduce",
                                  locale="zh-CN", timezone_id="Asia/Shanghai",
                                  permissions=["clipboard-read", "clipboard-write"])
        ctx.on("weberror", lambda err: errors.append(str(err.error)))
        ctx.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
        ctx.on("request", lambda req: traffic.append(req.url) if JOIN in req.url else None)
        ctx.set_default_timeout(7000)
        return ctx.new_page()

    admin = page()
    admin.goto("http://" + ADMIN + "/#workspace")
    open_tool = button(admin, "报名约齐")
    expect(open_tool).to_be_visible()
    check(admin, "desktop-entry")
    open_tool.click()
    expect(button(admin, "一键演练")).to_be_enabled()
    check(admin, "desktop-start")
    button(admin, "一键演练").click()
    progress = admin.locator(".su-progress")
    expect(progress).to_contain_text("5 / 6")
    slots = admin.locator(".su-slots button")
    expect(slots).to_have_count(6)
    slots.nth(2).click()
    admin.get_by_label("你的称呼").fill("试填同事")
    button(admin, "提交试填").click()
    expect(admin.get_by_text("试填成功")).to_be_visible()
    expect(progress).to_contain_text("5 / 6")
    check(admin, "desktop-trial")
    button(admin, "午休别安排").click()
    expect(slots).to_have_count(4)
    expect(admin.locator(".su-times")).not_to_contain_text("12:30")
    expect(admin.locator(".su-update")).to_contain_text("已移除 2 个时段")
    expect(admin.get_by_label("你的称呼")).to_have_value("试填同事")
    expect(admin.locator(".su-slots [aria-pressed=true]")).to_have_count(1)
    check(admin, "desktop-organizer")
    link = admin.get_by_role("link", name="同事视角")
    url = link.get_attribute("href")
    assert url.startswith("http://" + JOIN + "/join#")
    button(admin, "复制报名链接").click()
    expect(button(admin, "已复制")).to_be_visible()
    assert admin.evaluate("navigator.clipboard.readText()") == url
    with admin.expect_popup() as popup:
        link.click()
    guest = popup.value
    guest.wait_for_load_state()
    expect(guest.locator(".su-slots button")).to_have_count(4)
    guest.locator(".su-slots button").nth(1).click()
    guest.get_by_label("你的称呼").fill("小鹿")
    check(guest, "desktop-participant")
    mobile = page(390, 844)
    mobile.goto(url)
    mobile.locator(".su-slots button").nth(2).click()
    mobile.get_by_label("你的称呼").fill("余晴")
    check(mobile, "mobile-participant")
    button(guest, "确认报名").click()
    expect(button(guest, "取消报名")).to_be_visible()
    guest.reload()
    expect(guest.locator(".su-receipt")).to_contain_text("小鹿")
    expect(mobile.get_by_text("时段或名额有变化", exact=False)).to_be_visible()
    assert "小鹿" not in mobile.locator("body").inner_text()
    expect(progress).to_contain_text("6 / 6")
    expect(progress).to_contain_text("1 人候补")
    button(guest, "取消报名").click()
    button(guest, "确认取消").click()
    expect(guest.get_by_text("已经取消", exact=False)).to_be_visible()
    admin.bring_to_front()
    admin.get_by_role("button", name=re.compile("排期与候补.*邀请")).click()
    expect(admin.locator(".su-offers")).to_contain_text("小满")
    check(admin, "desktop-waitlist")
    button(admin, "复制邀请").click()
    expect(button(admin.locator(".su-offers"), "已复制")).to_be_visible()
    invitation = admin.evaluate("navigator.clipboard.readText()")
    assert "小满" in invitation and url in invitation and ADMIN not in invitation
    button(admin, "确认递补").click()
    expect(progress).to_contain_text("已约齐")
    expect(admin.locator(".su-offers")).to_have_count(0)
    button(admin, "按设备").click()
    expect(admin.locator(".su-group")).to_have_count(2)
    check(admin, "desktop-package")
    button(admin, "复制安排包").click()
    expect(button(admin, "已复制")).to_be_visible()
    package = admin.evaluate("navigator.clipboard.readText()")
    assert "小满" in package and "小鹿" not in package and "【安卓】3 人" in package and "【iOS】3 人" in package
    with admin.expect_download() as dl:
        button(admin, "导出按设备排期表").click()
    csv = dl.value.path().read_text(encoding="utf-8-sig")
    assert len(csv.splitlines()) == 7 and "小满" in csv and "小鹿" not in csv and "12:30" not in csv
    button(admin, "按时段").click()
    expect(admin.locator(".su-group")).to_have_count(4)
    print("PASS demo, local trial, cancellation, promotion, copied package and CSV", flush=True)
    button(admin, "全部报名页").click()
    admin.get_by_label("想约谁", exact=False).fill("下周找两个人测支付，安卓、iOS各一人，每场限1人")
    button(admin, "生成报名页").click()
    expect(progress).to_contain_text("0 / 2")
    expect(link).to_have_count(0)
    admin.get_by_label("一句话改规则").fill("把安卓名额改成 4 个")
    button(admin, "应用修改").click()
    expect(progress).to_contain_text("0 / 5")
    admin.get_by_label("安卓名额", exact=True).fill("1")
    button(admin, "保存规则").click()
    expect(progress).to_contain_text("0 / 2")
    button(admin, "开放报名").click()
    url = link.get_attribute("href")
    guest.goto(url)
    mobile.goto(url)
    expect(guest.locator(".su-slots button")).to_have_count(6)
    mobile.locator(".su-slots button").nth(1).click()
    check(mobile, "mobile-lunch")
    button(admin, "午休别安排").click()
    expect(mobile.get_by_text("时段或名额有变化", exact=False)).to_be_visible()
    expect(guest.locator(".su-slots button")).to_have_count(4)
    expect(mobile.locator(".su-slots button")).to_have_count(4)
    guest.locator(".su-slots button").first.click()
    guest.get_by_label("你的称呼").fill("云初")
    button(guest, "确认报名").click()
    expect(button(guest, "取消报名")).to_be_visible()
    expect(mobile.locator(".su-devices button").first).to_contain_text("已满")
    mobile.locator(".su-devices button").first.click()
    mobile.locator(".su-slots button").first.click()
    mobile.get_by_label("你的称呼").fill("许乔")
    check(mobile, "mobile-waitlist")
    button(mobile, "加入候补").click()
    expect(button(mobile, "取消候补")).to_be_visible()
    expect(progress).to_contain_text("1 人候补")
    button(guest, "取消报名").click()
    button(guest, "确认取消").click()
    expect(mobile.get_by_text("已留位，等组织者确认")).to_be_visible()
    admin.get_by_role("button", name=re.compile("排期与候补.*邀请")).click()
    button(admin, "确认递补").click()
    expect(button(mobile, "取消报名")).to_be_visible()
    mobile.reload()
    expect(mobile.locator(".su-receipt")).to_contain_text("许乔")
    assert "云初" not in mobile.locator("body").inner_text()
    check(mobile, "mobile-receipt")
    print("PASS live edits, independent browsers, waitlist, promotion and reload", flush=True)
    mobile.goto("http://" + ADMIN + "/#workspace")
    mobile.locator(".mobile-nav").get_by_role("button", name="工具").click()
    button(mobile.locator("dialog"), "报名约齐").click()
    mobile.locator(".su-history button").first.click()
    expect(mobile.locator(".su-title")).to_contain_text("支付复测")
    check(mobile, "mobile-organizer")
    button(mobile, "排期与候补").click()
    check(mobile, "mobile-package")
    for width, height in [(375, 812), (844, 390), (768, 1024)]:
        guest.set_viewport_size(dict(width=width, height=height))
        check(guest, "responsive-" + str(width), save=False)
    assert traffic and all("/api/" not in url or url.endswith("/api/join") for url in traffic), traffic
    assert not errors, errors
    with sqlite3.connect(Path(directory, "nexus.db")) as db:
        assert db.execute("SELECT COUNT(*) FROM signup_sheets").fetchone()[0] == 2
        assert "试填同事" not in db.execute("SELECT data FROM signup_sheets WHERE id=1").fetchone()[0]
    print("PASS no console errors, no management APIs on participant origin, SQLite and browser checks", flush=True)


class Signup(unittest.TestCase):
    def test_collaborative_signup(self):
        with tempfile.TemporaryDirectory() as temp, server(temp), sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.getenv("CHROME_BIN") or shutil.which("google-chrome"))
            print("Chrome", browser.version, "axe", bool(AXE), flush=True)
            try:
                run(browser, temp)
            finally:
                browser.close()


if __name__ == "__main__":
    unittest.main()
