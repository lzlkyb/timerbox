-- 独立日终对账（方案 §6.4）：每天记录前一日核对结果，异常留在 alerts 里供管理员跟进。
-- 只追加新表，旧镜像不读它，回滚无需处理。
CREATE TABLE billing_daily_closes (
    day             TEXT    PRIMARY KEY, -- 被核对的自然日（北京时间 YYYY-MM-DD）
    checked_at      INTEGER NOT NULL,
    fetched         INTEGER NOT NULL DEFAULT 0, -- 支付宝查到的流水条数
    paid            INTEGER NOT NULL DEFAULT 0, -- 本次补匹配成功的订单数
    unmatched       INTEGER NOT NULL DEFAULT 0, -- 本次新增/重复命中的待认领流水数
    pending_orders  INTEGER NOT NULL DEFAULT 0, -- 前一日之前创建仍未关闭的订单数
    unsettled_paid  INTEGER NOT NULL DEFAULT 0, -- 已支付但没有对应购买订阅的订单数
    open_unmatched  INTEGER NOT NULL DEFAULT 0, -- 前一日产生、仍待处理的待认领流水数
    alipay_checked  INTEGER NOT NULL DEFAULT 0, -- 是否实际调用过支付宝查账
    alerts          TEXT    NOT NULL DEFAULT '', -- 异常摘要（换行分隔），空串表示无异常
    created_at      INTEGER NOT NULL
);
CREATE INDEX billing_daily_closes_checked ON billing_daily_closes(checked_at DESC);
