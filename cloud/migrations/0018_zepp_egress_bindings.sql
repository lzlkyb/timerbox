-- Zepp 出站出口绑定：按 (租户, 设备, 凭据主体) 固定账号走哪个出口 IP。
-- 只有配置了多个出口时才写入；换 IP 容易触发上游风控，所以分配一次后不随配置调整而迁移
-- （出口被删掉才改绑）。设备 / 租户删除时随外键级联清除。
-- 旧镜像不认识这张表，不影响回滚。
CREATE TABLE zepp_egress_bindings (
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id  INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    subject    TEXT    NOT NULL, -- 凭据主体（刷步账号标识；旧任务为 default）
    egress_id  TEXT    NOT NULL, -- 出口 id：direct 或 TIMERBOX_ZEPP_EGRESSES 里的 id
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, device_id, subject)
);
CREATE INDEX zepp_egress_bindings_egress ON zepp_egress_bindings (egress_id);
