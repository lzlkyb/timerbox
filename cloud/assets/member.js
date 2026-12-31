(() => {
  'use strict';
  const root = document.querySelector('main.member');
  const $ = (selector) => root.querySelector(selector);
  const csrf = document.querySelector('.rail').dataset.csrf;
  const content = $('#m-content'),
    status = $('#m-status'),
    dialog = $('dialog');
  const [tabs, noticeTabs] = root.querySelectorAll('nav');
  const readAll = $('#m-read'),
    redeem = $('#m-redeem'),
    refresh = $('#m-refresh');
  const money = (cents) => '¥' + (cents / 100).toFixed(2);
  const date = (seconds) =>
    seconds ? new Date(seconds * 1000).toLocaleString('sv-SE', { dateStyle: 'short', timeStyle: 'short' }) : '—';
  const orderPath = (order) => 'billing/orders/' + encodeURIComponent(order.order_no);
  let generation = 0;

  async function api(path, body) {
    const res = await fetch('/web/' + path, {
      method: body ? 'POST' : 'GET',
      cache: 'no-store',
      headers: { 'X-CSRF-Token': csrf, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    if (res.redirected || res.status === 401) throw Error('登录已失效，请重新加载页面登录');
    const data = await res.json().catch(() => null);
    if (!res.ok || !data) throw Error(data?.error || '请求失败，请刷新后重试');
    return data;
  }

  function el(tag, cls, ...children) {
    const node = document.createElement(tag);
    node.className = cls;
    node.append(...children);
    return node;
  }
  function icon(name, size = 15) {
    const span = el('span', 'm-icon');
    // 只向公共图标函数传入固定图标名，所有服务端文案均作为文本节点插入。
    span.innerHTML = window.TB.icon(name, size);
    return span;
  }
  const note = (text) => el('small', '', text);
  const box = (...rows) => el('div', 'm-box', ...rows);
  const row = (name, title, text, ...actions) =>
    el('div', 'm-row', icon(name, 18), el('div', 'm-copy', el('strong', '', title), note(text)), ...actions);
  function link(label, href, cls = '') {
    const a = el('a', cls, label);
    a.href = href;
    return a;
  }
  function action(button, fn) {
    button.onclick = async () => {
      const version = generation;
      const message = dialog.open ? $('dialog [role=alert]') : status;
      message.textContent = '';
      button.disabled = true;
      button.setAttribute('aria-busy', 'true');
      try {
        await fn();
      } catch (error) {
        if (version === generation) {
          message.textContent = error.message;
          TB.enter(message);
        }
      } finally {
        button.disabled = false;
        button.removeAttribute('aria-busy');
      }
    };
    return button;
  }
  const btn = (label, fn, cls = '') => action(el('button', cls, label), fn);
  let paymentTimer;
  function clearPaymentTimer() {
    clearTimeout(paymentTimer);
    document.removeEventListener('visibilitychange', checkPayment);
    window.removeEventListener('pageshow', checkPayment);
  }
  let checkPayment;
  dialog.addEventListener('close', () => { if (!dialog.open) clearPaymentTimer(); });
  function show(title, ...children) {
    clearPaymentTimer();
    $('#m-title').textContent = title;
    $('#m-detail').replaceChildren(...children);
    $('dialog [role=alert]').textContent = '';
    if (!dialog.open) dialog.showModal();
    else TB.enter($('#m-detail'));
  }
  $('dialog button').onclick = () => dialog.close();
  function done(message, hash) {
    dialog.close();
    if (hash && location.hash !== hash) location.hash = hash;
    else load();
    status.textContent = message;
    TB.enter(status);
  }

  function purchaseLimit(s) {
    if (!s.membership_enabled) return '暂未开放';
    if (s.suspended) return '权益已暂停';
    if (s.tier.startsWith('legacy_')) return '历史权益无需购买';
    return '';
  }

  function overview(s) {
    const e = s.entitlements,
      u = s.usage,
      paid = s.tier !== 'free';
    const upgrade = paid && !purchaseLimit(s) && s.tier !== 'max';
    const end = s.current_period_end;
    const left = Math.ceil((end * 1000 - Date.now()) / 86400000);
    const trial = s.trial;
    const trialInfo = {
      eligible: ['可体验', '首次托管可体验 ' + trial?.days + ' 天，交接成功后开始计时。'],
      active: ['体验中', '云端体验至 ' + date(trial?.ends_at) + '，到期暂停，不自动扣款。'],
      transition: ['过渡期', '免费托管过渡期至 ' + date(trial?.ends_at) + '，到期暂停，不自动扣款。'],
      full: ['今日名额已满', '可以明天再试，桌面本地任务仍可免费使用。'],
      unavailable: ['体验暂未开放', '桌面本地任务仍可免费使用，开通会员即可托管。'],
      expired: ['云端托管已暂停', '可开通会员恢复托管，或在桌面端将本机任务切回本地。'],
    }[trial?.state];
    const validity = s.suspended
      ? '会员已暂停 · ' + (s.suspended_note || '请联系管理员')
      : paid && end
        ? date(end).slice(0, 10) + ' 到期 · 剩余 ' + Math.max(0, left) + ' 天 · 不自动扣款'
        : paid
          ? '当前权益长期有效'
          : trialInfo?.[1] || '免费版 · 无需续费';
    const hero = el(
      'div',
      'm-hero',
      $('#m-art').content.cloneNode(true),
      el(
        'div',
        'm-id',
        icon(paid ? 'crown' : 'cloud', 25),
        el('div', '', el('small', '', 'TIMERBOX MEMBER'), el('div', 'm-name', el('b', '', s.name), s.subtitle)),
        el('span', 'm-badge', s.suspended ? '已暂停' : paid ? '生效中' : trialInfo?.[0] || '当前套餐'),
      ),
      el('div', 'm-valid', icon('calendar-days'), validity),
      el(
        'div',
        'm-actions',
        link(paid && !purchaseLimit(s) ? '续费会员  〉' : '查看套餐  〉', '#plans', 'm-button m-main'),
        link(upgrade ? '升级套餐  ↗' : '订单与记录', upgrade ? '#plans' : '#orders', 'm-button'),
      ),
    );
    const quotas = [
      ['server', '云端任务', u.cloud_tasks, e.cloud_tasks],
      ['users-round', '云端账号', u.cloud_accounts, e.cloud_accounts],
      ['monitor', '绑定设备', u.devices, e.devices],
      ['activity', '今日执行', u.daily_cloud_runs.used, e.daily_cloud_runs],
    ];
    const grid = el(
      'div',
      'm-grid m-box',
      ...quotas.map(([i, label, n, max]) => {
        const meter = el('progress', '');
        meter.max = Math.max(1, max);
        meter.value = n;
        meter.setAttribute('aria-label', label);
        const count = el(
          'div',
          '',
          icon(i),
          label,
          el('div', 'm-count', el('b', '', n), note(' / ' + max)),
          meter,
          note(n > max ? '超出 ' + (n - max) : '剩余 ' + (max - n)),
        );
        if (label === '今日执行') return link(count, '/#logs');
        return count;
      }),
    );
    const perks = [
      ['history', '日志留存', e.log_retention_days + ' 天'],
      ['globe', 'Webhook', e.webhook ? '已开通' : '未包含'],
      ['copy', '批量创建', e.batch_create ? '已开通' : '未包含'],
    ];
    if (e.ai_daily_limit) perks.push(['cloud', '云端 AI 次数', e.ai_daily_limit + ' 次/日']);
    const details = el(
      'details',
      '',
      el('summary', '', '权益详情'),
      note(trial
        ? '云端任务按到期后的实际权益执行。没有托管额度时会暂停，可在桌面端切回本地。'
        : '到期后按免费版额度执行，超出额度的任务可能暂停。'),
      ...s.periods.map((p) =>
        note(p.tier_name + (p.pending ? ' · 待生效 ' : ' · ') + date(p.starts_at) + ' 至 ' + date(p.ends_at)),
      ),
      link('查看订单与记录', '#orders'),
    );
    return [
      hero,
      el('div', 'm-head', el('h2', '', '额度用量'), note('执行次数下次重置 ' + date(u.daily_cloud_runs.reset_at))),
      grid,
      el('div', 'm-head', el('h2', '', '我的权益'), link('全部权益  〉', '#plans')),
      el('div', 'm-grid m-perks', ...perks.map((p) => row(...p))),
      details,
    ];
  }

  function plans(s, list) {
    const tiers = ['free', 'starter', 'plus', 'pro', 'max'];
    return [
      box(
        ...list.map((p) => {
          const current = p.tier === s.tier;
          const actions = [el('b', '', money(p.monthly_price_cents) + ' / 月')];
          const reason = purchaseLimit(s) || (tiers.indexOf(p.tier) < tiers.indexOf(s.tier) ? '当前档位更高' : '');
          if (p.periods.length)
            actions.push(
              reason
                ? note(reason)
                : btn(current ? '续费' : '查看', () => choose(p, s), current ? 'm-primary' : ''),
            );
          return row(
            'crown',
            p.name + ' · ' + p.subtitle,
            p.max_tasks +
              ' 项云端任务 · ' +
              p.max_accounts +
              ' 个账号 · ' +
              p.max_devices +
              ' 台设备 · 每日 ' +
              p.daily_runs +
              ' 次 · 日志留存 ' +
              p.log_retention_days +
              ' 天',
            ...actions,
          );
        }),
      ),
    ];
  }
  function choose(p, s) {
    const select = el('select', '');
    select.setAttribute('aria-label', '购买周期');
    for (const period of p.periods) {
      const first = !s.first_purchase_used && period.first_price_cents != null;
      select.add(
        new Option(
          period.months +
            ' 个月 · ' +
            (first ? '首购 ' : '') +
            money(first ? period.first_price_cents : period.price_cents),
          period.months,
        ),
      );
    }
    // 同一周期的网络重试沿用幂等键，避免响应丢失后再次创建订单。
    const keys = new Map();
    show(
      p.name + ' · ' + p.subtitle,
      select,
      el('p', '', '新订单会关闭已有的待支付订单。支付金额可能有小额浮动，请按订单显示的金额付款。'),
      btn(
        '确认下单',
        async () => {
          const months = Number(select.value);
          if (!keys.has(months))
            keys.set(months, Array.from(crypto.getRandomValues(new Uint32Array(4))).join('-'));
          const order = await api('billing/orders', { tier: p.tier, months, idem_key: keys.get(months) });
          if (dialog.open && select.isConnected) receipt(order, s);
        },
        'm-primary',
      ),
    );
  }
  const states = {
    pending: '待支付',
    paid: '已支付',
    expired: '已过期',
    cancelled: '已取消',
    partial: '待补差',
    refunded: '已退款',
    closed: '已关闭',
  };
  function receipt(o, s) {
    const deadline = Math.min(o.expires_at * 1000, Date.now() + o.remaining_seconds * 1000);
    const payable = o.status === 'pending' && deadline > Date.now();
    const state = o.status === 'pending' && !payable ? '支付时间已过' : (states[o.status] || o.status);
    const info = [
      el('p', '', o.tier_name + ' · ' + o.months + ' 个月 · ' + state),
      note('订单号 ' + o.order_no),
      note('创建时间 ' + date(o.created_at)),
      el('h3', '', '订单金额 ' + money(o.pay_cents)),
    ];
    if (payable) {
      if (s.alipay_qr) {
        const image = el('img', 'm-qr');
        image.src = s.alipay_qr;
        image.alt = '支付宝收款码';
        info.push(image);
      }
      info.push(
        el(
          'p',
          '',
          '请在 ' +
            date(o.expires_at) +
            ' 前按订单金额使用支付宝付款，保留交易号。' +
            (s.alipay_qr ? '' : '请向管理员获取收款码。'),
        ),
      );
    } else if (o.status === 'partial') info.push(note('请在桌面端订单中查看补差详情。'));
    else if (o.paid_at) info.push(note('支付时间 ' + date(o.paid_at)));
    else if (o.status === 'pending') info.push(note('支付时间已过，请勿付款。'));
    show(
      '订单详情',
      ...info,
      btn('刷新订单', async () => {
        const updated = await api(orderPath(o));
        if (dialog.open && info[0].isConnected) receipt(updated, s);
      }),
      btn('查看订单与记录', () => done('', '#orders'), 'm-primary'),
    );
    if (payable) {
      // 后台标签页可能暂停计时。恢复时先撤掉付款指引，订单最终状态仍以服务端为准。
      checkPayment = () => {
        if (dialog.open && info[0].isConnected && Date.now() >= deadline) {
          receipt({ ...o, remaining_seconds: 0 }, s);
        }
      };
      paymentTimer = setTimeout(checkPayment, deadline - Date.now());
      document.addEventListener('visibilitychange', checkPayment);
      window.addEventListener('pageshow', checkPayment);
    }
  }
  function orders(s, list, history) {
    const rows = list.map((o) => {
      const buttons = [
        btn('详情', async () => {
          const fresh = await api(orderPath(o));
          if (buttons[0].isConnected) receipt(fresh, s);
        }),
      ];
      if (o.status === 'pending')
        buttons.push(
          btn('取消订单', () =>
            show(
              '取消订单',
              el('p', '', '确定取消订单 ' + o.order_no + '？已付款请勿取消。'),
              btn('确认取消', async () => {
                await api(orderPath(o) + '/cancel', {});
                done('订单已取消');
              }),
            ),
          ),
        );
      return row(
        'ticket',
        o.tier_name + ' · ' + o.months + ' 个月 · ' + money(o.pay_cents),
        date(o.created_at) + ' · ' + (states[o.status] || o.status) + ' · ' + o.order_no,
        ...buttons,
      );
    });
    return [
      rows.length ? box(...rows) : note('暂无订单'),
      el('h2', '', '有效期记录'),
      history.length
        ? box(
            ...history.map((h) =>
              row(
                'history',
                h.label + ' · ' + h.tier_name,
                date(h.created_at) + (h.new_end_at ? ' · 到期时间 ' + date(h.new_end_at) : ''),
              ),
            ),
          )
        : note('暂无有效期变更'),
    ];
  }

  function redeemCode() {
    const input = el('input', '');
    input.placeholder = '请输入会员兑换码';
    input.setAttribute('aria-label', '会员兑换码');
    input.maxLength = 64;
    input.autocomplete = 'off';
    const preview = btn(
      '预览兑换权益',
      async () => {
        const code = input.value.trim();
        if (!code) throw Error('请输入兑换码');
        const p = await api('membership/redeem/preview', { code });
        if (!input.isConnected || !dialog.open || input.value.trim() !== code) return;
        const actions = [btn('重新输入', redeemCode)];
        if (!p.already_redeemed)
          actions.push(
            btn(
              '确认兑换',
              async () => {
                const result = await api('membership/redeem', { code });
                done(
                  result.already_redeemed
                    ? '此码已兑换'
                    : '兑换成功 · ' + result.name + ' 至 ' + date(result.new_period_end),
                );
              },
              'm-primary',
            ),
          );
        show(
          '兑换会员码',
          el('h3', '', p.name + ' · ' + p.subtitle + ' · ' + (p.months ? p.months + ' 个月' : p.days + ' 天')),
          el('p', '', p.already_redeemed ? '此码已兑换' : '预计生效时间 ' + date(p.start_at)),
          note('权益到期时间 ' + date(p.new_period_end)),
          ...p.pending_periods.map((q) =>
            note('待生效 ' + q.tier_name + ' · ' + date(q.starts_at) + ' 至 ' + date(q.ends_at)),
          ),
          ...actions,
        );
      },
      'm-primary',
    );
    input.onkeydown = (event) => {
      if (event.key === 'Enter' && !event.isComposing) preview.click();
    };
    show('兑换会员码', input, preview);
    input.focus();
  }

  function referrals(r) {
    const rule = r.rule,
      stats = r.stats;
    const purchase = rule.version === 'purchase-v2';
    const reason = !r.enabled ? '邀请活动暂未开放' : r.reason;
    const actions = [];
    if (!reason && !r.code)
      actions.push(
        btn(
          '生成邀请码',
          async () => {
            await api('referrals/code', {});
            done('邀请码已生成');
          },
          'm-primary',
        ),
      );
    if (r.code && !reason)
      actions.push(
        btn('分享邀请链接', async () => {
          if (r.link && navigator.share) {
            try {
              await navigator.share({ title: 'TimerBox 好友邀请', text: '注册并体验 TimerBox 云端功能', url: r.link });
              return;
            } catch (error) {
              if (error.name === 'AbortError') return;
            }
          }
          if (!navigator.clipboard) throw Error('当前环境不支持自动复制，请复制下方邀请链接');
          await navigator.clipboard.writeText(r.link || r.code);
          status.textContent = r.link ? '邀请链接已复制' : '邀请码已复制';
        }, 'm-primary'),
        ...(r.link ? [btn('复制邀请链接', async () => {
          if (!navigator.clipboard) throw Error('请手动复制邀请链接');
          await navigator.clipboard.writeText(r.link);
          status.textContent = '邀请链接已复制';
        })] : []),
        btn('复制邀请码', async () => {
          if (!navigator.clipboard) throw Error('请手动复制邀请码');
          await navigator.clipboard.writeText(r.code);
          status.textContent = '邀请码已复制';
        }),
      );
    const labels = {
      granted: '已发放',
      revoked: '已撤销',
      limit_reached: '本月已达上限',
      blocked: '未通过',
      pending: '待达成',
      achieved: '已达成',
      rejected: '未通过',
    };
    const records = r.relations.map((item) => {
      const achievement = {
        device: '首次绑定设备', cloud_task: '完成云端任务', purchase: '好友首次付费',
      }[item.achievement_by];
      const next = item.status === 'pending'
        ? (purchase ? '等待好友首次付费到账' : '等待好友首次绑定设备或完成云端任务')
        : item.risk_status === 'refund_review'
          ? '好友退款，奖励待复核'
          : item.reward_status === 'limit_reached'
            ? '本月名额已用完，此记录不会自动顺延发放'
            : item.reward_status === 'blocked'
              ? '奖励未发放，如有疑问请联系管理员复核'
              : item.reward_status === 'revoked'
                ? '奖励已撤销，如有疑问请联系管理员'
                : '';
      const period = item.reward_status === 'granted' && item.reward_start_at && item.reward_end_at
        ? date(item.reward_start_at) + ' 至 ' + date(item.reward_end_at)
        : item.achieved_at ? '达成于 ' + date(item.achieved_at) : date(item.created_at);
      return row('users-round', item.invitee, [
        date(item.created_at),
        labels[item.reward_status] || labels[item.status] || item.status,
        achievement,
        item.reward_status === 'granted' ? item.reward_tier + ' ' + item.reward_days + ' 天' : '',
        period,
        next,
      ].filter(Boolean).join(' · '));
    });
    const progress = rule.monthly_limit > 0
      ? el('section', 'm-referral-progress',
          el('div', '', el('strong', '', String(stats.rewarded_this_month)), el('span', '', ' / ' + rule.monthly_limit + ' 人已获得')) ,
          el('progress', ''),
          note('还可获得 ' + stats.remaining_this_month + ' 人的奖励'))
      : el('section', 'm-referral-progress', el('strong', '', '本月奖励已暂停'), note('当前每月奖励名额为 0，已达成的邀请仍会保留记录。'));
    if (rule.monthly_limit > 0) {
      const meter = progress.querySelector('progress');
      meter.max = rule.monthly_limit;
      meter.value = Math.min(stats.rewarded_this_month, rule.monthly_limit);
      meter.setAttribute('aria-label', '本月奖励名额使用情况');
    }
    return [
      box(
        row(
          'ticket',
          '我的邀请码',
          reason || r.code || '尚未生成',
          ...actions,
        ),
      ),
      el('section', 'm-referral-steps',
        el('h2', '', '邀请流程'),
        el('ol', '',
          ...[
            ['分享链接', '好友打开后自动带入推荐码'],
            ['好友注册', purchase ? '好友可按规则使用自己的云端体验' : '好友仍可领取自己的注册福利'],
            purchase ? ['好友首次付费', '首笔实付到账后达成'] : ['完成首次使用', '首次绑定设备或完成云端任务'],
            ['奖励到账', rule.days + ' 天 ' + rule.tier_name + ' 发给你'],
          ].map(([title, detail], index) =>
            el('li', '', el('b', '', String(index + 1)), el('div', '', el('strong', '', title), note(detail))),
          ),
        ),
        el('p', '', purchase ? '奖励归邀请人。好友退款时会复核奖励。' : '奖励归邀请人；好友的注册福利不受影响。'),
      ),
      progress,
      el(
        'p',
        '',
        rule.condition +
          '。每次奖励 ' +
          rule.tier_name +
          ' ' +
          rule.days +
          ' 天，每月上限 ' +
          rule.monthly_limit +
          ' 次。',
      ),
      note(rule.valid_for),
      el('h2', '', '邀请记录'),
      note(
        '已邀请 ' +
          stats.invited +
          ' 人 · 达成 ' +
          stats.achieved +
          ' 人 · 本月剩余奖励 ' +
          stats.remaining_this_month +
          ' 次',
      ),
      records.length ? box(...records) : note('暂无邀请记录'),
    ];
  }

  function notices(list) {
    document.querySelectorAll('#bell,.rail a[href="/member#notices"]').forEach((a) =>
      a.classList.toggle(
        'has-unread',
        list.some((n) => !n.read_at),
      ),
    );
    readAll.disabled = !list.some((n) => !n.read_at) && list.length < 100;
    const rows = list.map((n) => {
      const actions = n.read_at
        ? [note('已读')]
        : [
            btn(
              '标为已读',
              async () => {
                await api('notices/' + n.id + '/read', {});
                await load();
              },
              'm-primary',
            ),
          ];
      return row('bell', n.title, date(n.created_at) + '\n' + n.body, ...actions);
    });
    return rows.length
      ? [box(...rows), ...(rows.length === 100 ? [note('仅显示最近 100 条，全部已读也会标记更早的消息。')] : [])]
      : [note('暂无站内消息')];
  }

  async function load() {
    const version = ++generation;
    const active = [...tabs.children].find((a) => a.hash === location.hash) || tabs.firstElementChild;
    const inbox = location.hash === '#notices';
    $('h1').textContent = inbox ? '通知中心' : '会员中心';
    document.title = $('h1').textContent + ' · TimerBox';
    tabs.hidden = redeem.hidden = inbox;
    noticeTabs.hidden = readAll.hidden = !inbox;
    readAll.disabled = true;
    for (const a of tabs.children) {
      if (a === active) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    }
    status.textContent = '';
    refresh.setAttribute('aria-busy', 'true');
    content.replaceChildren(note('加载中…'));
    try {
      let nodes;
      if (inbox) {
        const data = await api('notices');
        if (version !== generation) return;
        nodes = notices(data.notices);
      } else if (active.hash === '#invite') nodes = referrals(await api('referrals'));
      else if (active.hash === '#orders') {
        const [s, list, history] = await Promise.all([
          api('membership'),
          api('billing/orders'),
          api('membership/history'),
        ]);
        nodes = orders(s, list.orders, history.items);
      } else if (active.hash === '#plans') {
        const [s, list] = await Promise.all([api('membership'), api('membership/plans')]);
        nodes = plans(s, list.plans);
      } else nodes = overview(await api('membership'));
      if (version === generation) content.replaceChildren(...nodes);
    } catch (error) {
      if (version === generation) content.replaceChildren(el('p', 'm-error', error.message));
    } finally {
      if (version === generation) {
        refresh.removeAttribute('aria-busy');
        TB.enter(content);
      }
    }
  }
  for (const [button, name] of [
    [refresh, 'refresh-cw'],
    [redeem, 'ticket'],
    [readAll, 'check'],
  ])
    button.prepend(icon(name));
  refresh.onclick = load;
  redeem.onclick = redeemCode;
  action(readAll, async () => {
    await api('notices/read-all', {});
    done('已全部标为已读');
  });
  window.addEventListener('hashchange', () => {
    dialog.close();
    root.scrollTop = 0;
    load();
  });
  load();
})();
