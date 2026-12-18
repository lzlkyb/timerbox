# 当前 UI 的任务流程交互稿

入口为 ../task-editor.html。它直接导入当前项目的 tokens.css、App.css、TaskCard、ScheduleOverview、TaskCreateModal、PlanDrawer、TimeEditor、ZeppFields、AccountsView 和 LogsView。默认浅色，也可切换深色或跟随系统。

本稿重点评审盒仔（TimerBox 的电子伙伴）、AI 对话建任务、新建任务与编辑任务。保留当前顶栏、时间轴、列表与右侧抽屉结构；任务界面新增悬浮盒仔伙伴，右侧伙伴面板带入当前任务计划上下文，演示工作区概览、执行安排查询、任务创建、操作预览、确认执行和故障恢复提示。任务计划页不再提供独立的「对话创建」按钮，用户从盒仔的创建建议进入同一面板内的任务创建流程。盒仔会在伙伴面板里补问账号、时间和星期，生成带字段来源的未保存草稿，确认后返回创建结果；编辑抽屉新增固定保存区、保存状态、校验和未保存关闭确认。设置与云端入口仅说明范围。登录及执行使用演示适配，不连接真实服务。

任务存在浏览器独立键 timerbox.design.current-ui.v1 下，刷新可恢复。账号、密码和授权令牌不写入存储。使用页脚“重置演示”恢复样例。与软件真实配置和现有原型的存储键分离。

从仓库根目录构建和检查

```powershell
node design-prototype/task-flow/build.mjs
npx tsc -p design-prototype/task-flow/tsconfig.json
node --test design-prototype/task-flow/interaction.test.mjs
python -m http.server 4178 --bind 127.0.0.1 --directory design-prototype
```

预览 http://127.0.0.1:4178/task-editor.html，也可直接打开生成的单文件 HTML。

建议点击任务界面右下角的悬浮盒仔，体验当前页面上下文、工作区概览和三个建议入口：执行安排会展示查询结果卡；创建任务在伙伴面板中进行；失败记录会展示授权检查和稍后处理。也可以在输入框输入“创建一个刷步任务”或“解释最近的失败记录”，查看操作预览和恢复提示。

点击悬浮盒仔后，从伙伴面板「帮我创建一个刷步任务」，体验同一面板内的 AI 解析状态、工作日刷步示例、缺少账号时的补问、字段来源、操作预览和创建结果；点击 AI 状态可查看发送范围并切换本地规则。也可以输入“创建一个刷步任务”，先查看低风险操作卡，再进入任务描述。最后验收普通新建刷步、编辑保存、未保存关闭确认、非法时间和模拟存储失败重试。AI 方案见 [对话式任务创建 AI 方案](../../docs/对话式任务创建AI方案.md)，全局能力规划见 [AI 软件管家总方案](../../docs/AI 软件管家总方案.md)。

