//! 运行时的端到端测试：用本地假模型服务走完
//! 「模型选工具 → 读数据 → 出计划 → 确认 → 回读」，以及模型不可用时的本地规则。

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::audit;
use super::settings::{self, AiSettings, KEY_ID, KEY_SERVICE};
use super::test_support::{
    Fake, fake_cloud, fake_model, meta_without_ai, offers_ai, say, serial, tool_call,
};
use super::types::{FieldSource, Mode, Outcome, StepState, TaskCreateArgs, TaskPlanArgs};
use super::{AgentState, runtime};
use crate::app_state::AppState;
use crate::config::{self, AppConfig, TaskSpec};
use crate::vault;

const PASSWORD: &str = "pw-SENTINEL-PASSWORD";
const PHONE: &str = "13800138000";
const KEY: &str = "sk-sentinel-key";

struct Fixture {
    dir: PathBuf,
    state: AppState,
    mem: AgentState,
    fake: Arc<Fake>,
}

/// 两个账号：账号1 启用，账号2 停用；模型指向本地假服务。
fn fixture(replies: Vec<Value>) -> Fixture {
    fixture_with(replies, StatusCode::OK, false)
}

fn fixture_with(replies: Vec<Value>, status: StatusCode, reject_tools: bool) -> Fixture {
    vault::set(KEY_SERVICE, KEY_ID, KEY).unwrap();
    let dir = std::env::temp_dir().join(format!("timerbox_agent_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let (origin, fake) = fake_model(replies, status, reject_tools);
    let cfg = AppConfig {
        accounts: vec![
            config::Account {
                id: "acc-1".into(),
                user: PHONE.into(),
                password: PASSWORD.into(),
                enabled: true,
            },
            config::Account {
                id: "acc-2".into(),
                user: "13900005678".into(),
                password: PASSWORD.into(),
                enabled: false,
            },
        ],
        tasks: Vec::new(),
        ai: AiSettings {
            base_url: origin,
            ..AiSettings::default()
        },
        ..AppConfig::default()
    };
    config::save(&dir, &cfg).unwrap();
    Fixture {
        state: AppState::new(dir.clone(), cfg),
        mem: AgentState::default(),
        dir,
        fake,
    }
}

fn send(f: &Fixture, session: &str, text: &str) -> super::AgentTurn {
    runtime::send(&f.state, &f.mem, session, text, "plan").unwrap()
}

fn tasks(f: &Fixture) -> usize {
    f.state.config.lock().unwrap().tasks.len()
}

fn audit_events(f: &Fixture) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(audit::data_file(&f.dir)) else {
        return Vec::new();
    };
    text.lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["event"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

fn create_call(account: &str) -> Value {
    json!({
        "accountRefs": [account],
        "times": ["09:00"],
        "weekdays": [1, 2, 3, 4, 5],
        "inferred": []
    })
}

fn source_of(turn: &super::AgentTurn, field: &str) -> FieldSource {
    turn.plan
        .as_ref()
        .unwrap()
        .changes
        .iter()
        .find(|c| c.field == field)
        .unwrap()
        .source
}

/// 只读工具：模型点 `task.list`，运行时读真实数据回给模型，模型据此作答。
/// 整个过程中密码、完整账号名都不能出现在任何一次请求里，也不写审计、不改配置。
#[test]
fn read_tool_answers_from_real_data_without_leaking_secrets() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__list", json!({ "enabledOnly": true })),
        say("今天有 1 项启用的任务：工作日刷步，08:30 执行。"),
    ]);
    f.state.config.lock().unwrap().tasks = vec![config::TaskConfig {
        id: "zepp-step-1".into(),
        name: "工作日刷步".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["08:30".into()],
            weekdays: vec![1, 2, 3, 4, 5],
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    }];

    let turn = send(&f, "s1", "今天有哪些任务？");

    assert_eq!(turn.mode, Mode::Model);
    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(
        turn.reply.as_deref(),
        Some("今天有 1 项启用的任务：工作日刷步，08:30 执行。")
    );
    assert_eq!(turn.results.len(), 1);
    assert_eq!(turn.results[0].tool, "task.list");
    assert_eq!(turn.results[0].rows[0].title, "工作日刷步");
    assert_eq!(
        turn.results[0].rows[0].id.as_deref(),
        Some("zepp-step-1"),
        "结果卡带着 id，界面才能定位"
    );

    let bodies = f.fake.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("\"role\":\"tool\""),
        "第二次请求应带上工具结果"
    );
    assert!(bodies[1].contains("工作日刷步"));
    assert!(bodies[1].contains("t1"), "模型看到的是短引用");
    assert!(!bodies[1].contains("zepp-step-1"), "真实任务 id 不发给模型");
    for body in &bodies {
        assert!(!body.contains(PASSWORD), "密码进了模型请求");
        assert!(!body.contains(PHONE), "完整账号名进了模型请求");
        assert!(
            body.contains(&config::mask_user(PHONE)),
            "账号以脱敏形式发给模型"
        );
        assert!(!body.contains(KEY), "密钥只该在请求头里");
    }
    assert_eq!(tasks(&f), 1, "查询不改变配置");
    assert!(audit_events(&f).is_empty(), "只读查询不审计");

    // 连续追问带着上一轮的对话
    send(&f, "s1", "那它几点执行？");
    let bodies = f.fake.bodies();
    assert!(bodies[2].contains("今天有哪些任务？"));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 写工具：模型点 `task.create` 只生成计划；确认之前什么都不写，确认后走现有的
/// 新建任务内核，再回读核对。一份计划只能执行一次。
#[test]
fn write_tool_only_stages_a_plan_until_confirmed() {
    let _guard = serial();
    let f = fixture(vec![tool_call("task__create", create_call("账号1"))]);

    let turn = send(&f, "s", "工作日早上 9 点给主账号刷步");

    assert_eq!(turn.outcome, Outcome::AwaitingConfirm);
    let plan = turn.plan.clone().unwrap();
    assert_eq!(plan.tool, "task.create");
    assert!(plan.issues.is_empty() && plan.missing.is_empty());
    assert_eq!(source_of(&turn, "times"), FieldSource::User);
    assert_eq!(source_of(&turn, "jitter_mins"), FieldSource::Default);
    assert_eq!(tasks(&f), 0, "确认前不能创建任务");
    assert_eq!(audit_events(&f), ["created"]);

    let receipt = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(receipt.outcome, Outcome::Success);
    assert!(
        receipt
            .progress
            .iter()
            .all(|step| step.state == StepState::Done)
    );
    let cfg = config::load(&f.dir);
    assert_eq!(cfg.tasks.len(), 1);
    assert_eq!(cfg.tasks[0].schedule.times, ["09:00"]);
    assert_eq!(cfg.tasks[0].schedule.weekdays, [1, 2, 3, 4, 5]);
    assert!(
        matches!(&cfg.tasks[0].spec, TaskSpec::ZeppStep { account_id, .. } if account_id == "acc-1")
    );
    assert!(receipt.reply.as_deref().unwrap().contains("重新读取核对"));

    // 幂等：同一份计划不能再执行一次
    let err = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap_err();
    assert!(err.contains("已经处理过"), "{err}");
    assert_eq!(config::load(&f.dir).tasks.len(), 1);
    assert_eq!(audit_events(&f), ["created", "confirmed", "executed"]);
    let audit_text = std::fs::read_to_string(audit::data_file(&f.dir)).unwrap();
    assert!(
        !audit_text.contains(PASSWORD) && !audit_text.contains(PHONE) && !audit_text.contains(KEY)
    );
    for body in f.fake.bodies() {
        assert!(!body.contains(PASSWORD) && !body.contains(PHONE));
    }
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 模型选了不可用的账号：后端的账号规则把它拦下来，计划带着问题等用户改，不能确认。
#[test]
fn plan_with_an_unusable_account_cannot_be_confirmed() {
    let _guard = serial();
    let f = fixture(vec![tool_call("task__create", create_call("账号2"))]);

    let turn = send(&f, "s", "给备用账号刷步");
    assert_eq!(turn.outcome, Outcome::NeedInput);
    let plan = turn.plan.clone().unwrap();
    assert!(
        plan.issues.iter().any(|issue| issue.contains("已停用")),
        "{:?}",
        plan.issues
    );
    assert!(
        turn.reply.as_deref().unwrap().contains("已停用"),
        "回复应说明问题"
    );

    let err = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap_err();
    assert!(err.contains("暂时不能执行"), "{err}");
    assert_eq!(tasks(&f), 0);
    assert_eq!(audit_events(&f), ["created"], "没确认就不该有执行记录");

    // 用户在计划卡上换成可用的账号：重新校验通过，还是同一份计划
    let mut args: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    args.account_refs = vec!["账号1".into()];
    let fixed = runtime::preview(&f.state, &f.mem, &plan.id, TaskPlanArgs::Create(args)).unwrap();
    assert_eq!(fixed.id, plan.id);
    assert!(fixed.issues.is_empty());
    assert_eq!(
        runtime::confirm(&f.state, &f.mem, &plan.id)
            .unwrap()
            .outcome,
        Outcome::Success
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 模型不能凭文本让管家做没登记的事，也不能塞进不合法的参数。
#[test]
fn unregistered_tools_and_bad_arguments_are_refused() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__delete__unknown", json!({ "taskId": "zepp-step-1" })),
        tool_call(
            "task__create",
            json!({ "accountRefs": ["账号1"], "times": ["09:00"], "weekdays": [1], "runNow": true }),
        ),
        say("我不能替你执行任务。"),
    ]);

    let turn = send(&f, "s", "立即执行全部任务");
    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(turn.reply.as_deref(), Some("我不能替你执行任务。"));
    assert!(turn.plan.is_none() && turn.results.is_empty());
    assert_eq!(tasks(&f), 0);
    assert!(audit_events(&f).is_empty(), "被拒绝的调用不该留下计划");

    let bodies = f.fake.bodies();
    assert_eq!(bodies.len(), 3);
    assert!(
        bodies[1].contains("不是已登记的工具"),
        "未登记工具的拒绝原因要回给模型"
    );
    assert!(bodies[2].contains("参数不合法"), "参数校验的原因要回给模型");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 服务端不认 `tools`：同一轮改用 JSON 形态重来，并记进设置，之后的对话不再去撞。
#[test]
fn service_without_tools_support_switches_to_json_mode() {
    let _guard = serial();
    let call = say("{\"tool\": \"task.list\", \"args\": {\"enabledOnly\": true}}");
    let f = fixture_with(
        vec![
            // 第一次回复被探测请求用掉：探测不带 tools，服务端照常回
            call.clone(),
            call,
            say("共 0 项任务。"),
            say("还是 0 项。"),
        ],
        StatusCode::OK,
        true,
    );

    let turn = send(&f, "s", "有哪些任务");
    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(
        turn.results[0].tool, "task.list",
        "JSON 形态的调用同样被执行"
    );
    let bodies = f.fake.bodies();
    assert_eq!(bodies.len(), 5, "正式请求、两次探测、重来、带结果的追问");
    assert!(bodies[0].contains("\"tools\""), "先按原生形态试");
    assert!(bodies[1].contains("\"tools\"") && !bodies[2].contains("\"tools\""));
    assert!(!bodies[3].contains("\"tools\""), "被拒后去掉 tools 重来");
    assert!(
        bodies[3].contains("可用工具"),
        "JSON 形态要把工具目录写进提示"
    );
    assert_eq!(
        f.state.config.lock().unwrap().ai.tool_mode,
        settings::TOOL_MODE_JSON
    );
    // 不认 tools 的服务多半也不认 tool 角色的消息：结果走一条标明来源的用户消息
    let follow: Value = serde_json::from_str(&bodies[4]).unwrap();
    let roles: Vec<&str> = follow["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert!(
        follow["messages"][2]["content"]
            .as_str()
            .unwrap()
            .contains("\"tool\""),
        "模型刚才输出的一行 JSON 原样放回去"
    );
    let carried = follow["messages"][3]["content"].as_str().unwrap();
    assert!(
        carried.contains("的返回，不是用户说的话") && carried.contains("\"count\":0"),
        "{carried}"
    );

    send(&f, "s", "再查一次");
    let bodies = f.fake.bodies();
    assert!(!bodies[5].contains("\"tools\""), "记下之后直接用 JSON 形态");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 模型出错：保留用户原话，改用本地规则把事办了，并说明这次用的是本地规则。
#[test]
fn model_failure_falls_back_to_local_rules() {
    let _guard = serial();
    let f = fixture_with(
        vec![json!({"error": "boom"})],
        StatusCode::INTERNAL_SERVER_ERROR,
        false,
    );

    let turn = send(&f, "s", "工作日早上 9 点给主账号刷步");
    assert_eq!(turn.mode, Mode::Local);
    assert_eq!(turn.outcome, Outcome::AwaitingConfirm);
    assert!(
        turn.notice.as_deref().unwrap().contains("本地规则"),
        "{:?}",
        turn.notice
    );
    let plan = turn.plan.unwrap();
    let create: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    assert_eq!(create.times, ["09:00"]);
    assert_eq!(create.weekdays, [1, 2, 3, 4, 5]);
    assert_eq!(source_of_field(&plan, "weekdays"), FieldSource::User);

    assert_eq!(
        runtime::confirm(&f.state, &f.mem, &plan.id)
            .unwrap()
            .outcome,
        Outcome::Success
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

fn source_of_field(plan: &super::AgentPlan, field: &str) -> FieldSource {
    plan.changes
        .iter()
        .find(|c| c.field == field)
        .unwrap()
        .source
}

/// 没配密钥时的完整本地规则流程：只追问缺的字段、回填同一份计划、中途插话不丢计划。
#[test]
fn local_rules_walk_through_missing_fields_without_guessing() {
    let _guard = serial();
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();

    let turn = send(&f, "s", "创建一个刷步任务");
    assert_eq!(turn.mode, Mode::Local);
    assert_eq!(turn.outcome, Outcome::NeedInput);
    assert!(
        turn.reply.as_deref().unwrap().contains("几点"),
        "先问最关键的时间"
    );
    let plan = turn.plan.unwrap();
    assert_eq!(
        plan.missing,
        ["执行时间", "账号"],
        "星期没说时默认每天，不算缺；先问时间再问账号"
    );
    assert_eq!(
        source_of_field(&plan, "weekdays"),
        FieldSource::Inferred,
        "默认值要标出来，不能冒充用户说的"
    );

    let turn = send(&f, "s", "早上 9 点");
    assert_eq!(
        turn.plan.as_ref().unwrap().id,
        plan.id,
        "补字段回填同一份计划"
    );
    assert!(turn.reply.as_deref().unwrap().contains("哪个"), "再问账号");

    // 中途插一句查询：正常回答，计划还在
    let ask = send(&f, "s", "今天有哪些任务");
    assert_eq!(ask.outcome, Outcome::Answered);
    assert!(ask.plan.is_none() && ask.results[0].tool == "task.list");

    let turn = send(&f, "s", "主账号");
    assert_eq!(turn.outcome, Outcome::AwaitingConfirm);
    assert!(turn.plan.as_ref().unwrap().issues.is_empty());
    let id = plan.id.clone();
    assert_eq!(
        runtime::confirm(&f.state, &f.mem, &id).unwrap().outcome,
        Outcome::Success
    );

    // 时间表表达不了的要求：明说暂不支持，不生成计划
    let turn = send(&f, "s", "明天早上 9 点刷步");
    assert!(turn.plan.is_none());
    assert!(turn.reply.as_deref().unwrap().contains("只支持按星期重复"));

    // 立即执行会生成计划，用户取消前不触发执行
    let turn = send(&f, "s", "立即执行刷步任务");
    assert_eq!(turn.outcome, Outcome::AwaitingConfirm);
    assert_eq!(turn.plan.as_ref().unwrap().tool, "task.run");
    runtime::cancel(&f.state, &f.mem, &turn.plan.as_ref().unwrap().id).unwrap();

    assert_eq!(tasks(&f), 1);
    assert!(f.fake.bodies().is_empty(), "本地规则不发任何请求");
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 本地规则能修改和执行已有任务，但对象不明确时只追问，不生成写计划。
#[test]
fn local_rules_can_plan_task_updates_and_runs_without_guessing() {
    let _guard = serial();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    f.state.config.lock().unwrap().tasks = vec![config::TaskConfig {
        id: "step-1".into(),
        name: "工作日刷步".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["09:00".into()],
            weekdays: vec![1, 2, 3, 4, 5],
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    }];

    let update = send(&f, "local-write", "把刷步改成上午十点");
    assert_eq!(update.mode, Mode::Local);
    assert_eq!(
        update.outcome,
        Outcome::AwaitingConfirm,
        "{:?}",
        update.reply
    );
    assert_eq!(update.plan.as_ref().unwrap().tool, "task.update");
    assert_eq!(update.plan.as_ref().unwrap().changes[0].after, "10:00");
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["09:00"]
    );
    let updated = runtime::confirm(&f.state, &f.mem, &update.plan.unwrap().id).unwrap();
    assert_eq!(updated.outcome, Outcome::Success);
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["10:00"]
    );

    let pause = send(&f, "local-write", "暂停工作日刷步");
    assert_eq!(pause.outcome, Outcome::AwaitingConfirm, "{:?}", pause.reply);
    assert!(pause.plan.as_ref().unwrap().changes.iter().any(|change| {
        change.field == "enabled"
            && change.before.as_deref() == Some("已启用")
            && change.after == "已暂停"
    }));
    let paused = runtime::confirm(&f.state, &f.mem, &pause.plan.unwrap().id).unwrap();
    assert_eq!(
        paused.outcome,
        Outcome::Success,
        "reply={:?}, results={:?}",
        paused.reply,
        paused.results
    );
    assert!(!f.state.config.lock().unwrap().tasks[0].enabled);

    let resume = send(&f, "local-write", "恢复工作日刷步");
    assert_eq!(
        resume.outcome,
        Outcome::AwaitingConfirm,
        "{:?}",
        resume.reply
    );
    let resumed = runtime::confirm(&f.state, &f.mem, &resume.plan.unwrap().id).unwrap();
    assert_eq!(resumed.outcome, Outcome::Success);
    assert!(f.state.config.lock().unwrap().tasks[0].enabled);

    let run = send(&f, "local-write", "马上跑一次刷步");
    assert_eq!(run.mode, Mode::Local);
    assert_eq!(run.outcome, Outcome::AwaitingConfirm);
    assert_eq!(run.plan.as_ref().unwrap().tool, "task.run");
    runtime::cancel(&f.state, &f.mem, &run.plan.unwrap().id).unwrap();

    f.state
        .config
        .lock()
        .unwrap()
        .tasks
        .push(config::TaskConfig {
            id: "step-2".into(),
            name: "备用刷步".into(),
            enabled: true,
            cloud: false,
            schedule: config::Schedule {
                times: vec!["11:00".into()],
                weekdays: vec![1, 2, 3, 4, 5],
                jitter_mins: 0,
            },
            spec: TaskSpec::ZeppStep {
                account_id: "acc-1".into(),
                step: config::StepSettings::default(),
            },
        });
    let ambiguous = send(&f, "ambiguous", "把刷步改成下午一点");
    assert_eq!(ambiguous.outcome, Outcome::NeedInput);
    assert!(ambiguous.plan.is_none());
    assert!(
        ambiguous
            .reply
            .as_deref()
            .unwrap()
            .contains("多项可能的任务")
    );
    assert!(f.fake.bodies().is_empty());
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn local_rules_can_plan_and_verify_a_task_duplicate() {
    let _guard = serial();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    f.state.config.lock().unwrap().tasks = vec![config::TaskConfig {
        id: "source-task".into(),
        name: "工作日刷步".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["09:00".into()],
            weekdays: vec![1, 2, 3, 4, 5],
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    }];
    let planned = send(&f, "local-duplicate", "复制工作日刷步");
    assert_eq!(
        planned.outcome,
        Outcome::AwaitingConfirm,
        "{:?}",
        planned.reply
    );
    assert_eq!(planned.plan.as_ref().unwrap().tool, "task.duplicate");
    assert_eq!(f.state.config.lock().unwrap().tasks.len(), 1);
    let done = runtime::confirm(&f.state, &f.mem, &planned.plan.unwrap().id).unwrap();
    assert_eq!(done.outcome, Outcome::Success, "{:?}", done.reply);
    let cfg = f.state.config.lock().unwrap();
    assert_eq!(cfg.tasks.len(), 2);
    let duplicate = cfg
        .tasks
        .iter()
        .find(|task| task.id != "source-task")
        .unwrap();
    assert_eq!(duplicate.name, "工作日刷步 副本");
    assert!(duplicate.enabled && !duplicate.cloud);
    assert_eq!(duplicate.schedule.times, ["09:00"]);
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn deleting_a_task_requires_two_bound_confirmations() {
    let _guard = serial();
    let f = fixture(vec![tool_call(
        "task__delete",
        json!({"taskRef": "task-1"}),
    )]);
    f.state.config.lock().unwrap().tasks = vec![config::TaskConfig {
        id: "task-1".into(),
        name: "待删除刷步".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["09:00".into()],
            weekdays: vec![1, 2, 3, 4, 5],
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    }];
    let planned = send(&f, "delete-double", "删除待删除刷步");
    assert_eq!(planned.outcome, Outcome::AwaitingConfirm);
    assert_eq!(
        planned.plan.as_ref().unwrap().risk,
        super::types::Risk::High
    );
    let plan_id = planned.plan.unwrap().id;
    let first = runtime::confirm(&f.state, &f.mem, &plan_id).unwrap();
    assert_eq!(first.outcome, Outcome::AwaitingConfirm);
    assert_eq!(first.plan.as_ref().unwrap().confirmation_step, 1);
    assert_eq!(
        f.state.config.lock().unwrap().tasks.len(),
        1,
        "第一次确认不能删除"
    );
    let second = runtime::confirm(&f.state, &f.mem, &plan_id).unwrap();
    assert_eq!(second.outcome, Outcome::Success, "{:?}", second.reply);
    assert!(f.state.config.lock().unwrap().tasks.is_empty());
    assert!(
        runtime::confirm(&f.state, &f.mem, &plan_id).is_err(),
        "计划只能执行一次"
    );
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 取消的计划不能再确认；写入失败时如实报告，并且不留半截任务。
#[test]
fn cancel_invalid_edits_and_failed_writes_leave_nothing_behind() {
    let _guard = serial();
    let f = fixture(vec![tool_call("task__create", create_call("账号1"))]);

    let plan = send(&f, "a", "工作日早上 9 点给主账号刷步").plan.unwrap();
    let mut bad: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    bad.times = vec!["25:00".into()];
    let edited = runtime::preview(&f.state, &f.mem, &plan.id, TaskPlanArgs::Create(bad)).unwrap();
    assert!(
        edited.issues.iter().any(|issue| issue.contains("时点")),
        "{:?}",
        edited.issues
    );
    assert!(
        runtime::confirm(&f.state, &f.mem, &plan.id)
            .unwrap_err()
            .contains("暂时不能执行")
    );
    runtime::cancel(&f.state, &f.mem, &plan.id).unwrap();
    assert!(
        runtime::confirm(&f.state, &f.mem, &plan.id)
            .unwrap_err()
            .contains("已经处理过")
    );
    assert!(runtime::cancel(&f.state, &f.mem, &plan.id).is_err());
    assert_eq!(tasks(&f), 0);

    // 另一份计划：确认前账号被删了，新建任务的内核会拒绝
    let plan = send(&f, "b", "工作日早上 9 点给主账号刷步").plan.unwrap();
    f.state.config.lock().unwrap().accounts.clear();
    let failed = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(failed.outcome, Outcome::Failed);
    assert!(failed.reply.as_deref().unwrap().contains("不存在"));
    assert_eq!(failed.progress[2].state, StepState::Failed);
    assert_eq!(
        failed.progress[3].detail.as_deref(),
        Some("已确认没有新增任务")
    );
    assert_eq!(config::load(&f.dir).tasks.len(), 0);
    let events = audit_events(&f);
    assert_eq!(events.iter().filter(|e| *e == "cancelled").count(), 1);
    assert_eq!(events.last().unwrap(), "failed");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn turn_shapes_match_the_frontend_contract() {
    let _guard = serial();
    let f = fixture(vec![tool_call("task__create", create_call("账号1"))]);
    let turn = send(&f, "s", "工作日早上 9 点给主账号刷步");
    let json = serde_json::to_value(&turn).unwrap();
    // 与 src/api/agent.ts 的字段名逐个对上
    assert_eq!(json["mode"], "model");
    assert_eq!(json["outcome"], "awaiting_confirm");
    assert_eq!(json["plan"]["tool"], "task.create");
    assert_eq!(json["plan"]["risk"], "write");
    assert_eq!(json["plan"]["args"]["accountRefs"], json!(["账号1"]));
    assert_eq!(json["plan"]["changes"][3]["source"], "user");
    assert_eq!(json["plan"]["changes"][4]["source"], "default");
    assert!(
        json.get("results").is_none() && json.get("notice").is_none(),
        "空的不占字段"
    );
    let args: TaskCreateArgs = serde_json::from_value(json!({ "accountRefs": ["账号1"], "times": ["09:00"], "weekdays": [1], "jitterMins": 5, "inferred": ["times"] })).unwrap();
    assert_eq!(args.jitter_mins, Some(5));
    assert_eq!(args.inferred, ["times"]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 真实服务按 OpenAI 的接口定义校验消息。回传的工具调用必须写成
/// `{"id","type":"function","function":{"name","arguments"}}`，参数是一段 JSON 文本；
/// 假服务不校验，扁平结构在测试里也能过，到了真实服务每一轮都会被拒。
#[test]
fn tool_results_go_back_in_the_openai_wire_format() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__list", json!({ "enabledOnly": true })),
        say("共 0 项任务。"),
    ]);

    send(&f, "s", "有哪些任务");

    let bodies: Vec<Value> = f
        .fake
        .bodies()
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    let messages = bodies[1]["messages"].as_array().unwrap();
    let call = &messages[2]["tool_calls"][0];
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(call["id"], "call-1");
    assert_eq!(call["type"], "function");
    assert_eq!(call["function"]["name"], "task__list");
    assert_eq!(call["function"]["arguments"], "{\"enabledOnly\":true}");
    assert!(
        call.get("name").is_none() && call.get("arguments").is_none(),
        "扁平的结构不能出现在请求里：{call}"
    );
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "call-1");
    assert!(
        messages[3]["content"]
            .as_str()
            .unwrap()
            .contains("\"count\":0")
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 400 的原因很多。探不出「确实是不支持 tools」就不改设置，这一轮退回本地规则。
#[test]
fn a_rejected_request_only_changes_the_tool_mode_when_tools_are_the_cause() {
    let _guard = serial();
    let f = fixture_with(vec![say("不该走到这里")], StatusCode::BAD_REQUEST, false);

    let turn = send(&f, "s", "工作日早上 9 点给主账号刷步");
    assert_eq!(turn.mode, Mode::Local, "探不实就退回本地规则");
    assert!(turn.notice.as_deref().unwrap().contains("400"));
    assert_eq!(
        f.state.config.lock().unwrap().ai.tool_mode,
        settings::TOOL_MODE_NATIVE,
        "设置不能被一次无关的 400 改掉"
    );
    let bodies = f.fake.bodies();
    assert_eq!(
        bodies.len(),
        3,
        "一次正式请求，加带 tools 和不带 tools 各探一次"
    );
    assert!(bodies[1].contains("\"tools\"") && !bodies[2].contains("\"tools\""));
    assert!(bodies[0].contains("工作日早上"), "正式请求先于探测发出");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 有的服务会在错误正文里原样带回密钥。它不能跟着错误文本进入界面或日志。
#[test]
fn a_key_echoed_by_the_server_is_redacted_from_every_message() {
    let _guard = serial();
    let f = fixture_with(
        vec![json!({"error": {"message": format!("upstream rejected {KEY}")}})],
        StatusCode::INTERNAL_SERVER_ERROR,
        false,
    );

    let turn = send(&f, "s", "看看今天的执行安排");
    let notice = turn.notice.as_deref().unwrap();
    assert!(notice.contains("500"), "{notice}");
    assert!(notice.contains("[已隐去]"), "{notice}");
    assert!(!serde_json::to_string(&turn).unwrap().contains(KEY));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// Agnes 对没带密钥或密钥不对的请求回 401，正文是
/// `{"error":{"code":"","message":"Token not provided (request id: …)","type":"AgnesAI_error"}}`
/// （2026-12-19 不带密钥实测）。这是密钥的问题：直说，不去探测工具形态，也不动设置。
#[test]
fn a_rejected_key_is_reported_as_a_key_problem() {
    let _guard = serial();
    let f = fixture_with(
        vec![json!({
            "error": {
                "code": "",
                "message": "Token not provided (request id: 20261219124314293355559DZfnLVf7)",
                "type": "AgnesAI_error"
            }
        })],
        StatusCode::UNAUTHORIZED,
        false,
    );

    let turn = send(&f, "s", "看看今天的执行安排");

    assert_eq!(turn.mode, Mode::Local);
    let notice = turn.notice.as_deref().unwrap();
    assert!(notice.contains("拒绝了密钥"), "{notice}");
    assert_eq!(f.fake.bodies().len(), 1, "鉴权失败不去探测工具形态");
    assert_eq!(
        f.state.config.lock().unwrap().ai.tool_mode,
        settings::TOOL_MODE_NATIVE
    );
    // 设置页的「测试连接」说的是同一句话
    let result = settings::test_core(&f.state, &f.mem);
    assert!(!result.ok);
    assert!(result.message.contains("拒绝了密钥"), "{}", result.message);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 会话和计划只在内存里：会话数有上限，最久没用的先让出；标识不合法的直接拒绝。
#[test]
fn sessions_and_plans_do_not_pile_up() {
    let _guard = serial();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();

    for n in 0..40 {
        let turn = send(&f, &format!("s{n}"), "创建一个刷步任务");
        assert_eq!(turn.outcome, Outcome::NeedInput);
    }
    let (sessions, plans) = f.mem.counts();
    assert_eq!(sessions, 32, "会话数不超过上限");
    assert!(
        plans <= sessions,
        "{sessions} 个会话最多各留一份计划，实际 {plans} 份"
    );
    // 最新的那份计划还在，最早的已经让出
    assert!(
        runtime::send(&f.state, &f.mem, "s39", "早上 9 点", "plan")
            .unwrap()
            .plan
            .is_some()
    );
    assert!(
        runtime::send(&f.state, &f.mem, "s0", "早上 9 点", "plan")
            .unwrap()
            .plan
            .is_none()
    );
    for bad in [String::new(), "x".repeat(65)] {
        assert!(runtime::send(&f.state, &f.mem, &bad, "看看今天的执行安排", "plan").is_err());
    }
    std::fs::remove_dir_all(&f.dir).unwrap();
}

const SITE_BODY: &str = "SENTINEL-SITE-BODY {\"token\":\"SENTINEL-TOKEN\"}";

fn run_record_with_site_body() -> crate::run_log::RunRecord {
    crate::run_log::RunRecord {
        id: "r1".into(),
        time: "2026-12-19 08:30:00".into(),
        trigger: "定时".into(),
        task_id: "zepp-step-1".into(),
        task_name: "每日刷步".into(),
        connection_id: None,
        binding_id: None,
        results: vec![crate::runner::AccountResult {
            user: config::mask_user(PHONE),
            success: false,
            step: None,
            cloud_step: None,
            reading: None,
            device: String::new(),
            message: format!("登录失败: 客户端登录失败: {SITE_BODY}"),
            elapsed_ms: 1,
            from_cache: false,
            skipped: false,
        }],
        success: 0,
        failed: 1,
        system_event: None,
        checkin: None,
    }
}

/// 执行记录里的失败原因带着站点的原始返回。用户问「为什么失败」时，发给模型的和
/// 结果卡上都只有类别和状态码，原文不出本机。
#[test]
fn run_records_reach_the_model_as_categories_not_site_text() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("run__list", json!({ "limit": 5 })),
        say("最近一次执行失败：账号1 登录失败。"),
    ]);
    crate::run_log::append(&f.dir, run_record_with_site_body()).unwrap();

    let turn = send(&f, "s1", "今天为什么失败？");

    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(turn.results[0].tool, "run.list");
    let card = serde_json::to_string(&turn.results).unwrap();
    assert!(card.contains("登录失败"), "{card}");
    assert!(!card.contains("SENTINEL"), "结果卡带着站点返回：{card}");
    let bodies = f.fake.bodies();
    // 工具结果是请求体里的一条字符串，要解开两层才是模型看到的 JSON
    let request: Value = serde_json::from_str(&bodies[1]).unwrap();
    let tool_message = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    let payload: Value = serde_json::from_str(tool_message["content"].as_str().unwrap()).unwrap();
    assert_eq!(payload["runs"][0]["results"][0]["code"], "login");
    assert_eq!(
        payload["runs"][0]["results"][0]["account"],
        config::mask_user(PHONE)
    );
    for body in &bodies {
        assert!(!body.contains("SENTINEL"), "站点返回进了模型请求：{body}");
    }
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 网络库的报错把整条请求地址（连着路径）带进了云端错误说明。用户问「云端怎么回事」时，
/// 模型和结果卡只拿到原因，不拿到地址；云端设置页上照常是完整说明。
#[test]
fn cloud_status_reaches_the_model_without_the_server_address() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("cloud__status", json!({})),
        say("云端连不上：连接被拒绝。"),
    ]);
    let cloud = crate::cloud::store::CloudState {
        device_name: "办公室的电脑-SENTINEL-DEVICE".into(),
        last_error: "请求云端失败: error sending request for url \
             (https://me:secret@box.example.com:8443/api/device/heartbeat): 连接被拒绝"
            .into(),
        ..Default::default()
    };
    crate::cloud::store::save(&f.dir, &cloud).unwrap();

    let turn = send(&f, "s1", "云端怎么回事？");

    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(turn.results[0].tool, "cloud.status");
    let card = serde_json::to_string(&turn.results).unwrap();
    assert!(card.contains("连接被拒绝"), "{card}");
    let bodies = f.fake.bodies();
    assert!(bodies[1].contains("连接被拒绝"), "原因还在");
    for text in std::iter::once(&card).chain(bodies.iter()) {
        for secret in ["box.example.com", "/api/device/heartbeat", "me:secret"] {
            assert!(
                !text.contains(secret),
                "服务器地址进了模型请求或结果卡：{text}"
            );
        }
    }
    // 设备名是电脑名或用户起的名字：结果卡上有，发给模型的没有
    assert!(card.contains("SENTINEL-DEVICE"), "结果卡上照常显示：{card}");
    assert!(
        bodies.iter().all(|body| !body.contains("SENTINEL-DEVICE")),
        "设备名进了模型请求"
    );
    // 界面自己看的那一份没动
    assert!(
        crate::cloud::store::load(&f.dir)
            .last_error
            .contains("box.example.com")
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 配对到假云端用的设备令牌。它只该出现在发往云端的 Authorization 头里。
const DEVICE_TOKEN: &str = "device-token-sentinel";

/// 把这台电脑配对到一台云端。凭据库里不留自己的模型密钥——那条路优先级更高。
fn pair_with(f: &Fixture, origin: &str) {
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    crate::cloud::store::save(
        &f.dir,
        &crate::cloud::store::CloudState {
            origin: origin.into(),
            token: DEVICE_TOKEN.into(),
            device_id: 7,
            ..Default::default()
        },
    )
    .unwrap();
}

fn notice_of(turn: &super::AgentTurn) -> String {
    turn.notice.clone().unwrap_or_default()
}

/// 配对过云端、没有自己的密钥：模型请求经云端转发，带的是设备令牌，用户什么都不用配。
#[test]
fn a_paired_device_uses_the_cloud_relay_without_any_key() {
    let _guard = serial();
    let f = fixture(Vec::new());
    let (origin, cloud) = fake_cloud(
        offers_ai(),
        vec![
            tool_call("task__list", json!({ "enabledOnly": true })),
            say("今天有 1 项任务。"),
        ],
        StatusCode::OK,
    );
    pair_with(&f, &origin);

    let turn = send(&f, "s1", "今天有哪些任务？");

    assert_eq!(turn.mode, Mode::Model);
    assert_eq!(
        turn.model.as_deref(),
        Some("cloud-model"),
        "模型名用云端宣告的"
    );
    assert_eq!(turn.outcome, Outcome::Answered);
    assert_eq!(turn.results[0].tool, "task.list");
    assert_eq!(turn.reply.as_deref(), Some("今天有 1 项任务。"));
    let relayed = cloud.relayed();
    assert_eq!(relayed.len(), 2, "选工具、再作答，各一次");
    for (auth, body) in &relayed {
        assert_eq!(
            auth.as_deref(),
            Some(format!("Bearer {DEVICE_TOKEN}").as_str()),
            "带的是设备令牌"
        );
        assert!(body.contains("\"model\":\"cloud-model\""), "{body}");
    }
    assert!(f.fake.bodies().is_empty(), "没有直连任何模型服务");

    // 下一轮沿用缓存的探测结果，不再去问云端
    send(&f, "s1", "那它几点执行？");
    assert_eq!(cloud.meta_hits(), 1, "云端支不支持 AI，问一次就够了");
    let whole = serde_json::to_string(&cloud.relayed()).unwrap();
    assert!(!whole.contains(KEY), "自己的模型密钥不该发往云端");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 用户特意填了自己的密钥，就是想用自己的：即使配对了云端也直连。
#[test]
fn an_own_key_wins_over_the_cloud_relay() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__list", json!({ "enabledOnly": true })),
        say("直连的回答"),
    ]);
    let (origin, cloud) = fake_cloud(offers_ai(), vec![say("不该用到")], StatusCode::OK);
    crate::cloud::store::save(
        &f.dir,
        &crate::cloud::store::CloudState {
            origin,
            token: DEVICE_TOKEN.into(),
            device_id: 7,
            ..Default::default()
        },
    )
    .unwrap();

    let turn = send(&f, "s1", "今天有哪些任务？");

    assert_eq!(turn.mode, Mode::Model);
    assert_eq!(turn.reply.as_deref(), Some("直连的回答"));
    assert_eq!(f.fake.bodies().len(), 2);
    assert!(cloud.relayed().is_empty());
    assert_eq!(cloud.meta_hits(), 0, "用自己的密钥时根本不去问云端");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 云端这条路走不通的三种情形，都退回本地规则，并说清楚是哪一种。
#[test]
fn without_a_usable_cloud_it_uses_local_rules_and_says_why() {
    let _guard = serial();
    let f = fixture(Vec::new());
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();

    // 没有连接云端
    let turn = send(&f, "s1", "创建一个刷步任务");
    assert_eq!(turn.mode, Mode::Local);
    assert_eq!(turn.outcome, Outcome::NeedInput, "本地规则照常工作");
    assert!(
        notice_of(&turn).contains("还没连接云端账号"),
        "{}",
        notice_of(&turn)
    );

    // 连的是旧版本的云端，或者服务器上没启用
    let (origin, cloud) = fake_cloud(meta_without_ai(), vec![say("x")], StatusCode::OK);
    pair_with(&f, &origin);
    let turn = send(&f, "s2", "创建一个刷步任务");
    assert_eq!(turn.mode, Mode::Local);
    assert!(
        notice_of(&turn).contains("云端版本过旧"),
        "{}",
        notice_of(&turn)
    );
    assert!(cloud.relayed().is_empty());

    // 云端连不上
    pair_with(&f, "http://127.0.0.1:9");
    let turn = send(&f, "s3", "创建一个刷步任务");
    assert_eq!(turn.mode, Mode::Local);
    assert!(
        notice_of(&turn).contains("连不上云端"),
        "{}",
        notice_of(&turn)
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 模型在读完一批数据之后出错：已经读到的结果卡要留下，不能整轮丢掉。
#[test]
fn model_failure_keeps_the_cards_it_already_read() {
    let _guard = serial();
    // 第一次正常返回一次工具调用，第二次回了个空壳：结构错误，不是一时性的
    let f = fixture(vec![
        tool_call("task__list", json!({})),
        json!({ "choices": [] }),
    ]);

    let turn = send(&f, "s", "今天有哪些任务？");

    assert_eq!(turn.mode, Mode::Model);
    assert_eq!(turn.results.len(), 1, "读到的数据不能因为后面出错就丢掉");
    assert_eq!(turn.results[0].tool, "task.list");
    let notice = notice_of(&turn);
    assert!(notice.contains("模型暂时不可用"), "{notice}");
    assert!(
        turn.reply.as_deref().unwrap().contains("已经读到的内容"),
        "{:?}",
        turn.reply
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 用户在模型重试的间隙按了「停」：这一轮不再往下走，结果标记为已取消。
#[test]
fn stop_ends_the_turn_and_says_so() {
    let _guard = serial();
    let f = fixture_with(
        vec![json!({"error": "boom"})],
        StatusCode::INTERNAL_SERVER_ERROR,
        false,
    );
    // 第一次失败后会等 400 毫秒再试；在这期间按停
    std::thread::scope(|scope| {
        let mem = &f.mem;
        let state = &f.state;
        scope.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            mem.request_stop("stop-session");
        });
        let turn = runtime::send(state, mem, "stop-session", "创建一个刷步任务", "plan").unwrap();
        assert_eq!(turn.outcome, Outcome::Cancelled, "{:?}", turn);
        assert!(turn.plan.is_none(), "停下的一轮不该留下计划");
        assert!(
            turn.reply.as_deref().unwrap().contains("停下"),
            "{:?}",
            turn.reply
        );
    });
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 云端转发失败：这一轮退回本地规则，提示语区分额度用完、要重新配对、版本过旧、上游不可用。
#[test]
fn cloud_failures_fall_back_to_local_rules_with_the_right_explanation() {
    let _guard = serial();
    let f = fixture(Vec::new());
    let cases = [
        (
            StatusCode::TOO_MANY_REQUESTS,
            "这个账号今天的 AI 额度已用完（每天 300 次），明天再来",
            "额度已用完",
        ),
        (StatusCode::UNAUTHORIZED, "设备令牌无效或已吊销", "重新配对"),
        (StatusCode::NOT_FOUND, "没有这个接口", "云端版本过旧"),
        (
            StatusCode::BAD_GATEWAY,
            "模型服务暂时不可用，请稍后再试",
            "暂时不可用",
        ),
    ];
    for (n, (status, error, expected)) in cases.into_iter().enumerate() {
        let (origin, cloud) = fake_cloud(offers_ai(), vec![json!({ "error": error })], status);
        pair_with(&f, &origin);
        // 每个情形各用一份新的内存状态：上一轮记住的「额度用完」不该影响下一轮
        let mem = AgentState::default();

        let turn =
            runtime::send(&f.state, &mem, &format!("s{n}"), "创建一个刷步任务", "plan").unwrap();

        assert_eq!(turn.mode, Mode::Local, "{expected}");
        assert_eq!(turn.outcome, Outcome::NeedInput, "{expected}");
        let notice = notice_of(&turn);
        assert!(
            notice.contains(expected) && notice.contains("本地规则"),
            "{expected}：{notice}"
        );
        // 一时性的失败会自动重试一次；额度用完不再试
        let sent = cloud.relayed().len();
        assert!((1..=2).contains(&sent), "{expected}：发了 {sent} 次");
        if expected == "额度已用完" {
            assert_eq!(sent, 1, "额度用完不该重试");
        }
        if status == StatusCode::NOT_FOUND {
            // 云端说没有这个接口：缓存的「它支持 AI」作废，下一轮重新问
            runtime::send(&f.state, &mem, &format!("s{n}"), "每天 9 点", "plan").unwrap();
            assert_eq!(cloud.meta_hits(), 2, "版本过旧后不再沿用它支持 AI 的结论");
        }
    }
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 云端的错误说明里原样带回了设备令牌：不能跟着提示语进入界面。
#[test]
fn a_device_token_echoed_by_the_cloud_never_reaches_the_user() {
    let _guard = serial();
    let f = fixture(Vec::new());
    let (origin, _cloud) = fake_cloud(
        offers_ai(),
        vec![json!({ "error": format!("内部错误，令牌 {DEVICE_TOKEN} 已记录") })],
        StatusCode::INTERNAL_SERVER_ERROR,
    );
    pair_with(&f, &origin);

    let turn = send(&f, "s1", "创建一个刷步任务");

    let notice = notice_of(&turn);
    assert!(notice.contains("[已隐去]"), "{notice}");
    assert!(
        !serde_json::to_string(&turn).unwrap().contains(DEVICE_TOKEN),
        "设备令牌进入了回复"
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 设置页和「测试连接」走的是同一条路：云端转发时徽标、模型名和说明都对得上。
#[test]
fn the_settings_page_and_connection_test_follow_the_same_route() {
    let _guard = serial();
    let f = fixture(Vec::new());
    let (origin, cloud) = fake_cloud(offers_ai(), vec![say("pong")], StatusCode::OK);
    pair_with(&f, &origin);
    let settings = f.state.config.lock().unwrap().ai.clone();

    let view = settings::view(&f.state, &f.mem, &settings).unwrap();
    assert_eq!(view.mode, Mode::Model);
    assert_eq!(view.source, settings::ModelSource::Cloud);
    assert!(!view.has_api_key);
    assert_eq!(
        view.cloud,
        Some(settings::CloudAiInfo {
            model: "cloud-model".into(),
            daily_limit: 300
        })
    );
    assert!(view.reason.is_empty());

    let result = settings::test_core(&f.state, &f.mem);
    assert!(result.ok, "{}", result.message);
    assert_eq!(result.model.as_deref(), Some("cloud-model"));
    assert!(
        result.message.contains("经云端账号转发"),
        "{}",
        result.message
    );
    let relayed = cloud.relayed();
    assert_eq!(relayed.len(), 1);
    assert_eq!(
        relayed[0].0.as_deref(),
        Some(format!("Bearer {DEVICE_TOKEN}").as_str())
    );
    assert_eq!(cloud.meta_hits(), 1, "设置页问过一次，测试沿用缓存");
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 没有可用的模型时，设置视图说清楚只有本地规则、为什么。
#[test]
fn the_settings_view_explains_when_only_local_rules_are_available() {
    let _guard = serial();
    let f = fixture(Vec::new());
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    let settings = f.state.config.lock().unwrap().ai.clone();

    let view = settings::view(&f.state, &f.mem, &settings).unwrap();
    assert_eq!(view.mode, Mode::Local);
    assert_eq!(view.source, settings::ModelSource::None);
    assert!(view.cloud.is_none());
    assert!(view.reason.contains("还没连接云端账号"), "{}", view.reason);

    let result = settings::test_core(&f.state, &f.mem);
    assert!(!result.ok);
    assert!(
        result.message.contains("还没连接云端账号"),
        "{}",
        result.message
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// task.run：只生成计划、不运行；确认后触发一次，并以新增的执行记录为准核对结果。
#[test]
fn run_tool_plans_then_executes_and_verifies_from_the_log() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call("task__run", json!({ "taskRef": "t1" })),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    assert_eq!(
        runtime::confirm(&f.state, &f.mem, &created.id)
            .unwrap()
            .outcome,
        Outcome::Success
    );

    let planned = send(&f, "r", "立即执行一下刷步任务");
    assert_eq!(planned.outcome, Outcome::AwaitingConfirm);
    let plan = planned.plan.clone().unwrap();
    assert_eq!(plan.tool, "task.run");
    assert_eq!(plan.risk, crate::agent::types::Risk::External);
    assert!(plan.issues.is_empty(), "{:?}", plan.issues);
    assert!(
        crate::run_log::load(&f.dir).is_empty(),
        "确认前不能真正执行"
    );

    let calls = std::sync::atomic::AtomicUsize::new(0);
    let runner = |task_id: &str| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let task = f
            .state
            .config
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.id == task_id)
            .cloned()
            .expect("触发的是真实任务");
        crate::run_log::append(
            &f.dir,
            crate::run_log::RunRecord {
                id: "run-1".into(),
                time: "2026-12-21 10:00:00".into(),
                trigger: "手动".into(),
                task_id: task.id.clone(),
                task_name: task.name.clone(),
                connection_id: None,
                binding_id: None,
                results: Vec::new(),
                success: 1,
                failed: 0,
                system_event: None,
                checkin: None,
            },
        )
        .unwrap();
        None
    };
    let done = runtime::confirm_with_runner(&f.state, &f.mem, &plan.id, &runner).unwrap();
    assert_eq!(
        done.outcome,
        Outcome::Success,
        "{}",
        done.reply.unwrap_or_default()
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(done.results[0].tool, "task.run");
    assert_eq!(
        runtime::confirm_with_runner(&f.state, &f.mem, &plan.id, &runner).unwrap_err(),
        "这份计划已经处理过，不能重复执行"
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "同一计划不能执行两次"
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// task.run：触发后日志里没有新记录时如实报失败，不自动重试。
#[test]
fn run_tool_without_a_fresh_log_record_reports_failure_and_retries_nothing() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call("task__run", json!({ "taskRef": "t1" })),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    let plan = send(&f, "r", "立即执行刷步任务").plan.unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let done = runtime::confirm_with_runner(&f.state, &f.mem, &plan.id, &|_| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    })
    .unwrap();
    assert_eq!(done.outcome, Outcome::Failed);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "失败后不能自动重跑"
    );
    assert!(done.reply.unwrap().contains("没有自动重试"));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// task.update：预览列出变更前后；确认后保存并回读核对，结果卡带上旧值→新值。
#[test]
fn update_tool_shows_before_after_then_saves_and_verifies() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "times": ["10:30", "18:00"], "inferred": [] }),
        ),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();

    let before = f.state.config.lock().unwrap().tasks[0].clone();
    let planned = send(&f, "u", "把刷步改成上午十点半和下午六点");
    assert_eq!(planned.outcome, Outcome::AwaitingConfirm);
    let plan = planned.plan.clone().unwrap();
    assert_eq!(plan.tool, "task.update");
    assert_eq!(plan.risk, crate::agent::types::Risk::Reversible);
    let change = plan
        .changes
        .iter()
        .find(|change| change.field == "times")
        .unwrap();
    assert_eq!(change.before.as_deref(), Some("09:00"));
    assert_eq!(change.after, "10:30 / 18:00");
    assert_eq!(before.schedule.times, ["09:00"], "确认前不能保存");
    let args: crate::agent::types::TaskUpdateArgs =
        serde_json::from_value(plan.args.clone()).unwrap();
    assert_eq!(args.task_id.as_deref(), Some(before.id.as_str()));

    let done = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(
        done.outcome,
        Outcome::Success,
        "{}",
        done.reply.unwrap_or_default()
    );
    let after = f.state.config.lock().unwrap().tasks[0].clone();
    assert_eq!(after.schedule.times, ["10:30", "18:00"]);
    assert_eq!(
        after.schedule.weekdays,
        [1, 2, 3, 4, 5],
        "没改的字段保持原值"
    );
    assert_eq!(done.results[0].tool, "task.update");
    assert!(
        done.results[0].rows[0]
            .value
            .as_deref()
            .unwrap()
            .contains("09:00 → 10:30 / 18:00")
    );
    assert!(done.reply.unwrap().contains("09:00 → 10:30 / 18:00"));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 更新计划生成后，任务被其它入口改过时，旧确认不能覆盖新值。
#[test]
fn update_plan_is_rejected_when_its_source_values_changed() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "times": ["10:30"] }),
        ),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    let plan = send(&f, "u", "把刷步改到上午十点半").plan.unwrap();

    f.state.config.lock().unwrap().tasks[0].schedule.times = vec!["08:00".into()];
    let result = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(result.outcome, Outcome::Failed);
    assert!(result.reply.unwrap().contains("发生了变化"));
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["08:00"],
        "旧计划不能覆盖后来保存的设置"
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// task.update：不合法的设置能预览出问题，但不能确认；PlanCard 仍可按原计划撤销字段。
#[test]
fn update_tool_rejects_invalid_schedule_and_explains_no_change() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "times": ["25:00"] }),
        ),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    let plan = send(&f, "u", "把刷步改到二十五点").plan.unwrap();
    assert_eq!(plan.tool, "task.update");
    assert!(
        plan.issues.iter().any(|issue| issue.contains("时点")),
        "{:?}",
        plan.issues
    );
    assert!(
        runtime::confirm(&f.state, &f.mem, &plan.id)
            .unwrap_err()
            .contains("暂时不能执行")
    );
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["09:00"]
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn account_enabled_tool_previews_impact_then_confirms_and_reads_back() {
    let _guard = serial();
    let f = fixture(vec![tool_call(
        "account__set_enabled",
        json!({ "accountRef": "账号2", "enabled": true }),
    )]);
    let planned = send(&f, "account-toggle", "启用账号2");
    let plan = planned.plan.unwrap();
    assert_eq!(plan.tool, "account.set_enabled");
    assert_eq!(plan.changes[0].before.as_deref(), Some("已停用"));
    assert_eq!(plan.changes[0].after, "已启用");
    assert!(!f.state.config.lock().unwrap().accounts[1].enabled);
    let done = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(done.outcome, Outcome::Success, "{:?}", done.reply);
    assert!(f.state.config.lock().unwrap().accounts[1].enabled);
    assert_eq!(done.results[0].tool, "account.set_enabled");
    assert_eq!(audit_events(&f), ["created", "confirmed", "executed"]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn settings_update_rejects_out_of_range_and_confirms_local_interval() {
    let _guard = serial();
    let f = fixture(vec![tool_call(
        "settings__update",
        json!({ "setting": "sleepGapSecs", "seconds": 40 }),
    )]);
    let plan = send(&f, "gap", "把账号间隔调成 40 秒").plan.unwrap();
    assert_eq!(plan.tool, "settings.update");
    assert!(plan.issues.is_empty());
    assert_eq!(f.state.config.lock().unwrap().sleep_gap_secs, 15);
    let done = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(done.outcome, Outcome::Success, "{:?}", done.reply);
    assert_eq!(f.state.config.lock().unwrap().sleep_gap_secs, 40);
    let reloaded = config::load(&f.dir);
    assert_eq!(reloaded.sleep_gap_secs, 40);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 真实端点联调。默认不跑，常规测试不碰网络：
///
/// ```text
/// TIMERBOX_AI_KEY=你的密钥 cargo test real_endpoint -- --ignored --nocapture
/// ```
///
/// 密钥只从环境变量进测试进程，不经过对话、文件或真实的系统凭据库（测试构建里凭据库
/// 是进程内的表）。数据是一份示例任务，不是本机的。问一句只读的问题，走完
/// 「选工具 → 读数据 → 作答」，把用上的模式、工具形态、耗时和回复打出来看。
#[test]
#[ignore]
fn real_endpoint_answers_a_read_only_question() {
    let _guard = serial();
    let Ok(key) = std::env::var("TIMERBOX_AI_KEY") else {
        panic!("需要真实密钥：先设置环境变量 TIMERBOX_AI_KEY，再带 --ignored 运行");
    };
    vault::set(KEY_SERVICE, KEY_ID, &key).unwrap();
    let dir = std::env::temp_dir().join(format!("timerbox_agent_real_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = AppConfig {
        accounts: vec![config::Account {
            id: "acc-1".into(),
            user: "demo".into(),
            password: String::new(),
            enabled: true,
        }],
        tasks: vec![config::TaskConfig {
            id: "zepp-step-demo".into(),
            name: "示例刷步".into(),
            enabled: true,
            cloud: false,
            schedule: config::Schedule {
                times: vec!["08:30".into()],
                weekdays: vec![1, 2, 3, 4, 5],
                jitter_mins: 0,
            },
            spec: TaskSpec::ZeppStep {
                account_id: "acc-1".into(),
                step: config::StepSettings::default(),
            },
        }],
        // `ai` 用默认值：就是设置页里的 Agnes 预设
        ..AppConfig::default()
    };
    config::save(&dir, &cfg).unwrap();
    let state = AppState::new(dir.clone(), cfg);
    let mem = AgentState::default();

    let started = std::time::Instant::now();
    let turn = runtime::send(&state, &mem, "real", "现在有哪些任务？", "plan").unwrap();
    let elapsed = started.elapsed();
    let tool_mode = state.config.lock().unwrap().ai.tool_mode.clone();
    println!(
        "模式 {:?} · 结果 {:?} · 工具形态 {tool_mode} · 耗时 {elapsed:?}",
        turn.mode, turn.outcome
    );
    println!("{}", serde_json::to_string_pretty(&turn.results).unwrap());
    println!("回复：{}", turn.reply.as_deref().unwrap_or(""));
    if let Some(notice) = &turn.notice {
        println!("提示：{notice}");
    }

    // 不论服务端答成什么样，密钥都不能出现在交给界面的任何文字里
    assert!(
        !serde_json::to_string(&turn).unwrap().contains(&key),
        "密钥出现在了回复里"
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    assert_eq!(
        turn.mode,
        Mode::Model,
        "没有用上模型：{}",
        turn.notice.as_deref().unwrap_or("")
    );
    assert_eq!(turn.outcome, Outcome::Answered, "模型没有正常作答");
    assert!(
        !turn.results.is_empty(),
        "模型没有读数据就回答了：{}",
        turn.reply.as_deref().unwrap_or("")
    );
}

/// 本地模式下有待确认的草稿时说「改成 10 点」：改的是这份草稿，而不是回一句「不能修改」。
/// （以前「改成」会被路由归到「不能修改已有任务」，这条路径被挡住了。）
#[test]
fn local_rules_patch_the_open_draft_instead_of_refusing() {
    let _guard = serial();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();

    let turn = send(&f, "s", "每天晚上 10 点给主账号刷步");
    assert_eq!(turn.mode, Mode::Local);
    assert_eq!(turn.outcome, Outcome::AwaitingConfirm);
    let plan = turn.plan.clone().unwrap();
    assert_eq!(plan.missing, Vec::<String>::new(), "{:?}", plan.missing);
    let before: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    assert_eq!(before.times, ["22:00"]);
    let plan_id = plan.id.clone();

    // 补一个钟点：沿用原来的时段（晚上），回填同一份计划
    let turn = send(&f, "s", "改成 11 点");
    assert_eq!(turn.outcome, Outcome::AwaitingConfirm, "{:?}", turn.reply);
    let plan = turn.plan.clone().unwrap();
    assert_eq!(plan.id, plan_id, "还是同一份计划");
    let after: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    assert_eq!(after.times, ["23:00"], "沿用晚上的时段");
    assert!(
        turn.reply.as_deref().unwrap().contains("确认"),
        "应当是新计划的确认提示：{:?}",
        turn.reply
    );

    // 改星期也能走同一条回填路径
    let turn = send(&f, "s", "改成周末");
    let weekend: TaskCreateArgs = serde_json::from_value(turn.plan.clone().unwrap().args).unwrap();
    assert_eq!(weekend.weekdays, [0, 6]);

    // 删除不能被当成改草稿；没有匹配任务时只说明现状，不生成计划
    let turn = send(&f, "s", "把每日刷步删掉");
    assert!(turn.plan.is_none());
    assert!(
        turn.reply.as_deref().unwrap().contains("还没有任务"),
        "{:?}",
        turn.reply
    );

    assert_eq!(tasks(&f), 0, "确认前不能创建");
    assert!(f.fake.bodies().is_empty());
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 「撤销这次修改」有后端实现：修改成功后保存旧值，确认撤销后按旧值改回去并再次回读核对。
#[test]
fn update_can_be_undone_through_a_reversed_plan() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "times": ["10:30"], "inferred": [] }),
        ),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["09:00"]
    );

    let plan = send(&f, "u", "把刷步改成上午十点半").plan.unwrap();
    let done = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(done.outcome, Outcome::Success);
    assert!(done.reply.as_deref().unwrap().contains("撤销"));
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["10:30"]
    );

    // 撤销：生成一份反向计划（10:30 → 09:00），确认之前不改
    let undo = send(&f, "u", "撤销这次修改");
    assert_eq!(undo.outcome, Outcome::AwaitingConfirm, "{:?}", undo.reply);
    let undo_plan = undo.plan.clone().unwrap();
    assert_eq!(undo_plan.tool, "task.update");
    assert!(undo_plan.goal.contains("撤销"), "{}", undo_plan.goal);
    let change = undo_plan
        .changes
        .iter()
        .find(|change| change.field == "times")
        .unwrap();
    assert_eq!(change.before.as_deref(), Some("10:30"));
    assert_eq!(change.after, "09:00");
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["10:30"],
        "确认撤销前不能改"
    );

    let back = runtime::confirm(&f.state, &f.mem, &undo_plan.id).unwrap();
    assert_eq!(back.outcome, Outcome::Success, "{:?}", back.reply);
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["09:00"],
        "按旧值改回去了"
    );

    // 撤销成功后旧值记录清空：再说一次没有可撤销的
    let again = send(&f, "u", "撤销这次修改");
    assert_eq!(again.outcome, Outcome::Answered);
    assert!(again.plan.is_none());
    assert!(again.reply.as_deref().unwrap().contains("没有可以撤销"));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 模型不可用（本地规则模式）时也能撤销：撤销不依赖模型，按后端留下的旧值出反向计划。
#[test]
fn undo_still_works_when_only_local_rules_are_available() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "times": ["10:30"], "inferred": [] }),
        ),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    let plan = send(&f, "u", "把刷步改成上午十点半").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["10:30"]
    );

    // 密钥没了或模型不可用：之后的对话都走本地规则
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    let undo = send(&f, "u", "撤销上一次修改");
    assert_eq!(undo.mode, Mode::Local);
    assert_eq!(undo.outcome, Outcome::AwaitingConfirm, "{:?}", undo.reply);
    let undo_plan = undo.plan.clone().unwrap();
    assert!(undo_plan.goal.contains("撤销"), "{}", undo_plan.goal);
    let back = runtime::confirm(&f.state, &f.mem, &undo_plan.id).unwrap();
    assert_eq!(back.outcome, Outcome::Success, "{:?}", back.reply);
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times,
        ["09:00"]
    );
    assert!(
        f.fake.bodies().len() <= 4,
        "撤销计划本身由本地规则整理，不发请求"
    );
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// 计划带有效期；确认结果写进会话历史，下一轮问起时模型能看到刚才做了什么。
#[test]
fn plans_carry_an_expiry_and_confirmed_results_enter_history() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        say("你刚才创建了工作日刷步，早上 9 点执行。"),
    ]);
    let turn = send(&f, "s", "工作日早上 9 点给主账号刷步");
    let plan = turn.plan.clone().unwrap();
    let expires = plan.expires_at.expect("计划要带有效期");
    let now = chrono::Utc::now().timestamp();
    assert!(
        expires > now + 25 * 60 && expires <= now + 30 * 60 + 5,
        "有效期应在 30 分钟内：{expires} vs {now}"
    );
    // 改字段不续期
    let mut args: TaskCreateArgs = serde_json::from_value(plan.args.clone()).unwrap();
    args.times = vec!["09:30".into()];
    let fixed = runtime::preview(&f.state, &f.mem, &plan.id, TaskPlanArgs::Create(args)).unwrap();
    assert_eq!(fixed.expires_at, plan.expires_at, "改字段不续期");

    runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    let follow = send(&f, "s", "刚才创建的任务几点执行？");
    assert_eq!(follow.outcome, Outcome::Answered);
    let bodies = f.fake.bodies();
    let last = bodies.last().unwrap();
    assert!(
        last.contains("确认了计划") && last.contains("已创建"),
        "确认结果应进入下一轮上下文：{last}"
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

/// task.run 被执行层跳过（没有写日志）：如实说明被跳过及原因，而不是当成「没有读到执行记录」。
#[test]
fn run_tool_reports_a_skip_reason_instead_of_uncertainty() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("task__create", create_call("账号1")),
        tool_call("task__run", json!({ "taskRef": "t1" })),
    ]);
    let created = send(&f, "c", "工作日早上 9 点给主账号刷步").plan.unwrap();
    runtime::confirm(&f.state, &f.mem, &created.id).unwrap();
    let plan = send(&f, "r", "立即执行刷步任务").plan.unwrap();
    let done = runtime::confirm_with_runner(&f.state, &f.mem, &plan.id, &|_| {
        Some("正在安装更新，本次不执行".to_string())
    })
    .unwrap();
    assert_eq!(done.outcome, Outcome::Failed);
    let reply = done.reply.clone().unwrap();
    assert!(
        reply.contains("没有运行") && reply.contains("正在安装更新"),
        "{reply}"
    );
    assert!(
        !reply.contains("没有返回可用结果"),
        "不该报成不确定：{reply}"
    );
    assert!(crate::run_log::load(&f.dir).is_empty(), "被跳过不写日志");
    assert_eq!(done.results[0].tool, "task.run");
    assert!(
        done.results[0]
            .rows
            .iter()
            .any(|row| row.value.as_deref() == Some("本次已跳过，没有运行")),
        "{:?}",
        done.results[0].rows
    );
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn selected_slot_corrections_preserve_other_runs_and_reject_stale_writes() {
    let _guard = serial();
    let f = fixture(vec![]);
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    f.state.config.lock().unwrap().tasks = vec![config::TaskConfig {
        id: "step-1".into(),
        name: "工作日刷步".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["08:30".into(), "12:39".into(), "22:49".into()],
            weekdays: (0..=6).collect(),
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    }];

    let submit = |text: &str, slot: Option<&str>, plan: Option<&str>| {
        runtime::send_with(
            &f.state,
            &f.mem,
            "slots",
            text,
            "plan",
            Some(runtime::Selection::Task(runtime::TaskSelection {
                task_id: "step-1".into(),
                slot: slot.map(String::from),
                plan_id: plan.map(String::from),
            })),
            &|_| {},
        )
    };
    let request = "改成晚上八点，周末不跑";
    let ask = submit(request, None, None).unwrap();
    assert_eq!(ask.outcome, Outcome::NeedInput);
    assert!(ask.plan.is_none());
    assert_eq!(ask.results[0].rows.len(), 3);
    assert!(submit(request, Some("00:15"), None).is_err());
    let first = submit(request, Some("22:49"), None).unwrap().plan.unwrap();
    assert_eq!(first.args["times"], json!(["08:30", "12:39", "20:00"]));
    let plan = submit("还是八点半吧", None, Some(&first.id))
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(first.id, plan.id);
    assert_eq!(plan.args["times"], json!(["08:30", "12:39", "20:30"]));
    assert_eq!(plan.args["weekdays"], json!([1, 2, 3, 4, 5]));
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times[2],
        "22:49"
    );
    let done = runtime::confirm(&f.state, &f.mem, &plan.id).unwrap();
    assert_eq!(done.outcome, Outcome::Success);
    assert!(submit("还是九点半", None, Some(&plan.id)).is_err());
    assert!(runtime::confirm(&f.state, &f.mem, &plan.id).is_err());
    for selection in [
        runtime::Selection::Run {
            run_id: "r1".into(),
        },
        runtime::Selection::Task(runtime::TaskSelection {
            task_id: "other".into(),
            slot: None,
            plan_id: None,
        }),
    ] {
        let result = runtime::send_with(
            &f.state,
            &f.mem,
            "slots",
            "撤销这次修改",
            "plan",
            Some(selection),
            &|_| {},
        );
        assert!(result.is_err());
    }
    let undo = send(&f, "slots", "撤销这次修改").plan.unwrap();
    assert_eq!(undo.args["times"], json!(["08:30", "12:39", "22:49"]));
    f.state.config.lock().unwrap().tasks[0].enabled = false;
    assert_eq!(
        runtime::confirm(&f.state, &f.mem, &undo.id)
            .unwrap()
            .outcome,
        Outcome::Failed
    );
    assert!(send(&f, "slots", "撤销这次修改").plan.is_none());
    assert_eq!(
        f.state.config.lock().unwrap().tasks[0].schedule.times[2],
        "20:30"
    );
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn selected_task_limits_model_tools_and_local_fallback() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call(
            "task__update",
            json!({ "taskRef": "t1", "enabled": false, "inferred": [] }),
        ),
        say("请先切换任务。"),
    ]);
    let task = config::TaskConfig {
        id: "private-first".into(),
        name: "晨间任务".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            times: vec!["08:00".into()],
            weekdays: vec![1],
            jitter_mins: 0,
        },
        spec: TaskSpec::ZeppStep {
            account_id: "acc-1".into(),
            step: config::StepSettings::default(),
        },
    };
    let other = config::TaskConfig {
        id: "private-second".into(),
        name: "傍晚任务".into(),
        ..task.clone()
    };
    f.state.config.lock().unwrap().tasks = vec![task, other];
    let submit = |text: &str| {
        runtime::send_with(
            &f.state,
            &f.mem,
            "selected",
            text,
            "plan",
            Some(runtime::Selection::Task(runtime::TaskSelection {
                task_id: "private-second".into(),
                slot: None,
                plan_id: None,
            })),
            &|_| {},
        )
    };
    let reply = submit("暂停它").unwrap();
    assert!(reply.plan.is_none());
    let bodies = f.fake.bodies();
    assert!(bodies[0].contains("选中的任务是 t2"));
    assert!(bodies.iter().all(|body| !body.contains("private-second")));
    vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    let list = submit("看看它的安排").unwrap();
    assert_eq!(list.results[0].rows.len(), 1);
    assert_eq!(
        list.results[0].rows[0].id.as_deref(),
        Some("private-second")
    );
    assert!(submit("暂停晨间任务").is_err());
    assert_eq!(
        submit("暂停").unwrap().plan.unwrap().args["taskId"],
        "private-second"
    );
    f.state.config.lock().unwrap().tasks.pop();
    assert!(submit("暂停").is_err());
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn selected_run_uses_only_the_requested_sanitized_record() {
    let _guard = serial();
    let f = fixture(vec![
        tool_call("run__list", json!({ "limit": 5 })),
        say("这次登录失败。"),
    ]);
    crate::run_log::append(&f.dir, run_record_with_site_body()).unwrap();
    let mut other = run_record_with_site_body();
    other.id = "r2".into();
    other.task_name = "无关记录".into();
    crate::run_log::append(&f.dir, other).unwrap();
    let ask = |id: &str| {
        runtime::send_with(
            &f.state,
            &f.mem,
            "selected-run",
            "这次为什么失败？",
            "logs",
            Some(runtime::Selection::Run { run_id: id.into() }),
            &|_| {},
        )
    };
    assert!(ask("missing").is_err());
    for mode in [Mode::Model, Mode::Local] {
        let turn = ask("r1").unwrap();
        assert_eq!(turn.mode, mode);
        assert_eq!(turn.results[0].rows.len(), 1);
        assert_eq!(turn.results[0].rows[0].id.as_deref(), Some("r1"));
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    }
    for body in f.fake.bodies() {
        assert!(
            !body.contains("SENTINEL")
                && !body.contains("无关记录")
                && !body.contains("zepp-step-1")
        );
    }
    std::fs::remove_dir_all(&f.dir).unwrap();
}
