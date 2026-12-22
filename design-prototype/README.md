# TimerBox UI 交互稿

计划页交互稿入口为 [plan-upgrade.html](./plan-upgrade.html)，会打开 [task-editor.html](./task-editor.html?plan=1) 的计划页模式。该模式复用生产 `ScheduleOverview`、`TaskCard` 与生产图标，在真实控件上增加计划专用的时间轴层次、筛选区、任务卡片和交互动效。默认演示当前列表形态的 9 项任务（3 项本地、6 项云端），包括待处理状态、回执和玥玥。数据与操作为本地演示，不连接线上服务；其他页面仍可从整体交互稿入口打开。

整体升级设计稿入口为 [task-editor.html](./task-editor.html)，计划、账号、执行日志、云端、会员、管理和设置均可交互。它复用当前桌面端的计划、账号、日志、设置等生产组件，扩展页面使用本地模拟数据，不连接线上服务。AgentRouter 云端入口保持隐藏。

打开 [真实 UI 与升级稿逐页对比](./comparison.html)，可切换页面、查看生产源码现状并操作右侧原型。计划页包含此前旧稿截图，其他页面直接展示源码事实说明，避免将提案误认成已经上线的界面。

## 交互稿说明

主入口 [task-editor.html](./task-editor.html) 由 [task-flow/build.mjs](./task-flow/build.mjs) 从当前应用组件生成，复用任务编辑器、计划卡和现有样式。会员和管理等补充页属于设计提案。原型中的演示数据和操作不会连接后端。完整流程见 [整体升级交互稿说明](./task-flow/README.md)。

本地验收运行 `node --test design-prototype/prototype.test.mjs`。
