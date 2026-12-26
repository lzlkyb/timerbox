// 仅供本地界面检查使用。Playwright 将函数直接注入空白页面，不能依赖闭包。
export function installDemo() {
  const empty = location.search === "?empty";
  const admin = !empty;
  const email = "demo@example.com";
  const task = {
    id: "demo-step", kind: "zepp-step", account_id: "example", enabled: true, cloud: false,
    name: "每日运动数据同步提醒及自动执行计划（长任务名称演示）",
    schedule: { times: ["08:30", "12:30", "20:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
    min_step: 100, max_step: 200, verify: true, auto_bind: true,
  };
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
  let id = 0;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: () => ++id,
    unregisterCallback() {},
    async invoke(cmd) {
      switch (cmd) {
        case "plugin:event|listen": return ++id;
        case "ui_heartbeat": return true;
        case "get_config": return {
          schema: 2, sleep_gap_secs: 15, autostart: false, site_connections: [], tasks: empty ? [] : [task],
          accounts: empty ? [] : [{ id: task.account_id, user: "13800001234", password: "", enabled: true }],
        };
        case "get_status": return {
          last: null, running: null, next_run: empty ? "" : "今天 12:30", binding: null, unverified: [],
          config_notes: [], config_readonly: false, tasks: empty ? [] : [{ task_id: task.id,
            next_run: "今天 12:30", next_run_at: new Date().setHours(12, 30, 0, 0) / 1000, has_retry: false }],
        };
        case "get_logs": return empty ? [] : [true, false].map((ok, i) => ({
          id: "demo" + i, task_id: task.id, task_name: task.name, time: i ? "2026-12-25 20:00:00" : "2026-12-26 08:30:00",
          trigger: "本机", success: Number(ok), failed: Number(!ok),
          results: [{ user: "演示账号", success: ok, message: ok ? "已完成" : "演示设备暂时无法连接，请稍后重试", step: 100 }],
        }));
        case "agent_get_settings": return { mode: "local", source: "none", cloud: null, hasApiKey: false,
          allowSend: false, preset: "", baseUrl: "", model: "", toolMode: "native", timeoutSecs: 30 };
        case "get_cloud_state": return cloud;
        case "sync_now": return { ...cloud, last_error: "演示设备离线，请检查网络后重试" };
        case "get_app_cloud_dashboard": return { email, is_admin: admin, admin_api: admin, membership,
          tasks: [], devices: [], runs: [], jobs: [] };
        case "get_cloud_admin_overview": return { registration: "invite", smtp_configured: false, key_version: 1,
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
        case "list_checkin_templates": return [];
        default: return null;
      }
    },
  };
}
