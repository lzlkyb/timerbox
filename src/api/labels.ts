/**
 * 云端展示层的中文标签。
 *
 * 存储与接口仍用编码值（协议不变）。新服务端会在 JSON 里附带 label 字段，
 * 桌面端优先用服务端给的；这里作为旧服务端的兜底。与云端 `cloud/src/labels.rs`
 * 保持同一套映射，未知值原样返回。
 */

export function cloudLabel(status: string) {
  const labels: Record<string, string> = {
    queued: "已排队", running: "执行中", failed: "执行失败", done: "已完成",
    "needs-auth": "需重新授权", uncertain: "结果待核实", checked: "成功", "checked-in": "签到成功",
    "already-checked-in": "今天已签到", "needs-verification": "结果待核实", unconfirmed: "待确认",
    success: "成功", skipped: "已跳过", retryable: "待重试", deferred: "已延后",
    refused: "站点拒绝", "site-rejected": "站点异常", "quota-full": "配额已用完",
  };
  return labels[status.replace(/_/g, "-")] ?? status;
}

export function triggerLabel(trigger: string) {
  const labels: Record<string, string> = {
    schedule: "定时",
    web: "网页手动",
    manual: "手动",
    retry: "重试",
    handoff: "本机交接",
  };
  return labels[trigger] ?? trigger;
}

export function workerLabel(name: string) {
  const labels: Record<string, string> = {
    scheduler: "任务调度",
    notify: "通知投递",
    retention: "数据清理",
  };
  return labels[name] ?? name;
}

export function sourceLabel(source: string) {
  const labels: Record<string, string> = {
    open: "开放注册",
    invite: "邀请注册",
    admin: "管理员创建",
  };
  return labels[source] ?? source;
}

export function actionLabel(action: string) {
  const labels: Record<string, string> = {
    "account.export": "导出账号数据",
    "admin.password.change": "管理员修改自己的密码",
    "admin.password.reset": "管理员重置密码",
    "admin.recovery.generate": "生成管理员恢复码",
    "channel.upsert": "保存通知渠道",
    "credential.read": "读取凭据",
    "credential.revoke": "撤销凭据",
    "credential.upsert": "上传凭据",
    "device.revoke": "吊销设备",
    "keys.rotate": "轮换密钥",
    "keys.rotate.failed": "轮换密钥中止",
    "registration.mode": "修改注册方式",
    "site.limit": "修改站点配额",
    "tenant.delete": "注销账号",
    "tenant.password.reset": "重置账号密码",
    "tenant.password.set": "设置账号密码",
    "tenant.join": "接受邀请注册",
    "tenant.register": "注册账号",
    "tenant.status": "修改账号状态",
  };
  return labels[action] ?? action;
}

/** 旧服务端审计详情里的英文枚举翻译；新服务端直接给 detail_label。 */
export function auditDetailLabel(detail: string) {
  let text = detail
    .replace("（free 套餐）", "（免费套餐）")
    .replace(" → active", " → 正常")
    .replace(" → disabled", " → 已封禁")
    .replace(" → open", " → 开放注册")
    .replace(" → closed", " → 关闭注册")
    .replace(" → invite", " → 邀请制")
    .replace("，open", "，正常")
    .replace("，paused", "，已暂停");
  const space = text.indexOf(" ");
  const head = space === -1 ? text : text.slice(0, space);
  const mapped = credentialLabel(head);
  if (mapped !== head) text = mapped + (space === -1 ? "" : text.slice(space));
  return text;
}

function credentialLabel(kind: string) {
  const labels: Record<string, string> = {
    "zepp-account": "Zepp 账号",
    "newapi-token": "New API 令牌",
    "workbuddy-access": "WorkBuddy 凭据",
    "workbuddy-ai-access": "WorkBuddy 国际版 凭据",
    "xingchi-access": "星驰 API 凭据",
    "minimax-access": "MiniMax Code 凭据",
    "modelscope-access": "魔搭 ModelScope 凭据",
    "agentrouter-audit-access": "AgentRouter 到账核验 凭据",
    "agentrouter-claim-access": "AgentRouter 自动领取 凭据",
    webhook: "Webhook",
    smtp: "邮件",
  };
  return labels[kind] ?? kind;
}
