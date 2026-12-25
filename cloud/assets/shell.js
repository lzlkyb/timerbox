(() => {
  const root = document.documentElement;
  function preference(key, value) {
    try {
      if (value === undefined) return localStorage.getItem('tb.' + key);
      localStorage.setItem('tb.' + key, value);
    } catch {
      /* Private windows may disable persistence. */
    }
  }
  const icon = (name, size = 16) =>
    '<svg class="tb-icon" width="' +
    size +
    '" height="' +
    size +
    '" aria-hidden="true"><use href="/assets/icons.svg#' +
    name +
    '"></use></svg>';
  function site(site) {
    const file = [
      [/workbuddy|codebuddy|copilot[.]tencent[.]com/i, 'workbuddy.svg'],
      [/zepp|刷步/i, 'zepp.png'],
      [/minimax/i, 'minimax.png'],
      [/modelscope|魔搭/i, 'modelscope.png'],
      [/agentrouter|newapi/i, 'newapi.png'],
      [/xingchi|星驰/i, 'xingchi.svg'],
      [/toter|肖恩/i, 'toter.svg'],
    ].find(([re]) => re.test(site));
    return file ? '<img class="tb-site" alt="" src="/assets/' + file[1] + '">' : icon('globe');
  }
  function applyTheme(theme) {
    root.dataset.theme = theme;
    root.classList.toggle('dark', theme === 'dark');
    const toggle = document.querySelector('.toolbar [data-theme-toggle]');
    if (toggle) toggle.innerHTML = icon(theme === 'dark' ? 'sun' : 'moon', 17);
  }
  applyTheme(preference('theme') || (matchMedia('(prefers-color-scheme:dark)').matches ? 'dark' : 'light'));
  root.classList.toggle('fold', preference('fold') === 'true');
  window.TB = { icon, site };
  function navigation() {
    const path = location.pathname,
      hash = location.hash;
    const active =
      path === '/'
        ? ['#mine', '#accounts', '#logs', '#cloud'].includes(hash)
          ? '/' + hash
          : '/'
        : path.startsWith('/admin')
          ? '/admin'
          : path === '/devices'
            ? '/#cloud'
            : path === '/notify' || (path === '/member' && hash === '#notices')
              ? '/member#notices'
              : path;
    document.querySelectorAll('.rail-nav a,.dock a,.admin-tabs a').forEach((a) => {
      const mobile = a.closest('.dock') && !['/', '/#logs', '/#cloud'].includes(active);
      const current = a.closest('.admin-tabs')
        ? a.pathname === path && a.hash === (hash === '#tenants' ? hash : '')
        : a.getAttribute('href') === (mobile ? '/#mine' : active);
      if (current) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    });
  }
  addEventListener('hashchange', navigation);
  document.addEventListener('click', (e) => {
    if (e.target.closest('[data-theme-toggle]')) {
      applyTheme(root.classList.contains('dark') ? 'light' : 'dark');
      preference('theme', root.dataset.theme);
    }
  });
  document.addEventListener('DOMContentLoaded', () => {
    const rail = document.querySelector('.rail');
    if (!rail) return;
    document.querySelector('#initial').textContent = rail.dataset.email.charAt(0).toUpperCase();
    document.querySelectorAll('.rail [data-icon],.dock [data-icon],#bell').forEach((a) => {
      const label = document.createElement('span');
      label.textContent = a.textContent;
      a.replaceChildren(label);
      a.insertAdjacentHTML('afterbegin', icon(a.dataset.icon, a.closest('.dock') ? 19 : 17));
    });
    const collapse = document.querySelector('#collapse');
    function update() {
      collapse.innerHTML = icon(root.classList.contains('fold') ? 'panel-left-open' : 'panel-left-close', 17);
      collapse.setAttribute('aria-expanded', !root.classList.contains('fold'));
    }
    collapse.onclick = () => {
      preference('fold', root.classList.toggle('fold'));
      update();
    };
    update();
    navigation();
    applyTheme(root.dataset.theme);
  });
})();
