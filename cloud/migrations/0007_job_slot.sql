-- 桌面端的 schedule.times 是数组，同一个任务一天可能有多个时间点。
-- 原来唯一键不含时间点，云端一天只建得出一条作业，于是只有最早那个时间点会跑，
-- 其余的静默丢失。加上 slot（当天的分钟数）后每个时间点各有一条作业；
-- 手动触发用 -1，表示「不占某个计划时间点」。
ALTER TABLE cloud_jobs ADD COLUMN slot INTEGER NOT NULL DEFAULT -1;

DROP INDEX cloud_jobs_day;
CREATE UNIQUE INDEX cloud_jobs_day
    ON cloud_jobs(tenant_id, device_id, task_local_id, business_day, slot);
