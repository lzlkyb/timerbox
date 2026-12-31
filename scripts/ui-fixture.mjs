// 仅供本地界面检查使用。Playwright 将函数直接注入空白页面，不能依赖闭包。
export function installDemo() {
  const empty = location.search === "?empty";
  const trialUser = new URLSearchParams(location.search).get("trial");
  const dailyAccounts = location.search === "?daily-accounts";
  const admin = !empty && !trialUser;
  const policy = { open: true, days: 7, tasks: 3, accounts: 3, runs: 15, ai: 10, daily_slots: 50 };
  const trial = { ...policy, state: trialUser || "eligible",
    ends_at: trialUser === "active" ? Date.now() / 1000 + 2 * 86400 : trialUser === "expired" ? Date.now() / 1000 - 1 : null };
  let report = { enabled: false, policy, affected_users: 2, affected_tasks: 2,
    total: 0, active: 0, today: 0, paid: 0, transition: 0, runs: 0 };
  const email = "demo@example.com";
  const task = {
    id: "demo-step", kind: "zepp-step", account_id: "example", enabled: true, cloud: false,
    name: "每日运动数据同步提醒及自动执行计划（长任务名称演示）",
    schedule: { times: ["08:30", "12:30", "20:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
    min_step: 100, max_step: 200, verify: true, auto_bind: true,
  };
  const daily = dailyAccounts ? [
    ["workbuddy", "国内账号（演示）", { reward: { amount: 100, unit: "积分" }, credits: { remaining: 1234, at: "2026-12-26 08:30:00" } }],
    ["workbuddy-ai", "国际账号（演示）", null],
    ["xingchi", "星驰账号（演示）", { reward: { amount: 15, unit: "额度" }, remaining_quota: 3292.0557516 }],
    ["modelscope", "魔搭账号（演示）", { reward: { amount: 200, unit: "魔粒" }, available_magicubes: 150 }],
  ].map(([site, name, balance]) => {
    const cloud = site.startsWith("workbuddy");
    const binding_id = "demo-binding-" + site;
    const receipt_account_key = cloud ? site + ":" + "a".repeat(64) : null;
    const checkin = { site, template_id: site + "-checkin", template_version: 1, adapter_version: "daily-v1",
      account: name, business_day: "2026-12-26", outcome: { code: "checked-in", receipt: "已完成" }, elapsed_ms: 1200,
      balance, receipt_account_key };
    return { task: { id: site, name, kind: "daily-checkin", site, schedule: task.schedule, cloud, enabled: true, binding_id },
      record: { id: "daily-" + site, task_id: site, task_name: name, time: "2026-12-26 08:30:00",
        trigger: cloud ? "云端" : "本机", binding_id: cloud ? null : binding_id, success: 1, failed: 0, results: [], checkin },
      receipt_account_key };
  }) : [];
  const agent = { id: "agent-demo", template: "agentrouter.daily-login", login_method: "github", account_label: "GitHub（演示）", auth_state: "ok", paused_tasks: [] };
  if (dailyAccounts) daily.push({
    task: { id: "agent", name: "AgentRouter 签到（演示）", kind: "site-checkin", template: agent.template, connection: agent.id, schedule: task.schedule, cloud: false, enabled: true },
    record: { id: "agent-log", task_id: "agent", task_name: "AgentRouter 签到（演示）", connection_id: agent.id, time: "2026-12-26 08:40:00",
      trigger: "本机", success: 1, failed: 0, results: [], checkin: { site: "AgentRouter", template_id: agent.template, template_version: 1, adapter_version: "p0",
        account: agent.account_label, business_day: "2026-12-26", login_method: "github", outcome: { code: "checked-in", receipt: "已完成" }, elapsed_ms: 1200,
        balance: { today_usd: 2, month_usd: 12, after: { quota: 4000000, per_unit: 500000 }, used_quota: 2000000 } } },
  });
  const cloud = {
    origin: "", default_origin: "https://timerbox.example.com", insecure: false, paired: !empty, logged_in: !empty,
    account_email: empty ? "" : email, account_is_admin: admin, email: empty ? "" : email,
    device_name: "测试设备（演示）", device_id: empty ? null : 1, last_sync: empty ? 0 : Date.now() / 1000,
    last_error: "", revoked_notice: "", cred_error: "", creds: [],
  };
  const free = {
    tier: "free", name: "Free", subtitle: "免费版", monthly_price_cents: 0, max_tasks: 1, max_accounts: 3,
    max_devices: 1, daily_runs: 30, log_retention_days: 7, webhook: false, batch_create: false,
    ai_daily_limit: 30, sort_order: 0, periods: [],
  };
  const membership = {
    ...free, status: "active", current_period_end: null, subscription_tier: null, subscription_source: null,
    subscription_source_ref: null, first_purchase_used: false, auto_renew: false, membership_enabled: true,
    entitlements: { cloud_tasks: 1, cloud_accounts: 3, devices: 1, daily_cloud_runs: 30,
      log_retention_days: 7, webhook: false, batch_create: false, ai_daily_limit: 30 },
    usage: { cloud_tasks: 0, cloud_accounts: 0, devices: 1,
      daily_cloud_runs: { used: 0, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 } },
  };
  if (trialUser) {
    membership.trial = trial;
    const active = trialUser === "active";
    const hosted = active || trialUser === "expired";
    task.cloud = hosted;
    Object.assign(membership.entitlements, { cloud_tasks: active ? 3 : 0, cloud_accounts: active ? 3 : 0,
      daily_cloud_runs: active ? 15 : 0, ai_daily_limit: active ? 10 : 0 });
    membership.usage.cloud_tasks = membership.usage.cloud_accounts = Number(hosted);
    membership.usage.daily_cloud_runs.limit = active ? 15 : 0;
  }
  let id = 0;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: () => ++id,
    unregisterCallback() {},
    async invoke(cmd, args) {
      switch (cmd) {
        case "plugin:event|listen": return ++id;
        case "ui_heartbeat": return true;
        case "panel_action": window.panelActions = (window.panelActions ?? 0) + 1; return;
        case "get_config": return {
          schema: 2, sleep_gap_secs: 15, autostart: false, site_connections: dailyAccounts ? [agent] : [], tasks: empty ? [] : [task, ...daily.map(row => row.task)],
          accounts: empty ? [] : [{ id: task.account_id, user: "13800001234", password: "", enabled: true }],
        };
        case "get_status": return {
          last: null, running: null, next_run: empty ? "" : "今天 12:30", binding: null, unverified: [],
          config_notes: [], config_readonly: false, tasks: empty ? [] : [{ task_id: task.id,
            next_run: "今天 12:30", next_run_at: new Date().setHours(12, 30, 0, 0) / 1000, has_retry: false }],
        };
        case "get_logs": return empty ? [] : dailyAccounts ? daily.flatMap(row => row.record ? [row.record] : []) : [true, false].map((ok, i) => ({
          id: "demo" + i, task_id: task.id, task_name: task.name, time: i ? "2026-12-25 20:00:00" : "2026-12-26 08:30:00",
          trigger: "本机", success: Number(ok), failed: Number(!ok),
          results: [{ user: "演示账号", success: ok, message: ok ? "已完成" : "演示设备暂时无法连接，请稍后重试", step: 100 }],
        }));
        case "refresh_daily_balance":
          return { credits: { remaining: 998.35, at: "2026-12-26 10:15:00" } };
        case "workbuddy_login_state": {
          const key = daily.find(row => row.task.id === args?.taskId)?.receipt_account_key;
          return key ? { days_left: 7, receipt_account_key: key } : null;
        }
        case "agent_get_settings": return { mode: "local", source: "none", cloud: null, hasApiKey: false,
          allowSend: false, preset: "", baseUrl: "", model: "", toolMode: "native", timeoutSecs: 30 };
        case "test_cloud": return { service: "timerbox-cloud", register_open: true, membership_enabled: true, trial };
        case "admin_trial_policy":
          if (args.policy) report = { ...report, enabled: true, policy: args.policy, transition: 2 };
          return report;
        case "get_cloud_state": return cloud;
        case "sync_now": return { ...cloud, last_error: "演示设备离线，请检查网络后重试" };
        case "get_app_cloud_dashboard": return { email, is_admin: admin, admin_api: admin, membership,
          tasks: task.cloud ? [{ ...task, local_id: task.id, executor: "cloud", device_id: 1, device_name: cloud.device_name }] : [],
          devices: trialUser ? [{ id: 1, name: cloud.device_name }] : [], runs: [], jobs: [] };
        case "get_cloud_admin_overview": return { membership_enabled: true, registration: "invite", smtp_configured: false, key_version: 1,
          stats: { tenants: 1, active_tenants: 1, new_tenants_7d: 0, devices: 1, active_devices_24h: 1, cloud_tasks: 1,
            runs_today: 1, runs_7d: 6, successful_runs_7d: 6, failed_runs_7d: 0, attention_runs_7d: 0, due_jobs: 0, failed_notifications: 0,
            installs: { enabled: true, active: 12, guest: 10, automatic: 6, unknown: 1, ratio: "9.1%", week: 23, month: 48,
              platforms: "windows 10 · macos 2", versions: "0.9.0 12", days: Array.from({length: 30}, (_, i) => {
                const active = i === 29 ? 12 : 1 + i * 7 % 13;
                return { day: new Date(Date.UTC(2026, 11, i - 3)).toISOString().slice(0, 10), active, height: Math.round(active * 100 / 13) };
              }) } },
          tenants: [{ id: 1, email, is_admin: true, status: "active", created_at: 1_700_000_000 }], sites: [], audit: [] };
        case "get_membership_plans": return [free, { ...free, tier: "starter", name: "Starter", subtitle: "轻享版",
          max_tasks: 5, max_accounts: 10, max_devices: 2, daily_runs: 100, sort_order: 1, monthly_price_cents: 990,
          periods: [{ months: 1, price_cents: 990, first_price_cents: 690 }] }];
        case "get_membership_status": return membership;
        case "get_referral_summary": return {
          enabled: true, eligible: true, reason: "", flagged: false, flag_reason: "", code: null, link: null,
          rule: { version: "v1", tier: "starter", tier_name: "Starter", days: 7, monthly_limit: 5, month_timezone: "Asia/Shanghai" },
          stats: { invited: 0, pending: 0, achieved: 0, rewarded: 0, rewarded_this_month: 0, remaining_this_month: 5, total_reward_days: 0 },
          relations: [], month_start: 1_796_054_400, month_end: 1_798_732_800,
        };
        case "list_my_compensations": return { items: [], now: Date.now() / 1000 };
        case "list_membership_notices": return { notices: [], unread: 0 };
        case "get_membership_history": return { items: [] };
        case "list_membership_orders":
        case "list_billing_appeals":
        case "list_checkin_templates": return dailyAccounts ? [{
          id: agent.template, version: 1, label: "AgentRouter", origin: "https://agentrouter.org",
          action: { Relogin: {} }, methods: [{ id: agent.login_method, label: "GitHub", verified: false }],
        }] : [];
        default: return null;
      }
    },
  };
}
