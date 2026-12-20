import { afterEach, expect, it, vi } from "vitest";
import { downloadBlob } from "./download";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("下载链接先挂进 DOM 再点击，对象 URL 延迟释放", () => {
  vi.useFakeTimers();
  const create = vi.fn(() => "blob:demo");
  const revoke = vi.fn();
  vi.stubGlobal("URL", { ...URL, createObjectURL: create, revokeObjectURL: revoke });
  let attachedAtClick = false;
  let removedAfterClick = false;
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    attachedAtClick = document.body.contains(this);
    removedAfterClick = !document.body.contains(this);
  });
  const blob = new Blob(["a,b"], { type: "text/csv" });

  downloadBlob(blob, "demo.csv");

  expect(create).toHaveBeenCalledWith(blob);
  expect(click).toHaveBeenCalledTimes(1);
  expect(attachedAtClick).toBe(true);
  expect(removedAfterClick).toBe(false);
  expect(document.querySelector("a[download='demo.csv']")).toBeNull();
  // click 之后不能立刻释放
  expect(revoke).not.toHaveBeenCalled();
  vi.advanceTimersByTime(999);
  expect(revoke).not.toHaveBeenCalled();
  vi.advanceTimersByTime(1);
  expect(revoke).toHaveBeenCalledWith("blob:demo");
});
