-- 只留每日合计和互相独立的分布。请求摘要用于短期重试去重，不关联安装或账号。
CREATE TABLE install_days (
    day TEXT PRIMARY KEY,
    active INTEGER NOT NULL,
    signed INTEGER NOT NULL,
    unknown INTEGER NOT NULL,
    automatic INTEGER NOT NULL,
    new_week INTEGER NOT NULL,
    new_month INTEGER NOT NULL,
    CHECK (signed >= 0 AND unknown >= 0 AND signed + unknown <= active AND automatic <= active)
);
CREATE TABLE install_distribution (
    day TEXT NOT NULL,
    dimension TEXT NOT NULL,
    label TEXT NOT NULL,
    total INTEGER NOT NULL,
    PRIMARY KEY(day, dimension, label)
);
CREATE TABLE install_receipts (
    digest BLOB PRIMARY KEY,
    expires_at INTEGER NOT NULL
);
