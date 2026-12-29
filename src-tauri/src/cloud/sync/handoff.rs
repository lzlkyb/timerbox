use super::*;
use crate::config::Handoff;
use crate::marker;

pub(super) fn needs_retry(snapshot: &Value) -> bool {
    snapshot["handoffs"]
        .as_object()
        .is_some_and(|all| all.values().any(|h| h["pending"] == true))
}

fn confirm(cfg: &mut AppConfig, id: &str, value: &Value) -> Result<marker::Marker, String> {
    let ack: Handoff = serde_json::from_value(value.clone()).map_err(|_| "没有收到交接确认")?;
    let h = cfg.handoffs.get_mut(id).ok_or("交接不存在")?;
    if !h.pending
        || ack.pending
        || h.id != ack.id
        || h.version != ack.version
        || h.cloud != ack.cloud
    {
        return Err("等待云端在途作业结束或交接确认".into());
    }
    let task = cfg
        .tasks
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or("任务不存在")?;
    task.cloud = ack.cloud;
    let last = ack.last.clone();
    *h = ack;
    if !task.cloud
        && let config::TaskSpec::SiteCheckin { connection, .. } = &task.spec
        && !cfg.site_connections.iter().any(|c| c.id == *connection)
    {
        cfg.handoffs.remove(id);
    }
    Ok(last)
}

pub(super) fn send_snapshot(
    app: &AppHandle,
    client: &CloudClient,
    body: &Value,
) -> Result<usize, String> {
    let response = client.snapshot(body)?;
    let n = response["accepted"].as_u64().ok_or("缺少快照确认")? as usize;
    let state = app.state::<AppState>();
    let mut waiting = false;
    for (id, sent) in body["handoffs"].as_object().into_iter().flatten() {
        if sent["pending"] != true {
            continue;
        }
        let ack = &response["handoffs"][id];
        if ack["pending"] != false {
            waiting = true;
            continue;
        }
        if sent["cloud"] == false {
            pull_once(app, client)?.ok_or("等待同步云端结果")?;
        }
        let st = super::store::load(&state.data_dir);
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = cfg.clone();
        let last = confirm(&mut next, id, ack)?;
        let key = next
            .tasks
            .iter()
            .find(|t| t.id == *id && !t.cloud)
            .map(|t| creds::CredentialKey::of(t, &st));
        if key
            .as_ref()
            .is_some_and(|k| k.kind == crate::daily::Site::AgentrouterClaim.credential())
            && let Some(day) = &next.handoffs[id].claim_day
            && day == &crate::daily::today()
        {
            crate::atomic::write(
                &crate::commands::daily_marker(&state.data_dir, id),
                day.as_bytes(),
            )
            .map_err(|_| "领取登记保存失败")?;
        }
        if key.is_some() && !last.date.is_empty() {
            marker::mark(&state.data_dir, id, &last.date, &last.slot);
            if marker::load(&state.data_dir).get(id) != last {
                return Err("交接标记保存失败".into());
            }
        }
        config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
        *cfg = next;
        state.sched.replace_tracks(
            crate::app_state::tracks_of(&cfg),
            cfg.handoffs.get(id).map(|ack| (id.as_str(), ack)),
        );
        drop(cfg);
        crate::commands::refresh_tray_title(app);
        let _ = app.emit("cloud-handoff", ());
        if let Some(key) = key {
            creds::revoke_unused(app, &key)?;
        }
    }
    if waiting {
        return Err("等待云端在途作业结束或交接确认".into());
    }
    Ok(n)
}

#[test]
fn handoff_survives_restart_and_requires_matching_receipt() {
    let mut cfg = AppConfig::with_step_fixture();
    let id = cfg.tasks[0].id.clone();
    cfg.tasks[0].cloud = true;
    cfg.handoffs.insert(
        id.clone(),
        Handoff {
            id: "abc".into(),
            version: 2,
            pending: true,
            cloud: false,
            last: Default::default(),
            claim_day: None,
        },
    );
    let mut cfg: AppConfig = serde_json::from_value(json!(cfg)).unwrap();
    assert_eq!(snapshot_json(&cfg, true)["tasks"][0]["executor"], "local");
    assert!(crate::app_state::tracks_of(&cfg).is_empty());
    assert!(needs_retry(&snapshot_json(&cfg, true)));
    let mut ack = json!(cfg.handoffs[&id]);
    assert!(confirm(&mut cfg, &id, &ack).is_err());
    ack["pending"] = json!(false);
    ack["version"] = json!(1);
    assert!(confirm(&mut cfg, &id, &ack).is_err());
    ack["version"] = json!(2);
    ack["last"] = json!({"date":"2026-12-15","slot":"09:00"});
    confirm(&mut cfg, &id, &ack).unwrap();
    assert!(!cfg.tasks[0].cloud);
    assert!(!needs_retry(&snapshot_json(&cfg, true)));
    assert_eq!(cfg.handoffs[&id].last.slot, "09:00");
    assert!(confirm(&mut cfg, &id, &ack).is_err());
}

#[test]
fn removed_connection_cannot_restore_old_handoff() {
    let mut cfg = AppConfig::with_step_fixture();
    let id = cfg.tasks[0].id.clone();
    cfg.tasks[0].cloud = true;
    cfg.tasks[0].spec = config::TaskSpec::SiteCheckin {
        template: "test".into(),
        connection: "removed".into(),
    };
    cfg.handoffs.insert(
        id.clone(),
        Handoff {
            id: "back".into(),
            version: 3,
            pending: true,
            cloud: false,
            last: Default::default(),
            claim_day: None,
        },
    );
    let mut ack = json!(cfg.handoffs[&id]);
    ack["pending"] = json!(false);
    confirm(&mut cfg, &id, &ack).unwrap();
    assert!(cfg.handoffs.is_empty());
    assert!(confirm(&mut cfg, &id, &ack).is_err());
    assert!(!cfg.tasks[0].cloud);
}
