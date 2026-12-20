-- 兑换码批次（方案 §3.13）：批次备注、指定用户、每人上限、每人累计天数上限与停用状态。
CREATE TABLE IF NOT EXISTS membership_code_batches (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_key        TEXT    NOT NULL UNIQUE,
    tier             TEXT    NOT NULL,
    days             INTEGER NOT NULL DEFAULT 0,
    months           INTEGER NOT NULL DEFAULT 0,
    total_count      INTEGER NOT NULL DEFAULT 0,
    expires_at       INTEGER NOT NULL DEFAULT 0,
    note             TEXT    NOT NULL DEFAULT '',
    allowed_tenant_id INTEGER,                           -- 非空：仅该租户可兑换
    allowed_email    TEXT    NOT NULL DEFAULT '',
    per_user_limit   INTEGER NOT NULL DEFAULT 0,         -- 本批次每人最多兑换次数（0 = 不限）
    user_days_cap    INTEGER NOT NULL DEFAULT 365,       -- 每人经兑换码累计天数上限（≤365，可调小）
    status           TEXT    NOT NULL DEFAULT 'active',  -- active | disabled
    disabled_at      INTEGER NOT NULL DEFAULT 0,
    disabled_by      TEXT    NOT NULL DEFAULT '',
    disabled_note    TEXT    NOT NULL DEFAULT '',
    created_by       TEXT    NOT NULL DEFAULT '',
    created_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS membership_code_batches_created
    ON membership_code_batches(created_at DESC);

-- 只追加列：码归属的批次与指定用户；旧码批次 id 为 0、无指定用户。
ALTER TABLE membership_codes ADD COLUMN batch_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE membership_codes ADD COLUMN allowed_tenant_id INTEGER;
CREATE INDEX IF NOT EXISTS membership_codes_batch ON membership_codes(batch_id);

-- 兑换时实际获得的自然日天数（自然月按实际日历天数计，旧记录为 0 时回退 days）。
ALTER TABLE membership_code_redemptions ADD COLUMN natural_days INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS membership_code_redemptions_tenant
    ON membership_code_redemptions(tenant_id, created_at DESC);
