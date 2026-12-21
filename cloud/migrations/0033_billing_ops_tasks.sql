-- 运营任务队列（P3-6）：把待认领、部分付款、待退款、日终异常等需要人工跟进的事项统一排队。
--
-- 只追加新表。同 (kind, ref_no) 唯一，重复扫描只更新不重复建任务。
CREATE TABLE billing_ops_tasks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kind            TEXT    NOT NULL, -- unmatched | partial | refund | daily_close | duplicate
    ref_no          TEXT    NOT NULL, -- 关联单号（交易号 / 订单号 / 退款单号 / 日期）
    priority        INTEGER NOT NULL DEFAULT 2, -- 1 = 紧急（退款/日终失败），2 = 普通
    status          TEXT    NOT NULL DEFAULT 'open', -- open | auto_resolved | manual_done
    suggestion      TEXT    NOT NULL DEFAULT '', -- 建议动作说明 / JSON
    due_at          INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    resolved_by     TEXT    NOT NULL DEFAULT '',
    resolved_at     INTEGER,
    UNIQUE (kind, ref_no)
);
CREATE INDEX billing_ops_tasks_status ON billing_ops_tasks(status, priority, due_at);
