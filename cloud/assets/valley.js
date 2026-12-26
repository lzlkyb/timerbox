(() => {
  const esc = (value) =>
    String(value ?? '').replace(
      /[&<>"']/g,
      (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c],
    );
  const pad = (n) => String(n).padStart(2, '0');
  const day = (d) => [d.getFullYear(), pad(d.getMonth() + 1), pad(d.getDate())].join('-');
  const clock = (d) => pad(d.getHours()) + ':' + pad(d.getMinutes());
  const dateOf = (run) => new Date(run.created_at * 1000);
  const nameOf = (r) =>
    (r.name || r.site || '执行记录') + (r.account && !r.name?.includes(r.account) ? ' · ' + r.account : '');
  const source = (t) => (t.executor === 'cloud' ? '云端' : t.device_name || '电脑');
  const trigger = (r) =>
    typeof r.cloud === 'boolean'
      ? r.cloud
        ? '云端'
        : '电脑'
      : { schedule: '定时', web: '网页手动', manual: '手动', retry: '重试', handoff: '本机交接' }[r.trigger] ||
        r.trigger ||
        '执行';
  const alive = (t) => t.enabled && !t.paused;
  const icon = (name, size = 14) => window.TB.icon(name, size);
  const logo = (r) =>
    '<span class="tv-logo">' +
    (window.TB.site(r.site || r.kind || '') || esc(Array.from(nameOf(r))[0])) +
    '</span>';
  const btn = (action, body, label = '', disabled = false) =>
    `<button type="button" data-act="${action}" ${label ? `aria-label="${esc(label)}" title="${esc(label)}"` : ''} ${disabled ? 'disabled' : ''}>${body}</button>`;
  let sequence = 0;
  // 与 ScheduleOverview 共用山景路径，渐变 ID 按实例隔离。
  const scenery = (id) => `<svg aria-hidden="true" class="tv-sky" viewBox="0 0 600 180" preserveAspectRatio="none">
 <defs><linearGradient id="${id}-haze" x2="0" y2="1"><stop stop-color="var(--mist, #f9b572)"/><stop offset="1" stop-color="#fff5d9"/></linearGradient><linearGradient id="${id}-hill" x2="1" y2=".1"><stop stop-color="#e29754" stop-opacity="0"/><stop offset=".9" stop-color="var(--hill, #ed995a)"/></linearGradient></defs>
 <g class="tv-sun"><circle cx="399" cy="77" r="106" fill="#fff6c9" opacity=".28"/><circle cx="399" cy="77" r="79" fill="#fff8de" opacity=".54"/><circle cx="399" cy="77" r="54" fill="#fff8df"/></g><path fill="url(#${id}-haze)" opacity=".85" d="M0 117 Q64 111 123 87 T222 83 Q269 102 318 76 T417 73 Q462 87 508 61 T600 41 V180H0Z"/>
 <path fill="url(#${id}-hill)" opacity=".6" d="M0 134 Q97 70 186 95 T337 97 Q422 121 481 82 T600 74 V180H0Z"/><path fill="url(#${id}-hill)" opacity=".48" d="M0 116 Q64 110 151 124 T332 111 Q438 104 492 117 T600 85V180H0Z"/>
 <path class="tv-stars" fill="currentColor" d="M232 25l2 6 5 2-5 2-2 6-2-6-5-2 5-2z M308 46l1 4 4 1-4 1-1 4-1-4-4-1 4-1z M504 38l2 5 4 1-4 2-2 5-1-5-5-2 5-1z"/>
 <g class="tv-birds" fill="none" stroke="#a46235" stroke-width="1.6" stroke-linecap="round" opacity=".68"><path d="M244 45q6 -1 10 4q2 -6 9 -7M273 32q4 0 7 3q3 -5 8 -5M278 59q4 0 6 3q3 -4 7 -4"/></g></svg>`;

  window.renderValley = (el, { tasks = [], runs = [], attention, onTask, onRun }) => {
    const root = document.createElement('section');
    root.className = 'tv-valley';
    root.setAttribute('aria-label', '调度概览');
    root.innerHTML =
      '<div class="tv-board">' +
      scenery('tv' + ++sequence) +
      '<div class="tv-content"></div></div><dialog aria-label="时间表"></dialog>';
    el.replaceChildren(root);
    const find = (s) => root.querySelector(s);
    const board = find('.tv-board'),
      content = find('.tv-content'),
      panel = find('dialog');
    const pet = btn('yue', TB.yue('idle-loop'), '盒仔玥玥 · 快捷查询');
    function pose(clip) {
      content.querySelector('[data-yue]').dataset.yue = clip;
      TB.syncYue();
    }
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const other = [];
    const calendars = new Map();
    // 按浏览器当天的真实分钟映射到任务所在星期，跨日和夏令时跳时都由 Intl 处理。
    function calendar(timeZone) {
      if (calendars.has(timeZone)) return calendars.get(timeZone);
      let fmt;
      try {
        fmt = new Intl.DateTimeFormat('en-GB', {
          timeZone,
          weekday: 'short',
          hour: '2-digit',
          minute: '2-digit',
          hourCycle: 'h23',
        });
      } catch {
        return null;
      }
      const result = new Map();
      const start = new Date(date() + 'T00:00'),
        end = new Date(start);
      end.setDate(end.getDate() + 1);
      for (let ms = +start; ms < +end; ms += 60000) {
        const key = fmt.format(ms);
        const time = key.slice(-5);
        if (!result.has(time)) result.set(time, []);
        result
          .get(time)
          .push({
            weekday: ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'].indexOf(key.slice(0, 3)),
            local: clock(new Date(ms)),
          });
      }
      calendars.set(timeZone, result);
      return result;
    }
    const seen = new Set();
    const history = [...runs]
      .sort((a, b) => b.created_at - a.created_at)
      .filter((r) => {
        const key = JSON.stringify([r.device, r.id]);
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      });
    const events = history.slice(0, 6).reverse(),
      last = events.length - 1;
    const taskFor = (r) => tasks.findIndex((t) => t.device === r.device && t.task === r.task);
    let selected = '',
      slots,
      groups,
      index = last,
      reviewing = false,
      timer,
      tick;
    const date = () => selected || day(new Date());
    const heading = () => (selected ? selected.slice(5) + ' 时间表' : '今日时间表');
    const observer = new ResizeObserver(layout);

    function preferences() {
      const hour = new Date().getHours();
      let light;
      try {
        light = localStorage.getItem('tb.light');
      } catch {
        /* 禁用站点存储时沿用自动光线和系统动效偏好。 */
      }
      board.dataset.period =
        light === 'night'
          ? 'night'
          : light === 'day'
            ? 'morning'
            : hour < 5 || hour >= 19
              ? 'night'
              : hour < 11
                ? 'morning'
                : hour < 15
                  ? 'noon'
                  : 'sunset';
    }
    function plan() {
      observer.disconnect();
      reviewing = false;
      const now = new Date(),
        hour = now.getHours();
      preferences();
      const upcoming = tasks
        .filter((t) => alive(t) && (t.executor === 'cloud' || t.online) && t.next_run_at * 1000 > now.getTime())
        .sort((a, b) => a.next_run_at - b.next_run_at)[0];
      const next = upcoming && new Date(upcoming.next_run_at * 1000);
      const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
      const when = !next
        ? ''
        : day(next) === day(now)
          ? '今天'
          : day(next) === day(tomorrow)
            ? '明天'
            : day(next).slice(5);
      const weekday = new Date(date() + 'T12:00').getDay();
      if (board.dataset.day !== date()) calendars.clear();
      board.dataset.day = date();
      other.length = 0;
      slots = tasks
        .flatMap((t, i) => {
          const foreign = t.timezone && t.timezone !== zone;
          const map = foreign && calendar(t.timezone);
          if (foreign && !map) {
            other.push(t);
            return [];
          }
          return t.times
            .filter((s) => /^([01]?[0-9]|2[0-3]):[0-5][0-9]$/.test(s))
            .flatMap((s) => {
              const original = s.padStart(5, '0');
              const matches = foreign ? map.get(original) || [] : [{ weekday, local: original }];
              return matches
                .filter((m) => !t.weekdays.length || t.weekdays.includes(m.weekday))
                .map(({ local: time }) => {
                  const [h, m] = time.split(':').map(Number);
                  return {
                    t,
                    i,
                    time,
                    minute: h * 60 + m,
                    origin: foreign ? t.timezone + ' ' + original : '',
                    reason: !alive(t) ? '已暂停' : '',
                  };
                });
            });
        })
        .sort((a, b) => a.minute - b.minute);
      groups = [];
      for (const slot of slots) {
        if (slot.reason) continue;
        const group = groups.at(-1);
        if (group && slot.minute - group[0].minute < 52) group.push(slot);
        else groups.push([slot]);
      }
      const markers = groups
        .map((g, j) => {
          const { t, i } = g[0];
          const label = g.map((s) => s.time + ' ' + s.t.name + ' · ' + source(s.t)).join('，');
          return btn(
            g.length > 1 ? 'group:' + j : 'task:' + i,
            `<span class="tv-brand" data-cloud="${t.executor === 'cloud'}">${logo(t)}</span>${g.length > 1 ? '<small>+' + (g.length - 1) + '</small>' : ''}`,
            label,
          );
        })
        .join('');
      const percent = (hour * 60 + now.getMinutes()) / 14.4;
      const caption = upcoming ? source(upcoming) + ' · ' + when : '按计划自动运行';
      // 分钟刻度刷新时保留播放器，避免重播提醒或打断待机动作。
      const previous = content.querySelector('.tv-top:not(.tv-review) [data-act="yue"]');
      // 换日后仍需由原生 dialog 将焦点还给原来的入口。
      const opener = content.querySelector('[data-act="agenda"]');
      content.innerHTML = `<div class="tv-top">
        <div class="tv-next"><span>${icon('clock-3')} 下次执行</span><strong>${next ? clock(next) : '—'}</strong></div>
        <div class="tv-info"><b title="${esc(upcoming?.name)}">${esc(upcoming?.name || '暂无计划')}</b><span title="${esc(caption)}">${esc(caption)}</span></div>
        ${pet}<div class="tv-actions">${btn('agenda', heading() + icon('chevron-right', 16))}
        ${events.length ? btn('replay', icon('history') + '执行回放') : ''}</div></div>
        <div class="tv-axis" role="group" aria-label="${date()} 计划时点，不含随机延迟和重试">
          ${!selected ? `<div class="tv-now" style="width:${percent}%"></div><time style="left:clamp(11px,${percent}%,100% - 11px)">${clock(now)}</time>` : ''}
          <div class="tv-markers">${markers}</div>
          <div class="tv-ticks">${Array.from({ length: 9 }, (_, i) => '<span>' + pad(3 * i) + '</span>').join('')}</div>
        </div>`;
      observer.observe(find('.tv-axis'));
      if (opener) {
        const updated = content.querySelector('[data-act="agenda"]');
        opener.replaceChildren(...updated.childNodes);
        updated.replaceWith(opener);
      }
      const figure = find('[data-act="yue"]');
      if (previous) figure.replaceWith(previous);
      else {
        if (attention) figure.querySelector('[data-yue]').dataset.yue = 'notice-card';
        figure.onmouseenter = () => pose('look-user');
        figure.onmouseleave = () => pose('idle-loop');
      }
      TB.syncYue();
      layout();
    }

    // 先限制两端位置再排层，避免午夜附近的宽标记挤到相邻时点。
    function layout() {
      const axis = find('.tv-axis');
      if (!axis) return;
      const ends = [],
        width = axis.clientWidth;
      [...find('.tv-markers').children].forEach((button, i) => {
        const size = button.offsetWidth;
        const x = Math.max(0, Math.min(width - size, (groups[i][0].minute / 1440) * width - size / 2));
        let lane = 0;
        while (ends[lane] + 7 > x) lane++;
        ends[lane] = x + size;
        button.style.left = x + 'px';
        button.style.bottom = 9 + 31 * lane + 'px';
      });
      axis.style.marginTop = 40 + 31 * Math.max(0, ends.length - 1) + 'px';
    }

    function show(title, html) {
      stop();
      panel.setAttribute('aria-label', title);
      panel.innerHTML = '<header><b>' + title + '</b>' + btn('close', icon('x', 16), '关闭') + '</header>' + html;
      if (!panel.open) panel.showModal();
      else {
        panel.querySelector('button').focus();
        TB.enter(panel.querySelector('.tv-dates'));
      }
      TB.syncYue();
      panel.scrollTop = 0;
    }
    const row = (action, r, label, meta) =>
      btn(
        action,
        logo(r) + '<span><b>' + esc(label) + '</b><small>' + esc(meta) + '</small></span>' + icon('chevron-right'),
      );
    function agenda(group) {
      const items = (group || slots)
        .map(({ t, i, time, reason, origin }) =>
          row(
            'task:' + i,
            t,
            time + '　' + t.name,
            [source(t), t.account, origin, reason].filter(Boolean).join(' · '),
          ),
        )
        .join('');
      const separate = other
        .map((t) =>
          row(
            'task:' + tasks.indexOf(t),
            t,
            t.name,
            [source(t), t.timezone || '时区待同步', t.times.join(' / '), alive(t) ? '' : '已暂停']
              .filter(Boolean)
              .join(' · '),
          ),
        )
        .join('');
      show(
        heading(),
        `<div class="tv-dates">${btn('prevDay', icon('chevron-left'), '前一天')}
        <input aria-label="选择日期" type="date" value="${date()}">${btn('nextDay', icon('chevron-right'), '后一天')}${btn('today', '今天')}</div>
        <p>${esc(zone)} · 按计划设定时点排列，不含随机延迟和重试。</p>
        ${group ? btn('agenda', '显示全天计划') : ''}${items || '<p>当日暂无本时区计划</p>'}
        ${!group && separate ? '<h4>其他时区及待同步计划</h4>' + separate : ''}`,
      );
    }
    function setDate(value) {
      selected = value === day(new Date()) ? '' : value;
      plan();
      agenda();
    }
    function assistant() {
      // 仅依据本次返回的最新回执提示，缺少凭据状态时不能断言授权正常。
      const auth = tasks.filter((t) => {
        const r = history.find(
          (r) =>
            r.device === t.device && r.task === t.task && (!t.account || !r.account || t.account === r.account),
        );
        return (
          r &&
          r.status !== 'ok' &&
          /重新授权|登录已过期|登录失效|授权过期|授权失效/.test(r.outcome + ' ' + r.detail)
        );
      });
      const today = history.filter((r) => (r.day || day(dateOf(r))) === day(new Date()));
      const offline = new Map(
        tasks.filter((t) => t.online === false).map((t) => [t.device, t.device_name || '电脑']),
      );
      const section = (title, items) =>
        '<details><summary>' +
        title +
        '</summary>' +
        (items.join('') || '<p>当前数据中暂无匹配记录</p>') +
        '</details>';
      show(
        '盒仔玥玥',
        '<div class="tv-hello">' +
          TB.yue('listen') +
          '<b>' +
          (auth.length ? '有 ' + auth.length + ' 项任务需要检查授权' : '今天想了解什么？') +
          '</b><p>快捷查询 · 仅依据本页任务和回执</p></div>' +
          section(
            '哪些账号需要重新授权？',
            auth.map((t) => row('task:' + tasks.indexOf(t), t, nameOf(t), source(t))),
          ) +
          section(
            '看看今天的执行结果',
            today.map((r) => row('run:' + history.indexOf(r), r, nameOf(r), clock(dateOf(r)) + ' · ' + r.outcome)),
          ) +
          section(
            '哪台设备离线了？',
            Array.from(offline.values(), (name) => '<p>' + esc(name) + ' · 离线</p>'),
          ),
      );
    }

    const position = (i) => (last ? (i / last) * 100 : 50) + '%';
    const verdict = (r) => r.outcome || { ok: '成功', error: '失败', skip: '跳过', pending: '等待中' }[r.status];
    function replay() {
      observer.disconnect();
      reviewing = true;
      index = last;
      content.innerHTML = `<div class="tv-top tv-review"><div class="tv-summary" aria-live="polite"></div>${pet}
        <div class="tv-actions">${btn('back', icon('calendar-clock') + '返回计划')}${btn('locate', '查看任务')}</div></div>
        <div class="tv-controls">${btn('play', icon('play', 16), '播放回放', !last)}
          <div class="tv-track"><div></div><input type="range" aria-label="拖动回放进度" min="0" max="${last}" ${last ? '' : 'disabled'}>
          ${events
            .map((r, j) =>
              btn(
                'point:' + j,
                logo(r) +
                  (['error', 'pending'].includes(r.status) ? '<i>!</i>' : '') +
                  '<time>' +
                  clock(dateOf(r)) +
                  '</time>',
                [nameOf(r), day(dateOf(r)), clock(dateOf(r)), verdict(r)].join(' · '),
              ),
            )
            .join('')}</div>
          ${btn('prev', icon('chevron-left', 16), '上一条')}${btn('next', icon('chevron-right', 16), '下一条')}</div>`;
      move(last);
      TB.enter(content);
    }
    const control = (action) => find('[data-act="' + action + '"]');
    function stop() {
      clearTimeout(timer);
      timer = null;
      if (!reviewing) return;
      const play = control('play');
      play.innerHTML = icon('play', 16);
      play.ariaLabel = play.title = '播放回放';
    }
    function move(i, auto = false, dragging = false) {
      if (!auto || i === last) stop();
      const changed = i !== index;
      index = i;
      const r = events[i],
        d = dateOf(r);
      pose({ ok: 'celebrate', error: 'concerned', pending: 'notice-card' }[r.status] || 'idle-loop');
      const title = nameOf(r),
        info = r.detail === r.outcome ? '' : r.detail;
      const gain = r.status === 'ok' && /^(获得 |本次净增 )/.test(info);
      find('.tv-summary').innerHTML =
        `<div class="tv-caption"><span>${icon('history')}执行回放 ${i + 1} / ${events.length}</span>
        <span>${esc(trigger(r))} · ${day(d).slice(5)} ${clock(d)}</span>${btn('detail', '本次明细' + icon('chevron-right', 13))}</div>
        <b title="${esc(title)}">${esc(title)}</b>
        <div class="tv-result" data-status="${esc(r.status)}"><strong title="${esc(verdict(r))}">${esc(gain ? info.replace(/^(获得 |本次净增 )/, '+') : verdict(r))}</strong>
        <span title="${esc(info)}">${esc(gain ? verdict(r) : info)}</span></div>`;
      if (changed && !dragging) TB.enter(find('.tv-summary'));
      control('locate').hidden = taskFor(r) < 0;
      control('prev').disabled = !i;
      control('next').disabled = i === last;
      find('.tv-track > div').style.width = position(i);
      const slider = find('.tv-track input');
      slider.value = i;
      slider.setAttribute('aria-valuetext', title);
      events.forEach((_, j) => {
        const point = control('point:' + j);
        point.style.left = position(j);
        point.setAttribute('aria-pressed', j === i);
      });
      if (auto && i < last) {
        control('play').innerHTML = icon('pause', 16);
        control('play').ariaLabel = control('play').title = '暂停回放';
        timer = setTimeout(() => move(i + 1, true), 2400);
      }
    }

    function openItem(item, callback) {
      stop();
      panel.close();
      if (item) callback?.(item);
    }
    root.onclick = (e) => {
      if (e.target === panel) {
        const r = panel.getBoundingClientRect();
        if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) panel.close();
        return;
      }
      const button = e.target.closest('[data-act]');
      if (!button) return;
      const [act, n] = button.dataset.act.split(':');
      switch (act) {
        case 'close':
          panel.close();
          break;
        case 'yue':
          assistant();
          break;
        case 'task':
          openItem(tasks[n], onTask);
          break;
        case 'run':
          openItem(history[n], onRun);
          break;
        case 'detail':
          openItem(events[index], onRun);
          break;
        case 'locate':
          openItem(tasks[taskFor(events[index])], onTask);
          break;
        case 'agenda':
          agenda();
          break;
        case 'group':
          agenda(groups[n]);
          break;
        case 'today':
          setDate('');
          break;
        case 'prevDay':
        case 'nextDay': {
          const d = new Date(date() + 'T12:00');
          d.setDate(d.getDate() + (act === 'prevDay' ? -1 : 1));
          setDate(day(d));
          break;
        }
        case 'replay':
          replay();
          control('back').focus();
          break;
        case 'back':
          stop();
          plan();
          TB.enter(content);
          control('replay').focus();
          break;
        case 'play':
          timer ? stop() : move(index === last ? 0 : index, true);
          break;
        case 'prev':
          move(index - 1);
          break;
        case 'next':
          move(index + 1);
          break;
        case 'point':
          move(+n);
          break;
      }
    };
    root.onchange = (e) => {
      if (e.target.type === 'date' && e.target.value) setDate(e.target.value);
    };
    root.oninput = (e) => {
      if (e.target.type === 'range') move(+e.target.value, false, true);
    };
    root.onpointerdown = (e) => {
      const point = e.target.closest('[data-act^="point:"]');
      if (!point || e.button !== 0) return;
      // 阻止站点图片的原生拖放抢走回放轨道的指针捕获。
      e.preventDefault();
      point.parentElement.setPointerCapture(e.pointerId);
      move(+point.dataset.act.split(':')[1]);
    };
    root.onpointermove = (e) => {
      const track = find('.tv-track');
      if (!track?.hasPointerCapture(e.pointerId)) return;
      const rect = track.getBoundingClientRect();
      const i = Math.max(0, Math.min(last, Math.round(((e.clientX - rect.left) / rect.width) * last)));
      if (i !== index) move(i, false, true);
    };
    function refresh() {
      clearTimeout(tick);
      if (document.hidden) return stop();
      if (!reviewing && !panel.open) {
        const focus = content.contains(document.activeElement) && document.activeElement.dataset.act;
        if (selected === day(new Date())) selected = '';
        plan();
        if (focus) control(focus)?.focus({ preventScroll: true });
      }
      tick = setTimeout(refresh, 60000 - (Date.now() % 60000));
    }
    document.addEventListener('visibilitychange', refresh);
    window.addEventListener('storage', preferences);
    window.addEventListener('tb:settings', preferences);
    if (document.hidden) plan();
    else refresh();
    return () => {
      clearTimeout(timer);
      clearTimeout(tick);
      observer.disconnect();
      document.removeEventListener('visibilitychange', refresh);
      window.removeEventListener('storage', preferences);
      window.removeEventListener('tb:settings', preferences);
      panel.close();
      root.remove();
    };
  };
})();
