(() => {
  'use strict';
  // 与客户端 A 方案 (PR #2) 共用叠加 MP4。只解码前景角色，切换时保留上一帧直到新画布就绪。
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const size = 240;
  const scratch = document.createElement('canvas');
  scratch.width = size;
  scratch.height = size * 2;
  const ctx = scratch.getContext('2d', { willReadFrequently: true });
  let host,
    video,
    visible = false,
    frame,
    fade,
    pending;
  const observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (entry.target !== host) continue;
      visible = entry.isIntersecting;
      sync();
    }
  });
  function stop(clear) {
    clearTimeout(pending);
    cancelAnimationFrame(frame);
    if (video) {
      video.pause();
      video.removeAttribute('src');
      video.load();
      video = null;
    }
    if (clear && host) {
      clearTimeout(fade);
      host.querySelectorAll('canvas').forEach((c) => c.remove());
      host.classList.remove('playing');
    }
  }
  function start(clip) {
    const player = document.createElement('video');
    video = player;
    player.muted = true;
    player.playsInline = true;
    player.loop = clip === 'idle-loop' || clip === 'listen' || clip === 'wait-confirm';
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = size;
    canvas.dataset.clip = clip;
    const output = canvas.getContext('2d');
    const fail = () => {
      if (player === video) stop(true);
    };
    function draw() {
      if (player !== video || player.readyState < 2) return;
      try {
        // 上半幅为颜色，下半幅灰度为 alpha。一次读回，避免把黑底和蒙版画进页面。
        ctx.drawImage(player, 0, 0, size, size * 2);
        const pixels = ctx.getImageData(0, 0, size, size * 2);
        const d = pixels.data,
          offset = size * size * 4;
        for (let i = 0; i < offset; i += 4) d[i + 3] = d[i + offset];
        output.putImageData(pixels, 0, 0, 0, 0, size, size);
      } catch {
        fail();
        return;
      }
      if (!canvas.isConnected) {
        clearTimeout(fade);
        const old = host.querySelector('canvas:last-child');
        host.querySelector('canvas.fading')?.remove();
        host.append(canvas);
        host.classList.add('playing');
        if (old) {
          old.classList.add('fading');
          fade = setTimeout(() => old.remove(), 280);
        }
      }
    }
    function tick() {
      if (video !== player || player.ended) return;
      draw();
      if (player !== video) return;
      if (player.requestVideoFrameCallback) player.requestVideoFrameCallback(tick);
      else frame = requestAnimationFrame(tick);
    }
    player.onerror = fail;
    player.onended = () => {
      if (player !== video) return;
      draw();
      // 计划页的提醒只播一次，回放则保留当前回执对应的动作。
      if (clip === 'notice-card' && !host.closest('.tv-review')) {
        host.dataset.yue = 'idle-loop';
        sync();
      }
    };
    player.src = '/assets/yue/' + clip + '.mp4';
    player.play().then(tick, fail);
  }
  function sync() {
    const scope = document.querySelector('dialog[open]') || document.getElementById('desk');
    const next = scope?.querySelector('[data-yue]');
    if (next !== host) {
      observer.disconnect();
      stop(true);
      host = next;
      visible = false;
      if (host) observer.observe(host);
    }
    let still = reduced.matches || document.hidden || !visible;
    try {
      still ||= localStorage.getItem('tb.motion') === 'off';
    } catch {
      /* 沿用系统偏好 */
    }
    if (!host || still || !ctx) return stop(true);
    const clip = host.dataset.yue;
    if (video?.getAttribute('src') === '/assets/yue/' + clip + '.mp4') return;
    stop(false);
    // 拖动回放时不为每个途经的时点下载一段视频。
    pending = setTimeout(() => start(clip), 100);
  }
  TB.yue = (clip) =>
    '<span class="tv-yue" data-yue="' +
    clip +
    '" aria-hidden="true"><img src="/assets/yue.png" alt=""></span>';
  TB.syncYue = sync;
  document.addEventListener('close', sync, true);
  document.addEventListener('visibilitychange', sync);
  reduced.addEventListener('change', sync);
  window.addEventListener('storage', sync);
  window.addEventListener('tb:settings', sync);
})();
