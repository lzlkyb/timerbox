import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    include: ["src/**/*.{test,spec}.{ts,tsx}"],
    // 门禁里要求「测试真的跑过」，没有测试文件时不该静默通过
    passWithNoTests: false,
  },
});