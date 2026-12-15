// v0.2.4 只提示可用更新，下载与安装都要经旧版界面触发。
import { invoke } from '@tauri-apps/api/core';
import { api } from './api/client';

const record = (phase: string) => invoke('p3_record', { phase });
const wait = () => new Promise(resolve => setTimeout(resolve, 250));

async function run() {
  await record('start');
  let downloaded = false;
  for (let i = 0; i < 180; i++) {
    await wait();
    const state = await api.getUpdateState();
    if (state.phase === 'error' || state.error) throw Error();
    if (state.phase !== 'available' && state.phase !== 'staged') continue;
    if (state.info?.currentVersion !== '0.2.4' || state.info.version !== '0.2.5') throw Error();
    const label = state.phase === 'available' ? '下载更新' : '安装并重启';
    const button = Array.from(document.querySelectorAll('.update-card button')).find(b =>
      b instanceof HTMLButtonElement && !b.disabled && b.textContent?.trim() === label && b.getClientRects().length);
    if (!(button instanceof HTMLButtonElement)) {
      document.querySelector<HTMLButtonElement>('button.update-badge')?.click();
      continue;
    }
    if (state.phase === 'available') {
      if (!downloaded) button.click();
      downloaded = true;
      continue;
    }
    // 旧版非强制策略返回 null，探针另查客户端验签后保存的策略缓存。
    if (!downloaded || await api.getUpdatePolicy() !== null) throw Error();
    await record('before');
    button.click();
    return;
  }
  throw Error();
}

void run().catch(() => record('failed').finally(() => api.quitApp()));
