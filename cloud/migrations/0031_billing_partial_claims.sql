-- 误付认领与补差自动开通（P1）：部分付款状态 partial、补差报价与支付明细。
--
-- 只追加，不改旧表语义。旧镜像不认识新增列/表，照常运行；历史订单保持原状态。
-- 回填：已支付订单的 paid_cents 记为原 pay_cents（此前没有部分付款概念）。

ALTER TABLE billing_orders ADD COLUMN paid_cents INTEGER NOT NULL DEFAULT 0;
ALTER TABLE billing_orders ADD COLUMN topup_cents INTEGER NOT NULL DEFAULT 0;
ALTER TABLE billing_orders ADD COLUMN topup_issued_at INTEGER;
ALTER TABLE billing_orders ADD COLUMN topup_expires_at INTEGER;
ALTER TABLE billing_orders ADD COLUMN overpay_cents INTEGER NOT NULL DEFAULT 0;
ALTER TABLE billing_orders ADD COLUMN claim_count INTEGER NOT NULL DEFAULT 0;

UPDATE billing_orders SET paid_cents = pay_cents WHERE status = 'paid' AND paid_cents = 0;

-- 订单支付明细：认领的误付流水（claim）、补差流水（topup）、管理员手工补齐（manual）。
-- released_at 非空表示该笔认领已随订单关闭/撤销释放（保留行做审计，但不再占用交易号唯一性）。
CREATE TABLE billing_order_payments (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    order_no        TEXT    NOT NULL,
    trade_no        TEXT    NOT NULL,
    amount_cents    INTEGER NOT NULL,
    kind            TEXT    NOT NULL DEFAULT 'claim', -- claim | topup | manual
    payer_account   TEXT    NOT NULL DEFAULT '',
    paid_at         INTEGER NOT NULL DEFAULT 0,
    operator        TEXT    NOT NULL DEFAULT '',
    note            TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    released_at     INTEGER
);
CREATE INDEX billing_order_payments_order ON billing_order_payments(order_no, id);
CREATE UNIQUE INDEX billing_order_payments_active_trade
    ON billing_order_payments(trade_no) WHERE released_at IS NULL;

-- 补差金额唯一性分配用：只扫未结算且报价未过期的 partial 订单。
CREATE INDEX billing_orders_partial_topup ON billing_orders(topup_cents)
    WHERE status = 'partial' AND topup_cents > 0;

-- 待认领流水增加「已被误付认领」（claimed）状态说明见 billing_unmatched_transactions.status；
-- 字段本身无约束，不需要迁移。认领时写 claimed + linked_order_no = 订单号。
