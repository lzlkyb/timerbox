import { act } from "react";
import { describe, expect, it } from "vitest";
// harness 必须先于 useAppData 引入：它里面的 vi.mock 要在 api 模块加载前生效，
// 否则拿到的是真的 @tauri-apps/api/core（jsdom 里没有 __TAURI_INTERNALS__）。
import { mocks, root, setupAppTest, status } from "./harness";
import { useAppData, type AppData } from "../App/useAppData";

// 后端 `get_status` 改成 async + spawn_blocking 之后，两次刷新可以同时在飞：
// 30 秒的轮询撞上 `run-complete` 的立即刷新时，先发的那次完全可能后回来。
// 这份用例守住「只认最后一次请求的结果」——否则界面会把「正在执行」擦掉，
// 或者在任务跑完后又把旧的进度显示回去。
setupAppTest();

function Probe({ onReady }: { onReady: (data: AppData) => void }) {
  onReady(useAppData(() => {}));
  return null;
}

describe("状态刷新的先后顺序", () => {
  it("先发后到的旧结果不会覆盖新结果", async () => {
    const pending: Array<(value: unknown) => void> = [];
    mocks.invoke.mockImplementation((name: string) => {
      if (name === "get_status") {
        return new Promise((resolve) => pending.push(resolve));
      }
      return Promise.resolve(null);
    });

    let data!: AppData;
    await act(async () => {
      root.render(<Probe onReady={(next) => { data = next; }} />);
    });

    // 两次刷新都还没回来
    await act(async () => { data.refreshStatus(); });
    await act(async () => { data.refreshStatus(); });
    expect(pending).toHaveLength(2);

    // 后发的先回来：这是在跑任务的状态
    await act(async () => { pending[1](status({ next_run: "新的" })); });
    expect(data.status?.next_run).toBe("新的");

    // 先发的才是慢的那次：停在旧的「没有任务在跑」
    await act(async () => { pending[0](status({ next_run: "旧的" })); });
    expect(data.status?.next_run).toBe("新的");
  });

  it("轮询回来的内容没变就不重设状态、不重渲", async () => {
    mocks.invoke.mockImplementation((name: string) => {
      if (name === "get_status") return Promise.resolve(status({ next_run: "同一刻" }));
      return Promise.resolve(null);
    });

    let renders = 0;
    let data!: AppData;
    function Probe() {
      renders += 1;
      data = useAppData(() => {});
      return null;
    }
    await act(async () => {
      root.render(<Probe />);
    });
    // 先读一次，记下当前状态对象
    await act(async () => {
      await data.refreshStatus();
    });
    const beforeStatus = data.status;
    const beforeRenders = renders;

    // 同样内容再来一次：状态对象保持原引用，组件不再重渲
    await act(async () => {
      await data.refreshStatus();
    });
    expect(data.status).toBe(beforeStatus);
    expect(renders).toBe(beforeRenders);
  });
});
