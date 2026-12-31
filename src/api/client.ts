import { invoke } from "@tauri-apps/api/core";
import type { TaskCreatePlan } from "../App/views/TaskCreateModal";
import type {
  AgentRequest, AgentPlan, AgentSettingsPatch, AgentSettingsView, AgentTestResult, AgentTurn, TaskCreateArgs, TaskUpdateArgs,
} from "./agent";
import type { AdminBillingAppeal, AdminBillingOrder, AdminCodeBatchDetail, AdminDailyClose, AdminMembershipCode, AdminMembershipCodeBatch, AdminUnmatchedTxn, BillingAppeal, ClaimScanResult, RefundEligibility, AppCloudDashboard, AppCloudIssueAck, AppConfig, BillingOrder, CloudAdminInvite, CloudAdminOverview, CloudAdminRotate, CloudMeta, CloudState, ForceUpdatePolicy, CloudQuotaError, MembershipDowngrade, MembershipKeepResult, MembershipNoticePage, MembershipHistoryPage, MembershipPlan, MembershipStatus, ProbeReport, RedeemPreview, RunRecord, Schedule, SiteTemplate, Status, TaskKind, UpdateActivity, UpdateState, ZeppTaskPlan } from "./types";

export const api = {
  getConfig: async () => {
    const cfg = await invoke<AppConfig>("get_config");
    for (const task of cfg.tasks) {
      if (task.kind === "daily-checkin" && cfg.daily_bindings) task.binding_id = cfg.daily_bindings[task.id];
    }
    return cfg;
  },
  saveConfig: (cfg: AppConfig) => invoke<void>("save_config", { cfg }),
  /** 执行全部启用任务 */
  previewRunNow: () => invoke<string[]>("preview_run_now"),
  runNow: (taskIds: string[]) => invoke<void>("run_now", { taskIds }),
  /** 执行单个任务。`force` 只在最小间隔二次确认点「仍要执行」时传 true */
  runTask: (taskId: string, force = false) =>
    force ? invoke<void>("run_task", { taskId, force: true }) : invoke<void>("run_task", { taskId }),
  getStatus: () => invoke<Status>("get_status"),
  getLogs: () => invoke<RunRecord[]>("get_logs"),
  clearLogs: () => invoke<void>("clear_logs"),
  logCloudSystemEvent: (category: string, detail: string) => invoke<void>("log_cloud_system_event", { category, detail }),
  addAccount: (user: string, password: string) =>
    invoke<void>("add_account", { user, password }),
  removeAccount: (user: string) => invoke<void>("remove_account", { user }),
  /** 密码单独写入：getConfig 不回传密码，改密码只能走这条 */
  setPassword: (user: string, password: string) =>
    invoke<void>("set_password", { user, password }),
  setAccountEnabled: (user: string, enabled: boolean) =>
    invoke<void>("set_account_enabled", { user, enabled }),
  addTask: (name: string, kind: TaskKind, plan?: TaskCreatePlan) => invoke<string>("add_task", { name, kind, plan }),
  /** 新建刷步任务：按选中的账号拆成 N 条任务，返回各任务 id */
  addZeppTasks: (name: string, plan: ZeppTaskPlan & { schedule: Schedule }) =>
    invoke<string[]>("add_zepp_tasks", { name, plan }),
  /** 列出刷步任务绑定账号已绑定的设备（指定设备下拉用），不自动绑设备 */
  zeppListDevices: (taskId: string) =>
    invoke<import("./types").ZeppDeviceView[]>("zepp_list_devices", { taskId }),
  /** 手动执行前检查最小间隔：会被拦时返回原因，界面弹「仍要执行」二次确认 */
  zeppMinGapBlock: (taskId: string) =>
    invoke<string | null>("zepp_min_gap_block", { taskId }),
  previewCheckin: (taskId: string) => invoke<string>("preview_checkin", { taskId }),
  bindDaily: (binding: import("./types").DailyBinding, plan?: TaskCreatePlan) => invoke<string>("bind_daily", { ...binding, plan }),
  /**
   * 账号密码绑定：后端登录换凭据，用户不用去找访问令牌。
   * `strategy` 决定存长期令牌还是存密码。
   */
  bindDailyLogin: (
    args: { site: import("./types").DailySite; alias: string; target?: string; login: string; password: string; strategy: import("./types").LoginStrategy },
    plan?: TaskCreatePlan,
  ) => invoke<string>("bind_daily_login", { ...args, plan }),
  /**
   * 星驰授权：贴一次续期令牌（refresh_token），后端续出双令牌并落盘。
   *
   * 星驰是 sub2api，没有「长期访问令牌」，只有短期 access_token + 滚动 refresh_token。
   * 让用户贴 access_token 会导致绑定能过、第二天签到必然 401，所以单独一个入口。
   */
  bindXingchiLogin: (
    args: { alias: string; target?: string; refreshToken: string },
    plan?: TaskCreatePlan,
  ) => invoke<string>("bind_xingchi_login", { ...args, plan }),
  /**
   * 星驰授权窗口：应用打开隔离的有头浏览器登录页，用户在窗口里登录一次。
   * 返回 `state`，之后用 `pollXingchiLogin` 等结果。
   */
  startXingchiLogin: () => invoke<{ state: string }>("start_xingchi_login"),
  /** 轮询一次星驰登录结果。`status` 为 `pending` 时前端隔两秒再问 */
  pollXingchiLogin: (state: string) =>
    invoke<
      | { status: "pending" }
      | { status: "ready"; login: string; expires_at: number }
      | { status: "failed"; reason: string }
    >("poll_xingchi_login", { state }),
  /** 星驰登录成功后落盘：建任务或更新已有账号的授权 */
  commitXingchiLogin: (args: {
    state: string;
    alias: string;
    target?: string;
    plan?: TaskCreatePlan;
  }) => invoke<string>("commit_xingchi_login", args),
  /** 取消星驰登录：关闭授权窗口并清理临时浏览器配置 */
  cancelXingchiLogin: () => invoke<void>("cancel_xingchi_login"),
  /**
   * MiniMax Code 设备授权：申请一次性授权码（user_code）与确认页。
   * 前端拿到 `url` 后用 `openUrl` 在系统浏览器打开，再按 `interval` 轮询。
   */
  startMinimaxLogin: () =>
    invoke<{ state: string; user_code: string; url: string; interval: number; expires_in: number }>(
      "start_minimax_login",
    ),
  /** 轮询一次 MiniMax 授权结果。`status` 为 `pending` 时前端隔 `interval` 秒再问 */
  pollMinimaxLogin: (state: string) =>
    invoke<
      | { status: "pending"; interval?: number }
      | { status: "ready"; login: string; expires_at: number }
      | { status: "failed"; reason: string }
    >("poll_minimax_login", { state }),
  /** MiniMax 授权成功后落盘：建任务或更新已有账号的授权 */
  commitMinimaxLogin: (args: {
    state: string;
    alias: string;
    target?: string;
    plan?: TaskCreatePlan;
  }) => invoke<string>("commit_minimax_login", args),
  /** 取消 MiniMax 授权会话 */
  cancelMinimaxLogin: () => invoke<void>("cancel_minimax_login"),
  /** 在系统浏览器打开 MiniMax 官方授权页（后端校验只允许 account.minimax.cn） */
  openUrl: (url: string) => invoke<void>("open_minimax_url", { url }),
  /**
   * WorkBuddy 登录：申请会话并打开系统浏览器。
   * 返回 `state` 与要展示的地址，之后用 `pollWorkbuddyLogin` 等结果。
   */
  startWorkbuddyLogin: (site: string) =>
    invoke<{ site: string; url: string; state: string }>("start_workbuddy_login", { site }),
  /** 轮询一次登录结果。`status` 为 `pending` 时前端隔两秒再问 */
  pollWorkbuddyLogin: (site: string, state: string) =>
    invoke<
      | { status: "pending" }
      | { status: "ready"; name: string; email: string; account_type: string; expires_at: number }
      | { status: "failed"; reason: string }
    >("poll_workbuddy_login", { site, state }),
  /** 登录成功后落盘：建任务或更新已有账号的授权 */
  commitWorkbuddyLogin: (args: {
    site: string;
    state: string;
    alias: string;
    target?: string;
    plan?: TaskCreatePlan;
  }) => invoke<string>("commit_workbuddy_login", args),
  /** 这个账号的登录还能用几天；`null` 表示旧版手工令牌，没有有效期信息 */
  refreshDailyBalance: (taskId: string, bindingId: string | null, receiptAccountKey: string | null) =>
    invoke<import("./types").BalanceReading>("refresh_daily_balance", { taskId, bindingId, receiptAccountKey }),
  workbuddyLoginState: (taskId: string) =>
    invoke<import("./types").WorkbuddyLoginState | null>("workbuddy_login_state", { taskId }),
  addManualCheckin: (site: string, plan?: TaskCreatePlan) => invoke<string>("add_manual_checkin", { site, plan }),
  openWorkbuddy: () => invoke<void>("open_workbuddy"),
  confirmManualCheckin: (taskId: string, day: string) =>
    invoke<void>("confirm_manual_checkin", { taskId, day }),
  removeTask: (taskId: string) => invoke<void>("remove_task", { taskId }),
  // ---------- 站点签到 ----------
  listCheckinTemplates: () => invoke<SiteTemplate[]>("list_checkin_templates"),
  /** 只读探测一个网址：认出它是什么程序、能怎么签到 */
  probeSite: (url: string) => invoke<ProbeReport>("probe_site", { url }),
  /** 保存探测生成、用户确认的站点。后端按内置目录再校验一遍 */
  addCheckinSite: (template: SiteTemplate) =>
    invoke<void>("add_checkin_site", { template }),
  /** 移除用户添加的站点。还有授权或任务在用它时后端会拒绝 */
  removeCheckinSite: (id: string) => invoke<void>("remove_checkin_site", { id }),
  /** 创建签到任务。授权必须已经存在：任务是绑定成功之后才建的。 */
  addCheckinTask: (template: string, connection: string, name = "") =>
    invoke<string>("add_checkin_task", { name, template, connection }),
  /**
   * 打开专用浏览器窗口，等用户完成站点登录。结果经 `site-bind-complete` 事件回来。
   * - `connection`：给这个已有授权重新登录（必须登录成同一个账号）
   * - `task`：绑定成功后把这个任务指向新的授权（被应用暂停的才恢复启用）
   * - `newTask`：绑定成功的同时新建一个签到任务
   * - `origin`：用站点公布的这个入口（主域名或备用域名）。不给时沿用授权上次的
   *   入口，首次绑定用主域名
   */
  startSiteBind: (
    template: string,
    method: string,
    opts: { connection?: string; task?: string; newTask?: boolean; origin?: string; plan?: TaskCreatePlan } = {},
  ) =>
    invoke<void>("start_site_bind", {
      template,
      method,
      connection: opts.connection,
      task: opts.task,
      newTask: opts.newTask,
      plan: opts.plan,
      origin: opts.origin,
    }),
  cancelSiteBind: () => invoke<void>("cancel_site_bind"),
  /** 解除站点授权：授权记录与浏览器里的会话一并删除，引用它的任务保留 */
  unbindSiteAccount: (connection: string) =>
    invoke<void>("unbind_site_account", { connection }),
  // ---------- 云端控制面 ----------
  getCloudState: () => invoke<CloudState>("get_cloud_state"),
  cloudLogin: (email: string, password: string) =>
    invoke<CloudState>("cloud_login", { email, password }),
  /** 请求发送注册验证码；返回服务器的提示语（不泄露邮箱是否已注册） */
  cloudRegisterCode: (email: string) =>
    invoke<string>("cloud_register_code", { email }),
  /** 邮箱验证码注册并登录云端账号（成功后自动连接本设备） */
  cloudRegister: (payload: {
    email: string;
    code: string;
    password: string;
    terms: boolean;
    referralCode?: string;
  }) =>
    invoke<CloudState>("cloud_register", {
      email: payload.email,
      code: payload.code,
      password: payload.password,
      terms: payload.terms,
      ...(payload.referralCode?.trim() ? { referralCode: payload.referralCode.trim() } : {}),
    }),
  /** 请求发送找回密码验证码；返回服务器的提示语（不泄露邮箱是否已注册） */
  cloudPasswordResetCode: (email: string) =>
    invoke<string>("cloud_password_reset_code", { email }),
  /** 邮箱验证码重置密码并登录（云端会吊销该账号的全部旧会话） */
  cloudPasswordReset: (payload: { email: string; code: string; password: string }) =>
    invoke<CloudState>("cloud_password_reset", payload),
  cloudConnectDevice: () => invoke<CloudState>("cloud_connect_device"),
  cloudLogout: () => invoke<CloudState>("cloud_logout"),
  getAppCloudDashboard: () => invoke<AppCloudDashboard>("get_app_cloud_dashboard"),
  /** 确认忽略云端异常（执行记录 / 云端作业），旧服务端不支持时由调用方退回本地忽略 */
  ackAppCloudIssues: (items: AppCloudIssueAck[]) =>
    invoke<{ acked: number }>("ack_app_cloud_issues", { items }),
  // ---------- 会员中心（云端中心） ----------
  getMembershipPlans: () => invoke<MembershipPlan[]>("get_membership_plans"),
  getMembershipStatus: () => invoke<MembershipStatus>("get_membership_status"),
  createMembershipOrder: (tier: string, months: number, idemKey: string) =>
    invoke<BillingOrder>("create_membership_order", { tier, months, idemKey }),
  listMembershipOrders: () => invoke<BillingOrder[]>("list_membership_orders"),
  getMembershipOrder: (orderNo: string) =>
    invoke<BillingOrder>("get_membership_order", { orderNo }),
  cancelMembershipOrder: (orderNo: string) =>
    invoke<void>("cancel_membership_order", { orderNo }),
  scanMembershipOrderClaims: (orderNo: string) =>
    invoke<ClaimScanResult>("scan_membership_order_claims", { orderNo }),
  claimMembershipOrderPayment: (orderNo: string, candidateId: number, tradeNo: string) =>
    invoke<BillingOrder>("claim_membership_order_payment", { orderNo, candidateId, tradeNo }),
  claimMembershipOrderDuplicate: (
    orderNo: string,
    candidateId: number,
    tradeNo: string,
    action: import("./types").DuplicateAction,
  ) =>
    invoke<BillingOrder>("claim_membership_order_duplicate", {
      orderNo,
      candidateId,
      tradeNo,
      action,
    }),
  refreshMembershipTopup: (orderNo: string) =>
    invoke<BillingOrder>("refresh_membership_topup", { orderNo }),
  previewRedeemCode: (code: string) => invoke<RedeemPreview>("preview_redeem_code", { code }),
  redeemMembershipCode: (code: string) => invoke<RedeemPreview>("redeem_membership_code", { code }),
  checkCloudQuota: () => invoke<CloudQuotaError | null>("check_cloud_quota"),
  getMembershipDowngrade: () => invoke<MembershipDowngrade>("get_membership_downgrade"),
  setMembershipKeep: (localIds: string[]) =>
    invoke<MembershipKeepResult>("set_membership_keep", { localIds }),
  listBillingAppeals: () => invoke<BillingAppeal[]>("list_billing_appeals"),
  submitBillingAppeal: (input: {
    kind: string;
    orderNo?: string;
    tradeNo?: string;
    paidAt?: string;
    reason?: string;
  }) =>
    invoke<BillingAppeal>("submit_billing_appeal", {
      kind: input.kind,
      orderNo: input.orderNo ?? null,
      tradeNo: input.tradeNo ?? null,
      paidAt: input.paidAt ?? null,
      reason: input.reason ?? null,
    }),
  checkRefundEligibility: (orderNo: string) =>
    invoke<RefundEligibility>("check_refund_eligibility", { orderNo }),
  listMembershipNotices: () => invoke<MembershipNoticePage>("list_membership_notices"),
  getMembershipHistory: () => invoke<MembershipHistoryPage>("get_membership_history"),
  markMembershipNoticeRead: (id: number) =>
    invoke<{ ok: boolean; changed: boolean; unread: number }>("mark_membership_notice_read", { id }),
  markAllMembershipNoticesRead: () =>
    invoke<{ ok: boolean; changed: boolean; unread: number }>("mark_all_membership_notices_read"),
  // ---------- 会员运营（管理员） ----------
  adminCreateMembershipCodes: (input: {
    tier: string;
    months: number;
    days: number;
    count: number;
    expiresAt: number;
    note: string;
  }) =>
    invoke<{ codes: string[]; count: number }>("admin_create_membership_codes", {
      tier: input.tier,
      months: input.months,
      days: input.days,
      count: input.count,
      expiresAt: input.expiresAt,
      note: input.note,
    }),
  adminListMembershipCodes: () =>
    invoke<{ codes: AdminMembershipCode[]; summary: { unused: number; used: number; disabled: number } }>(
      "admin_list_membership_codes",
    ),
  adminDisableMembershipCode: (id: string) =>
    invoke<{ ok: boolean; disabled: number }>("admin_disable_membership_code", { id }),
  adminCreateCodeBatch: (input: {
    tier: string;
    months: number;
    days: number;
    count: number;
    expiresAt: number;
    note: string;
    allowedEmail?: string;
    perUserLimit?: number;
    userDaysCap?: number;
  }) =>
    invoke<{
      codes: string[];
      count: number;
      batch_id?: number;
      batch_key?: string;
      allowed_tenant_id?: number | null;
      batch?: AdminMembershipCodeBatch;
    }>("admin_create_code_batch", {
      tier: input.tier,
      months: input.months,
      days: input.days,
      count: input.count,
      expiresAt: input.expiresAt,
      note: input.note,
      allowedEmail: input.allowedEmail ?? "",
      perUserLimit: input.perUserLimit ?? 0,
      userDaysCap: input.userDaysCap ?? 365,
    }),
  adminListCodeBatches: () =>
    invoke<{ batches: AdminMembershipCodeBatch[] }>("admin_list_code_batches"),
  adminCodeBatchDetail: (id: number) =>
    invoke<AdminCodeBatchDetail>("admin_code_batch_detail", { id }),
  adminDisableCodeBatch: (id: number, note = "") =>
    invoke<{ ok: boolean; disabled: number }>("admin_disable_code_batch", { id, note }),
  /** 管理端：权益计算观察模式差异汇总（开关关闭期间记录） */
  adminListShadowDiffs: (days = 14) =>
    invoke<import("./types").AdminShadowDiffSummary>("admin_list_shadow_diffs", { days }),
  adminGrantMembershipBatch: (input: {
    batchKey: string;
    tier: string;
    months: number;
    days: number;
    tenantIds: number[];
    reason: string;
  }) => invoke<{ ok: boolean; granted: number; skipped: number }>("admin_grant_membership_batch", input),
  adminRunLaunchGift: (dryRun: boolean) =>
    invoke<{
      cutoff: number;
      eligible: number[];
      already_granted: number;
      granted: number;
      skipped: number;
      dry_run: boolean;
    }>("admin_run_launch_gift", { dryRun }),
  adminTrialPolicy: (policy?: import("./types").TrialPolicy) =>
    invoke<import("./types").TrialReport>("admin_trial_policy", {policy: policy ?? null}),
  adminSetMembershipEnabled: (enabled: boolean) =>
    invoke<{ ok: boolean; membership_enabled: boolean }>("admin_set_membership_enabled", { enabled }),
  /** 管理端：暂停/恢复单个会员权益（必须填原因） */
  adminSetMembershipSuspend: (tenantId: number, suspended: boolean, note: string) =>
    invoke<{
      ok: boolean;
      suspended: boolean;
      changed: number;
      paused_tasks?: number;
      resumed_tasks?: number;
      tier: string;
      ends_at: number | null;
    }>("admin_set_membership_suspend", { tenantId, suspended, note }),
  adminSetUsageTimezone: (timezone: string) =>
    invoke<{ ok: boolean; timezone: string }>("admin_set_usage_timezone", { timezone }),
  adminListDailyClose: () => invoke<{ closes: AdminDailyClose[] }>("admin_list_daily_close"),
  /** 我的推荐页：推荐码/链接、进度统计、规则与关系记录 */
  getReferralSummary: () => invoke<import("./types").ReferralSummary>("get_referral_summary"),
  /** 生成（或读取）自己的推荐码 */
  createReferralCode: () => invoke<import("./types").ReferralSummary>("create_referral_code"),
  /** 被限制参与推荐活动时提交申诉 */
  appealReferral: (note: string) => invoke<{ ok: boolean }>("appeal_referral", { note }),
  /** 管理端：推荐运营视图 */
  adminListReferrals: () => invoke<import("./types").AdminReferralOverview>("admin_list_referrals"),
  /** 管理端：调整推荐规则（每月上限与奖励天数） */
  adminSetReferralRule: (monthlyLimit: number, rewardDays: number) =>
    invoke<{ ok: boolean; rule: import("./types").ReferralRule }>("admin_set_referral_rule", {
      monthlyLimit,
      rewardDays,
    }),
  /** 管理端：撤销推荐奖励并限制邀请人参与 */
  adminRevokeReferral: (id: number, note: string) =>
    invoke<{ ok: boolean; id: number; revoked_days: number }>("admin_revoke_referral", { id, note }),
  /** 管理端：限制/解除某账号参与推荐活动 */
  adminFlagReferral: (tenantId: number, flagged: boolean, reason: string) =>
    invoke<{ ok: boolean }>("admin_flag_referral", { tenantId, flagged, reason }),
  /** 管理端：故障事件与补偿批次概览（方案 §3.12） */
  adminListIncidents: () => invoke<import("./types").ServiceIncidentOverview>("admin_list_incidents"),
  /** 管理端：创建故障事件 */
  adminCreateIncident: (input: {
    title: string;
    scope: string;
    startedAt: number;
    endedAt?: number;
    rootCause?: string;
    recoveryNote?: string;
    owner?: string;
    publicNote?: string;
    internalNote?: string;
  }) =>
    invoke<{ ok: boolean; id: number }>("admin_create_incident", {
      title: input.title,
      scope: input.scope,
      startedAt: input.startedAt,
      endedAt: input.endedAt ?? 0,
      rootCause: input.rootCause ?? "",
      recoveryNote: input.recoveryNote ?? "",
      owner: input.owner ?? "",
      publicNote: input.publicNote ?? "",
      internalNote: input.internalNote ?? "",
    }),
  /** 管理端：更新/恢复/关闭故障事件 */
  adminUpdateIncident: (
    id: number,
    input: {
      endedAt?: number | null;
      status?: string | null;
      rootCause?: string | null;
      recoveryNote?: string | null;
      owner?: string | null;
      publicNote?: string | null;
      internalNote?: string | null;
      close?: boolean;
    },
  ) =>
    invoke<{ ok: boolean; id: number; status: string; ended_at: number }>("admin_update_incident", {
      id,
      endedAt: input.endedAt ?? null,
      status: input.status ?? null,
      rootCause: input.rootCause ?? null,
      recoveryNote: input.recoveryNote ?? null,
      owner: input.owner ?? null,
      publicNote: input.publicNote ?? null,
      internalNote: input.internalNote ?? null,
      close: input.close ?? false,
    }),
  /** 管理端：受影响用户候选名单预览（不落库） */
  adminIncidentCandidates: (input: { startedAt: number; endedAt?: number; include?: string[]; tenantIds?: number[] }) =>
    invoke<import("./types").ServiceIncidentCandidates>("admin_incident_candidates", {
      startedAt: input.startedAt,
      endedAt: input.endedAt ?? 0,
      include: input.include ?? [],
      tenantIds: input.tenantIds ?? [],
    }),
  /** 管理端：创建补偿批次（不发放） */
  adminCreateIncidentBatch: (input: {
    incidentId: number;
    tier: string;
    days: number;
    months: number;
    scope: string;
    publicNote: string;
    reason: string;
    tenantIds: number[];
  }) =>
    invoke<{ ok: boolean; batch: import("./types").ServiceIncidentBatch }>("admin_create_incident_batch", {
      incidentId: input.incidentId,
      tier: input.tier,
      days: input.days,
      months: input.months,
      scope: input.scope,
      publicNote: input.publicNote,
      reason: input.reason,
      tenantIds: input.tenantIds,
    }),
  /** 管理端：批次明细 */
  adminIncidentBatch: (id: number) =>
    invoke<import("./types").ServiceIncidentBatchDetail>("admin_incident_batch", { id }),
  /** 管理端：发放批次（大范围/高金额需 confirm） */
  adminRunIncidentBatch: (id: number, confirm: boolean) =>
    invoke<{ ok: boolean; status: string; granted: number; failed: number; skipped: number }>(
      "admin_run_incident_batch",
      { id, confirm },
    ),
  /** 管理端：只重试失败项 */
  adminRetryIncidentBatch: (id: number) =>
    invoke<{ ok: boolean; status: string; granted: number; failed: number; skipped: number }>(
      "admin_retry_incident_batch",
      { id },
    ),
  /** 管理端：导出批次结果 CSV */
  adminExportIncidentBatch: (id: number) =>
    invoke<{ ok: boolean; batch_id: number; csv: string }>("admin_export_incident_batch", { id }),
  /** 管理端：单用户手工补偿 */
  adminCompensateUser: (input: {
    tenantId: number;
    tier: string;
    days: number;
    months: number;
    reason: string;
    incidentId?: number | null;
    ticket?: string;
    publicNote?: string;
  }) =>
    invoke<{ ok: boolean; already: boolean; batch_key: string; ends_at: number; days: number; months: number }>(
      "admin_compensate_user",
      {
        tenantId: input.tenantId,
        tier: input.tier,
        days: input.days,
        months: input.months,
        reason: input.reason,
        incidentId: input.incidentId ?? null,
        ticket: input.ticket ?? "",
        publicNote: input.publicNote ?? "",
      },
    ),
  /** 我收到的故障补偿记录 */
  listMyCompensations: () =>
    invoke<{ items: import("./types").MyCompensation[]; now: number }>("list_my_compensations"),
  adminListBillingOrders: (query?: string) =>
    invoke<{ orders: AdminBillingOrder[] }>("admin_list_billing_orders", { query: query ?? null }),
  adminListUnmatched: () => invoke<{ unmatched: AdminUnmatchedTxn[] }>("admin_list_unmatched"),
  adminLinkUnmatched: (id: number, orderNo: string, note: string) =>
    invoke<{ ok: boolean }>("admin_link_unmatched", { id, orderNo, note }),
  adminReopenUnmatched: (id: number, input: { email: string; tier: string; months: number; note: string }) =>
    invoke<{ ok: boolean; order_no: string; tier: string; months: number }>("admin_reopen_unmatched", {
      id,
      email: input.email,
      tier: input.tier,
      months: input.months,
      note: input.note,
    }),
  adminIgnoreUnmatched: (id: number, note: string) =>
    invoke<{ ok: boolean }>("admin_ignore_unmatched", { id, note }),
  adminRecordRefund: (orderNo: string, amountCents: number, channelRefundNo: string, note: string) =>
    invoke<{ ok: boolean; refund_no: string }>("admin_record_refund", {
      orderNo,
      amountCents,
      channelRefundNo,
      note,
    }),
  adminListRefunds: (status?: string) =>
    invoke<{ refunds: import("./types").AdminRefund[] }>("admin_list_refunds", { status: status ?? null }),
  adminCompleteRefund: (refundNo: string, channelRefundNo: string, note: string) =>
    invoke<{ ok: boolean }>("admin_complete_refund", { refundNo, channelRefundNo, note }),
  adminListBillingTasks: (status?: string) =>
    invoke<{ tasks: import("./types").AdminOpsTask[] }>("admin_list_billing_tasks", { status: status ?? null }),
  adminDoneBillingTask: (id: number, note: string) =>
    invoke<{ ok: boolean }>("admin_done_billing_task", { id, note }),
  adminBillingMetrics: () => invoke<import("./types").BillingOpsMetrics>("admin_billing_metrics"),
  adminListOrderPayments: (orderNo: string) =>
    invoke<{ payments: import("./types").AdminOrderPayment[] }>("admin_order_payments", { orderNo }),
  adminClosePartialOrder: (orderNo: string, note: string) =>
    invoke<{ ok: boolean }>("admin_close_partial_order", { orderNo, note }),
  adminSettlePartialOrder: (orderNo: string, tradeNo: string, note: string) =>
    invoke<{ ok: boolean }>("admin_settle_partial_order", { orderNo, tradeNo, note }),
  adminRevokeClaimOrder: (orderNo: string, note: string) =>
    invoke<{ ok: boolean }>("admin_revoke_claim_order", { orderNo, note }),
  adminListBillingAppeals: (status?: string) =>
    invoke<{ appeals: AdminBillingAppeal[] }>("admin_list_billing_appeals", { status: status ?? null }),
  adminApproveBillingAppeal: (
    id: number,
    input: { orderNo?: string; amountCents?: number; channelRefundNo?: string; note: string },
  ) =>
    invoke<{ ok: boolean; appeal: AdminBillingAppeal }>("admin_approve_billing_appeal", {
      id,
      orderNo: input.orderNo ?? null,
      amountCents: input.amountCents ?? null,
      channelRefundNo: input.channelRefundNo ?? null,
      note: input.note,
    }),
  adminRejectBillingAppeal: (id: number, note: string) =>
    invoke<{ ok: boolean; appeal: AdminBillingAppeal }>("admin_reject_billing_appeal", { id, note }),
  getCloudAdminOverview: () => invoke<CloudAdminOverview>("get_cloud_admin_overview"),
  createCloudInvite: () => invoke<CloudAdminInvite>("create_cloud_invite"),
  setCloudTenantStatus: (tenantId: number, status: "active" | "disabled") =>
    invoke<void>("set_cloud_tenant_status", { tenantId, status }),
  setCloudRegistration: (mode: string) =>
    invoke<void>("set_cloud_registration", { mode }),
  setCloudSiteLimit: (site: string, dailyCap: number | null, status: string) =>
    invoke<void>("set_cloud_site_limit", { site, dailyCap, status }),
  rotateCloudKeys: () => invoke<CloudAdminRotate>("rotate_cloud_keys"),
  /** 管理员给普通用户改密/重置：reset 模式返回只显示这一次的临时密码 */
  setCloudUserPassword: (tenantId: number, mode: "reset" | "set", password = "") =>
    invoke<string | null>("set_cloud_user_password", { tenantId, mode, password }),
  /** 管理员修改自己的密码；服务端吊销全部会话，返回未登录状态 */
  changeCloudAdminPassword: (oldPassword: string, newPassword: string) =>
    invoke<CloudState>("change_cloud_admin_password", { oldPassword, newPassword }),
  triggerCloudTask: (id: string) => invoke<{ status: string }>("trigger_cloud_task", { id }),
  triggerRemoteCloudTask: (deviceId: number, id: string) =>
    invoke<{ status: string }>("trigger_remote_cloud_task", { deviceId, id }),
  /** 保存自定义地址；空串恢复默认。已连接时后端会拒绝换服务器 */
  setCloudOrigin: (origin: string) => invoke<CloudState>("set_cloud_origin", { origin }),
  /** 只读测试：确认地址是 TimerBox 云端且接口版本兼容 */
  testCloud: (origin: string) => invoke<CloudMeta>("test_cloud", { origin }),
  pairDevice: (origin: string, code: string, name: string) =>
    invoke<CloudState>("pair_device", { origin, code, name }),
  unpairDevice: () => invoke<CloudState>("unpair_device"),
  syncNow: () => invoke<CloudState>("sync_now"),
  /**
   * 重新上传「由云端执行」的凭据：上次没传上去时的补救。
   * 站点会话会重新开一次无头浏览器读，所以要点几秒；能传的都传，失败原因仍留在
   * `cred_error` 上。
   */
  retryCloudCredentials: () => invoke<CloudState>("retry_cloud_credentials"),
  /**
   * 开关某个任务的「由云端执行」。开启时后端先上传凭据（站点签到会开一次无头浏览器
   * 读登录会话，要等几秒），成功才改配置；失败时配置原样不动。
   */
  setTaskCloud: (id: string, enabled: boolean, activate = false) =>
    invoke<void>("set_task_cloud", { id, enabled, ...(activate && { activate }) }),
  // ---------- AI 管家（盒仔玥玥） ----------
  /** 模型设置。密钥只以「是否已配置」出现 */
  agentGetSettings: () => invoke<AgentSettingsView>("agent_get_settings"),
  agentUpdateSettings: (patch: AgentSettingsPatch) =>
    invoke<AgentSettingsView>("agent_update_settings", { patch }),
  /** 密钥只进不出：写入系统凭据后返回的设置里只有 hasApiKey */
  agentSetApiKey: (key: string) => invoke<AgentSettingsView>("agent_set_api_key", { key }),
  agentClearApiKey: () => invoke<AgentSettingsView>("agent_clear_api_key"),
  /** 用保存的设置和密钥真发一条很短的请求 */
  agentTestConnection: () => invoke<AgentTestResult>("agent_test_connection"),
  /** 一轮对话。只读工具直接执行；写工具只返回计划，等确认 */
  agentSend: (input: AgentRequest) =>
    invoke<AgentTurn>("agent_send", input),
  /** 让正在跑的这轮在下一个检查点停下；已经读到的结果仍会返回 */
  agentStop: (sessionId: string) => invoke<void>("agent_stop", { sessionId }),
  /** 用户在计划卡上改了字段：重新校验并更新计划，不产生副作用 */
  agentPreview: (planId: string, args: TaskCreateArgs | TaskUpdateArgs) =>
    invoke<AgentPlan>("agent_preview", { planId, args }),
  /** 执行一份已确认的计划。只能执行一次，执行后回读核对 */
  agentConfirm: (planId: string) => invoke<AgentTurn>("agent_confirm", { planId }),
  agentCancel: (planId: string) => invoke<void>("agent_cancel", { planId }),
  agentAuditList: (limit = 20) => invoke<Array<{ time: string; event: string; tool: string; risk: string; summary: string; detail?: string }>>("agent_audit_list", { limit }),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) => invoke<void>("set_autostart", { enabled }),
  logFrontendError: (message: string, stack: string) =>
    invoke<void>("log_frontend_error", { message, stack }),
  openLogFile: () => invoke<void>("open_log_file"),
  exportDiagnostics: () => invoke<void>("export_diagnostics"),
  getLogPath: () => invoke<string>("get_log_path"),
  /**
   * 上报「窗口里有未提交的输入」。
   *
   * 关窗时后端据此决定销毁还是隐藏。销毁能释放整个 WebView2 进程组（约 90MB），
   * 代价是会丢掉 DOM 状态，包括用户填了一半的新增账号表单。
   */
  setWindowDirty: (dirty: boolean) => invoke<void>("set_window_dirty", { dirty }),
  // ---------- 更新 ----------
  checkUpdate: (manual = false) => invoke<boolean>("check_update", { manual }),
  updatePreferences: (enabled: boolean, ignored: string | null, paused: string | null, prompted: string | null, restore = false) =>
    invoke<[string | null, string | null]>("update_preferences", { enabled, ignored, paused, prompted, restore }),
  downloadUpdate: (version?: string, automatic = false) =>
    invoke<void>("download_update", automatic ? { version, automatic } : { version }),
  installUpdate: (version: string, packageId: string, confirmed: string | null) =>
    invoke<void>("install_update", { version, packageId, confirmed }),
  restartUpdate: (confirmed: string | null) => invoke<void>("restart_update", { confirmed }),
  cancelDownload: () => invoke<void>("cancel_download"),
  getUpdateState: () => invoke<UpdateState>("get_update_state"),
  getUpdateActivity: () => invoke<UpdateActivity>("update_activity"),
  getUpdatePolicy: () => invoke<ForceUpdatePolicy | null>("update_policy_verdict"),
  quitApp: () => invoke<void>("quit_app"),
};

/** 账号脱敏展示：按字符切，中文/emoji 不会切在半个字符上 */
