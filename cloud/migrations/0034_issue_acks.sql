-- 云端异常忽略确认（P1）：记录用户对某条执行记录或云端作业的「忽略」，
-- 概览按 acked_at 过滤，其他设备刷新 dashboard 后同步生效。
-- 只追加新表，旧镜像不读取该表，可安全回滚；旧版本运行期间忽略只在本机生效。
CREATE TABLE issue_acks (
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind            TEXT    NOT NULL, -- run | job
    ref_id          TEXT    NOT NULL,
    acked_at        INTEGER NOT NULL,
    acked_device_id INTEGER,          -- 预留：当前个人会话不绑定设备，写 NULL
    PRIMARY KEY (tenant_id, kind, ref_id)
);
CREATE INDEX issue_acks_tenant ON issue_acks(tenant_id, acked_at);
