// 仅在隔离副本的主窗口运行。更新轮询、预下载、任务保护和安装都由应用处理。
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { api } from './api/client';

const record = (phase: string) => invoke<boolean>('p3_record', { phase });
const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));

async function run() {
  const version = await getVersion();
  if (version === '0.0.1') {
    await record('start');
    for (let i = 0; i < 180; i++) {
      await wait(250);
      const state = await api.getUpdateState();
      if (state.phase === 'error') throw Error();
      if (state.phase !== 'staged') continue;
      const button = Array.from(document.querySelectorAll('button')).find(b =>
        b.textContent?.trim() === '安装并重启' && !b.disabled && b.getClientRects().length);
      if (!button) {
        document.querySelector<HTMLButtonElement>('button.update-badge[data-phase="staged"][aria-expanded="false"]')?.click();
        continue;
      }
      const policy = await api.getUpdatePolicy();
      if (policy?.latestVersion !== '0.0.2' || policy.mandatory ||
          state.info?.version !== '0.0.2' || !state.info.packageId) throw Error();
      await record('before');
      button.click();
      for (;;) {
        await wait(500);
        const result = await api.getUpdateState();
        if (result.phase === 'error' || result.error) throw Error();
      }
    }
    throw Error();
  }
  if (await record('after')) return; // 移动复测由原生菜单退出，不能用 quitApp 兜底。
  while (!(await api.getLogs()).length) await wait(500);
  await wait(2000);
  await record('done');
  await api.quitApp();
}

void run().catch(() => record('failed').finally(() => api.quitApp()));
