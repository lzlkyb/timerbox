import { act } from "react";
import { describe, expect, it } from "vitest";
import type { CloudState } from "../api";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  click,
  cloudState,
  config,
  emit,
  host,
  input,
  mocks,
  mount,
  press,
  setupAppTest,
  settle,
  toast,
  type,
  zepp,
} from "./harness";

setupAppTest();

describe("云端控制面", () => {
  it("默认展示官方地址；测试连接把当前输入交给后端", async () => {
    // 官方服务器已配好（发布包就是这样）：显示地址占位符，并给「恢复默认」
    backend.cloud = cloudState({ default_is_placeholder: false });
    await mount();
    await click("设置");

    expect(input('input[aria-label="云端服务器"]').placeholder).toBe(
      "https://timerbox.example.com",
    );
    expect(host.textContent).toContain("未连接");

    await click("测试连接");
    expect(argsOf("test_cloud")).toMatchObject({ origin: "" });
    expect(host.textContent).toContain("连接成功：timerbox-cloud 0.1.0");
    expect(host.querySelector(".cloud-msg-success[role='status']")?.textContent).toContain("连接成功");
  });

  it("连接测试失败时以错误提示播报原因", async () => {
    backend.cloudError = "云端地址不可用";
    await mount();
    await click("设置");

    await click("测试连接");

    expect(host.querySelector(".cloud-msg-error[role='alert']")?.textContent).toContain("云端地址不可用");
  });

  it("失焦保存服务器地址完成后再测试连接，迟到的保存反馈不覆盖测试结果", async () => {
    let resolveSave!: (value: CloudState) => void;
    const savePending = new Promise<CloudState>((resolve) => { resolveSave = resolve; });
    let rejectTest!: (reason: string) => void;
    const testPending = new Promise<never>((_, reject) => { rejectTest = reject; });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "set_cloud_origin") return savePending;
      if (name === "test_cloud") return testPending;
      return answer(name, args);
    });

    await mount();
    await click("设置");
    const origin = input('input[aria-label="云端服务器"]');
    origin.focus();
    await type(origin, "https://cloud.example");
    await act(async () => { origin.blur(); });
    await settle();
    await click("测试连接");

    expect(calls("set_cloud_origin")).toHaveLength(1);
    expect(calls("test_cloud")).toHaveLength(0);
    await act(async () => { resolveSave(cloudState({ origin: "https://cloud.example" })); });
    await settle();
    expect(argsOf("test_cloud")).toMatchObject({ origin: "https://cloud.example" });

    await act(async () => { rejectTest("云端地址不可用"); });
    await settle();
    expect(host.querySelector(".cloud-msg-error[role='alert']")?.textContent).toContain("云端地址不可用");
  });

  // 开发包与还没配官方服务器的构建会走到这里：不能再把用户往示例域名上引，
  // 那个域名永远不会解析，报出来的 DNS 错误看起来像产品坏了
  it("官方服务器没配时提示填自己的地址，不给「恢复默认」", async () => {
    await mount();
    await click("设置");

    expect(input('input[aria-label="云端服务器"]').placeholder).toBe("https://你的域名");
    expect(host.textContent).toContain("这个版本没有内置官方服务器地址");
    expect(button("恢复默认")).toBeUndefined();
  });

  it("配对成功后显示账号与设备；断开后回到未连接", async () => {
    await mount();
    await click("设置");
    await type(input('input[aria-label="配对码"]'), "abcd2345");
    await click("连接");

    expect(argsOf("pair_device")).toMatchObject({ origin: "", code: "abcd2345" });
    expect(host.textContent).toContain("a@example.com");
    expect(host.textContent).toContain("测试机");
    expect(host.textContent).toContain("已连接");

    await click("断开");
    expect(host.textContent).toContain("未连接");
    expect(host.textContent).not.toContain("a@example.com");
  });

  it("断开时服务器上的凭据没删掉：说明原因，面板照样显示已断开", async () => {
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
    });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      // 断开已经完成，只是收尾没做干净：后端走错误通道把没做完的部分报上来
      if (name === "unpair_device") {
        backend.cloud = cloudState();
        throw "已断开，但有 1 份凭据没有从服务器上删掉。请到云端网页手动删除，否则云端还会按原来的计划继续执行";
      }
      return answer(name, args);
    });
    await mount();
    await click("设置");
    await click("断开");

    expect(host.textContent).toContain("有 1 份凭据没有从服务器上删掉");
    expect(host.textContent).toContain("未连接");
    expect(host.textContent).not.toContain("测试机");
  });

  it("同步失败时把原因显示在面板里", async () => {
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
      last_error: "设备令牌无效或已吊销",
    });
    await mount();
    await click("设置");

    expect(host.textContent).toContain("设备令牌无效或已吊销");
  });
});

describe("由云端执行", () => {
  const account = { user: "a@b.c", password: "", enabled: true };

  function cloudSwitch(): HTMLInputElement {
    return input('input[aria-label="由云端执行"]');
  }

  function alerts(): string[] {
    return [...host.querySelectorAll('.task [role="alert"]')].map((e) => e.textContent ?? "");
  }

  /** 展开「刷步」任务卡：开关在设置里 */
  async function expandZepp() {
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
  }

  async function flip() {
    await act(async () => { cloudSwitch().click(); });
    await settle();
  }

  it("打开开关：后端收到这个任务的 id，任务标成云端执行，这台电脑上不再运行它", async () => {
    backend.config = config({ accounts: [account] });
    await mount();
    await expandZepp();
    expect(cloudSwitch().checked).toBe(false);

    await flip();

    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(cloudSwitch().checked).toBe(true);
    expect(host.querySelector(".task-tags")?.textContent).toContain("云端执行");
    expect(button("执行")?.disabled).toBe(true);
    expect(button("执行")?.title).toBe("这个任务由云端执行，不会在这台电脑上运行");
    expect(toast()).toContain("改由云端执行");
    expect(alerts()).toEqual([]);

    // 关掉：同一个命令，enabled 为 false
    await flip();
    expect(argsOf("set_task_cloud", 1)).toEqual({ id: "zepp-step", enabled: false });
    expect(cloudSwitch().checked).toBe(false);
    expect(button("执行")?.disabled).toBe(false);
  });

  it("后端拒绝时，原因留在任务卡上，开关不动", async () => {
    backend.config = config({ accounts: [account] });
    backend.cloudToggleError = "开启云端执行失败：还没有连接云端";
    await mount();
    await expandZepp();

    await flip();

    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(alerts()).toEqual(["开启云端执行失败：还没有连接云端"]);
    expect(cloudSwitch().checked).toBe(false);
  });

  it("云端执行的结果记进日志：刷新列表，不弹提示", async () => {
    await mount();
    const fetched = calls("get_logs").length;
    backend.logs = [
      {
        id: "cloud-7",
        time: "2026-12-12 08:30:05",
        trigger: "云端",
        task_id: "zepp-step",
        task_name: "刷步",
        results: [
          {
            user: "a***c",
            success: true,
            step: null,
            cloud_step: null,
            device: "云端",
            message: "云端执行成功",
            elapsed_ms: 0,
            from_cache: false,
          },
        ],
        success: 1,
        failed: 0,
      },
    ];

    await emit("cloud-runs", null);

    expect(calls("get_logs").length).toBeGreaterThan(fetched);
    await click("执行日志");
    expect(host.textContent).toContain("云端 · 2026-12-12 08:30:05");
    expect(host.textContent).toContain("云端执行成功");
    expect(toast()).toBeNull();
  });

  it("开着云端执行时，卡片上说清云端用的是哪个账号", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      creds: [{ task_id: "zepp-step", label: "a***c", current: "a***c" }],
    });
    await mount();
    await expandZepp();

    const line = host.querySelector(".task-cloud-cred")?.textContent ?? "";
    expect(line).toContain("云端使用：a***c");
    expect(line).not.toContain("重新上传");
  });

  it("本地换了账号而云端还是旧的：卡片提示，并给一键重新上传", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      creds: [{ task_id: "zepp-step", label: "old***0001", current: "a***c" }],
    });
    await mount();
    await expandZepp();

    const line = () => host.querySelector(".task-cloud-cred")?.textContent ?? "";
    expect(line()).toContain("云端使用：old***0001");
    expect(line()).toContain("本地已换成 a***c");

    await click("重新上传");
    expect(calls("retry_cloud_credentials").length).toBe(1);
    expect(line()).toContain("云端使用：a***c");
    expect(line()).not.toContain("本地已换成");
  });

  it("凭据没传上去：面板说清原因，重新上传成功后这行消失", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      cred_error: "「刷步」：连不上云端",
    });
    await mount();
    await click("设置");

    const line = () => host.querySelector(".cloud-error-row")?.textContent ?? "";
    expect(line()).toContain("云端登录信息没有更新：「刷步」：连不上云端");

    await click("重新上传");
    expect(calls("retry_cloud_credentials").length).toBe(1);
    expect(host.querySelector(".cloud-error-row")).toBeNull();
    expect(host.textContent).toContain("云端登录信息已更新");
  });

  it("云端不再认这台电脑：任务改回本机、连接断开，并说一声", async () => {
    const notice =
      "云端不再认这台电脑（设备已在网页上被吊销，或云端账号被停用）。原来由云端执行的 1 个任务已改回在这台电脑上运行。";
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
    });
    await mount();
    await expandZepp();
    expect(cloudSwitch().checked).toBe(true);
    expect(button("执行")?.disabled).toBe(true);

    // 后台的同步线程撞上 401：后端已经把任务改回本地、清掉配对，然后通知界面。
    // 这不是用户在界面上做的操作，不提示的话任务就无声无息地换了地方跑。
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ revoked_notice: notice });
    await emit("cloud-revoked", { notice });

    expect(toast()).toContain("云端不再认这台电脑");
    expect(cloudSwitch().checked).toBe(false);
    expect(button("执行")?.disabled).toBe(false);
    await click("设置");
    expect(host.textContent).toContain("未连接");
    expect(host.querySelector(".cloud-notice")?.textContent).toBe(notice);
  });

  it("被吊销的说明留在面板里，重新连上之后不再显示", async () => {
    backend.cloud = cloudState({ revoked_notice: "设备已被吊销过" });
    await mount();
    await click("设置");
    expect(host.textContent).toContain("设备已被吊销过");

    await type(input('input[aria-label="配对码"]'), "abcd2345");
    await click("连接");
    expect(host.textContent).not.toContain("设备已被吊销过");
    expect(host.textContent).toContain("已连接");
  });
});
