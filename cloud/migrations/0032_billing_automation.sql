-- 支付全链路自动化（P3）：数据补齐与生命周期字段。
--
-- 只追加。旧镜像不认识新增列/表，照常运行。
-- 1) 回填历史已支付订单的实付金额（修复正常自动结算未写 paid_cents 的遗漏）；
-- 2) 订单增加关闭时间、关闭原因、部分付款截止时间（P3-2 / P3-4）；
-- 3) 待认领流水增加处理人、建议订单（管理端建议与审计）；
-- 4) 退款单支持待打款任务（status=pending）与来源/交易号（P3-3 / P3-5）；
-- 5) 日终对账支持失败重试与跨天补跑（P3-2）。

UPDATE billing_orders SET paid_cents = pay_cents WHERE status = 'paid' AND paid_cents = 0;

ALTER TABLE billing_orders ADD COLUMN closed_at INTEGER;
ALTER TABLE billing_orders ADD COLUMN close_reason TEXT NOT NULL DEFAULT '';
ALTER TABLE billing_orders ADD COLUMN partial_deadline INTEGER;

CREATE INDEX billing_orders_partial_deadline ON billing_orders(partial_deadline)
    WHERE status = 'partial';
CREATE INDEX billing_orders_created ON billing_orders(created_at);

ALTER TABLE billing_unmatched_transactions ADD COLUMN resolved_by TEXT NOT NULL DEFAULT '';
ALTER TABLE billing_unmatched_transactions ADD COLUMN suggested_order_no TEXT NOT NULL DEFAULT '';

CREATE INDEX billing_unmatched_amount ON billing_unmatched_transactions(channel, status, amount_cents);
CREATE INDEX billing_unmatched_created ON billing_unmatched_transactions(created_at);

ALTER TABLE billing_refunds ADD COLUMN source TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE billing_refunds ADD COLUMN trade_no TEXT NOT NULL DEFAULT '';
ALTER TABLE billing_refunds ADD COLUMN resolved_at INTEGER;
ALTER TABLE billing_refunds ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;

CREATE INDEX billing_refunds_status ON billing_refunds(status, created_at);
CREATE INDEX billing_refunds_order ON billing_refunds(order_no);

ALTER TABLE billing_daily_closes ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE billing_daily_closes ADD COLUMN status TEXT NOT NULL DEFAULT 'done';
