-- 站内通知：会员开通、赠送、兑换码到账、到期提醒等给用户看的消息。
--
-- 与 0004 的 notifications（邮件/Webhook 出站队列）分开：这里是用户下次打开
-- 客户端时在云端中心与通知记录里看到的内容，不对外投递。
-- 只追加新表与索引，旧镜像不认识、回滚无需处理；`dedup` 非空时按 (tenant_id, dedup)
-- 幂等，同一批次/订单/到期档位不会重复入账。

CREATE TABLE user_notices (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind       TEXT    NOT NULL DEFAULT 'membership', -- membership | expiry | billing
    dedup      TEXT    NOT NULL DEFAULT '',
    title      TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    read_at    INTEGER
);

CREATE UNIQUE INDEX user_notices_dedup ON user_notices(tenant_id, dedup) WHERE dedup <> '';
CREATE INDEX user_notices_tenant ON user_notices(tenant_id, created_at DESC);
