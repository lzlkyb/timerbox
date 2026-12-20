-- 用户申诉与退款申请（方案 §6.3 / §6.5）：用户提交「已付款但未到账」或退款申请，
-- 由管理员核对流水 / 登记人工退款后处理并通知。
CREATE TABLE billing_appeals (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id     INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind          TEXT    NOT NULL,                    -- not_credited | refund_request
    order_no      TEXT    NOT NULL DEFAULT '',         -- 关联订单号（付款申诉可留空）
    trade_no      TEXT    NOT NULL DEFAULT '',         -- 用户填写的支付宝交易号
    paid_at       TEXT    NOT NULL DEFAULT '',         -- 用户填写的付款时间（自由文本）
    reason        TEXT    NOT NULL DEFAULT '',
    eligible      INTEGER NOT NULL DEFAULT 0,          -- 退款申请是否在 7 天未使用窗口内（特批仍可提交）
    status        TEXT    NOT NULL DEFAULT 'pending',  -- pending | resolved | rejected
    admin_note    TEXT    NOT NULL DEFAULT '',
    refund_no     TEXT    NOT NULL DEFAULT '',         -- 通过并登记退款后的退款单号
    handled_by    TEXT    NOT NULL DEFAULT '',
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    resolved_at   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX billing_appeals_tenant ON billing_appeals(tenant_id, created_at DESC);
CREATE INDEX billing_appeals_status ON billing_appeals(status, created_at);
