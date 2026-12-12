-- 通知队列：先入库，后台投递。队列里同一去重键只留一条，避免同一件事刷屏。

CREATE TABLE notifications (
    id         TEXT    PRIMARY KEY,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    level      TEXT    NOT NULL, -- info（成功类，可关）| alert（需要人处理）
    dedup      TEXT    NOT NULL,
    title      TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    status     TEXT    NOT NULL DEFAULT 'queued', -- queued | sent | failed
    attempts   INTEGER NOT NULL DEFAULT 0,
    next_at    INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    sent_at    INTEGER,
    last_error TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX notifications_due ON notifications(status, next_at);
CREATE UNIQUE INDEX notifications_open ON notifications(tenant_id, dedup) WHERE status = 'queued';
