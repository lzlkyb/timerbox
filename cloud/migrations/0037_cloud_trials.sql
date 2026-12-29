-- 旧镜像不执行新策略。仅追加，启用后回滚前须先核对权益与迁移兼容性。
CREATE TABLE cloud_trials (
    tenant_id INTEGER PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('trial','transition')),
    starts_at INTEGER NOT NULL,
    ends_at INTEGER NOT NULL,
    terms TEXT NOT NULL,
    notified INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX trial_start ON cloud_trials(kind, starts_at);
CREATE INDEX trial_end ON cloud_trials(ends_at, notified);
-- 仅记录每天激活总数，注销不会归还当日名额。
CREATE TABLE trial_daily_slots (
    window_start INTEGER PRIMARY KEY,
    activations INTEGER NOT NULL DEFAULT 0
);
-- 注销后仅保留有时限的防重复领取摘要。
CREATE TABLE trial_claims (
    digest TEXT PRIMARY KEY,
    owner INTEGER NOT NULL,
    until_at INTEGER NOT NULL
);
CREATE INDEX trial_claim_expiry ON trial_claims(until_at);
ALTER TABLE credentials ADD COLUMN trial_subject TEXT;
ALTER TABLE credentials ADD COLUMN trial_mail TEXT;
ALTER TABLE credentials ADD COLUMN trial_staged_at INTEGER;
CREATE INDEX trial_staged ON credentials(trial_staged_at) WHERE trial_staged_at IS NOT NULL;
ALTER TABLE membership_referrals ADD COLUMN reward_order_no TEXT;
-- 恢复托管只从下个时点执行，不补跑权益暂停期间的任务。
ALTER TABLE tasks ADD COLUMN resume_after INTEGER NOT NULL DEFAULT 0;
