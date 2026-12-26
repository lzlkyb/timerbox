(() => {
  const root = document.querySelector('.prefs');
  const pane = root.querySelector('dialog');
  const pages = [...root.querySelectorAll('[data-page]')];
  const pairing = root.querySelector('#pair-title');
  root.querySelectorAll('[data-symbol]').forEach((el) => {
    el.insertAdjacentHTML('afterbegin', window.TB.icon(el.dataset.symbol, 16));
  });

  function navigate() {
    const active = pages.find((el) => '#' + el.dataset.page === location.hash) || pages[0];
    if (active.hidden) TB.enter(active);
    pages.forEach((el) => {
      el.hidden = el !== active;
    });
    root.querySelectorAll('.pref-tabs a').forEach((link) => {
      if (link.hash === '#' + active.dataset.page) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    });
    root.scrollTop = 0;
    if (pairing && location.hash === '#pair') pane.showModal();
    else if (pane?.open) pane.close();
  }
  if (pane) {
    pane.querySelector('[data-close]').onclick = () => pane.close();
    pane.addEventListener('close', () => {
      if (pairing && location.hash === '#pair') history.replaceState(null, '', '/devices');
      pane.querySelectorAll('details').forEach((el) => {
        el.open = false;
      });
      pane.querySelectorAll('form').forEach((form) => form.reset());
    });
  }
  // 配对码由 POST 响应直接渲染，不能跳转到 GET 丢失一次性结果。
  if (root.querySelector('#pairing-code')) history.replaceState(null, '', '/devices#pair');
  window.addEventListener('hashchange', navigate);
  navigate();

  const kind = root.querySelector('#channel-kind');
  if (kind) {
    const add = root.querySelector('#add-channel');
    const edits = [...root.querySelectorAll('[data-edit]')];
    const available = [...kind.options].filter((opt) => !edits.some((btn) => btn.dataset.edit === opt.value));
    function selectChannel() {
      pane.querySelectorAll('[data-editor]').forEach((el) => {
        el.hidden = el.dataset.editor !== kind.value;
        if (pane.open && !el.hidden) TB.enter(el);
      });
      pane.querySelectorAll('[data-actions]').forEach((el) => {
        el.hidden = el.dataset.actions !== kind.value;
      });
    }
    function openChannel(existing) {
      root.querySelector('#channel-title').textContent = existing ? '通知设置' : '添加通知渠道';
      kind.disabled = !!existing;
      for (const option of kind.options) option.disabled = !existing && !available.includes(option);
      kind.value = existing || available[0].value;
      selectChannel();
      pane.showModal();
      pane.scrollTop = 0;
    }
    kind.onchange = selectChannel;
    add.hidden = !available.length;
    add.onclick = () => openChannel();
    edits.forEach((btn) => {
      btn.onclick = () => openChannel(btn.dataset.edit);
    });
  }

  const light = root.querySelector('#light');
  if (light) {
    const motion = root.querySelector('#motion');
    const error = root.querySelector('#storage-error');
    function sync() {
      try {
        const value = localStorage.getItem('tb.light');
        light.value = ['day', 'night'].includes(value) ? value : 'auto';
        motion.textContent = localStorage.getItem('tb.motion') === 'off' ? '开启动作' : '静止显示';
      } catch {
        error.hidden = false;
      }
    }
    function update(change) {
      try {
        change();
        error.hidden = true;
        window.dispatchEvent(new Event('tb:settings'));
      } catch {
        error.hidden = false;
      }
      sync();
    }
    light.onchange = () => update(() => localStorage.setItem('tb.light', light.value));
    motion.onclick = () =>
      update(() => {
        if (localStorage.getItem('tb.motion') === 'off') localStorage.removeItem('tb.motion');
        else localStorage.setItem('tb.motion', 'off');
      });
    window.addEventListener('storage', sync);
    sync();
  }
})();
