import { expect, it } from "vitest";

const styles = import.meta.glob("./**/*.css", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

it("样式中没有缺少定义且未提供回退值的变量", () => {
  expect(Object.keys(styles).length).toBeGreaterThan(0);
  const definitions = new Set(Object.values(styles).flatMap(css =>
    [...css.matchAll(/(--[\w-]+)\s*:/g)].map(match => match[1]),
  ));
  const missing: string[] = [];
  for (const [file, css] of Object.entries(styles)) {
    css.split("\n").forEach((line, index) => {
      // 有显式回退值的变量可以由运行时注入；没有回退的拼写错误会静默丢失样式。
      for (const match of line.matchAll(/var\((--[\w-]+)\s*\)/g)) {
        if (!definitions.has(match[1])) missing.push(file + ":" + (index + 1) + " " + match[1]);
      }
    });
  }
  expect(missing).toEqual([]);
});
