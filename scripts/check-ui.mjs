import assert from "node:assert/strict";
import { mkdir, rm } from "node:fs/promises";
import { preview } from "vite";
import { chromium } from "playwright-core";
import { installDemo } from "./ui-fixture.mjs";

const output = "test-results/ui";
await mkdir(output, { recursive: true });
const server = await preview({ preview: { host: "127.0.0.1", port: 0, strictPort: false } });
let browser;
try {
  browser = await chromium.launch(process.env.UI_BROWSER_PATH
    ? { executablePath: process.env.UI_BROWSER_PATH }
    : { channel: process.platform === "win32" ? "msedge" : "chrome" });
  for (const [width, height] of [[720, 560], [1024, 680], [1280, 800]]) {
    const failure = output + "/" + width + "-failure.png";
    await rm(failure, { force: true });
    const page = await browser.newPage({ viewport: { width, height }, timezoneId: "Asia/Shanghai", reducedMotion: "reduce" });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    page.setDefaultTimeout(6000);
    const url = server.resolvedUrls.local[0];
    await page.route("**/*", route => route.request().url().startsWith(url) ? route.continue() : route.abort());
    await page.clock.setFixedTime(new Date("2026-12-26T10:15:00+08:00"));
    await page.addInitScript(installDemo);
    const el = selector => page.locator(selector);
    const nav = id => el('[aria-controls="view-' + id + '"]').click();
    const press = key => page.keyboard.press(key);
    const button = name => page.getByRole("button", { name, exact: true });
    const check = async (name, selector) => {
      const target = el(selector).first();
      await target.waitFor();
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({ path: output + "/" + width + "-" + name + ".png", animations: "disabled" });
      const problems = await target.evaluate(node => {
        const failures = [];
        for (const box of [document.documentElement, document.querySelector(".shell-main"), node.closest('dialog,[role="dialog"]')]) {
          if (box && box.scrollWidth > box.clientWidth + 1) failures.push("横向溢出 " + box.className);
        }
        const rect = node.getBoundingClientRect();
        const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
        if (!node.contains(document.elementFromPoint(x, y))) failures.push("操作目标被遮挡或越界");
        return failures;
      });
      assert.deepEqual([...errors, ...problems], [], width + " / " + name + " / " + selector);
    };
    async function checkMember(name, selector) {
      await check(name, selector);
      const figures = el(".pet-dock .pet-stage:visible:not([data-no-space]), #view-membership .ma-art img:visible");
      assert.equal(await figures.count(), 1, name + " 应只有一个玥玥");
      const rail = el(".pet-stage[data-rail]:visible");
      if (await rail.count()) {
        const box = await rail.boundingBox();
        assert.ok(box.width <= 40 && box.height > 40 && box.height <= 64);
        await rail.click({ trial: true });
      }
    }
    try {
      await page.goto(url);
      await el(".replay-summary").waitFor();
      await check("replay", '[aria-label="上一条"]');
      assert.equal(await page.evaluate(() => window.panelActions ?? 0), 0);
      await button("上一条").click();
      await el(".replay-value strong.warn").waitFor();
      await button("今日计划").click();
      await check("plan", ".task-name");
      assert.equal(await page.evaluate(() => window.panelActions), 1);
      const agenda = el(".schedule-board .agenda-open");
      async function openAgenda() {
        assert.equal(await agenda.innerText(), "今日时间表");
        assert.ok(await agenda.evaluate(node => parseFloat(getComputedStyle(node).fontSize) >= 12 && node.scrollWidth <= node.clientWidth));
        await agenda.click();
        await el('.plan-drawer[aria-label="今日时间表"]').waitFor();
        assert.deepEqual(await el(".agenda-row b").allTextContents(), ["08:30", "12:30", "20:00"]);
        await press("Escape");
        await el(".plan-drawer").waitFor({ state: "hidden" });
      }
      const board = await el(".schedule-board").boundingBox();
      const plot = await el(".day-plot").boundingBox();
      const figure = await el(".pet-stage.is-anchored").boundingBox();
      assert.ok(board.height <= 205 && plot.x + plot.width <= figure.x, "时间轴与玥玥应并排显示");
      await openAgenda();
      await el(".timeline-toggle").click();
      await check("compact", ".agenda-open");
      await openAgenda();
      await el(".timeline-toggle").click();
      await el(".pet-stage").click();
      await check("chat", ".yue-compose textarea");
      await press("Escape");
      await el(".task-menu-trigger").click();
      await check("menu", ".task-row-menu button");
      await page.getByText("编辑任务", { exact: true }).click();
      await check("edit", ".drawer-title button");
      await press("Escape");
      await button("新建任务").click();
      const step = '.ed-grid:not(.recent) .ed-tile[data-kind="zepp-step"]';
      await check("create", step);
      await el(step).click();
      await check("step", ".create-advanced");
      await el(".create-advanced").click();
      await check("advanced", ".create-back");
      await press("Escape");
      await el(".create-advanced:focus").waitFor();
      await press("Escape");
      await button("新建任务").and(el(":focus")).waitFor();
      await button("新建任务").click();
      await el(step).click();
      const times = () => el(".time-chip input").evaluateAll(inputs => inputs.map(input => input.value));
      const before = await times();
      assert.ok(before.length >= 6);
      await el(".time-chip input").first().evaluate(input => {
        const clipboardData = new DataTransfer();
        clipboardData.setData("text/plain", "09:15");
        input.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
      });
      assert.deepEqual(await times(), ["09", "15", ...before.slice(2)]);
      await button("批量编辑").click();
      await press("Escape");
      await el(".create-time button:focus").waitFor();
      await el('[aria-label="步数预设"]').selectOption("segments");
      await el(".create-line").getByText("自定义", { exact: true }).click();
      await el('.zepp-fields input[value="segments"]:checked').waitFor({ state: "attached" });
      await check("segments", ".create-back");
      const scroller = el(".ed-body:has(.zepp-fields)");
      await scroller.evaluate(node => { node.scrollTop = node.scrollHeight; });
      if (width === 720) assert.ok(await scroller.evaluate(node => node.scrollTop > 0));
      await check("segments-end", ".ed-box footer .btn-primary");
      await page.reload();
      await nav("accounts");
      await button("修改密码").click();
      assert.equal(await el('.account summary[title="更多操作"]:visible').count(), 0);
      await check("password", ".account-password-editor input");
      await press("Escape");
      await button("修改密码").and(el(":focus")).waitFor();
      await page.goto(url + "?daily-accounts");
      await nav("accounts");
      const authorizationRow = name => el(".account-list .workspace-assets").filter({ has: page.locator("summary").getByText(name, { exact: true }) });
      const work = authorizationRow("WorkBuddy");
      await work.getByText("1,234", { exact: true }).waitFor();
      assert.match(await work.locator("summary").innerText(), /今日获得[\s\S]*100 积分[\s\S]*剩余积分/);
      assert.match(await el(".account-list .agent-metrics").innerText(), /累计使用[\s\S]*\$4\.00[\s\S]*\$8\.00/);
      const international = authorizationRow("WorkBuddy 国际版");
      await international.getByText("今日已签到", { exact: true }).waitFor();
      assert.doesNotMatch(await international.locator("summary").innerText(), /余额|剩余积分|今日获得/);
      const star = authorizationRow("星驰 API");
      assert.match(await star.locator("summary").innerText(), /今日获得[\s\S]*\+15 额度/);
      assert.match(await star.locator("summary").innerText(), /3,292\.06 额度/);
      const model = authorizationRow("魔搭 ModelScope");
      assert.match(await model.locator("summary").innerText(), /200 魔粒[\s\S]*150 魔粒/);
      await work.locator("summary").scrollIntoViewIfNeeded();
      await check("daily-accounts", ".account-list .workspace-assets summary");
      await work.locator("summary").click();
      await work.getByRole("button", { name: "刷新余额" }).click();
      await work.getByText("余额已更新").waitFor();
      await work.getByText("998.35", { exact: true }).waitFor();
      const detail = work.getByRole("button", { name: "执行明细" });
      await detail.scrollIntoViewIfNeeded();
      await check("daily-account-detail", ".account-list .workspace-assets details[open] .workspace-detail .btn");
      await detail.click();
      await el("#run-daily-workbuddy").waitFor();
      await page.goto(url);
      await nav("logs");
      await el(".filter-toggle").click();
      await page.getByText("导出与管理", { exact: true }).click();
      await el(".workspace-export[open] button").first().click({ trial: true });
      await check("logs", ".filter-toggle");
      await press("Escape");
      await el(".workspace-export:not([open]) summary:focus").waitFor();
      await el(".log-overview").first().click();
      await check("log-detail", ".log-overview");
      await nav("cloud");
      await button("同步本机计划").click();
      await check("cloud-error", "#view-cloud [role=alert]");
      assert.doesNotMatch(await el("#view-cloud").innerText(), /同步完成/);
      await page.getByRole("button", { name: /会员中心/ }).first().click();
      await checkMember("membership", ".ma-hero .ma-main");
      await button("邀请有礼").click();
      await checkMember("invite", ".membership-referral .ma-main");
      await button("管理").click();
      await check("admin", ".cloud-admin-nav button");
      await el(".install-stats summary").click();
      assert.equal(await el(".install-series button").count(), 7);
      await el(".install-stats select").selectOption("30");
      assert.equal(await el(".install-series button").count(), 30);
      await el(".install-series button").first().click();
      assert.match(await el(".install-stats output").innerText(), /2026-11-27 · 1$/);
      await el(".install-stats").scrollIntoViewIfNeeded();
      await check("install-stats", ".install-stats");
      await el(".install-stats summary").click();
      await el('.cloud-admin-nav [aria-controls="cloud-admin-membership"]').click();
      await button("额度与设置").click();
      const settings = el('.trial-admin input[name="daily_slots"]');
      await settings.scrollIntoViewIfNeeded();
      await check("trial-admin", '.trial-admin input[name="daily_slots"]');
      await settings.fill("12");
      page.once("dialog", dialog => dialog.accept());
      await button("确认启用新策略").click();
      await el(".trial-metrics").waitFor();
      assert.match(await el(".trial-admin").innerText(), /0 \/ 12/);
      await el(".cloud-admin-nav button").first().focus();
      await press("End");
      await el(".cloud-admin-nav button:last-child:focus").waitFor();
      await press("Enter");
      await el('.cloud-admin-nav button:last-child[aria-selected=true]:focus').waitFor();
      await nav("settings");
      await el('.settings-directory-item[aria-label="AI 与隐私"]').click();
      await check("ai", ".ai-panel summary");
      await el('.settings-directory-item[aria-label="关于与更新"]').click();
      await el(".about-toggle").click();
      await check("about", ".about-toggle");
      await el("#changelog-history").focus();
      await press("Escape");
      await el('.about-toggle[aria-expanded=false]:focus').waitFor();
      await el(".settings-back").click();
      await nav("plan");
      await el(".shell-theme-toggle").click();
      await check("dark-plan", '[data-theme=dark] .task-name');
      await button("新建任务").click();
      await el(step).click();
      await check("dark-step", ".create-advanced");
      await press("Escape");
      await nav("logs");
      await check("dark-logs", ".log-overview");
      await page.goto(url + "?empty");
      await check("empty", ".task-list .empty .btn");
      for (const name of ["AI 签到", "步数同步", "手动提醒"]) {
        await button(name).click();
        await el("#task-create-title").waitFor();
        await press("Escape");
        await el(".trial-shortcuts").waitFor();
      }
      await button("新建任务").click();
      await el(".ed-find input:focus").waitFor();
      assert.equal(await el(".task-list .empty").isVisible(), false);
      await press("Escape");
      await button("新建任务").and(el(":focus")).waitFor();
      await nav("accounts");
      await check("empty-accounts", "#view-accounts .account-empty .btn-primary");
      await nav("logs");
      await check("empty-logs", "#view-logs .empty strong");
      await nav("cloud");
      await check("offline", '#view-cloud input[type=email]');
      await button("注册新账号").click();
      await check("trial-register", ".trial-intro");
      assert.match(await el(".trial-intro").innerText(), /免费体验 7 天/);
      assert.equal(await el(".cloud-terms-doc").first().getAttribute("open"), null);
      for (const state of ["eligible", "active", "expired", "full"]) {
        await page.goto(url + "?trial=" + state);
        await el(".trial-entry").click();
        await check("trial-" + state, ".trial-strip strong");
        if (state === "eligible") {
          await button("新建云端任务").click();
          await el('.ed-location button[aria-pressed="true"]').waitFor();
          assert.equal(await el('.ed-location button[aria-pressed="true"]').innerText(), "云端");
          await press("Escape");
        } else if (state === "expired") {
          page.once("dialog", dialog => dialog.dismiss());
          await button("全部切回本地").click();
          await button("全部切回本地").waitFor();
        } else if (state === "full") {
          assert.equal(await button("新建云端任务").count(), 0);
        }
      }
      // 静态截图会跳过退场与中间帧，单独检查真实动画、连续反向操作及 portal。
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await page.goto(url);
      await el(".task-name").waitFor();
      await button("今日计划").click();
      await agenda.waitFor();
      await page.evaluate(() => {
        window.transitions = [];
        const animate = Element.prototype.animate;
        Element.prototype.animate = function (frames, options) {
          const effect = animate.call(this, frames, options);
          window.transitions.push([this.classList[0], frames[0]?.translate, options.duration]);
          return effect;
        };
      });
      const toggle = el(".timeline-toggle");
      await toggle.evaluate(async button => {
        for (let i = 0; i < 4; i++) {
          button.click();
          await new Promise(requestAnimationFrame);
        }
      });
      await page.waitForFunction(() => !document.querySelector(".schedule-board").getAnimations().length);
      assert.equal(await toggle.getAttribute("aria-expanded"), "true");
      assert.ok(await page.evaluate(() => window.transitions.some(([name]) => name === "schedule-board")));
      await openAgenda();
      await agenda.and(el(":focus")).waitFor();
      await button("新建任务").click();
      await el(step).click();
      await el(".create-advanced").click();
      await press("Escape");
      await el(".create-advanced:focus").waitFor();
      await press("Escape");
      await button("新建任务").and(el(":focus")).waitFor();
      const transitions = await page.evaluate(() => window.transitions);
      assert.ok(transitions.some(([name,, ms]) => name === "plan-drawer" && ms === 140));
      assert.ok(transitions.some(([name,, ms]) => name === "ed-box" && ms === 140));
      for (const x of ["12px 0", "-12px 0"]) assert.ok(transitions.some(([name, dx]) => name === "ed-body" && dx === x));
      await nav("settings");
      await el("#motion").evaluate(input => input.click());
      await el(".settings-back").click();
      await button("新建任务").click();
      await el(step).click();
      assert.equal(await el(".ed-box").evaluate(box => box.getAnimations({ subtree: true }).length), 0);
      await press("Escape");
      await button("新建任务").and(el(":focus")).waitFor();
      await nav("settings");
      await el("#motion").evaluate(input => input.click());
      assert.deepEqual(errors, []);
      if (width === 1280) {
        // 静态截图无法发现走近动作截断关切，或换页时残留上一页的画布。
        await page.goto(url);
        await el(".task-name").waitFor();
        await nav("accounts");
        const dock = el(".pet-dock");
        await dock.locator('canvas[data-clip="tilt"]').waitFor();
        const previous = await dock.locator("canvas").elementHandle();
        await nav("logs");
        assert.equal(await previous.evaluate(node => node.isConnected), false);
        await dock.locator('canvas[data-clip="concern"]').waitFor();
        assert.equal(await dock.locator("canvas").count(), 1);
        await page.screenshot({ path: output + "/1280-concern.png" });
        await dock.locator("video").evaluate(video => new Promise((resolve, reject) => {
          const timeout = setTimeout(() => reject(new Error("关切未完整播放")), 6000);
          video.addEventListener("ended", () => { clearTimeout(timeout); resolve(); }, { once: true });
        }));
        await dock.locator('canvas[data-clip="idle"]').waitFor();
        await nav("settings");
        await el(".settings-back").click();
        await nav("accounts");
        await nav("logs");
        await dock.locator("canvas[data-front]").waitFor();
        assert.equal(await dock.locator("canvas").count(), 1);
        assert.deepEqual(errors, []);
      }
      console.log(width + "×" + height + " 通过");
    } catch (error) {
      await page.screenshot({ path: failure });
      throw error;
    } finally {
      await page.close();
    }
  }
  console.log("演示数据截图已保存至 " + output);
} finally {
  await browser?.close();
  await server.close();
}
