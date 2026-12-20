-- 老用户推荐奖励（方案 §3.11）：推荐码、推荐关系与发奖/风控状态。
--
-- 只追加，不改旧表。旧镜像不认识这些表，回滚照常运行。
-- 规则锁定：绑定关系时把当时的奖励档位/天数/月度上限写进关系行，
-- 之后管理员调整规则只影响新建立的推荐关系。

-- 每个普通账号一个推荐码（公开分享用，不是凭据；关系行里只存摘要）。
CREATE TABLE referral_codes (
    tenant_id  INTEGER PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    code       TEXT    NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
);

-- 推荐关系：一个新用户最多绑定一个邀请人（invitee_id 唯一）。
CREATE TABLE membership_referrals (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    inviter_id      INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    invitee_id      INTEGER NOT NULL UNIQUE REFERENCES tenants(id) ON DELETE CASCADE,
    code_hash       TEXT    NOT NULL,                    -- 绑定所用推荐码的 sha256 摘要
    rule_version    TEXT    NOT NULL DEFAULT 'v1',
    reward_tier     TEXT    NOT NULL DEFAULT 'starter',
    reward_days     INTEGER NOT NULL DEFAULT 7,
    monthly_limit   INTEGER NOT NULL DEFAULT 5,          -- 绑定时锁定的每月奖励人数上限
    -- pending 待达成 | achieved 已达成 | rejected 已拒绝
    status          TEXT    NOT NULL DEFAULT 'pending',
    achievement_by  TEXT    NOT NULL DEFAULT '',         -- device | cloud_task
    achieved_at     INTEGER,
    -- none 未发放 | granted 已发放 | limit_reached 本月上限未发 | blocked 风控待复核 | revoked 已撤销
    reward_status   TEXT    NOT NULL DEFAULT 'none',
    reward_start_at INTEGER,
    reward_end_at   INTEGER,
    -- clean 正常 | blocked 风控拦截 | revoked 已撤销并限制参与
    risk_status     TEXT    NOT NULL DEFAULT 'clean',
    risk_reason     TEXT    NOT NULL DEFAULT '',
    signup_ip       TEXT    NOT NULL DEFAULT '',         -- 注册请求来源 IP（仅用于同 IP 批量注册复核）
    appeal_note     TEXT    NOT NULL DEFAULT '',
    appealed_at     INTEGER NOT NULL DEFAULT 0,
    note            TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX membership_referrals_inviter ON membership_referrals(inviter_id, achieved_at);
CREATE INDEX membership_referrals_status ON membership_referrals(status, created_at);

-- 风控限制：被标记的账号不参与推荐活动（不能邀请，也不发奖励），可由管理员解除。
CREATE TABLE referral_flags (
    tenant_id   INTEGER PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    flagged     INTEGER NOT NULL DEFAULT 1,
    reason      TEXT    NOT NULL DEFAULT '',
    updated_at  INTEGER NOT NULL,
    operator    TEXT    NOT NULL DEFAULT '',
    appeal_note TEXT    NOT NULL DEFAULT '',
    appealed_at INTEGER NOT NULL DEFAULT 0
);
