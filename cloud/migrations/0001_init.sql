-- 多租户初始结构。
--
-- 规矩：所有业务表都带 tenant_id，且每个查询都必须带上它。应用层拿不到裸连接池，
-- 只能拿到 TenantRepo（见 src/repo.rs），租户条件写漏了编译期不报，但隔离测试会报。
--
-- 凭据（站点 token、Zepp 密码）只以密文进库：ciphertext 用每个租户派生的密钥封装，
-- key_version 用于主密钥轮换。任何地方都不存明文。

CREATE TABLE tenants (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    email         TEXT    NOT NULL UNIQUE,
    password_hash TEXT    NOT NULL,
    is_admin      INTEGER NOT NULL DEFAULT 0,
    status        TEXT    NOT NULL DEFAULT 'active', -- active | disabled
    plan          TEXT    NOT NULL DEFAULT 'invite',
    created_at    INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash TEXT    PRIMARY KEY,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    csrf       TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    ip         TEXT    NOT NULL DEFAULT '',
    ua         TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX sessions_tenant ON sessions(tenant_id);

CREATE TABLE invites (
    code_hash  TEXT    PRIMARY KEY,
    created_by INTEGER NOT NULL REFERENCES tenants(id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    used_by    INTEGER REFERENCES tenants(id),
    used_at    INTEGER
);

CREATE TABLE devices (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id    INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name         TEXT    NOT NULL,
    token_hash   TEXT    NOT NULL UNIQUE,
    last_seen_at INTEGER,
    created_at   INTEGER NOT NULL
);
CREATE INDEX devices_tenant ON devices(tenant_id);

-- 桌面端在网页上生成一个短码，桌面端拿它换设备令牌（M2 使用）
CREATE TABLE pairing_codes (
    code_hash  TEXT    PRIMARY KEY,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    used_at    INTEGER
);

CREATE TABLE tasks (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id          INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- 桌面端的任务 id；云端只做镜像，不自己生成
    local_id           TEXT    NOT NULL,
    kind               TEXT    NOT NULL, -- zepp-step | site-checkin
    name               TEXT    NOT NULL,
    schedule_json      TEXT    NOT NULL,
    executor           TEXT    NOT NULL DEFAULT 'local', -- local | cloud
    enabled            INTEGER NOT NULL DEFAULT 1,
    template_id        TEXT,
    connection_local_id TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    UNIQUE (tenant_id, local_id)
);

CREATE TABLE credentials (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id   INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind        TEXT    NOT NULL, -- newapi-token | zepp-password
    subject     TEXT    NOT NULL, -- 站点域名 / 账号标识（脱敏前的稳定键）
    ciphertext  BLOB    NOT NULL,
    key_version INTEGER NOT NULL DEFAULT 1,
    fingerprint TEXT    NOT NULL, -- sha256(明文) 前 8 位，用于人眼核对
    created_at  INTEGER NOT NULL,
    UNIQUE (tenant_id, kind, subject)
);

-- 业务日去重：同一租户、同一站点、同一账号、同一天只提交一次
CREATE TABLE claims (
    tenant_id  INTEGER NOT NULL,
    site       TEXT    NOT NULL,
    account    TEXT    NOT NULL,
    item       TEXT    NOT NULL,
    day        TEXT    NOT NULL,
    state      TEXT    NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, site, account, item, day)
);

CREATE TABLE runs (
    id             TEXT    PRIMARY KEY,
    tenant_id      INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    task_local_id  TEXT    NOT NULL,
    site           TEXT,
    account        TEXT,
    business_day   TEXT    NOT NULL,
    outcome        TEXT    NOT NULL,
    detail         TEXT    NOT NULL DEFAULT '',
    balance_json   TEXT,
    retry_after    INTEGER,
    trigger        TEXT    NOT NULL,
    elapsed_ms     INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL
);
CREATE INDEX runs_tenant_time ON runs(tenant_id, created_at DESC);

CREATE TABLE channels (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind       TEXT    NOT NULL, -- smtp | webhook
    config_enc BLOB    NOT NULL,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    UNIQUE (tenant_id, kind)
);

-- 全局站点配额：防止一个站点被很多租户同时打
CREATE TABLE site_limits (
    site      TEXT    PRIMARY KEY,
    daily_cap INTEGER NOT NULL DEFAULT 200,
    status    TEXT    NOT NULL DEFAULT 'open', -- open | paused
    note      TEXT    NOT NULL DEFAULT ''
);

CREATE TABLE audit (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id INTEGER,
    at        INTEGER NOT NULL,
    actor     TEXT    NOT NULL,
    action    TEXT    NOT NULL,
    detail    TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX audit_at ON audit(at DESC);