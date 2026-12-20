import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    include: ["src/**/*.{test,spec}.{ts,tsx}"],
    // 门禁里要求「测试真的跑过」，没有测试文件时不该静默通过
    passWithNoTests: false,
    // 组件测试每个文件新建 jsdom，并行跑满时单个用例的启动开销会超过默认 5 秒，留足余量避免假失败
    testTimeout: 15000,
  },
});