# 当前 UI 的任务流程交互稿

入口为 ../task-editor.html。它直接导入当前项目的 tokens.css、App.css、TaskCard、ScheduleOverview、TaskCreateModal、PlanDrawer、TimeEditor、ZeppFields、AccountsView 和 LogsView。默认浅色，也可切换深色或跟随系统。

本稿重点评审对话建任务、新建任务与编辑任务。保留当前顶栏、时间轴、列表与右侧抽屉结构；对话入口生成未保存的刷步草稿，支持补问账号、自然语言调整时间、星期选择及明确确认；编辑抽屉新增固定保存区、保存状态、校验和未保存关闭确认。设置与云端入口仅说明范围。登录及执行使用演示适配，不连接真实服务。

任务存在浏览器独立键 timerbox.design.current-ui.v1 下，刷新可恢复。账号、密码和授权令牌不写入存储。使用页脚“重置演示”恢复样例。与软件真实配置和现有原型的存储键分离。

从仓库根目录构建和检查

```powershell
node design-prototype/task-flow/build.mjs
npx tsc -p design-prototype/task-flow/tsconfig.json
node --test design-prototype/task-flow/interaction.test.mjs
python -m http.server 4178 --bind 127.0.0.1 --directory design-prototype
```

预览 http://127.0.0.1:4178/task-editor.html，也可直接打开生成的单文件 HTML。

建议先体验「对话创建」中的工作日刷步示例、缺少账号时的补问和「明天一次」暂不支持提示；再验收普通新建刷步并选择账号和时间，编辑名称后保存，取消时继续编辑或放弃修改，以及输入非法时间、模拟存储失败后的重试。

