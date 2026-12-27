"""Production UI against a real disposable Nexus. Run after cargo build and npm run build.

python3 tests/browser/comparisons.py [directory-for-screenshots]
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import contextmanager
from urllib.request import urlopen

from playwright.sync_api import expect, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
EXE = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/nexus"
PORT = int(os.getenv("NEXUS_COMPARE_PORT", "18711"))
ADDRESS = f"127.0.0.1:{PORT}"
URL = f"http://{ADDRESS}"
OUTPUT = None


@contextmanager
def server():
    with tempfile.TemporaryDirectory() as directory:
        config = dict(state_dir=directory, worktree_root=directory + "/worktrees", http_addr=ADDRESS,
                      accept_mode="off", max_concurrent_workers=1,
                      feishu=dict(source_id="test", chat_ids=[], bot_name="奈克斯", lark_bin="none"),
                      github=dict(source_id="test", repos=[], bot_login="none", gh_bin="none", followed_pr_threads=[]),
                      repositories={}, allowed_actors=[], allowed_bots=[], proactive_rules=[],
                      router_llm=dict(provider="test", model="test", think_effort="medium", max_turns=1))
        (Path(directory) / "config.json").write_text(json.dumps(config))
        proc = subprocess.Popen([EXE, "start", "--state-dir", directory], cwd=ROOT,
                                env={"HOME": directory, "PATH": directory}, stdout=subprocess.DEVNULL)
        try:
            for _ in range(100):
                assert proc.poll() is None, "Nexus exited"
                try:
                    with urlopen(URL, timeout=1) as response:
                        assert b"/assets/" in response.read(), "Build web/dist first"
                    break
                except OSError:
                    time.sleep(.04)
            else:
                raise RuntimeError("Nexus did not start")
            yield
        finally:
            proc.terminate()
            proc.wait(timeout=5)


def button(root, name):
    return root.get_by_role("button", name=name, exact=True)


def page_for(browser, width, height, errors):
    mobile = width < 800
    context = browser.new_context(viewport={"width": width, "height": height}, device_scale_factor=1,
                                  locale="zh-CN", timezone_id="Asia/Shanghai", reduced_motion="reduce",
                                  has_touch=mobile, is_mobile=mobile)
    page = context.new_page()
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
    page.set_default_timeout(5000)
    page.goto(URL + "/#workspace")
    expect(page.locator(".toolbar")).to_be_visible()
    return page


def ready(page):
    expect(page.locator(".pair-pane iframe")).to_have_count(2)
    for i in range(2):
        frame = page.frame_locator(".pair-pane iframe").nth(i)
        expect(frame.locator("h1")).not_to_be_empty()
    expect(page.locator(".pair-panes")).to_have_attribute("aria-busy", "false")
    expect(page.locator(".pair-panes + [role=alert]")).to_have_count(0)


def shot(page, name):
    if OUTPUT:
        OUTPUT.mkdir(exist_ok=True, parents=True)
        page.screenshot(path=OUTPUT / ("r07-" + name + ".png"))
    print(name, page.viewport_size, flush=True)


def layout(page):
    # Check all visible controls, even below the fold, for clipped labels.
    result = page.evaluate("""() => {
      const dialog = document.querySelector('dialog[open]:last-of-type');
      const scope = dialog || document.documentElement;
      const issues = [];
      const overflow = el => el.scrollWidth > el.clientWidth + 1;
      if (overflow(document.documentElement) || overflow(scope)) issues.push('horizontal scroll');
      for (const el of scope.querySelectorAll('button, a, input, textarea, select')) {
        const r = el.getBoundingClientRect();
        if (el.closest('details:not([open])') || !r.width || !r.height || getComputedStyle(el).visibility === 'hidden') continue;
        if (r.left < -1 || r.right > innerWidth + 1 || (el.tagName === 'BUTTON' && overflow(el))) {
          issues.push('clipped ' + el.outerHTML.slice(0,120));
        }
        const y = r.y + r.height/2, x = r.x + r.width/2;
        if (dialog && y > dialog.getBoundingClientRect().top && y < dialog.getBoundingClientRect().bottom
            && !el.contains(document.elementFromPoint(x, y))) issues.push('covered ' + el.outerHTML.slice(0,120));
      }
      return issues;
    }""")
    assert not result, result


def frame_page(page, i):
    return page.frame_locator(".pair-pane iframe").nth(i)


def compare_size(page, width):
    ready(page)
    # In Chrome the hidden tab can receive its resize on a later frame.
    # Check both documents against the parent, not just one another.
    until = time.monotonic() + 3
    while True:
        sizes = [f.evaluate("() => [innerWidth, innerHeight, document.body.offsetHeight, document.body.scrollWidth]")
                 for f in page.frames[1:]]
        heights = page.locator(".pair-panes iframe").evaluate_all("els => els.map(el => el.clientHeight)")
        if (len(sizes) == 2 and sizes[0][:2] == sizes[1][:2] and heights == [s[1] for s in sizes]
                and all(w == width and h >= body and sw <= w for w, h, body, sw in sizes)):
            print("matched viewports", sizes)
            layout(page)
            return
        assert time.monotonic() < until, (sizes, heights)
        page.wait_for_timeout(40)


def open_tool(page):
    button(page, "双版对照").click()
    ready(page)


def api(path):
    with urlopen(URL + "/api/" + path) as response:
        return json.load(response)


def current():
    return api("comparisons/" + api("comparisons")["items"][0]["id"])["comparison"]


def run(browser):
    errors = []
    note = "用 B 版布局，重试放右边，保留 A 版失败原因那句话"
    choose = "就用这一版，准备 PR"
    abandon = "两版都不满意，直接放弃"
    p = page_for(browser, 1440, 900, errors)
    shot(p, "desktop-entry")
    open_tool(p)
    compare_size(p, 560)
    assert current()["demo"]
    shot(p, "desktop-compare")
    a, b = frame_page(p, 0), frame_page(p, 1)
    button(p, "试用").click()
    button(b, "重试").click()
    expect(p.locator(".pair-pane-title").last).to_have_attribute("aria-pressed", "true")
    expect(b.locator(".status").first).to_have_text("处理中…")
    expect(button(b, "重试")).to_be_disabled()
    expect(b.locator(".status").first).to_have_text("已完成")
    expect(b.locator(".record")).to_have_count(3)
    expect(a.locator(".status").first).to_have_text("未完成")
    button(b, "再试一次").click()
    button(p, "点选修改").click()
    button(p, "手机").click()
    compare_size(p, 352)
    shot(p, "desktop-narrow")
    button(p, "桌面").click()
    compare_size(p, 560)
    button(b, "重试").click()
    expect(p.locator(".pair-anchor")).to_contain_text("重试")
    p.get_by_label("修改意见").fill(note)
    expect(button(p, choose)).to_be_disabled()
    p.locator(".pair-pane-title").first.click()
    expect(p.get_by_label("修改意见")).to_have_value("")
    p.locator(".pair-pane-title").last.click()
    expect(p.get_by_label("修改意见")).to_have_value(note)
    shot(p, "desktop-annotate")
    button(p, "生成修订版").click()
    expect(p.locator(".pair-receipt")).to_contain_text(note)
    compare_size(p, 560)
    expect(a.locator(".reason")).to_have_text("连接超时")
    expect(b.locator(".reason")).to_contain_text("网络连接超时")
    assert button(a, "重试").bounding_box()["width"] > 0
    for idx, frame in enumerate([a, b]):
        assert frame.locator(".action").evaluate("el => el.getBoundingClientRect().x > innerWidth / 2") == bool(idx)
    assert current()["b"][1]["feedback"]["part"] == "action"
    shot(p, "desktop-feedback")
    button(p, "A / B 对照").click()
    expect(p.locator(".pair-pane-title").first).to_contain_text("页顶提醒")
    button(p, choose).click()
    expect(p.locator(".pair-delivery")).to_contain_text("已选 B 版第 2 稿")
    shot(p, "desktop-delivery")
    p.get_by_text("查看交付草稿", exact=True).click()
    expect(p.locator(".pair-delivery details p")).to_contain_text("右侧")
    assert "带入新任务" not in p.locator(".pair-delivery").inner_text()
    with p.expect_download() as download:
        p.get_by_role("link", name="下载获选成品").click()
    with tempfile.TemporaryDirectory() as folder:
        html = Path(folder) / "winner.html"
        download.value.save_as(html)
        file = p.context.new_page()
        file.goto(html.as_uri())
        expect(file.locator(".reason")).to_contain_text("网络连接超时")
        button(file, "重试").click()
        expect(file.locator(".status").first).to_have_text("已完成")
        file.close()
    p.reload()
    open_tool(p)
    expect(p.locator(".pair-delivery")).to_be_visible()
    expect(button(p, choose)).to_have_count(0)
    assert current()["outcome"]["side"] == "B"
    button(p, "关闭双版对照").click()
    print("PASS desktop rehearsal, retry, pin, cross-copy, decision, standalone download, reload")

    mobile = page_for(browser, 390, 844, errors)
    button(mobile, "工具").tap()
    button(mobile.get_by_role("dialog"), "双版对照").tap()
    button(mobile, "重新载入双版示例").tap()
    expect(button(mobile, choose)).to_be_visible()
    compare_size(mobile, 352)
    shot(mobile, "mobile-compare")
    mobile.locator(".pair-pane-title").last.tap()
    compare_size(mobile, 352)
    mb = frame_page(mobile, 1)
    button(mb, "重试").tap()
    expect(mobile.locator(".pair-anchor")).to_contain_text("重试")
    button(mobile, "重试放右边").tap()
    button(mobile, "保留 A 版失败原因").tap()
    button(mobile, "生成修订版").tap()
    expect(mobile.locator(".pair-receipt")).to_contain_text("手机")
    compare_size(mobile, 352)
    assert current()["b"][1]["feedback"]["viewport"] == "mobile"
    mobile.locator(".pair-pane-title").first.tap()
    expect(button(mobile, "回到最新稿")).to_be_visible()
    button(mobile, "回到最新稿").tap()
    expect(mb.locator(".reason")).to_contain_text("网络连接超时")
    shot(mobile, "mobile-feedback")
    button(mobile, abandon).tap()
    button(mobile, "继续比较").tap()
    button(mobile, abandon).tap()
    button(mobile, "确认放弃两版").tap()
    expect(mobile.locator(".pair-abandoned")).to_be_visible()
    assert current()["outcome"] == {"status": "discarded"}
    button(mobile, "记录").tap()
    expect(mobile.locator(".pair-list button")).to_have_count(3)
    mobile.locator(".pair-list button").filter(has_text="已有草稿").tap()
    expect(mobile.locator(".pair-delivery")).to_contain_text("已选 B 版第 2 稿")
    mobile.context.close()
    print("PASS mobile touch, empty demo, chips, before / after, cancel + discard, history")

    button(p, "新建任务").click()
    p.get_by_label("发送新任务").fill("上传失败，给我两版")
    button(p, "给我两版").click()
    expect(p.locator(".pair-create textarea")).to_have_value("上传失败，给我两版")
    p.get_by_text("自定义样例和文案").click()
    p.get_by_label("第一条记录").fill("报价单.pdf")
    p.get_by_label("A 版原因").fill("上传时网络中断，请稍候重试。")
    button(p, "生成两版").click()
    ready(p)
    expect(a.locator("h1")).to_have_text("上传记录")
    expect(b.locator("[data-part=item]")).to_have_text("报价单.pdf")
    assert current()["demo"] is False
    second = page_for(browser, 1024, 768, errors)
    open_tool(second)
    frame_page(second, 1).locator("[data-part=reason]").press("Enter")
    expect(second.locator(".pair-anchor")).to_contain_text("失败原因")
    second.get_by_label("修改意见").fill("保留 A 版失败原因")
    second.once("dialog", lambda d: d.dismiss())
    second.keyboard.press("Escape")
    expect(second.get_by_label("修改意见")).to_have_value("保留 A 版失败原因")
    button(p, "手动调整").click()
    p.get_by_label("按钮文字").fill("重新上传")
    button(p, "生成修订版").click()
    expect(p.locator(".pair-receipt")).to_be_visible()
    expect(button(b, "重新上传")).to_be_visible()
    assert not errors, errors
    with second.expect_response(lambda r: "/api/comparisons/" in r.url and r.request.method == "POST") as response:
        button(second, "生成修订版").click()
    assert response.value.status == 409
    expect(second.get_by_role("alert")).to_contain_text("这份对照已经变了")
    expect(second.get_by_label("修改意见")).to_have_value("保留 A 版失败原因")
    expect(button(second, choose)).to_be_disabled()
    second.once("dialog", lambda d: d.accept())
    button(second, "重新载入").click()
    expect(second.locator(".pair-pane-title").first).to_contain_text("第 2 稿")
    second.context.close()
    assert all("409" in e and "Failed to load resource" in e for e in errors), errors
    errors.clear()
    print("PASS keyboard pin, guard, expected HTTP 409, stale draft preserved, explicit refresh")
    button(p, "放大文字").click()
    button(p, "生成修订版").click()
    expect(p.get_by_label("修订记录")).to_be_visible()
    p.get_by_label("修订记录").select_option("2")
    expect(button(p, choose)).to_be_disabled()
    button(p, "回到最新稿").click()
    button(p, choose).click()
    expect(p.locator(".pair-delivery")).to_contain_text("已选 A 版第 3 稿")
    p.once("dialog", lambda d: d.accept())
    button(p, "带入新任务").click()
    assert "重新上传" in p.get_by_label("发送新任务").input_value()
    button(p, "关闭新建任务").click()
    print("PASS custom task, prompt, data, explicit changes, three versions, one unsent composer draft")
    open_tool(p)
    button(p, "新对照").click()
    p.locator(".pair-create textarea").fill("同步失败" + "VeryLongName" * 18)
    p.get_by_text("自定义样例和文案").click()
    p.get_by_label("第一条记录").fill("FileName" * 9)
    p.get_by_label("按钮文字").fill("重新同步文件")
    p.get_by_label("A 版原因").fill("详细说明" * 24)
    button(p, "生成两版").click()
    compare_size(p, 560)
    button(p, "手机").click()
    compare_size(p, 352)
    for w, h in [(390, 844), (375, 812), (844, 390), (768, 1024)]:
        p.set_viewport_size({"width": w, "height": h})
        compare_size(p, 352)
    print("PASS long prompt, 72-character name, maximum explanation, narrow + landscape layouts")
    button(p, "保留 B 版失败原因").click()
    p.locator(".pair-pane-title").last.click()
    button(p, "放大文字").click()
    button(p, "生成修订版").click()
    button(p, "A / B 对照").click()
    p.locator(".pair-pane-title").first.click()
    expect(button(p, "生成修订版")).to_be_disabled()
    button(p, "用 B 版第 2 稿作参考").click()
    expect(button(p, "生成修订版")).to_be_enabled()
    button(p, "清空修改").click()
    p.reload()
    open_tool(p)
    expect(p.locator(".pair-pane-title").last).to_have_attribute("aria-pressed", "true")
    print("PASS same-window reference change, explicit recheck, last edited side restored")
    state = api("overview?toolchain=false")["state"]
    assert all(not state[k] for k in ["triggers", "tickets", "outbox", "effects"])
    assert not errors, errors
    p.context.close()
    print("PASS no model keys, dispatch, tickets or effects, no unexpected page or console errors")


class Comparisons(unittest.TestCase):
    def test_candidate_comparisons(self):
        with server(), sync_playwright() as client:
            chrome = os.environ.get("CHROME_BIN") or shutil.which("google-chrome") or shutil.which("chromium")
            browser = client.chromium.launch(executable_path=chrome)
            print("Chromium", browser.version, URL)
            try:
                run(browser)
            finally:
                browser.close()


if __name__ == "__main__":
    if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
        OUTPUT = Path(sys.argv.pop(1))
    unittest.main()
