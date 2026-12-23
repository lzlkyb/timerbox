// 变更仅在预览构建的内存副本生效。源组件改版后若插入点消失就停止构建。
export function propose(name,code){
  const update=(before,after)=>{if(!code.includes(before))throw Error(name+' 缺少 '+before);code=code.replace(before,()=>after)};
  const hook=where=>update(where,'const proposed=Review.useReview();\n  '+where);
  const wrap=(start,end,fn)=>{const a=code.indexOf(start), b=code.indexOf(end,a);if(a<0||b<0)throw Error(name+' '+start);const body=code.slice(a,b);update(body,fn(body))};
  switch(name){
    case 'App.tsx': {
      hook('const [view, setView]');
      update('const [view, setView] = useState<View | "cloud">("plan");',
        'const [workspaceView,setView]=useState("plan");const view=proposed&&upgrade&&workspaceView!=="settings"?"membership":workspaceView;');
      update('previousWorkspace.current = { view,', 'previousWorkspace.current = { view:workspaceView,');
      update('if (view === next) return;', 'if (view === next) return; if(proposed&&upgrade)setUpgrade(null);');
      update('className="cloud-tier-entry"', 'className="cloud-tier-entry" aria-current={view==="membership"?"page":undefined} aria-controls={proposed?"view-membership":undefined}');
      update('onClick={() => setUpgrade({ tab: "overview" })}', 'onClick={()=>{if(view!=="membership")setUpgrade({tab:"overview"});else main.current?.scrollTo(0,0)}}');
      // 复用原来的会员入口参数和到账后的任务回跳。对照模式才挂载外层对话框。
      let membership;
      wrap('{upgrade && (','<AgentPanel',body=>{membership=body;return body.replace('{upgrade && (','{!proposed && upgrade && (')});
      update('<CloudCenterView ', '{proposed&&upgrade&&<section id="view-membership" className="secondary" aria-label="会员中心" hidden={view!=="membership"}>'+membership+'</section>}<CloudCenterView ');
      update('className={`app shell-redesign','data-screen={managing?"admin":view} className={`app shell-redesign');
      update('plan: "工作台"','membership:"会员中心",plan: proposed?"计划":"工作台"');
      update('<div className="topbar-center-status"','<div role={proposed?"button":undefined} tabIndex={proposed?0:undefined} onClick={()=>proposed&&selectSettings("about","diagnostics")} onKeyDown={e=>proposed&&e.key==="Enter"&&selectSettings("about","diagnostics")} className="topbar-center-status"');
      update('pending-entry" onClick={() => navigate("plan")}','pending-entry" onClick={()=>{navigate("plan");if(proposed)setFocusTask({attention:true})}}');
      update('onOpenLogs={(run) => { setFocusLogQuery','onOpenLogs={(run) => { if(proposed && run?.id){setFocusRun({id:run.id});navigate("logs");return} setFocusLogQuery');
      update('source={agentSource}', 'source="demo"');
      update('page={agentPage}', 'page={view==="membership"?"membership":agentPage}');
      break;
    }
    case 'App/views/MembershipUpgradeDialog.tsx':
      hook('const accountEmail =');
      wrap('return (','</BaseDialog>',body=>{
        const part=body.slice(body.indexOf('<MembershipPart'),body.lastIndexOf('/>')+2);
        return 'if(proposed)return '+part+';'+body;
      });break;
    case 'App/views/MembershipPart.tsx':
      hook('const [plans, setPlans]');
      update('<TierChip tier={plan.tier} />{plan.name}', '<span className="rv-tier-chip"><TierChip tier={plan.tier} /></span>{plan.name}');
      update('function scrollToTab(next: Tab) {','function scrollToTab(next: Tab) {if(proposed)return;');
      update('const lastTabRef =', 'useEffect(()=>{if(proposed)document.querySelector(".shell-main")?.scrollTo(0,0)},[proposed,tab]);const lastTabRef =');
      update('{msg && (',
        '{proposed&&<Review.MemberHeader tab={tab} select={goTab} unread={unread} notices={openNotices} refresh={refreshAll} busy={busyKey} task={returnTaskName}/>}{msg && (');
      wrap('<div className="membership-card-foot">','</section>',body=>'{!proposed&&<>'+body+'</>}');
      wrap('<section ref={cardRef}', '{tab === "plans" && (',body=>'{(!proposed||tab==="overview")&&<>'+body+'</>}');
      update('<UsageCard status={status} onUpgrade={() => goTab("plans")} />','{(!proposed||tab==="overview")&&<UsageCard status={status} onUpgrade={() => goTab("plans")} />}');
      break;
    case 'App/views/PlanView.tsx':
      hook('const [filter,');
      update('setFilter(focusTask.cloud ?','setFilter(proposed&&focusTask.attention ? "attention" : focusTask.cloud ?');
      update('if (!focusTask.id) return;', 'if(focusTask.attention)requestAnimationFrame(()=>document.querySelector(".task-filter [aria-pressed=true]")?.focus());if (!focusTask.id) return;');
      update('const problem = attention !== null;', 'if(proposed&&(attention==="等待重试"||attention==="正在切换执行位置"))attention=null;const problem = attention !== null;');
      update('<div className="plan-title">','<div className="plan-title">{proposed&&<strong className="rv-title">今日计划</strong>}');
      update('data-count={count}', 'data-count={proposed&&value==="attention"?undefined:count}');
      update('"没有符合筛选条件的任务"','proposed&&filter==="attention"&&!query?"已全部处理":"没有符合筛选条件的任务"');
      break;
    case 'TaskCard/任务回执.tsx':
      hook('const [wide,');update('const panel =','const room=Review.useRoom(control.dock);const panel =');
      update('if (!wide) panel','if (!(proposed?room:wide)) panel');update('}, [wide]);','}, [wide,room,proposed]);');
      update('return wide &&','return (proposed?room:wide) &&');break;
    case 'TaskCard.tsx':
      hook('const [open, showDrawer]');
      wrap('<strong className={tone}>{tone === "ok"','</button>',body=>'{proposed?<Review.Result record={useCloudResult||accountChanged?null:record} notice={notice} headline={headline} summary={summary} time={resultTime} tone={tone} enabled={task.enabled}/>:<>'+body+'</>}');
      update('<span>{account}</span>', '{(!proposed||account!=="后台自动签到")&&<span>{account}</span>}');
      update('<strong>{next}</strong>', '<strong>{proposed&&!task.enabled?(notice?"—":"已暂停"):next}</strong>{proposed&&task.enabled&&<span>{timeText?(weekdayText+" · "+(task.schedule.times.length>1?task.schedule.times.length+" 个时点":task.schedule.jitter_mins?"随机延迟":"准点")):"未设置时间"}</span>}');
      wrap('<span>{timeText ? [weekdayText','</button>',body=>'{!proposed&&<>'+body+'</>}');
      break;
    case 'ScheduleOverview.tsx':
      hook('let laneEnds:');update('let laneEnds:', 'const [subset,setSubset]=useState(null);let laneEnds:');
      update('<svg className="plan-landscape"','{proposed&&<Review.Scenery/>}<svg className="plan-landscape"');
      update('className="agenda-open" onClick={() => setOpen(true)}','className="agenda-open" onClick={() => {setSubset(null);setOpen(true)}}');
      update('onLocate(first.key) : setOpen(true)', 'onLocate(first.key) : (setSubset(proposed?group:null),setOpen(true))');
      update('{slots.map((t, i)', '{subset&&<button className="btn btn-sm btn-ghost" onClick={()=>setSubset(null)}>显示全天计划</button>}{(subset??slots).map((t, i)');
      update('{subset&&<button','{proposed&&subset&&<button');update('(subset??slots).map','(proposed&&subset?subset:slots).map');
      update('group.slice(0, 2)','group.slice(0, proposed?1:2)');update('group.length > 2 &&','group.length > (proposed?1:2) &&');update('{group.length - 2}', '{group.length - (proposed?1:2)}');
      break;
    case 'App/views/TaskCreateModal.tsx':
      hook('const [kind, setKind]');
      wrap('{picked.length * times.length > 30 ?', '</p>',body=>'{!proposed&&<>'+body+'</>}');break;
    case 'App/views/AccountsView.tsx':
      hook('const [issuesOnly,');
      update('<h1 id="accounts-heading">','{proposed&&<strong className="rv-title">账号与授权</strong>}<h1 id="accounts-heading">');
      update('{!onlyExpired && <AccountAssets','{!proposed&&!onlyExpired && <AccountAssets');
      wrap('{visibleDaily.length > 0 && <>','{visibleSites.length > 0 && <>',body=>'{!proposed&&<>'+body+'</>}');
      update('{!onlyExpired && (!term || visibleAccounts.length > 0)', '{proposed&&visibleDaily.length>0&&<><h2 className="secondary-heading">签到账号 · {visibleDaily.length}</h2><Review.Assets tasks={visibleDaily} logs={logs} Expiry={WorkbuddyExpiry} onViewLog={onViewLog} onViewTask={onViewTask}/></>}{!onlyExpired && (!term || visibleAccounts.length > 0)');
      break;
    case 'App/views/LogsView.tsx':
      hook('const [filter,');
      update('const activeCount = (filter.status', 'const activeCount = (!proposed&&filter.status');
      update('{filter.status !== "全部" && (','{!proposed&&filter.status !== "全部" && (');
      update('target?.focus({ preventScroll: true });','if(proposed&&target)document.querySelectorAll(".log-item details[open]").forEach(el=>el.open=false);target?.focus({ preventScroll: true });if(proposed&&target)target.querySelector("details").open=true;');
      update('const matches = items.filter(', 'const filterItems=(filter)=>items.filter(');
      update('const failedCount =','const matches=filterItems(filter);const failedCount =');
      update('<small role="status">{matches.length}', '{proposed&&<strong className="rv-title">执行日志</strong>}<small role="status">{matches.length}');
      wrap('<div className="page-actions">','</div>\n      </div>',body=>'<div className="page-actions">{proposed?<Review.ExportMenu>'+body.slice(body.indexOf('>')+1)+'</Review.ExportMenu>:<>'+body.slice(body.indexOf('>')+1)+'</>}');
      update('{logs.length > 0 && <div className="log-summary"', '{proposed&&<div className="rv-logs-filter task-filter">{filters.map(status=><button key={status} aria-pressed={filter.status===status} onClick={()=>setFilter({...filter,status})} data-count={filterItems({...filter,status}).length}>{status}</button>)}</div>}{!proposed&&logs.length > 0 && <div className="log-summary"');
      update('{filter.account && <AccountAssets','{!proposed&&filter.account && <AccountAssets');
      update('<small>{source} · {record.trigger} · {record.time}', '{proposed?<small>{record.time} · {source}{source!==record.trigger?" · "+record.trigger:""}</small>:<small>{source} · {record.trigger} · {record.time}');
      update('rows[0].label)}</small>', 'rows[0].label)}</small>}');break;
    case 'App/views/CloudCenterView.tsx':
      hook('const [deviceId,');
      update('onOpenLogs({ task_local_id: run.task_local_id })','onOpenLogs(proposed?run:{ task_local_id: run.task_local_id })');
      update('async function signOut() {','async function signOut() {if(proposed&&!window.confirm("退出后，已托管任务仍由云端执行。本机任务不受影响。确认退出吗？"))return;');
      update('<p>{accountReady ?', '{proposed&&<strong className="rv-title">云端中心</strong>}<p>{accountReady ?');
      update('{dashboard && current === "overview" && (','{proposed&&dashboard&&current==="overview"&&<Review.CloudSummary dashboard={dashboard} devices={()=>selectSection("devices")} tasks={onViewCloudTasks} member={onOpenMembership} issues={runIssues} showIssue={onOpenLogs}/>}{!proposed&&dashboard && current === "overview" && (');
      update('onClick={() => selectSection(item.id)}','onClick={() => proposed&&item.id==="tasks"?onViewCloudTasks():selectSection(item.id)}');
      update('{item.label}', '{proposed&&item.id==="jobs"?"调度诊断":proposed&&item.id==="tasks"?"查看云端计划 ↗":item.label}');break;
    case 'App/views/CloudAdminView.tsx':
      hook('const [overview,');update('<details className="cloud-admin-details">','<details key={String(proposed)} open={proposed} className="cloud-admin-details">');
      update('overview.stats.successful_runs_7d}<small> 次成功 / 7 天','proposed?overview.trends.reduce((s,r)=>s+r.successful_runs,0):overview.stats.successful_runs_7d}<small> 次成功 / {proposed?14:7} 天');break;
    case 'agent/AgentPanel.tsx':
      update('plan: "任务计划", accounts:', 'membership:"会员中心",plan: "任务计划", accounts:');
      hook('const pet = usePetVisual();');update('reply.outcome === "answered" ? "已读取当前工作区"','reply.outcome === "answered" ? (proposed&&!reply.results?.length?"已回复":"已读取当前工作区")');break;
    default:return code;
  }
  return 'import * as Review from "review-ui";\n'+code;
}
