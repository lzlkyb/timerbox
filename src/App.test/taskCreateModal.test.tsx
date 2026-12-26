import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  click,
  chooseCreateSite,
  config,
  cloudState,
  host,
  input,
  mocks,
  mount,
  press,
  settle,
  setupAppTest,
  toast,
  type,
  selectSoftware,
} from "./harness";

setupAppTest();

function dialog() {
  return host.querySelector<HTMLElement>('[role="dialog"]');
}

async function escapeKey() {
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await settle();
}

describe("新建任务弹窗", () => {
  it("时间批量编辑同步预览，合并重复时间，删除后可重填", async () => {
    backend.config = config({ tasks: [], accounts: [{ id: "one", user: "13900001234", password: "", enabled: true }] });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const card = dialog()!;
    expect(card.querySelectorAll(".time-chip")).toHaveLength(3);
    expect(card.querySelector("textarea, .zepp-fields, .create-name")).toBeNull();
    expect(card.querySelector(".create-preview")?.textContent).toContain("3 次 / 天");
    await click("批量编辑");
    const times = input(".create-time textarea");
    await type(times, "25:00");
    expect(button("创建任务")?.disabled).toBe(true);
    expect(card.querySelector(".create-preview")?.textContent).toContain("请设置执行时间");
    await type(times, "9:30 9:30");
    await click("完成编辑");
    expect(input('[aria-label="时点 1 分钟"]').value).toBe('30');
    expect(card.querySelector(".create-preview strong")?.textContent).toBe("09:30");
    await press(card.querySelector(".time-chip-x"), "删除时点");
    expect(button("创建任务")?.disabled).toBe(true);
    await type(input(".create-time textarea"), "19:15");
    await click("创建任务");
    expect(argsOf("add_zepp_tasks")).toMatchObject({ plan: { schedule: { times: ["19:15"] } } });
  });

  it("直接修改时分，自定义返回保留目标与星期，重复切换不残留面板", async () => {
    backend.config = config({ tasks: [], accounts: [{ id: "one", user: "13900001234", password: "", enabled: true }] });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await type(input('.create-targets input[aria-label="最少步数"]'), "15000");
    await type(input('[aria-label="时点 3 小时"]'), "20");
    await type(input('[aria-label="时点 3 分钟"]'), "30");
    await click("工作日");
    await click("自定义");
    expect(dialog()?.querySelector("fieldset")?.hidden).toBe(true);
    await type(input('.zepp-fields input[aria-label="最多步数"]'), "23000");
    await click("返回任务");
    expect(dialog()?.querySelectorAll(".create-preview")).toHaveLength(1);
    expect(dialog()?.querySelectorAll(".create-time")).toHaveLength(1);
    await click("创建任务");
    expect(argsOf("add_zepp_tasks")).toMatchObject({ plan: {
      zepp: { min_step: 15000, max_step: 23000 },
      schedule: { times: ["08:30", "12:39", "20:30"], weekdays: [1, 2, 3, 4, 5] },
    } });
  });

  it("提醒切到后台携带排期，已有后台草稿不会被再次覆盖", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("manual-checkin");
    await click("工作日");
    await click("更多设置");
    await type(input(".create-name input"), "晚间提醒");
    await click("15 分钟");
    await click("返回任务");
    await click("切换到 WorkBuddy 后台签到");
    expect(dialog()?.querySelector(".create-preview")?.textContent).toContain("工作日");
    await click("周末");
    await click("手动提醒");
    await click("切换到 WorkBuddy 后台签到");
    await click("登录 WorkBuddy");
    await settle();
    expect(argsOf("commit_workbuddy_login")).toMatchObject({ plan: {
      name: "晚间提醒", schedule: { weekdays: [0, 6], jitter_mins: 15 },
    } });
  });

  it("更换授权平台清除凭据，进入更多设置再返回不会清除", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("daily-checkin");
    await chooseCreateSite("agentrouter");
    await type(input('input[name="password"]'), "example");
    await click("更多设置");
    await click("返回任务");
    expect(input('input[name="password"]').value).toBe("example");
    await chooseCreateSite("agentrouter-claim");
    expect(input('input[name="password"]').value).toBe("");
    expect(dialog()?.querySelector(".create-preview")?.textContent).toContain("未到账才登录领取");
  });

  it("仅展开高级选项不会被当作未保存的修改", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await act(async () => { host.querySelector<HTMLButtonElement>(".create-advanced")!.click(); });
    await escapeKey();
    expect(dialog()?.querySelector(".create-rules")).toBeNull();
    await escapeKey();
    expect(dialog()).toBeNull();
    expect(host.querySelector(".task-unsaved-dialog")).toBeNull();
  });

  it("输入后恢复原值不会多弹一次未保存提示", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await press(host.querySelector(".create-advanced"), "更多设置");
    const name = input(".create-name input");
    await type(name, "临时名称");
    await type(name, "");
    await act(async () => { host.querySelector<HTMLElement>(".create-overlay")!.click(); });
    expect(dialog()).toBeNull();
    expect(host.querySelector(".task-unsaved-dialog")).toBeNull();
  });

  it("有输入时关闭需确认，继续编辑保留内容，放弃创建不落盘", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await press(host.querySelector(".create-advanced"), "更多设置");
    await type(input(".create-name input"), "未完成的任务");
    await click("取消");
    expect(host.querySelector(".task-unsaved-dialog")?.textContent).toContain("尚有未保存的新任务");
    await click("继续编辑");
    expect(input(".create-name input").value).toBe("未完成的任务");
    await act(async () => { host.querySelector<HTMLElement>(".create-overlay")!.click(); });
    await click("放弃创建");
    expect(dialog()).toBeNull();
    expect(calls("add_zepp_tasks")).toHaveLength(0);
  });

  it("未命名时填写授权信息也有关闭保护", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("daily-checkin");
    await chooseCreateSite("agentrouter");
    await type(input('input[name="alias"]'), "主号");
    await escapeKey();
    expect(host.querySelector(".task-unsaved-dialog")).not.toBeNull();
    await click("继续编辑");
    expect(input('input[name="alias"]').value).toBe("主号");
  });

  it.each([true, false])("打开目录可直接搜索，返回命中原卡片，关闭回到新建入口（空列表 %s）", async (empty) => {
    if (empty) backend.config = config({ tasks: [] });
    await mount();
    expect(dialog()).toBeNull();
    const opener = button("新建任务")!;
    opener.focus();
    await click("新建任务");

    const card = dialog();
    expect(card).not.toBeNull();
    expect(card!.getAttribute("aria-modal")).toBe("true");
    expect(card!.getAttribute("aria-labelledby")).toBe("task-create-title");
    expect(host.querySelector("#task-create-title")?.textContent).toBe("新建任务");
    expect(document.activeElement).toBe(input(".ed-find input"));
    const tile = card!.querySelector<HTMLButtonElement>('.ed-grid:not(.recent) [value="zepp"]')!;
    tile.focus();
    await press(tile, "刷步");
    expect(document.activeElement).toBe(input(".account-pick input"));
    await press(card!.querySelector('button[aria-label="返回"]'), "返回目录");
    expect(document.activeElement).toBe(card!.querySelector('.ed-grid:not(.recent) [value="zepp"]'));
    await escapeKey();
    expect(document.activeElement).toBe(opener);
  });

  it("预览、子页逐层退出，按 Esc 或点击返回后聚焦原入口", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const custom = button("自定义")!;
    custom.focus();
    await click("自定义");
    expect(document.activeElement).toBe(host.querySelector(".create-back"));
    const preview = host.querySelector<HTMLButtonElement>(".ed-strip")!;
    await press(preview, "执行预览");
    expect(document.activeElement).toBe(preview);
    expect(preview.getAttribute("aria-expanded")).toBe("true");
    await escapeKey();
    expect(preview.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(preview);
    await escapeKey();
    expect(document.activeElement).toBe(custom);
    button("更多设置")!.focus();
    await click("更多设置");
    await click("返回任务");
    expect(document.activeElement).toBe(button("更多设置"));
  });

  it("取消未保存确认回到原控件，放弃创建回到最初入口", async () => {
    await mount();
    const opener = button("新建任务")!;
    opener.focus();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await click("更多设置");
    const name = input(".create-name input");
    name.focus();
    await type(name, "暂存");
    const cancel = dialog()!.querySelector<HTMLButtonElement>(".create-cancel")!;
    cancel.focus();
    await press(cancel, "取消");
    expect(document.activeElement).toBe(button("继续编辑"));
    await act(async () => {
      host.querySelector("dialog[open]")!.dispatchEvent(new Event("cancel", { cancelable: true }));
    });
    expect(document.activeElement).toBe(cancel);
    await click("取消");
    await click("放弃创建");
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("输入法和子控件已消费的 Esc 不会关闭新建任务", async () => {
    await mount();
    await click("新建任务");
    const search = input(".ed-find input");
    await act(async () => {
      search.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Escape", isComposing: true }));
    });
    expect(dialog()).not.toBeNull();
    search.addEventListener("keydown", (event) => event.preventDefault(), { once: true });
    await act(async () => {
      search.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Escape" }));
    });
    expect(dialog()).not.toBeNull();
  });

  it("Tab 在新建弹窗内循环，云端确认接管键盘，取消回到提交按钮", async () => {
    backend.cloud = cloudState({ paired: true, logged_in: true });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await press(host.querySelector(".ed-location button:last-child"), "云端");
    const first = dialog()!.querySelector<HTMLButtonElement>('button[aria-label="返回"]')!;
    const submit = button("创建任务")!;
    for (const el of [first, submit]) vi.spyOn(el, "getClientRects").mockReturnValue({ length: 1 } as DOMRectList);
    first.focus();
    first.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, shiftKey: true }));
    expect(document.activeElement).toBe(submit);
    submit.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    expect(document.activeElement).toBe(first);
    submit.focus();
    await click("创建任务");
    const cancel = host.querySelector<HTMLButtonElement>("dialog[open] .btn-ghost")!;
    expect(document.activeElement).toBe(cancel);
    cancel.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    expect(document.activeElement).toBe(cancel);
    await press(cancel, "取消创建云端任务");
    expect(document.activeElement).toBe(submit);
    expect(calls("check_cloud_quota")).toHaveLength(0);
  });

  it("Esc 关闭，点遮罩关闭，点弹窗内容不关闭", async () => {
    await mount();
    await click("新建任务");

    await escapeKey();
    expect(dialog()).toBeNull();

    await click("新建任务");
    await act(async () => {
      host.querySelector<HTMLElement>(".create-card")!.click();
    });
    await settle();
    expect(dialog(), "点卡片内部不该关").not.toBeNull();

    await act(async () => {
      host.querySelector<HTMLElement>(".modal-overlay")!.click();
    });
    await settle();
    expect(dialog()).toBeNull();
  });

  it("提交成功后弹窗关闭，列表里出现新任务", async () => {
    await mount();
    await click("新建任务");
    await selectSoftware("manual-checkin");
    await click("创建提醒");

    expect(host.querySelector(".modal-overlay")).toBeNull();
    expect(host.textContent).toContain("签到提醒");
  });

  it("提交进行中按 Esc 和点遮罩都关不掉，完成后自动消失", async () => {
    let resolveBind!: () => void;
    const pending = new Promise<void>((resolve) => {
      resolveBind = resolve;
    });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "bind_daily_login") await pending;
      return answer(name, args);
    });

    await mount();
    await click("新建任务");
    await selectSoftware("daily-checkin");
    // 用账号密码直连（AgentRouter）：WorkBuddy 与星驰都改走一键登录流程，
    // 这里要测的是「提交中锁住弹窗」
    await chooseCreateSite("agentrouter");
    await type(input('input[name="alias"]'), "主号");
    await type(input('input[name="login"]'), "me@example.org");
    await type(input('input[name="password"]'), "pw-1");
    await click("验证并创建任务");

    expect(dialog()).not.toBeNull();
    expect(button("正在验证…")?.disabled).toBe(true);

    await escapeKey();
    expect(dialog(), "提交中 Esc 不关闭").not.toBeNull();

    await act(async () => {
      host.querySelector<HTMLElement>(".modal-overlay")!.click();
    });
    await settle();
    expect(dialog(), "提交中点遮罩不关闭").not.toBeNull();

    await act(async () => {
      resolveBind();
    });
    await settle();
    expect(dialog()).toBeNull();
  });

  it("魔搭显示专用令牌标签，并可打开访问令牌页", async () => {
    mocks.openUrl.mockResolvedValue(undefined);
    await mount();
    await click("新建任务");
    await selectSoftware("daily-checkin");
    await chooseCreateSite("modelscope");
    expect(dialog()!.textContent).toContain("魔搭访问令牌");
    expect(dialog()!.textContent).not.toContain("星驰面板访问令牌");
    await click("去魔搭创建访问令牌");
    expect(mocks.openUrl).toHaveBeenCalledWith("https://www.modelscope.cn/my/myaccesstoken");
  });

  it("多个启用账号：多选后按账号各建一条刷步任务", async () => {
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
        { id: "acc-3", user: "13700003333", password: "pw", enabled: false },
      ],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const form = host.querySelector('[role="dialog"] form')!;
    const picks = [...form.querySelectorAll<HTMLInputElement>(".account-pick input")];
    expect(picks).toHaveLength(2);
    expect(picks.every((p) => !p.checked)).toBe(true);
    expect(button("创建任务")?.disabled).toBe(true);
    expect(form.textContent).toContain("138***1111");
    expect(form.textContent).not.toContain("137***3333");

    for (const pick of picks) {
      await act(async () => { pick.click(); });
    }
    await press(host.querySelector(".create-advanced"), "更多设置");
    await type(input(".create-name input"), "晚间刷步");
    await click("返回任务");
    expect(button("创建 2 条任务")?.disabled).toBe(false);
    await click("创建 2 条任务");

    expect(calls("add_task")).toHaveLength(0);
    expect(argsOf("add_zepp_tasks")).toMatchObject({
      name: "晚间刷步",
      plan: {
        schedule: { times: ["08:30", "12:39", "22:49"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 10 },
        account_ids: ["acc-1", "acc-2"],
        zepp: { step_mode: "range", min_step: 18000, max_step: 25000, verify: true, auto_bind: true },
      },
    });
    expect(backend.config.tasks.map((t) => t.id)).toEqual(["zepp-step-1", "zepp-step-2"]);
    expect(toast()).toContain("已添加 2 条刷步任务，每个账号一条");
  });

  it("只有一个启用账号时默认勾选，直接创建一条绑定该账号的任务", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const pick = host.querySelector<HTMLInputElement>(".account-pick input")!;
    expect(pick.checked).toBe(true);
    expect(button("创建任务")?.disabled).toBe(false);
    await click("创建任务");
    expect(argsOf("add_zepp_tasks")).toMatchObject({
      plan: { account_ids: ["acc-1"] },
    });
    expect(toast()).toContain("已添加「刷步」任务");
  });

  it("首次刷步可展开准备步骤，创建成功后不再提示首次设置", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const form = host.querySelector('[role="dialog"] form')!;
    expect(form.querySelector(".zepp-steps")).toBeNull();
    await click("首次刷步前准备");
    expect(form.querySelector(".zepp-steps")).not.toBeNull();
    expect(form.textContent).toContain("注册 Zepp Life 账号");
    expect(form.textContent).toContain("我的 → 第三方接入 → 微信");
    expect(form.textContent).toContain("软件自动");
    expect(form.textContent).toContain("步数写入成功但微信没收到？多半是第 2 步没做。");
    await act(async () => { form.querySelector<HTMLInputElement>('input[aria-label="注册 Zepp Life 账号"]')!.click(); });
    await act(async () => { form.querySelector<HTMLInputElement>('input[aria-label="绑定微信运动"]')!.click(); });
    await click("返回任务");
    await click("创建任务");
    expect(localStorage.getItem("timerbox.zeppStepsAck")).toBe("1");

    await click("新建任务");
    await selectSoftware("zepp-step");
    const again = host.querySelector('[role="dialog"] form')!;
    expect(again.querySelector(".zepp-steps")).toBeNull();
    const toggle = again.querySelector<HTMLButtonElement>(".zepp-guide-toggle")!;
    expect(toggle.textContent).toBe("刷步前准备");
    await act(async () => { toggle.click(); });
    expect(again.querySelector(".zepp-steps")).not.toBeNull();
  });

  it("已确认过引导时新建刷步任务只露一行入口", async () => {
    localStorage.setItem("timerbox.zeppStepsAck", "1");
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const form = host.querySelector('[role="dialog"] form')!;
    expect(form.querySelector(".zepp-steps")).toBeNull();
    expect(form.querySelector(".zepp-guide-toggle")).not.toBeNull();
  });

  it("没有启用账号时不显示刷步引导", async () => {
    backend.config = config({ accounts: [], tasks: [] });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const form = host.querySelector('[role="dialog"] form')!;
    expect(form.querySelector(".zepp-steps")).toBeNull();
    expect(form.querySelector(".zepp-guide-toggle")).toBeNull();
    expect(form.textContent).toContain("还没有启用的 Zepp Life 账号");
  });
});

describe('按软件创建并选择位置',()=>{
  it('搜索软件，未配对时只在提交云端计划时要求登录，本机创建无需登录',async()=>{
    backend.config=config({tasks:[]});
    await mount();
    await click('新建任务');
    await type(input('.ed-find input'),'刷步');
    expect(host.querySelectorAll('.ed-tile')).toHaveLength(1);
    await selectSoftware('zepp-step');
    await press(host.querySelector('.ed-location button:last-child'),'云端');
    expect(host.querySelector('[aria-label="登录云端"]')).toBeNull();
    const submit = button('创建任务')!;
    submit.focus();
    await click('创建任务');
    expect(host.querySelector('[aria-label="登录云端"]')).not.toBeNull();
    expect(document.activeElement).toBe(input('dialog[open] input[type="email"]'));
    expect(calls('add_zepp_tasks')).toHaveLength(0);
    await press(host.querySelector('[aria-label="登录云端"] .btn-ghost'),'取消登录');
    expect(document.activeElement).toBe(submit);
    await press(host.querySelector('.ed-location button:first-child'),'本地');
    await click('创建任务');
    expect(calls('check_cloud_quota')).toHaveLength(0);
    expect(backend.config.tasks[0]).toMatchObject({enabled:true,cloud:false});
  });
  it("从空账号列表添加并选用新账号，保留已修改的时间",async()=>{
    backend.config=config({tasks:[],accounts:[]});
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await type(input('.ed-time input'),"11");
    await press(host.querySelector(".create-form .hint .create-link"),"添加账号");
    await type(input('.create-rules [name="login"]'),"13900001234");
    await type(input('.create-rules [name="password"]'),"test-only");
    await click("保存并选用账号");
    expect(input(".account-pick input").checked).toBe(true);
    expect(input(".ed-time input").value).toBe("11");
    expect(calls("add_zepp_tasks")).toHaveLength(0);
  });
  it("没有云端名额时不创建任务，保留草稿",async()=>{
    backend.config=config({tasks:[]});
    backend.cloud=cloudState({paired:true,logged_in:true});
    backend.cloudQuota={code:"cloud_task_limit_reached",error:"云端名额已满",used:1,limit:1,required_tier:"starter"};
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await press(host.querySelector('.ed-location button:last-child'),"云端");
    await click("创建任务");
    await click("确认并继续");
    expect(dialog()?.textContent).toContain("云端名额已满");
    expect(document.activeElement).toBe(dialog()!.querySelector('footer [role="alert"]'));
    expect(calls("add_zepp_tasks")).toHaveLength(0);
    expect(input(".account-pick input").checked).toBe(true);
  });
  for (const fail of [false,true]) it(fail?'交接失败时不启用本机调度':'确认并检查名额后才交接云端',async()=>{
    backend.config=config({tasks:[]});
    backend.cloud=cloudState({paired:true,logged_in:true});
    if(fail)backend.cloudToggleError='暂时离线';
    await mount();
    await click('新建任务');
    await selectSoftware('zepp-step');
    await press(host.querySelector('.ed-location button:last-child'),'云端');
    await click('创建任务');
    expect(calls('add_zepp_tasks')).toHaveLength(0);
    await click('确认并继续');
    expect(calls('check_cloud_quota')).toHaveLength(1);
    expect(argsOf('add_zepp_tasks')).toMatchObject({plan:{start_paused:true}});
    expect(argsOf('set_task_cloud')).toMatchObject({id:backend.config.tasks[0].id,enabled:true,activate:true});
    expect(backend.config.tasks[0]).toMatchObject({enabled:!fail,cloud:!fail});
    if(fail)expect(toast()).toContain('交接未确认');
  });
});
