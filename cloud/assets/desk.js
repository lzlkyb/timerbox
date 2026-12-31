(() => {
  'use strict';
  const $ = (s) => document.querySelector(s),
    { icon, site } = TB;
  const rail = $('.rail'),
    main = $('#desk'),
    csrf = rail.dataset.csrf;
  const esc = (x) =>
    String(x ?? '').replace(
      /[&<>'"]/g,
      (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', "'": '&#39;', '"': '&quot;' })[c],
    );
  const logo = (t) => '<span class="logo">' + site(t.site || t.kind) + '</span>';
  const button = (action, text, ico = '', style = '') =>
    `<button class="db ${style}" data-do="${action}" type="button">${ico ? icon(ico, 14) : ''}${text}</button>`;
  const link = (href, label, ico = '', style = '') =>
    `<a class="db ${style}" href="${href}">${ico ? icon(ico, 14) : ''}${label}</a>`;
  const pair = link('/devices#pair', '连接设备', 'plus', 'primary');
  const blank = (message) => `<div class="blank">${message}</div>`;
  const line = (title, note, action = '', image = '') =>
    `<div class="line">${image}<div class="fill"><b>${esc(title)}</b><small>${esc(note)}</small></div>${action}</div>`;
  const block = (title, body) => `<h3>${esc(title)}</h3><section class="box">${body}</section>`;
  const stamp = (ts) => (ts ? new Date(ts * 1000).toLocaleString('sv-SE').slice(0, 16) : '—');
  const weekdays = [1, 2, 3, 4, 5, 6, 0],
    week = '日一二三四五六';
  const sortedDays = (days) => weekdays.filter((d) => days.includes(d));
  const repeat = (days) =>
    ({ '': '每天', 1234560: '每天', 12345: '工作日', 60: '周末' })[sortedDays(days).join('')] ||
    '周' +
      sortedDays(days)
        .map((d) => week[d])
        .join('、');
  const cloud = (t) => t.executor === 'cloud',
    paused = (t) => !t.enabled || t.paused;
  const where = (t) => (cloud(t) ? '云端' : t.device_name || '电脑');
  const same = (a, b) => a.device != null && a.device === b.device && a.task === b.task;
  // 历史回执仍可在日志中查阅。旧版只有账号标签，新版优先核对执行时绑定。
  const current = (r, t) => same(r, t) && (r.current_binding ?? (
    r.account === t.account || (!r.account && !r.balance)
  ));
  const latest = (t) => data.runs.find((r) => current(r, t));
  const taskOf = (r) => data.tasks.find((t) => same(r, t));
  const byTask = (t) => data.tasks.indexOf(t),
    byRun = (r) => data.runs.indexOf(r);
  let data,
    page = '',
    filter = 0,
    query = '',
    device = '',
    range = 7,
    dispose,
    loading = false;
  let issues = [];
  const affected = (t) => issues.some((item) => current(item, t)) || needsAuth(t);
  const categories = [
    ['全部', () => true],
    ['电脑', (t) => !cloud(t)],
    ['云端', cloud],
    ['待处理', affected],
    ['已暂停', paused],
  ];
  const match = (t) =>
    (!device || String(t.device) === device) &&
    [t.name, t.site, t.device_name, t.account, t.outcome, t.detail]
      .join(' ')
      .toLowerCase()
      .includes(query.trim().toLowerCase());
  async function request(path, body) {
    const res = await fetch('/web/' + path, {
      cache: 'no-store',
      ...(body
        ? {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ ...body, _csrf: csrf }),
          }
        : {}),
    });
    if (res.redirected || res.status === 401) {
      location.assign('/login');
      throw Error('请重新登录');
    }
    const json = await res.json().catch(() => null);
    if (!res.ok || !json) throw Error(json?.error || '请求失败，请刷新后重试');
    return json;
  }
  const toast = document.createElement('div');
  toast.setAttribute('role', 'status');
  toast.id = 'desk-note';
  toast.hidden = true;
  const drawer = document.createElement('dialog');
  drawer.id = 'drawer';
  drawer.setAttribute('aria-labelledby', 'drawer-heading');
  document.body.append(drawer, toast);
  let noticeTimer;
  function say(text) {
    toast.textContent = text;
    toast.hidden = false;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (toast.hidden = true), 3800);
  }
  function show(title, html) {
    drawer.innerHTML = `<header><h2 id="drawer-heading">${esc(title)}</h2><button class="db plain" data-do="close" aria-label="关闭">${icon('x', 18)}</button></header>${html}<p class="error" role="alert" hidden></p>`;
    if (!drawer.open) drawer.showModal();
    else {
      drawer.querySelector('header button').focus({ preventScroll: true });
      TB.enter(drawer.querySelector('header + *'));
    }
    TB.syncYue();
    drawer.scrollTop = 0;
  }
  drawer.addEventListener('click', (e) => {
    if (e.target === drawer && e.clientX < drawer.getBoundingClientRect().left) drawer.close();
  });
  function heading(title, actions = '', sub = '') {
    return `<header class="desk-title"><h1>${title}</h1>${sub ? '<span>' + esc(sub) + '</span>' : ''}<div class="actions">${actions}</div></header>`;
  }
  const refresh = button('refresh', '刷新', 'refresh-cw');
  function tabs(items, active = filter, action = 'tab') {
    return (
      '<div class="segments">' +
      items
        .map((s, i) => `<button class="db" data-do="${action}:${i}" aria-pressed="${active === i}">${s}</button>`)
        .join('') +
      '</div>'
    );
  }
  function search(hint = '搜索任务或账号', devices = true) {
    return `<div class="searchbar">${devices ? '<select aria-label="筛选设备"><option value="">全部设备</option>' + data.devices.map((d) => `<option value="${d.id}" ${String(d.id) === device ? 'selected' : ''}>${esc(d.name)}</option>`).join('') + '</select>' : ''}
    <div>${icon('search', 15)}<input type="search" aria-label="${hint}" placeholder="${hint}" value="${esc(query)}"></div></div>`;
  }
  // 云端以下发的实际调度为准。电脑时点及编辑预览只按任务所在时区估算，不伪造随机延迟。
  function preview(t) {
    if (!t.times.length || !t.weekdays.length) return '暂无计划';
    const now = new Date().toLocaleString('sv-SE', { timeZone: t.timezone || undefined });
    const dow = new Date(now.slice(0, 10) + 'T12:00').getDay();
    for (let i = 0; i <= 7; i++) {
      const d = (dow + i) % 7;
      if (!t.weekdays.includes(d)) continue;
      const time = t.times.find((s) => i || s > now.slice(11, 16));
      if (time) return (['今天', '明天'][i] || '周' + week[d]) + ' ' + time;
    }
    return '暂无计划';
  }
  function next(t) {
    if (paused(t)) return '已暂停';
    if (!t.next_run_at) return preview({ ...t, weekdays: t.weekdays.length ? t.weekdays : weekdays });
    const zone = { timeZone: t.timezone },
      at = new Date(t.next_run_at * 1000).toLocaleString('sv-SE', zone);
    const today = new Date().toLocaleDateString('sv-SE', zone);
    const offset = (Date.parse(at.slice(0, 10)) - Date.parse(today)) / 86400000;
    return (['今天', '明天'][offset] || at.slice(5, 10)) + ' ' + at.slice(11, 16);
  }
  function taskRow(t) {
    const r = latest(t),
      id = byTask(t),
      off = !cloud(t) && !t.online;
    const disabled = paused(t) || off || !t.device;
    const result = off
      ? '设备离线'
      : needsAuth(t)
        ? '需重新授权'
        : (r?.status === 'ok' && reading(r)) || r?.outcome || '暂无记录';
    return `<div class="task-row"><button class="identity" data-do="task:${id}">${logo(t)}<span class="fill"><b>${esc(t.name)}</b><small><span class="location ${cloud(t) ? 'remote' : ''}">${icon(cloud(t) ? 'cloud' : 'monitor', 13)}${esc(where(t))}</span> ${esc(t.account)}</small></span></button>
      <div class="schedule"><b>${esc(next(t))}</b><small>${repeat(t.weekdays)} · ${t.times.length} 个时点${t.overridden ? ' · 网页已改' : ''}</small></div>
      <div class="result"><span class="${off ? '' : needsAuth(t) ? 'pending' : r?.status || ''}">${icon(off ? 'monitor' : needsAuth(t) ? 'circle-alert' : r?.status === 'ok' ? 'circle-check' : r?.status === 'error' ? 'circle-alert' : 'clock-3', 14)} ${esc(result)}</span><small>${r ? stamp(r.created_at).slice(5) : '—'}</small></div>
      <div class="actions">${needsAuth(t) ? button('account:' + id, '重新授权', 'key-round') : disabled ? button('task:' + id, '详情', 'chevron-right') : button('confirm:' + id, '执行', 'play')}<button class="db plain" data-do="task:${id}" aria-label="更多操作 · ${esc(t.name)}">${icon('ellipsis')}</button></div></div>`;
  }
  function plan() {
    const date = new Date().toLocaleDateString('zh-CN', { month: 'long', day: 'numeric', weekday: 'long' });
    return (
      heading('今日计划', refresh + pair, date) +
      '<div id="valley"></div><div class="filters">' +
      tabs(categories.map(([label, fn]) => label + ' <small>' + data.tasks.filter(fn).length + '</small>')) +
      search() +
      '</div>' +
      '<div id="results"></div>'
    );
  }
  function rows(tasks) {
    if (!tasks.length)
      return blank(
        data.tasks.length
          ? '没有匹配的任务 ' + button('clear', '清空筛选')
          : '尚未同步任务，请先连接电脑并在客户端同步计划。 ' + pair,
      );
    return (
      '<section class="box"><div class="task-row labels"><span>任务 / 账号</span><span>下次执行 / 计划</span><span>状态 / 最近结果</span><span>操作</span></div>' +
      tasks.map(taskRow).join('') +
      '</section>'
    );
  }
  const deviceName = (id) => data.devices.find((d) => d.id === id)?.name || '未关联设备';
  const trigger = (r) =>
    ({ web: '网页触发', schedule: '定时', retry: '重试', handoff: '本机交接', manual: '手动' })[r.trigger] ||
    '执行记录';
  const issueRun = (r) => ['error', 'pending'].includes(r.status);
  function reading(r) {
    const b = r?.balance;
    if (!b) return '';
    const parts = [];
    if (b.reward) parts.push('+' + b.reward.amount + ' ' + b.reward.unit);
    if (b.steps != null) parts.push('当日 ' + b.steps.toLocaleString() + ' 步');
    if (b.credits?.remaining != null) parts.push('余额 ' + b.credits.remaining + ' 积分');
    if (b.after || b.quota != null) parts.push('额度 ' + (b.after?.quota ?? b.quota));
    if (b.remaining_quota != null) parts.push('剩余 ' + b.remaining_quota.toLocaleString('zh-CN', {maximumFractionDigits: 2}) + ' 额度');
    if (b.available_magicubes != null) parts.push('可用 ' + b.available_magicubes.toLocaleString('zh-CN') + ' 魔粒');
    if (b.delayed) parts.push('奖励延迟到账');
    return parts.join(' · ');
  }
  function accountRows() {
    const tasks = data.tasks.filter((t) => match(t) && (!filter || affected(t)));
    return (
      [
        ['站点授权', (t) => affected(t)],
        ['签到账号', (t) => !affected(t) && t.kind !== 'zepp-step'],
        ['Zepp Life 账号', (t) => !affected(t) && t.kind === 'zepp-step'],
      ]
        .map(([name, test]) => {
          const rows = tasks.filter(test);
          return rows.length
            ? block(
                name + ' · ' + rows.length,
                rows
                  .map((t) => {
                    const r = latest(t);
                    return line(
                      t.name,
                      [where(t), t.account, reading(r) || r?.outcome].filter(Boolean).join(' · '),
                      button(
                        'account:' + byTask(t),
                        needsAuth(t) ? '重新授权' : '查看详情',
                        '',
                        needsAuth(t) ? 'primary' : '',
                      ),
                      logo(t),
                    );
                  })
                  .join(''),
              )
            : '';
        })
        .join('') || blank('没有匹配的账号 ' + button('clear', '清空筛选'))
    );
  }
  function needsAuth(t) {
    return latest(t)?.outcome === '需重新授权' || (cloud(t) && !t.bound);
  }
  function account(t) {
    const entries = data.runs.filter((r) => current(r, t) && reading(r)).slice(0, 12);
    const values = entries.map(
      (r) => r.balance.credits?.remaining ?? r.balance.remaining_quota ?? r.balance.available_magicubes ?? r.balance.steps ?? r.balance.after?.quota ?? r.balance.quota,
    );
    show(
      needsAuth(t) ? '重新授权' : '账号详情',
      line(t.name, [where(t), t.account, t.site].filter(Boolean).join(' · '), '', logo(t)) +
        (needsAuth(t)
          ? '<p class="warn">请在 ' +
            esc(t.device_name) +
            ' 的 TimerBox 客户端中重新登录该账号，确认云端授权后同步任务。</p>'
          : '') +
        (t.bound ? button('credential:' + t.credential_index, '查看云端凭据', 'key-round') : '') +
        button('task:' + byTask(t), '查看任务') +
        block(
          '最近读数 · 同设备同任务同账号',
          entries
            .map((r, i) =>
              line(
                reading(r),
                stamp(r.created_at),
                values[i] != null
                  ? `<meter min="0" max="${Math.max(1, ...values.filter(Number.isFinite))}" value="${values[i]}"></meter>`
                  : '',
              ),
            )
            .join('') || blank('暂无可用读数'),
        ),
    );
  }
  function logRows() {
    return data.runs.filter((r) => match(r) && [true, issueRun(r), r.cloud, r.trigger === 'web'][filter]);
  }
  function logLine(r) {
    return line(
      r.name || r.site,
      [stamp(r.created_at), trigger(r), r.account, reading(r), r.acked_at ? '已忽略' : '']
        .filter(Boolean)
        .join(' · '),
      `<span class="mark ${r.status}">${esc(r.outcome)}</span>` + button('receipt:' + byRun(r), '回执'),
      logo(r),
    );
  }
  function footprint() {
    const days = Array.from({ length: range }, (_, i) => {
      let d = new Date();
      d.setDate(d.getDate() - range + 1 + i);
      return d.toLocaleDateString('sv-SE');
    });
    const runs = data.runs.filter((r) => days.includes(stamp(r.created_at).slice(0, 10)));
    const ok = runs.filter((r) => r.status === 'ok');
    const counts = days.map((d) => ok.filter((r) => stamp(r.created_at).startsWith(d)).length);
    const max = Math.max(1, ...counts);
    return `<section class="box footprint"><div class="line">${icon('footprints')}<b class="fill">我的足迹</b>${tabs(['近 7 天', '近 30 天'], range === 7 ? 0 : 1, 'range')}${button('save-card', '保存成就卡', 'download')}</div>
      <div id="chart"><div><small>${days[0]} 至 ${days.at(-1)}</small><strong>成功执行 ${ok.length} 次</strong><small>共 ${runs.length} 次 · 异常 ${runs.filter(issueRun).length} 次</small></div>
      <div class="bars">${counts.map((n, i) => `<button data-do="day:${days[i]}" title="${days[i]} · 成功 ${n} 次"><i style="height:${(n / max) * 70}px"></i><small>${range === 7 || i % 5 === 0 ? days[i].slice(-2) : ''}</small></button>`).join('')}</div></div>
      <small>按浏览器本地日期汇总最近 ${data.runs.length} 条执行记录，含网页设备指令，最多 200 条。点击柱形查看当天回执。</small></section>`;
  }
  function download(name, href) {
    const a = document.createElement('a');
    a.download = name;
    a.href = href;
    a.click();
  }
  function card() {
    const c = document.createElement('canvas');
    c.width = 1080;
    c.height = 600;
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#fff4de';
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.fillStyle = '#583408';
    ['TimerBox · 我的足迹', ...Array.from($('#chart').firstElementChild.children, (e) => e.textContent)].forEach(
      (text, i) => {
        ctx.font = (i === 2 ? 'bold 64' : '32') + 'px Microsoft YaHei, sans-serif';
        ctx.fillText(text, 65, 75 + i * 78);
      },
    );
    const bars = $('#chart .bars').children;
    ctx.fillStyle = '#e9912c';
    Array.from(bars).forEach((b, i) => {
      const width = 950 / bars.length;
      ctx.fillRect(65 + i * width, 490, width * 0.65, -Math.max(2, parseFloat(b.firstChild.style.height) * 2));
    });
    ctx.font = '24px sans-serif';
    ctx.fillStyle = '#583408';
    ctx.fillText('基于最近 ' + data.runs.length + ' 条执行记录', 65, 555);
    download('TimerBox-足迹.png', c.toDataURL());
  }
  function membership() {
    const m = data.membership;
    if (!m) return link('/member', '查看会员权益');
    const trial = m.trial;
    const trialLabel = {
      eligible: '首次托管可体验 ' + trial?.days + ' 天',
      active: '体验至 ' + stamp(trial?.ends_at),
      transition: '过渡期至 ' + stamp(trial?.ends_at),
      full: '今日体验名额已满',
      unavailable: '体验暂未开放',
      expired: '云端托管已暂停，可在桌面端切回本地',
    }[trial?.state];
    return (
      '<section class="box benefits">' +
      line(
        m.name || m.tier,
        m.suspended ? '会员已暂停' : trialLabel || (m.current_period_end ? '到期时间 ' + stamp(m.current_period_end) : '当前权益'),
        link('/member', '会员中心'),
        icon('crown', 20),
      ) +
      '<div>' +
      [
        ['cloud_tasks', '云端任务'],
        ['cloud_accounts', '云端账号'],
        ['devices', '绑定设备'],
        ['daily_cloud_runs', '今日执行'],
      ]
        .map(([k, label]) => {
          const used = m.usage?.[k]?.used ?? m.usage?.[k],
            limit = m.entitlements?.[k];
          return Number.isFinite(used) && Number.isFinite(limit)
            ? `<div><small>${label}</small>${used} / ${limit}<meter value="${used}" max="${Math.max(1, limit)}"></meter></div>`
            : '';
        })
        .join('') +
      '</div></section>'
    );
  }
  function deviceRows() {
    return block(
      '已连接的设备',
      data.devices
        .map((d, i) =>
          line(
            d.name,
            d.online ? '在线' : '离线 · 上次连接 ' + stamp(d.last_seen_at),
            button('device:' + i, '管理'),
            icon('monitor', 18),
          ),
        )
        .join('') || blank('尚未连接电脑 ' + pair),
    );
  }
  function credential(i) {
    const c = data.creds[i];
    if (!c) return;
    const revoke = '/credentials/' + encodeURIComponent(c.kind) + '/' + encodeURIComponent(c.subject) + '/revoke';
    show(
      '云端凭据',
      line(c.label || c.subject, deviceName(c.device) + ' · ' + c.origin, '', icon('key-round')) +
        line('凭据指纹', c.fingerprint) +
        line('上传时间', stamp(c.created_at)) +
        `<form method="post" action="${esc(revoke)}"><input type="hidden" name="device" value="${c.device}"><input type="hidden" name="_csrf" value="${esc(csrf)}"><details class="confirm-action"><summary>撤销凭据</summary><p>撤销将删除服务器上的凭据，关联任务需要重新授权。</p><button class="danger-btn">确认撤销</button></details></form>`,
    );
  }
  function cloudBody() {
    if (filter === 1) return rows(data.tasks);
    if (filter === 2) return deviceRows() + link('/devices', '配对与吊销设备');
    if (filter === 3)
      return (
        block(
          '最近的网页指令',
          (data.commands || [])
            .map((c) =>
              line(
                taskOf(c)?.name || c.task,
                [stamp(c.created_at), c.status_label, c.detail].filter(Boolean).join(' · '),
              ),
            )
            .join('') || blank('暂无设备指令'),
        ) +
        block(
          '云端作业',
          data.jobs
            .map((j, i) =>
              line(
                j.name,
                [stamp(j.updated_at), j.status_label, j.detail, j.acked_at ? '已忽略' : '']
                  .filter(Boolean)
                  .join(' · '),
                button('job:' + i, '详情'),
              ),
            )
            .join('') || blank('暂无云端作业'),
        )
      );
    return (
      membership() +
      deviceRows() +
      block(
        '云端凭据',
        data.creds
          .map((c, i) =>
            line(
              c.label || c.subject,
              [deviceName(c.device), c.origin].join(' · '),
              button('credential:' + i, '查看详情'),
              icon('key-round'),
            ),
          )
          .join('') || blank('云端没有保存任何凭据。'),
      )
    );
  }
  function actions(t) {
    return (
      '<div class="actions">' +
      (cloud(t) && t.device ? button('edit:' + byTask(t), '调整时间', 'clock-3') : '') +
      (needsAuth(t)
        ? button('account:' + byTask(t), '重新授权', 'key-round')
        : !paused(t) && t.device && (cloud(t) || t.online)
          ? button('confirm:' + byTask(t), '立即执行', 'play', 'primary')
          : '') +
      '</div>'
    );
  }
  function detail(t) {
    show(
      '任务详情',
      line(t.name, [where(t), t.account].filter(Boolean).join(' · '), '', logo(t)) +
        line(
          '下次执行 · ' + next(t),
          [repeat(t.weekdays), t.times.join('、'), t.timezone].filter(Boolean).join(' · '),
        ) +
        line(
          cloud(t) ? (t.overridden ? '已使用网页排期' : '跟随客户端排期') : t.online ? '设备在线' : '设备离线',
          cloud(t) ? '时间以云端调度为准。' : '电脑任务请在对应客户端调整时间。',
        ) +
        actions(t) +
        block(
          '最近执行',
          data.runs
            .filter((r) => current(r, t))
            .slice(0, 5)
            .map(logLine)
            .join('') || blank('还没有执行记录。'),
        ),
    );
  }
  function receipt(r, job = false) {
    const t = taskOf(r);
    show(
      job ? '作业详情' : '执行回执',
      line(r.name, r.account || deviceName(r.device), '', logo(r)) +
        line(
          job ? r.status_label : r.outcome,
          stamp(r.created_at || r.updated_at) + ' · ' + trigger(r),
          '',
          TB.yue('idle-loop'),
        ) +
        line(
          '执行详情',
          [r.detail, reading(r), r.elapsed_ms != null ? r.elapsed_ms + ' ms' : '', r.acked_at ? '已忽略' : '']
            .filter(Boolean)
            .join(' · ') || '暂无补充信息',
        ) +
        (t ? button('task:' + byTask(t), '查看任务') : '') +
        (issues.includes(r) ? button('ack:' + issues.indexOf(r), '忽略此次异常') : ''),
    );
    feedback(drawer.querySelector('[data-yue]').closest('.line'), r.status);
  }
  // 只对明确的完成状态庆祝。排队、已送达和结果待核实都不能当作成功回执。
  function feedback(target, status) {
    const success = ['done', 'ok'].includes(status);
    const failed = ['error', 'failed', 'expired', 'needs_auth'].includes(status);
    const waiting = ['pending', 'delivered', 'queued', 'running'].includes(status);
    const pet = drawer.querySelector('[data-yue]');
    pet.dataset.yue = success ? 'celebrate' : failed ? 'concerned' : waiting ? 'wait-confirm' : 'notice-card';
    TB.syncYue();
    if (success || failed) {
      const color = success ? 'var(--ok-soft)' : 'var(--danger-soft)';
      TB.animate(target, [{ backgroundColor: color }, { backgroundColor: 'transparent' }], 800);
    } else TB.enter(target);
  }
  function editor(t) {
    let times = [...t.times],
      days = t.weekdays.length ? [...t.weekdays] : weekdays,
      batch = false;
    show(
      '调整执行时间',
      line(t.name, '云端 · ' + (t.account || t.device_name), '', logo(t)) +
        `<form id="edit-times"><div class="line"><b class="fill">执行时间</b><button class="db plain" type="button" id="batch">批量编辑</button></div>
      <div id="slots"></div><label id="bulk" hidden>用空格或逗号分隔多个时间<textarea rows="3" placeholder="08:30 12:00 21:15"></textarea></label>
      <h3>重复</h3><div class="actions" id="presets"></div><div class="actions" id="days"></div>
      <div id="preview"></div><p class="muted">按 ${esc(t.timezone)} 预览，不含随机延迟。网页改时只对云端生效，客户端主动更改排期后会恢复跟随。若今天已有时点过去，保存后云端可能立即补跑最近一次。</p>
      <button class="db primary" type="submit">保存排期</button> ${t.overridden ? button('reset:' + byTask(t), '恢复跟随客户端') : ''}</form>`,
    );
    const form = $('#edit-times'),
      bulk = $('#bulk textarea'),
      presets = [weekdays, [1, 2, 3, 4, 5], [6, 0]];
    function parse() {
      const raw = batch ? bulk.value.trim().split(/[，,、;；\s]+/) : times;
      return [...new Set(raw.filter(Boolean))].sort();
    }
    function valid() {
      return parse().length && parse().every((v) => /^([01][0-9]|2[0-3]):[0-5][0-9]$/.test(v));
    }
    function update() {
      const values = parse();
      const previous = $('#preview').textContent;
      $('#preview').innerHTML =
        icon('calendar-clock') +
        ' 下次计划<strong>' +
        (!valid()
          ? '请输入有效时间'
          : !days.length
            ? '请选择星期'
            : preview({ ...t, times: values, weekdays: days })) +
        '</strong>' +
        repeat(days) +
        ' · ' +
        values.length +
        ' 个时点';
      form.querySelector('[type=submit]').disabled = !valid() || !days.length;
      if (previous && previous !== $('#preview').textContent) TB.enter($('#preview strong'));
    }
    function render() {
      $('#slots').innerHTML =
        times
          .map(
            (v, i) =>
              `<span><input type="time" value="${esc(v)}" data-slot="${i}" aria-label="时间 ${i + 1}"><button class="db plain" type="button" data-remove="${i}" aria-label="移除时间">${icon('x', 13)}</button></span>`,
          )
          .join('') + '<button class="db" id="add-time" type="button">＋ 添加</button>';
      $('#presets').innerHTML = presets
        .map(
          (p, i) =>
            `<button class="db" type="button" data-preset="${i}" aria-pressed="${repeat(p) === repeat(days) && !!days.length}">${repeat(p)}</button>`,
        )
        .join('');
      $('#days').innerHTML = weekdays
        .map(
          (d) =>
            `<button class="db" type="button" data-week="${d}" aria-pressed="${days.includes(d)}">${week[d]}</button>`,
        )
        .join('');
      update();
    }
    form.oninput = (e) => {
      if (e.target.matches('[data-slot]')) times[e.target.dataset.slot] = e.target.value;
      update();
    };
    form.onclick = (e) => {
      const b = e.target.closest('button');
      if (!b || b.type === 'submit' || b.dataset.do) return;
      const { week, remove, preset } = b.dataset;
      if (b.id === 'batch') {
        if (batch) {
          if (!valid()) {
            bulk.setCustomValidity('请按 HH:mm 格式输入时间');
            bulk.reportValidity();
            bulk.setCustomValidity('');
            return;
          }
          times = parse();
        } else bulk.value = times.join(' ');
        batch = !batch;
        $('#bulk').hidden = !batch;
        $('#slots').hidden = batch;
        b.textContent = batch ? '逐个编辑' : '批量编辑';
      }
      if (b.id === 'add-time') times.push('');
      if (remove != null) times.splice(+remove, 1);
      if (preset != null) days = presets[preset];
      if (week != null) days = days.includes(+week) ? days.filter((d) => d !== +week) : [...days, +week];
      render();
      if (b.id === 'add-time') {
        const input = form.querySelectorAll('input[type=time]')[times.length - 1];
        TB.enter(input.parentElement);
        input.focus();
      } else if (b.id === 'batch' || remove != null) {
        TB.enter(batch ? $('#bulk') : $('#slots'));
        if (remove != null) ($('#slots [data-remove="' + remove + '"]') || $('#add-time')).focus();
      } else if (week != null || preset != null) {
        const active = form.querySelector(
          week != null ? '[data-week="' + week + '"]' : '[data-preset="' + preset + '"]',
        );
        active.focus({ preventScroll: true });
        TB.animate(active, [{ scale: '.95' }, { scale: '1' }], 120);
      }
    };
    form.onsubmit = (e) => {
      e.preventDefault();
      if (valid() && days.length) perform(form.querySelector('[type=submit]'), () => save(t, parse(), days));
    };
    render();
  }
  async function save(t, times, weekdays) {
    const result = await request('schedule', {
      device: t.device,
      task: t.task,
      expected: t.expected,
      times,
      weekdays,
      reset: !times,
    });
    drawer.close();
    say(result.overridden ? '已保存云端排期' : '已恢复跟随客户端');
    await reload();
  }
  function mine() {
    return (
      heading('我的') +
      line(
        data.email,
        data.is_admin ? '管理员' : '云端账号',
        link('/account#security', '账号安全'),
        icon('user-round', 20),
      ) +
      '<section class="box">' +
      Array.from(rail.querySelectorAll('.rail-nav a,.assistant'))
        .filter((a) => !['/', '/#logs', '/#cloud'].includes(a.getAttribute('href')))
        .map(
          (a) =>
            `<a class="line" href="${a.getAttribute('href')}">${icon(a.dataset.icon || 'user-round')}<b class="fill">${a.title}</b>${icon('chevron-right')}</a>`,
        )
        .join('') +
      '</section><button class="db" form="sign-out">退出账号</button>'
    );
  }
  function results(changed = true) {
    const target = $('#results');
    if (!target) return;
    if (page === 'cloud') target.innerHTML = cloudBody();
    else if (page === 'accounts') target.innerHTML = accountRows();
    else if (page === 'logs')
      target.innerHTML =
        '<section class="box">' +
        (logRows().map(logLine).join('') || blank('还没有匹配的执行记录。')) +
        '</section>';
    else
      target.innerHTML =
        (filter === 3 ? issueBanner() : '') + rows(data.tasks.filter((t) => match(t) && categories[filter][1](t)));
    if (changed) TB.enter(target);
  }
  function selectFilter(i) {
    filter = i;
    main.querySelectorAll('[data-do^="tab:"]').forEach((button) => {
      button.setAttribute('aria-pressed', button.dataset.do === 'tab:' + i);
    });
    // 筛选不重建时间轴，保留回放位置、玥玥播放器和搜索框焦点。
    results();
  }
  function issueBanner() {
    return issues.length
      ? `<div class="issue-note">${icon('circle-alert')}<span class="fill">近 72 小时有 ${issues.length} 条异常待处理</span>${button('issues', '查看异常')}</div>`
      : '';
  }
  function render() {
    const scroll = main.scrollTop;
    dispose?.();
    dispose = null;
    if (page === 'accounts')
      main.innerHTML =
        heading('账号与授权', link('/account#security', '账号安全', 'shield-check', 'primary')) +
        '<div class="filters">' +
        search('搜索账号或关联任务', false) +
        tabs(['全部', '只看异常']) +
        '</div>' +
        issueBanner() +
        '<div id="results"></div>';
    else if (page === 'logs')
      main.innerHTML =
        heading('执行日志', button('footprint', '我的足迹') + button('export', '导出记录', 'download')) +
        tabs(['全部 ' + data.runs.length, '异常 ' + data.runs.filter(issueRun).length, '云端', '网页触发']) +
        '<div class="filters">' +
        search() +
        '</div>' +
        footprint() +
        '<div id="results"></div>';
    else if (page === 'cloud')
      main.innerHTML =
        heading('云端中心', refresh + pair) +
        line(
          data.email,
          '最近刷新 ' + stamp(Date.now() / 1000),
          '<span class="mark ok">' + data.bindings.online + ' 台在线</span>',
          icon('cloud', 19),
        ) +
        tabs(['概览', '同步任务', '设备', '调度诊断']) +
        issueBanner() +
        '<div id="results"></div>';
    else if (page === 'mine') main.innerHTML = mine();
    else {
      main.innerHTML = plan();
      dispose = window.renderValley($('#valley'), {
        tasks: data.tasks,
        runs: data.runs,
        attention: !$('#attention').hidden,
        onTask: detail,
        onRun: receipt,
      });
    }
    results(false);
    TB.syncYue();
    main.scrollTop = scroll;
    TB.enter(main);
    document.title = main.querySelector('h1').textContent + ' · TimerBox Web';
  }
  function navigate() {
    if (!data) return;
    drawer.close();
    page = location.hash.slice(1);
    filter = 0;
    query = device = '';
    if (page === 'credentials') page = 'cloud';
    if (page === 'pending') filter = 3;
    render();
    main.scrollTop = 0;
    if (location.hash === '#credentials') main.scrollTop = main.scrollHeight;
    if (page === 'yue') {
      history.replaceState(null, '', '/');
      show(
        '盒仔玥玥 · 快捷查询',
        line(
          '今日概览',
          data.tasks.length +
            ' 个任务 · ' +
            issues.length +
            ' 条待处理 · ' +
            data.devices.filter((d) => !d.online).length +
            ' 台离线',
          '',
          TB.yue('greet-wave'),
        ) +
          button('problems', '看看异常账号', 'key-round') +
          link('/#logs', '查看执行结果', 'history') +
          button('devices', '查看在线设备', 'monitor'),
      );
    }
  }
  async function reload() {
    if (loading) return;
    loading = true;
    const refreshButton = $('[data-do="refresh"]');
    if (refreshButton) {
      refreshButton.disabled = true;
      refreshButton.setAttribute('aria-busy', 'true');
    }
    try {
      const first = !data;
      data = await request('workspace');
      // 网页指令可提供设备回执，不能把它当作一条云端作业或推测客户端其他历史。
      for (const c of data.commands) {
        const t = taskOf(c);
        data.runs.push({
          ...c,
          name: t?.name || c.task,
          site: t?.site,
          account: '',
          cloud: false,
          trigger: 'web',
          outcome: c.status_label,
          created_at: c.done_at || c.created_at,
          status: { done: 'ok', failed: 'error', expired: 'error' }[c.status] || 'pending',
        });
      }
      data.runs.sort((a, b) => b.created_at - a.created_at);
      data.runs = data.runs.slice(0, 200);

      issues = [
        ...data.runs.filter((r) => r.cloud && issueRun(r)),
        ...data.jobs.filter((j) => ['failed', 'needs_auth', 'uncertain'].includes(j.status)),
      ].filter((r) => {
        const at = r.created_at || r.updated_at;
        return (
          !r.acked_at &&
          at > Date.now() / 1000 - 72 * 3600 &&
          !data.runs.some((s) => same(s, r) && s.status === 'ok' && s.created_at > at)
        );
      });
      const attention = $('#attention'),
        pending = data.tasks.filter(affected).length + issues.filter((r) => !taskOf(r)).length;
      attention.hidden = !pending;
      attention.innerHTML = icon('circle-alert', 14) + ' 待处理 ' + pending;
      const tier = data.membership;
      if (tier && tier.tier !== 'free' && tier.name) {
        const entry = $('.rail a[href="/member"]');
        let badge = entry.querySelector('small');
        if (!badge) {
          badge = document.createElement('small');
          entry.append(badge);
        }
        badge.textContent = tier.name;
      }
      document
        .querySelectorAll('#bell,.rail a[href="/member#notices"]')
        .forEach((el) => el.classList.toggle('has-unread', data.unread_notices > 0));
      $('#summary').hidden = true;
      main.hidden = false;
      if (first) navigate();
      else render();
    } catch (err) {
      if (!main.children.length || !data || (!dispose && page === '')) {
        main.hidden = true;
        $('#summary').hidden = false;
      }
      say(err.message);
    } finally {
      loading = false;
      if (refreshButton) {
        refreshButton.disabled = false;
        refreshButton.removeAttribute('aria-busy');
      }
    }
  }
  async function perform(b, fn) {
    b.disabled = true;
    b.setAttribute('aria-busy', 'true');
    try {
      await fn();
    } catch (e) {
      if (drawer.open) {
        const alert = drawer.querySelector('[role=alert]');
        alert.textContent = e.message;
        alert.hidden = false;
        TB.enter(alert);
      } else say(e.message);
    } finally {
      b.removeAttribute('aria-busy');
      if (b.isConnected) b.disabled = false;
    }
  }
  async function submit(t) {
    const confirmation = drawer.querySelector('.confirm-note');
    const answer = await request('trigger', { device: t.device, task: t.task });
    if (!drawer.open || !confirmation.isConnected) return;
    const status = { queued: '已排队', already_queued: '已在队列中', already_done: '今天已完成' }[answer.status];
    show(
      '执行进度',
      line(t.name, status, '', logo(t)) +
        '<div class="confirm-note">' +
        TB.yue(answer.status === 'already_done' ? 'notice-card' : 'wait-confirm') +
        '<div id="progress" role="status"></div></div>' +
        button('refresh', '刷新记录', 'refresh-cw') +
        link('/#logs', '执行日志'),
    );
    const target = $('#progress');
    if (answer.kind === 'cloud') {
      await reload();
      target.innerHTML = '<p>请在云端中心查看作业状态，完成后可查看执行回执。</p>' + button('jobs', '调度诊断');
      return;
    }
    for (let i = 0; i < 30 && target.isConnected && drawer.open; i++) {
      const c = await request('commands/' + encodeURIComponent(answer.command_id));
      if (!target.isConnected || !drawer.open) return;
      const text = [c.status_label, c.detail].filter(Boolean).join(' · ');
      if (target.textContent !== text || target.dataset.status !== c.status) {
        target.textContent = text;
        target.dataset.status = c.status;
        feedback(target.parentElement, c.status);
      }
      if (c.done_at || ['expired', 'done', 'failed'].includes(c.status)) {
        await reload();
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 2000));
    }
  }
  function go(hash, index) {
    history.pushState(null, '', '/#' + hash);
    dispatchEvent(new Event('hashchange'));
    selectFilter(index);
  }
  async function action(raw) {
    const [op, id] = raw.split(':'),
      i = Number(id),
      t = data.tasks[i];
    switch (op) {
      case 'refresh':
        drawer.close();
        await reload();
        break;
      case 'close':
        drawer.close();
        break;
      case 'tab':
        if (filter !== i) selectFilter(i);
        break;
      case 'range':
        range = i ? 30 : 7;
        $('.footprint').outerHTML = footprint();
        $('#desk [data-do="range:' + i + '"]').focus({ preventScroll: true });
        TB.enter($('#chart'));
        break;
      case 'clear':
        query = device = '';
        main.querySelectorAll('.searchbar input,.searchbar select').forEach((el) => (el.value = ''));
        selectFilter(0);
        break;
      case 'task':
        detail(t);
        break;
      case 'account':
        account(t);
        break;
      case 'receipt':
        receipt(data.runs[i]);
        break;
      case 'job':
        receipt(data.jobs[i], true);
        break;
      case 'credential':
        credential(i);
        break;
      case 'device': {
        const d = data.devices[i];
        show(
          '设备详情',
          line(d.name, d.online ? '在线' : '离线') +
            block(
              '关联任务',
              data.tasks
                .filter((t) => t.device === d.id)
                .map((t) => line(t.name, where(t), button('task:' + byTask(t), '查看任务'), logo(t)))
                .join('') || blank('尚无任务'),
            ) +
            link('/devices', '管理与吊销'),
        );
        break;
      }
      case 'edit':
        editor(t);
        break;
      case 'reset':
        show(
          '恢复跟随客户端',
          line(t.name, '网页调整的排期将被取消。如果客户端今天的计划时间已过，云端可能立即补跑。') +
            button('restore:' + i, '确认恢复', '', 'primary') +
            button('edit:' + i, '取消'),
        );
        break;
      case 'restore':
        await save(t);
        break;
      case 'confirm':
        show(
          '确认立即执行',
          line(t.name, where(t) + ' · ' + (t.account || t.site), '', logo(t)) +
            '<p class="confirm-note">' + TB.yue('wait-confirm') + '将向' +
            (cloud(t) ? '云端' : '对应电脑') +
            '提交一次执行请求，原有排期保持不变。</p>' +
            button('submit:' + i, '确认执行', 'play', 'primary') +
            button('close', '取消'),
        );
        break;
      case 'submit':
        await submit(t);
        break;
      case 'jobs':
        go('cloud', 3);
        break;
      case 'devices':
        go('cloud', 2);
        break;
      case 'problems':
        go('accounts', 1);
        break;
      case 'issues':
        show(
          '待处理异常',
          issues
            .map((r) =>
              line(
                r.name,
                r.outcome || r.status_label,
                button(r.created_at ? 'receipt:' + byRun(r) : 'job:' + data.jobs.indexOf(r), '查看'),
              ),
            )
            .join('') + button('ack:all', '全部忽略'),
        );
        break;
      case 'ack': {
        const items = (id === 'all' ? issues : [issues[i]]).map((r) => ({
          kind: r.created_at ? 'run' : 'job',
          id: r.id,
        }));
        for (let n = 0; n < items.length; n += 200)
          await request('issues/ack', { items: items.slice(n, n + 200) });
        drawer.close();
        await reload();
        say('已忽略，历史记录仍可查看');
        break;
      }
      case 'day':
        show(
          id + ' · 执行记录',
          data.runs
            .filter((r) => stamp(r.created_at).startsWith(id))
            .map(logLine)
            .join('') || blank('暂无记录'),
        );
        break;
      case 'footprint':
        $('.footprint').scrollIntoView();
        break;
      case 'save-card':
        card();
        break;
      case 'export': {
        const url = URL.createObjectURL(
          new Blob([JSON.stringify(logRows(), null, 2)], { type: 'application/json' }),
        );
        download('TimerBox-执行记录.json', url);
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        break;
      }
    }
  }
  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-do]');
    if (b) perform(b, () => action(b.dataset.do));
    if (e.target.closest('#attention') && location.hash === '#pending') navigate();
    if (e.target.closest('#drawer a')) drawer.close();
  });
  main.addEventListener('input', (e) => {
    if (e.target.matches('.searchbar input')) {
      query = e.target.value;
      results();
    }
  });
  main.addEventListener('change', (e) => {
    if (e.target.matches('.searchbar select')) {
      device = e.target.value;
      results();
    }
  });
  addEventListener('hashchange', navigate);
  $('#summary').hidden = true;
  reload();
})();
