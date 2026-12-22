
'use strict';
// All three views share this in-memory demo. The schedule is frozen so comparisons stay reproducible.
const app = document.querySelector('#app');
const $ = s => document.querySelector(s);
const e = v => String(v ?? '').replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;');
const now='14:26', week='一二三四五六日', every='1234567';
const devices=['书房电脑','办公笔记本'];
const accounts=[{id:1,name:'Zepp Life',label:'lin@example.com',on:true,step:true},
 {id:2,name:'New API',label:'lin_27',on:true}, {id:3,name:'AgentRouter',label:'lin_27',on:true,local:true},
 {id:4,name:'星河 API',label:'lin_27',on:true}, {id:5,name:'青云 API',label:'lin_27',on:false},
 {id:7,name:'WorkBuddy',label:'lin@example.com',on:true,cloud:true},
 {id:8,name:'WorkBuddy',label:'demo2@example.com',on:true,cloud:true}];
let tasks=[
 {id:1,name:'午后步数同步',account:1,times:['15:30'],steps:8800,days:every,cloud:true,on:true},
 {id:2,name:'New API 每日签到',account:2,times:['08:30'],days:every,cloud:true,on:true},
 {id:3,name:'AgentRouter 签到',account:3,times:['12:00'],days:every,cloud:false,on:true},
 {id:4,name:'晚间步数同步',account:1,times:['21:00'],steps:12000,days:every,cloud:false,on:true},
 {id:5,name:'星河 API 签到',account:4,times:['06:30'],days:every,cloud:true,on:true},
 {id:6,name:'青云 API 签到',account:5,times:['09:00'],days:'12345',cloud:false,on:false},
 {id:7,name:'WorkBuddy 每日签到',account:7,times:['10:05'],days:every,cloud:true,on:true,kind:'daily-checkin'},
 {id:8,name:'WorkBuddy 每日签到',account:8,times:['09:30'],days:every,cloud:true,on:true,kind:'daily-checkin'}];
// 当前后端已经返回本次奖励和余额；积分批次到期仍需统一接口，这里用演示数据把用户要看的资产链路表现出来。
const assets={
  2:{total:1520,today:100,week:420,credential:'2027-01-17',pointsExpire:'2026-12-20',nextBatch:320,unit:'积分'},
  7:{total:3820,today:100,week:680,credential:'2027-01-17',pointsExpire:'2026-12-20',nextBatch:320,unit:'WorkBuddy 积分'},
  8:{total:1240,today:100,week:320,credential:'2027-02-03',pointsExpire:'2026-12-22',nextBatch:180,unit:'WorkBuddy 积分'}
};
const logs=[['12:00',3,'成功'],['10:05',7,'成功'],['09:30',8,'成功'],['08:30',2,'成功'],['06:30',5,'待核实'],['昨天 21:00',4,'成功'],['昨天 15:30',1,'成功'],['周一 09:00',6,'需授权']].map(([time,id,state])=>{const t=task(id),asset=assets[t.account]||null;return {time,id,state,name:t.name,cloud:t.cloud,via:'定时执行',shared:true,asset,reward:state==='成功'&&asset?100:0}});
let nextId=10, current=0,page='计划',filter='全部',logAccountFilter='all',dark=false,auth='',pair='',expires=0,invite='',mode='邀请码注册',rotation=1,accountQuery='',accountIssues=false,planQuery='';
const savedState={};
const prefs={auto:true,motion:true,gap:5}, blocked=new Set(), sites=[{name:'New API',limit:150,on:true},{name:'星河 API',limit:80,on:true}];
const channels=[{kind:'飞书',target:'https://example.com/hooks/demo',on:true,success:false,quiet:true,start:'22:00',end:'08:00'}];
const deliveries=[{time:'06:31',name:'飞书',content:'星河 API 签到 · 待核实',ok:false}];
const audit=['书房电脑完成同步','新增飞书通知','办公笔记本配对成功'],adminAudit=['更新 New API 站点配额','生成邀请码'];
const views=[['桌面端','Monitor',{计划:'CalendarDays',账号:'Users',执行日志:'History',云端:'Cloud',设置:'Settings'}],['云端用户','Cloud',{总览:'LayoutDashboard',任务:'ListChecks',设备:'Laptop',活动:'Activity',通知:'Bell',账号:'UserRound'}],['管理端','ShieldCheck',{用户与邀请:'Users',平台运维:'ServerCog'}]];
function task(id){return tasks.find(t=>t.id===+id)}
const account=t=>(t.account===1&&accounts.find(a=>a.step&&a.on))||accounts.find(a=>a.id===t.account), connected=()=>devices.includes('书房电脑');
const latest=t=>logs.find(l=>l.id===t.id), today=l=>!l.time.includes(' ');
const icon=n=>n?(icons[n]||''):'', join=a=>a.join('');
const btn=(text,act,i='',c='')=>`<button type="button" class="btn ${c}" data-a="${act}">${icon(i)}${text}</button>`;
const primary=(text,a,i)=>btn(text,a,i,'btn-primary'), small=(text,a,i)=>btn(text,a,i,'btn-sm'), danger=(text,a)=>btn(text,a,'','btn-danger');
const ib=(title,a,i)=>`<button type="button" class="icon-btn" aria-label="${e(title)}" title="${e(title)}" data-a="${a}">${icon(i)}</button>`;
const tag=(s,t='neutral',i)=>`<span class="tag ${t}">${icon(i)}${s}</span>`;
const note=(s,t='')=>`<div class="notice ${t}">${icon(t?'CircleAlert':'Info')}<span>${s}</span></div>`;
const head=(title,desc='',actions='')=>`<header class="page-head"><div><h1>${title}</h1>${desc?`<p class="lead">${desc}</p>`:''}</div><div class="actions">${actions}</div></header>`;
const panel=(title,content,tools='',flush=false)=>`<section class="panel"><div class="panel-head"><h2>${title}</h2>${tools}</div><div class="panel-body ${flush?'flush':''}">${content}</div></section>`;
const row=(title,desc,tools='')=>`<div class="setting-row"><div><strong>${title}</strong><p>${desc}</p></div><div class="actions">${tools}</div></div>`;
const toggle=(title,id,on)=>`<label class="switch"><input aria-label="${e(title)}" data-switch="${id}" type="checkbox" role="switch" ${on?'checked':''}><span class="switch-track"></span></label>`;
const field=(name,title,v='',type='text',opts='')=>`<label class="field"><span class="field-label">${title}</span><input autocomplete="off" class="input" required name="${name}" value="${e(v)}" type="${type}" ${opts}></label>`;
const select=(name,title,options,v)=>`<label class="field"><span class="field-label">${title}</span><select class="select" name="${name}">${join(options.map(([key,label])=>`<option value="${e(key)}" ${key==v?'selected':''}>${e(label)}</option>`))}</select></label>`;
const chips=labels=>`<div class="segmented">${join(labels.map(x=>btn(x,'filter:'+x,'',filter===x?'active':'')))}</div>`;
const empty=(title,act='')=>`<div class="empty"><div class="empty-mark">${icon('CalendarClock')}</div><strong>${title}</strong>${act}</div>`;
const stack=(...arr)=>`<div class="stack">${join(arr)}</div>`;
const table=(headers,rows)=>rows.length?`<div class="table-wrap"><table><thead><tr>${join(headers.split(' ').map(x=>`<th>${x}</th>`))}</tr></thead><tbody>${join(rows.map(r=>`<tr>${join(r.map(x=>`<td>${x}</td>`))}</tr>`))}</tbody></table></div>`:empty('暂无记录');

const place=t=>t.cloud?'云端':'本机', where=t=>tag(place(t),t.cloud?'blue':'neutral',t.cloud?'Cloud':'Monitor');
const accountIdentity=a=>a?e(a.name+' · '+a.label):'账号已移除';
const taskIdentity=t=>accountIdentity(t&&account(t));
const result=s=>tag(s,s==='成功'?'ok':s==='失败'?'bad':s==='待核实'||s==='需授权'?'warn':'neutral',s==='成功'?'CircleCheck':s==='待核实'?'CircleAlert':'');
const assetFor=t=>assets[account(t)?.id]||null;
const assetLine=a=>a?a.unit+' '+a.total.toLocaleString()+' · 今日 +'+a.today+' · 凭证至 '+a.credential:'';
const zepps=()=>accounts.filter(a=>a.step&&a.on);
const ready=t=>account(t).step?zepps().length:account(t).on;
const days=t=>t.days===every?'每天':t.days==='12345'?'工作日':'周'+join([...t.days].map(d=>week[d-1]));
const paused=t=>t.cloud&&sites.some(s=>s.name===account(t).name&&!s.on);
function problem(t){
 if(t.busy)return t.busy;
 if(!ready(t))return '需授权';
 if(t.cloud&&account(t).step&&zepps().length!==1)return '云端刷步需要且仅允许一个启用的 Zepp 账号';
 if(paused(t))return '站点暂停';
 if(latest(t)?.state==='待核实')return '待核实';
 if(!t.on)return '已暂停';if(t.cloud&&logs.some(l=>l.id===t.id&&today(l)&&l.cloud))return '今日已执行';
 return '';
}
function plan(){
 const slots=[];
 for(let d=0;d<8;d++)for(const t of tasks)if(t.on&&ready(t)&&!paused(t)&&t.days.includes(String((d+6)%7+1)))for(const time of (t.cloud?t.times.slice(0,1):t.times))slots.push({t,time,d});
 slots.sort((a,b)=>a.d-b.d||a.time.localeCompare(b.time));
 const next=slots.find(v=>v.d||v.time>now&&!['今日已执行','待核实'].includes(problem(v.t))), times=[...new Set(slots.filter(x=>!x.d).map(x=>x.time))];
 const point=time=>((+time.slice(0,2)*60+ +time.slice(3))/14.4)+'%';
 const last=logs[0];
 const readyTasks=tasks.filter(t=>t.on&&!['已暂停','今日已执行'].includes(problem(t))), attention=tasks.filter(t=>t.on&&problem(t)&&problem(t)!=='今日已执行');
 return head('任务计划','管理本机和云端的全部任务；云端只是执行位置标识。',btn('全部执行一次','all','Play')+primary('新建任务','new','Plus'))+
 '<div class="plan-summary"><div><span>全部任务</span><strong>'+tasks.length+'</strong></div><div><span>正常运行</span><strong>'+readyTasks.length+'</strong></div><div class="attention"><span>待处理</span><strong>'+attention.length+'</strong></div><div><span>今日收益</span><strong>+'+logs.filter(l=>today(l)&&l.state==='成功'&&l.asset).reduce((n,l)=>n+(l.reward||0),0)+'</strong><small>积分演示值</small></div></div>'+
 `<section class="board panel"><div class="board-top"><div class="next"><span>${icon('AlarmClock')}下次执行</span><b>${next?.time||'--:--'}</b>${next?`<button data-a="detail:${next.t.id}">${next.d?next.d===1?'明天 ':'周'+week[(next.d+6)%7]+' ':''}${e(next.t.name)} ${icon('ChevronRight')}</button>`:'暂无计划'}</div>
 <div class="ruler"><div class="row"><strong>今日时间表</strong><span>12 月 17 日 · 周四</span></div>
 <div class="track" style="--pos:${point(now)}"><div class="ticks"></div><i class="cursor">${now}</i>
 ${join(times.map(time=>{const group=slots.filter(x=>!x.d&&x.time===time),hint=e(time+' · '+group.map(x=>x.t.name).join('、'));return `<button data-a="slot:${time.replace(':','')}" class="pin ${time<now?'past':''}" aria-label="${hint}" style="left:${point(time)}"><span>${hint}</span></button>`}))}
 ${join(['00','06','12','18','24'].map((h,n)=>`<small style="left:${n*25}%">${h}:00</small>`))}</div></div></div>
 <button class="previous" data-a="log:0">${icon('History')}最近执行 <strong>${e(last.name)}</strong> ${last.time} · ${last.via} ${result(last.state)} ${icon('ChevronRight')}</button></section>`+list(tasks);
}
function list(data){
 const search=planQuery.trim().toLowerCase();
 const visible=data.filter(t=>{const a=account(t),matches=!search||[t.name,a?.name,a?.label].join(' ').toLowerCase().includes(search);return matches&&(filter==='全部'||filter===place(t)||filter==='已暂停'&&!t.on||filter==='已启用'&&t.on&&!problem(t)||filter==='待处理'&&!!problem(t));});
 return panel(`任务列表 <span class="count">${visible.length}</span>`,join(visible.map(t=>{
 const a=account(t),p=problem(t),l=latest(t);
 return `<article class="task ${t.on?'':'off'}"><button class="task-main" data-a="detail:${t.id}"><span class="task-glyph ${a.step?'step':a.local?'local':''}">${icon(a.step?'Footprints':a.local?'Globe':'CalendarCheck')}</span><span><span class="task-name">${e(t.name)}</span><span class="task-meta">${a.step?'Zepp Life · '+t.steps.toLocaleString()+' 步':e(a.name+' · '+a.label)}</span></span></button>
 <button class="when" data-a="${current?'detail':'edit'}:${t.id}"><b>${t.times.join(' / ')}</b><small>${days(t)}</small></button>
 <div class="location">${where(t)}</div><button class="last" data-a="detail:${t.id}">${p&&p!=='今日已执行'?result(p):l?`<span>${icon('CircleCheck')}${l.state==='需授权'?'已授权':l.state}</span>${l.time}`:'等待首次执行'}</button>
 <div class="task-actions">${current?'':toggle('启用 '+t.name,'task:'+t.id,t.on)}${p?small(p==='需授权'&&!current?'去授权':p==='待核实'?'核实结果':p==='今日已执行'?'看结果':'查看','detail:'+t.id):small(current?'远程执行':'运行','run:'+t.id,'Play')}${ib('查看详情','detail:'+t.id,'ChevronRight')}</div></article>`;
 }))||empty(data.length?'没有匹配的任务':'暂无任务',current?btn('前往桌面端','go:0:计划'):primary('新建任务','new','Plus')), '<div class="list-tools">'+chips(['全部','本机','云端','待处理','已暂停'])+'<label class="inline-search">'+icon('Search')+'<input type="search" data-plan-search aria-label="搜索任务或账号" placeholder="搜索任务或账号" value="'+e(planQuery)+'"></label></div>',true);
}

const dialog=$('#dialog');let submitAction,timer;
function toast(msg){clearTimeout(timer);$('#status').innerHTML=`<div class="toast">${icon('CircleCheck')}${e(msg)}</div>`;timer=setTimeout(()=>$('#status').innerHTML='',3100)}
function modal(title,body,submit,action,extra='',risk=false){
 submitAction=action;
 dialog.innerHTML=`<form><div class="modal-head"><h2 id="dialog-title">${e(title)}</h2>${ib('关闭','close','X')}</div><div class="modal-body stack">${body}<div id="error" role="alert"></div></div><div class="modal-foot">${extra||btn('取消','close')}${submit?`<button type="submit" class="btn ${risk?'btn-danger':'btn-primary'}">${submit}</button>`:''}</div></form>`;
 if(!dialog.open)dialog.showModal();dialog.scrollTop=0;
}
function fail(msg){$('#error').textContent=msg;$('#error').scrollIntoView({block:'nearest'})}
function ask(title,msg,yes,action,risk=true){modal(title,note(msg,risk?'warn':''),yes,action,'',risk)}
function done(msg){dialog.close();render();toast(msg)}
dialog.onsubmit=event=>{event.preventDefault();if(submitAction)submitAction(Object.fromEntries(new FormData(event.target)))};
const choice=(name,i,title,desc,on,off=false)=>`<button type="button" data-a="${name}" class="choice ${on?'selected':''} ${off?'disabled':''}" ${off?'disabled':''} aria-pressed="${on}"><span class="choice-icon">${icon(i)}</span><span><strong>${title}</strong>${desc}</span></button>`;
let draft;
function wizard(stage=1){
 const t=draft,a=account(t),step=a.step;
 const reason=!connected()?'请先在「云端」配对电脑。':a.local?'该站点需要浏览器重新登录，仅支持本机执行。':step&&zepps().length!==1?'云端刷步需要且仅允许一个启用中的 Zepp 账号。':!ready(t)?'请先完成账号授权。':'';
 if(reason)t.cloud=false;
 const bar=`<div class="stepper">${['类型与账号','执行时间','执行位置'].map((s,n)=>`<span class="${n+1===stage?'active':n<stage?'done':''}"><i>${n+1}</i>${s}</span>`).join('<div class="step-line"></div>')}</div>`;
 const content=stage===1?`<div class="choice-grid">${choice('kind:1','Footprints','刷步','Zepp Life',t.kind==='zepp-step'||step)}${choice('kind:2','CalendarCheck','站点签到','使用站点授权',t.kind==='site-checkin'||(!t.kind&&!step))}${choice('kind:3','CircleCheck','后台自动签到','登录后自动领取奖励',t.kind==='daily-checkin')}${choice('kind:4','BellRing','人工签到提醒','只提醒，不自动登录',t.kind==='manual-checkin')}</div>`+
 field('name','任务名称',t.name,'text','maxlength="32"')+(step?note('使用全部已启用的 Zepp 账号 · '+(zepps().map(z=>e(z.label)).join('、')||'暂无可用账号')):select('account','签到站点',accounts.filter(x=>!x.step).map(x=>[x.id,x.name+' · '+(x.on?x.label:'需授权')]),t.account))+
 (!ready(t)?btn('模拟授权并继续','authorize:'+a.id,'KeyRound'):''):
 stage===2?`<div class="time-fields">${join(t.times.map((v,j)=>`<div class="row">${field('time'+j,'执行时间 '+(j+1),v,'time')}${j?ib('移除时间','minus:'+j,'X'):''}</div>`))}${small('添加时间','more','Plus')}</div><div><span class="field-label">生效星期</span><div class="week">${join([...week].map((d,j)=>`<label><input type="checkbox" name="day${j+1}" ${t.days.includes(String(j+1))?'checked':''}><span>${d}</span></label>`))}</div></div>`+
 (step?field('steps','目标步数',t.steps||8800,'number','min="1" max="98800"'):'')+`<details><summary>按间隔填充时间</summary><div class="row"><input class="input" type="number" aria-label="间隔小时" name="interval" min="1" max="24" value="4"> 小时 ${small('从首个时间填充','fill')}</div></details>`:
 `<div class="choice-grid">${choice('place:0','Monitor','本机执行','需要电脑保持运行',!t.cloud)}${choice('place:1','Cloud','云端执行','电脑关机也能执行',t.cloud,!!reason)}</div>`+
 note(reason||(t.cloud?'仅上传本任务所需的加密凭据。同一业务日只创建一个作业，取最早时间。':'任务由本机执行。配对后可从网页远程触发。'),reason?'warn':'')+
 row(e(t.name),days(t)+' · '+t.times.join(' / ')+' · '+e(a.name),where(t));
 modal(t.id?'编辑任务':'新建任务',bar+content,stage<3?'下一步':t.id?'保存修改':'创建任务',v=>{
 if(stage===1){t.name=v.name.trim();if(!t.name)return fail('请填写任务名称');if(!ready(t))return fail('请先授权账号');wizard(2)}
 else if(stage===2){captureTime();if(!t.days)return fail('至少选择一天');t.times=[...new Set(t.times)].sort();wizard(3)}
 else{if(t.id)Object.assign(task(t.id),{...t,busy:task(t.id).busy});else tasks.unshift({...t,id:nextId++});filter='全部';done(t.id?'计划已更新':connected()?'已创建任务并同步至云端':'已创建本机任务')}
 },stage>1?btn('上一步','back:'+stage,'ArrowLeft'):'');
}
function captureTime(){const v=Object.fromEntries(new FormData(dialog.querySelector('form')));draft.times=draft.times.map((_,i)=>v['time'+i]);draft.days=[...every].filter(d=>v['day'+d]).join('');if(v.steps)draft.steps=+v.steps}

function history(data){return join(data.map(l=>{const t=task(l.id);return row(e(l.name)+' '+result(l.state),taskIdentity(t)+' · '+l.time+' · '+place(t||{cloud:l.cloud})+' · '+l.via+(l.reward?' · +'+l.reward+' '+e(l.asset?.unit||'积分'):''),ib('查看记录','log:'+logs.indexOf(l),'ChevronRight'))}))||empty('暂无执行记录')}
function detail(t){const a=account(t),p=problem(t);
 const asset=assetFor(t);
 modal(t.name,row(days(t)+' · '+t.times.join(' / '),e(a.name)+' · '+e(a.label),where(t))+
 (asset?'<section class="asset-inline"><div><span>当前总积分</span><strong>'+asset.total.toLocaleString()+'</strong></div><div><span>本次/今日新增</span><strong>+'+asset.today+'</strong></div><div><span>凭证有效期</span><strong>'+asset.credential+'</strong></div><div><span>最近积分到期</span><strong>'+asset.pointsExpire+'</strong></div></section>':'')+
 (asset?note('积分资产为演示数据 · '+asset.nextBatch+' 积分将在 '+asset.pointsExpire+' 到期，请在执行记录里查看每次变动。'):'')+
 (p==='待核实'?note('上次提交后未收到明确结果。请先到站点核实签到记录，避免重复提交。','warn')+btn('模拟查看站点记录','verify:'+t.id,'ExternalLink'):p?note(p==='今日已执行'?'今天已有云端作业，同一任务每天只执行一次。':p+(p==='需授权'?' · 请在桌面端重新绑定账号':''),p==='今日已执行'?'':'warn'):'')+
 (current?note('书房电脑 · 计划和执行位置由桌面端管理。'+(t.cloud?'同一业务日只执行一个作业。':'远程命令在设备下次同步时领取，10 分钟未领取将过期。')):'')+
 '<div><h3>最近执行</h3>'+history(logs.filter(l=>l.id===t.id).slice(0,3))+'</div>',null,null,
 (current?'':ib('删除任务','delete:'+t.id,'Trash2')+btn('编辑计划','edit:'+t.id,'Pencil'))+(!p?primary(current?'远程执行':'立即运行','run:'+t.id,'Play'):!current&&p==='需授权'?primary('去授权','go:0:账号'):btn('关闭','close')));
}
function allowed(t){return !problem(t)}
function run(t){
 if(!allowed(t))return toast(problem(t)==='今日已执行'?'今天已有云端作业，请查看执行记录':problem(t));
 const remote=!!current;
 if(remote&&!t.cloud&&Date.now()-t.remote<60000)return toast('60 秒内已提交过远程命令');
 if(remote&&!t.cloud)t.remote=Date.now();
 t.busy=remote?'排队中':'执行中';
 const asset=assetFor(t),l={name:t.name,id:t.id,time:now,state:t.busy,cloud:t.cloud,via:remote?(t.cloud?'云端作业':'远程触发'):'手动执行',shared:connected(),asset,reward:0};logs.unshift(l);
 done(t.name+' · '+l.state);
 function change(state){l.state=state;if(state==='成功'&&asset&&!l.reward){l.reward=100;asset.total+=l.reward;asset.today+=l.reward;asset.week+=l.reward}t.busy=state==='成功'||state==='失败'||state==='过期'?'':state;if(!auth)render();if(!t.busy)toast(t.name+' · '+state)}
 if(t.busy==='排队中')setTimeout(()=>change(t.cloud?'执行中':'已送达'),850);
 setTimeout(()=>change(remote&&!t.cloud&&!connected()?'过期':!t.cloud&&l.shared&&!connected()?'失败':'成功'),2100);
}
function accountViewBase(){
 const term=accountQuery.trim().toLowerCase(),matches=(...v)=>!term||v.some(x=>String(x||'').toLowerCase().includes(term));
 const totals=Object.values(assets).reduce((n,a)=>n+a.total,0),todayGain=Object.values(assets).reduce((n,a)=>n+a.today,0);

 const available=accounts.filter(a=>!a.removed),zepp=available.filter(a=>a.step&&matches(a.name,a.label,...tasks.filter(t=>t.account===a.id).map(t=>t.name))),sites=available.filter(a=>!a.step&&matches(a.name,a.label,...tasks.filter(t=>t.account===a.id).map(t=>t.name)));
 const daily=tasks.filter(t=>!account(t).step&&(!accountIssues||!account(t).on)&&matches(t.name,account(t).name,account(t).label));
 const issues=available.filter(a=>!a.on),shownZepp=accountIssues?zepp.filter(a=>!a.on):zepp,shownSites=accountIssues?sites.filter(a=>!a.on):sites,rows=(items,step)=>items.map(a=>{const related=tasks.filter(t=>t.account===a.id),asset=assets[a.id];return row((step?'Zepp Life':e(a.name))+' · '+e(a.label)+' '+tag(a.on?step?'已启用':'已授权':step?'已停用':'需重新授权',a.on?'ok':'warn'),(asset?assetLine(asset)+' · ':'')+(related.length?related.map(t=>e(t.name)+' · '+place(t)+(t.on?'':' · 已暂停')).join(' / '):'暂无关联任务')+(a.local?' · 浏览器登录，仅本机可用':''),step?toggle('启用 '+a.label,'zepp:'+a.id,a.on)+ib('移除账号','remove:'+a.id,'Trash2'):(!a.on?small('重新授权','renew:'+a.id,'KeyRound'):'')+(!related.length?small('创建任务','new','Plus'):'')+ib('解除授权','remove:'+a.id,'Unplug'))}).join('');
 const group=(title,count,content,none)=>panel(title+' <span class="count">'+count+'</span>','<div class="account-items">'+(content||empty(none))+'</div>','',true);
 return head('账号与授权','账号供本机和云端任务使用；任务启停和执行位置在计划中管理。',primary('添加账号','add','Plus'))+
 '<div class="asset-summary"><div><span>可追踪资产</span><strong>'+totals.toLocaleString()+'</strong><small>积分演示总量</small></div><div><span>今日新增</span><strong>+'+todayGain+'</strong><small>来自执行记录</small></div><div><span>最近到期</span><strong>2026-12-20</strong><small>320 积分批次</small></div><div><span>凭证最早到期</span><strong>2027-01-17</strong><small>需续期时会提示</small></div></div>'+
 '<div class="account-toolbar"><label class="account-search">'+icon('Search')+'<input type="search" data-account-search aria-label="搜索账号或关联任务" placeholder="搜索账号或关联任务" value="'+e(accountQuery)+'"></label>'+(issues.length?btn((accountIssues?'查看全部':'只看异常')+' · '+issues.length,'account-issues','CircleAlert','btn-sm'):'')+'<span>'+available.filter(a=>a.step&&a.on).length+' 个已启用 · '+available.filter(a=>a.step).length+' 个刷步账号</span></div>'+
 (accountIssues&&issues.length?note(issues.length+' 个账号需处理，相关计划会等待授权。','warn'):'')+
 stack(group('按任务绑定的账号',daily.length,join(daily.map(t=>row(e(t.name),e(account(t).name)+' · '+place(t)+' · '+(t.on?'已启用':'已暂停')+' · '+t.times.join(' / '),small('查看计划','detail:'+t.id,'CalendarDays')))),'暂无绑定账号'),group('站点授权',shownSites.length,rows(shownSites,false),'暂无需处理的站点授权'),group('Zepp Life',shownZepp.length,rows(shownZepp,true),accountIssues?'暂无需处理的 Zepp Life 账号':'还没有账号。添加 Zepp Life 账号后即可执行刷步任务。'));
}
const cloudTasks=()=>tasks.filter(t=>t.cloud);
function accountView(){
 const html=accountViewBase(),start=html.indexOf('<div class="asset-summary">'),end=html.indexOf('<div class="account-toolbar">',start);
 const assetTerm=accountQuery.trim().toLowerCase(),wallets=Object.entries(assets).filter(([id])=>{const owner=accounts.find(x=>x.id===+id);return !assetTerm||[owner?.name,owner?.label].some(v=>String(v||'').toLowerCase().includes(assetTerm))}).map(([id,a])=>{const owner=accounts.find(x=>x.id===+id);return '<article class="account-wallet"><div><strong>'+accountIdentity(owner)+'</strong>'+tag(owner?.cloud?'云端账户':'站点账户',owner?.cloud?'blue':'neutral')+'</div><b>'+a.total.toLocaleString()+'<small> '+e(a.unit)+'</small></b><span>今日收获 +'+a.today+' · 近 7 天 +'+a.week+'</span><span>最近到期 '+a.nextBatch+' · '+a.pointsExpire+'</span></article>'}).join('')||empty('没有匹配的积分资产');
 const summary='<section class="account-assets"><div class="section-title"><div><h2>积分资产</h2><p>按平台分别统计，积分不会跨站点合并</p></div>'+tag('演示数据','neutral')+'</div><div class="account-wallets">'+wallets+'</div><div class="credential-deadline">'+icon('KeyRound')+'<span>登录凭证最早到期</span><strong>2027-01-17</strong><small>到期前请重新授权</small></div></section>';
 return start<0?html:html.slice(0,start)+summary+html.slice(end);
}
function logView(){
 const data=logs.filter(l=>(!current||l.shared)&&(filter==='全部'||l.state===filter||filter==='远程触发'&&l.via===filter||filter==='云端作业'&&l.cloud)&&(logAccountFilter==='all'||String(task(l.id)?.account)===logAccountFilter));
 const todayLogs=data.filter(today),gain=todayLogs.reduce((n,l)=>n+(l.reward||0),0),success=todayLogs.filter(l=>l.state==='成功').length,pending=todayLogs.filter(l=>l.state==='待核实').length;
 const wallets=Object.entries(assets).map(([id,a])=>{const owner=accounts.find(x=>x.id===+id);return '<article class="wallet-card '+(+id===7?'wallet-featured':'')+'"><div class="wallet-top"><span>'+accountIdentity(owner)+'</span>'+tag(owner?.cloud?'云端账户':'站点账户',owner?.cloud?'blue':'neutral')+'</div><strong class="wallet-total">'+a.total.toLocaleString()+'<small> '+e(a.unit)+'</small></strong><div class="wallet-breakdown"><span>今日收获</span><b>+'+a.today+'</b><span>近 7 天</span><b>+'+a.week+'</b></div><div class="wallet-expiry"><span>最近到期</span><strong>'+a.nextBatch.toLocaleString()+' '+e(a.unit)+' · '+a.pointsExpire+'</strong></div><div class="wallet-expiry credential"><span>登录凭证</span><strong>有效至 '+a.credential+'</strong></div></article>'}).join('');
 const next=Object.entries(assets).map(([id,a])=>({...a,site:accountIdentity(accounts.find(x=>x.id===+id))})).sort((a,b)=>a.pointsExpire.localeCompare(b.pointsExpire))[0];
 return head('成果总览','本机与云端的执行结果、积分收获和待处理事项都集中在这里。')+
 '<section class="achievement-hero"><div class="achievement-copy"><span class="achievement-kicker">今日成果 · 12 月 17 日</span><strong>+'+gain+'<small> 积分</small></strong><p>已完成 '+success+' 项任务 · 共执行 '+todayLogs.length+' 项</p></div><div class="achievement-side"><span>待核实结果</span><strong>'+pending+' 项</strong><button class="btn btn-sm" data-a="filter:待核实">查看并核实</button></div></section>'+
 '<section class="wallet-section"><div class="section-title"><div><h2>我的积分资产</h2><p>分平台查看总积分、近期收获和有效期</p></div><button class="btn btn-sm" data-a="go:0:账号">管理账号与凭证</button></div><div class="wallet-grid">'+wallets+'</div></section>'+
 '<div class="expiry-callout"><span class="expiry-icon">'+icon('CalendarClock')+'</span><div><strong>'+e(next.site)+' · '+next.nextBatch.toLocaleString()+' '+e(next.unit)+' 即将到期</strong><p>到期日期 '+next.pointsExpire+' · 请及时使用</p></div><button class="btn btn-sm" data-a="go:0:账号">查看资产</button></div>'+
 panel('执行记录',history(data),chips(current?['全部','云端作业','远程触发','待核实']:['全部','成功','待核实','需授权']))+'<label class="log-account-select"><span>按登录账号查看</span><select data-log-account><option value="all" '+(logAccountFilter==='all'?'selected':'')+'>全部账号</option>'+Object.keys(assets).map(id=>{const owner=accounts.find(x=>x.id===+id);return '<option value="'+id+'" '+(logAccountFilter===id?'selected':'')+'>'+accountIdentity(owner)+'</option>'}).join('')+'</select></label><p class="prototype-note">积分、奖励和有效期为演示数据。单次奖励可在对应执行记录中查看。</p>';
}
function credentials(){return panel('云端凭据',join(cloudTasks().map(t=>row(e(t.name),e(account(t).name+' · '+account(t).label),current?tag('已加密','ok','LockKeyhole'):small('更新','refresh:'+t.id)+small('撤销','revoke:'+t.id))))||empty('暂无云端凭据'))}
function connection(){return `<div class="connection-card"><div class="connection-identity"><div class="connection-logo">${icon(connected()?'CloudCheck':'CloudOff')}</div><div><strong>书房电脑 · ${connected()?'已连接':'未连接'}</strong><span>${connected()?'14:26 已同步 · 每 30 秒同步一次':'使用云端设备页的 8 位配对码连接'}</span></div></div><div class="actions">${connected()?btn('立即同步','sync','RefreshCw')+ib('断开连接','disconnect:0','Unplug'):primary('输入配对码','pair','Link2')}</div></div>`}
function desktopCloud(){return head('云端','同步任务计划，在网页上查看结果或远程执行。',btn('打开云端用户页','go:1:总览','ArrowUpRight'))+stack(connection(),credentials(),note('只有开启云端执行的任务会上传加密登录凭据。本机任务仅同步计划与执行记录。'))}
function settings(){return head('设置')+stack(panel('通用',row('开机自启动','登录 Windows 后启动 TimerBox',toggle('开机自启动','auto',prefs.auto))+row('任务内账号间隔','两次账号执行之间的等待时间',small(prefs.gap+' 秒','gap','Pencil'))+row('深色外观','应用于三个演示界面',toggle('深色外观','dark',dark))+row('界面动效','跟随系统的减少动态效果偏好',toggle('界面动效','motion',prefs.motion))),panel('关于',row('TimerBox · v0.2.2','桌面端交互演示',small('检查更新','update'))+row('恢复演示数据','清除本次体验中的修改',small('重置','reset','RotateCcw'))))}

const mirrored=()=>connected()?tasks:[];
function quota(){return panel('邀请版 · 演示用量',join([['任务',mirrored().length,100],['凭据',cloudTasks().length,50],['今日作业',logs.filter(l=>today(l)&&l.cloud).length,500]].map(([k,n,max])=>`<div class="quota-row">${k}<div class="progress"><span style="width:${n/max*100}%"></span></div><span class="quota-count">${n} / ${max}</span></div>`)))}
 function overview(){const data=logs.filter(l=>l.shared&&today(l)),pending=mirrored().filter(t=>problem(t)==='待核实'),gain=data.filter(l=>l.state==='成功'&&l.asset).reduce((n,l)=>n+(l.reward||0),0);return head('云端总览','lin@example.com · 12 月 17 日',primary('查看任务','go:1:任务','ListChecks'))+
 '<div class="stats">'+join([['设备在线',+connected()+' / '+devices.length,'Laptop'],['云端执行',cloudTasks().length,'Cloud'],['今日成功',data.filter(l=>l.state==='成功').length,'CircleCheck'],['今日新增积分','+'+gain,'CircleCheck'],['结果待核实',pending.length,'CircleAlert']].map(([s,n,i])=>'<div class="stat-card"><div class="stat-label">'+icon(i)+s+'</div><div class="stat-value">'+n+'</div></div>'))+'</div>'+
 '<div class="asset-banner"><div><span>WorkBuddy 总积分</span><strong>3,820</strong><small>近 7 天 +680 · 下批 320 积分将于 12 月 20 日到期</small></div><button class="btn btn-ghost btn-sm" data-a="go:0:账号">查看账号资产</button></div>'+
 '<div class="columns">'+stack(...pending.map(t=>`<div class="cloud-banner warn"><div class="cloud-symbol">${icon('CircleAlert')}</div><div class="banner-copy"><strong>${e(t.name)} · 待核实</strong><span>未收到明确结果，已停止自动重试。</span></div>${small('核实结果','detail:'+t.id)}</div>`),panel('今日活动',history(data),small('全部活动','go:1:活动')))+stack(panel('我的设备',deviceRows(),small('管理','go:1:设备')),quota())+'</div>'}
const deviceRows=()=>join(devices.map(d=>row(d,d==='书房电脑'?'刚刚同步 · Windows':'昨天 18:45 · Windows',d==='书房电脑'?tag('在线','ok'):tag('离线'))))||empty('尚未配对设备');
function deviceView(){return head('设备','最近 120 秒内收到心跳的设备显示为在线。',primary('生成配对码','code','Plus'))+stack(pair?`<div class="code-display"><div><strong>${pair}</strong><div class="subtle">10 分钟内有效 · 仅限一次</div></div><div class="actions">${ib('复制配对码','copy:pair','Copy')}${small('前往桌面配对','go:0:云端')}</div></div>`:'',panel('已配对设备',join(devices.map((d,i)=>row(d,d==='书房电脑'?'在线 · 刚刚同步':'离线 · 昨天 18:45',danger('吊销','disconnect:'+i))))||empty('尚未配对设备')),credentials())}
function notification(){return head('通知','配置消息渠道，查看投递结果。',primary('添加渠道','channel:new','Plus'))+stack(panel('通知渠道',join(channels.map((c,i)=>row(e(c.kind)+' '+tag(c.success?'全部结果':'仅异常'),e(c.target)+(c.quiet?' · '+c.start+'–'+c.end+' 免打扰':''),toggle('启用'+c.kind,'channel:'+i,c.on)+small('测试','test:'+i)+ib('编辑','channel:'+i,'Pencil')+ib('删除','drop:'+i,'Trash2'))))||empty('没有通知渠道')),panel('投递记录',join(deliveries.map((d,i)=>row(e(d.content),d.time+' · '+d.name,d.ok?tag('已送达','ok'):tag('投递失败','bad')+small('重试','retry:'+i,'RefreshCw'))))))}
function channel(id,kind){
 const c=channels[id]||{on:true,start:'22:00',end:'08:00'};kind=kind||c.kind||'通用 JSON';const mail=kind==='SMTP 邮件';
 const check=(key,title)=>`<label class="checkline"><input type="checkbox" name="${key}" ${c[key]?'checked':''}>${title}</label>`;
 modal(id==='new'?'添加渠道':'编辑渠道',select('kind','渠道类型',['通用 JSON','企业微信','飞书','钉钉','SMTP 邮件'].map(v=>[v,v]),kind)+
 (mail?field('host','SMTP 服务器',c.host||'smtp.example.com')+field('port','端口',c.port||465,'number','min="1" max="65535"')+field('from','发件邮箱',c.from||'notice@example.com','email'):'')+
 field('target',mail?'收件邮箱':'Webhook 地址',kind===c.kind?c.target:mail?'lin@example.com':'https://example.com/hooks/demo',mail?'email':'url')+check('success','成功时也通知')+check('quiet','启用免打扰')+`<div class="form-grid">${field('start','开始',c.start,'time')}${field('end','结束',c.end,'time')}</div>`+note('使用示例地址体验，测试消息仅在演示中投递。'),'保存渠道',v=>{Object.assign(c,v,{quiet:!!v.quiet,success:!!v.success});if(id==='new')channels.push(c);audit.unshift('保存'+kind+'通知');done('通知渠道已保存')});dialog.querySelector('[name=kind]').onchange=ev=>channel(id,ev.target.value)
}
function audits(data){return panel('审计记录',join(data.map((s,j)=>row(e(s),j===0?'刚刚':'12 月 17 日'))))}
function user(){return head('账号','lin@example.com',btn('退出登录','auth:登录','LogOut'))+stack(quota(),audits(audit),panel('数据与隐私',row('导出我的数据','下载演示任务、设备和执行记录',small('导出 JSON','export','Download'))+row('注销账号','删除云端数据并断开设备',danger('注销账号','cancel'))))}


const people=['admin','lin','qiao','ming'];
function admin(){return head('用户与邀请','邀请码为单次使用，7 天内有效。',primary('生成邀请码','invite','Ticket'))+stack(invite?`<div class="code-display"><strong>${invite}</strong>${small('复制','copy:invite','Copy')}</div>`:'',panel('用户列表',table('账号 角色 套餐 状态 操作',people.map((x,i)=>[x+'@example.com',i?'普通用户':'管理员',['Pro','Invite','Free','Pro'][i],blocked.has(i)?tag('已封禁','bad'):tag('正常','ok'),i?small(blocked.has(i)?'解封':'封禁','ban:'+i):'受保护']))),panel('注册策略',row(mode,'开放注册需配置系统 SMTP · 演示环境已配置',btn('更改','mode','Settings2'))))}
function ops(){return head('平台运维','按站点管理云端执行。')+stack(panel('站点配额',join(sites.map((s,i)=>row(s.name+' '+tag(s.on?'运行中':'已暂停',s.on?'ok':'warn'),'每日配额 '+s.limit,small('调整配额','quota:'+i)+small(s.on?'暂停':'恢复','pause:'+i))))),panel('密钥管理',row('凭据加密密钥 · v'+rotation,'轮换后使用新的密钥版本',btn('轮换密钥','rotate','KeyRound'))),audits([...adminAudit,...audit]))}
function login(){return `<div class="auth-wrap"><section class="auth-card"><img class="auth-mark" src="timerbox.svg" alt=""><h1>${auth}</h1><p class="lead">TimerBox 云端 · 演示账号</p><form id="login">${field('email','邮箱','lin@example.com','email','readonly')}${auth==='邀请码注册'?field('invite','邀请码',invite||'TB-EXAMPLE'):auth==='开放注册'?field('code','邮箱验证码','','text','placeholder="填写演示验证码"')+small('获取验证码','otp'):'<label class="field">密码<input class="input" readonly value="••••••••"></label>'}<button class="btn btn-primary">${auth==='登录'?'登录':'注册并登录'}</button></form><div class="auth-switch">${auth==='登录'?mode==='关闭注册'?'暂未开放注册':btn(mode,'auth:'+mode):btn('返回登录','auth:登录')}</div></section></div>`}
const pages=[{计划:plan,账号:accountView,执行日志:logView,云端:desktopCloud,设置:settings},{总览:overview,任务:()=>head('任务','计划在桌面端编辑。远程触发本机任务时，请保持设备在线。')+(connected()?list(mirrored()):empty('请先配对电脑',btn('前往设备','go:1:设备'))),设备:deviceView,活动:logView,通知:notification,账号:user},{用户与邀请:admin,平台运维:ops}];
function render(animate=false){
 document.documentElement.dataset.theme=dark?'dark':'light';document.documentElement.classList.toggle('still',!prefs.motion);
 const header=`<header class="topbar"><div class="brand"><img width="34" height="34" alt="" src="./timerbox.svg">TimerBox <span class="draft-label">交互稿</span></div><nav class="surface-switch">${join(views.map(([k,i],j)=>btn(k,'go:'+j,i,current===j?'active':'')))}</nav><div class="topbar-tools"><span class="demo-pill">演示数据</span>${ib('恢复演示数据','reset','RotateCcw')}${ib(dark?'切换浅色':'切换深色','dark',dark?'Sun':'Moon')}</div></header>`;
 const nav=`<nav class="${current?'console-side':'product-nav'}">${current?`<div class="side-label">${current===1?'个人空间':'平台管理'}</div>`:''}${join(Object.entries(views[current][2]).map(([k,i])=>btn(k,'go:'+current+':'+k,i,page===k?'active':'')))}${current?'':btn(connected()?'云端已同步':'未连接云端','go:0:云端',connected()?'CloudCheck':'CloudOff','sync-link')}</nav>`;
 const body=current===1&&(auth||blocked.has(1))?blocked.has(1)?empty('该演示账号已被封禁',btn('返回管理端','go:2')):login():`${current?'':nav}<main class="page ${animate?'enter':''}"><div class="${current?'console-layout':''}">${current?nav:''}<div class="content">${pages[current][page]()}</div></div></main>`;
 app.innerHTML=header+body;
 const form=$('#login');if(form)form.onsubmit=ev=>{ev.preventDefault();if(auth==='开放注册'&&form.code.value!=='635912')return toast('请获取演示验证码');if(auth==='邀请码注册'&&form.invite.value!==(invite||'TB-EXAMPLE'))return toast('邀请码无效');if(auth==='邀请码注册')invite='';auth='';go(1)};
 if(animate)document.querySelector('nav.product-nav .active,nav.console-side .active')?.scrollIntoView({block:'nearest',inline:'nearest'});
}
function go(view,name){dialog.close();current=+view;page=name||Object.keys(pages[current])[0];filter='全部';render(true);window.scrollTo(0,0)}
function localize(){tasks.forEach(t=>t.cloud=false)}
function checkZepp(){if(zepps().length!==1)tasks.filter(t=>account(t).step).forEach(t=>t.cloud=false)}
function logAction(s){adminAudit.unshift(s);done(s)}
document.addEventListener('change',ev=>{
 const el=ev.target;if(el.matches('[data-log-account]')){logAccountFilter=el.value;render();return;}if(!el.dataset.switch)return;
 const [k,id]=el.dataset.switch.split(':'),on=el.checked;
 if(k==='task'){const t=task(id);if(on&&!ready(t)){el.checked=false;return detail(t)}t.on=on}
 else if(k==='zepp'){accounts.find(a=>a.id===+id).on=on;checkZepp()}
 else if(k==='channel')channels[id].on=on;
 else if(k==='dark')dark=on;else prefs[k]=on;
 render();toast(on?'已开启':'已关闭');
});

document.addEventListener('click',async ev=>{
 const b=ev.target.closest('[data-a]');if(!b)return;
 const [action,id,arg]=b.dataset.a.split(':'), t=task(id),a=accounts.find(x=>x.id===+id);
 switch(action){
 case 'go':go(id,arg);break;
 case 'filter':filter=id;render();break;
 case 'account-issues':accountIssues=!accountIssues;render();break;
 case 'dark':dark=!dark;render();break;
 case 'close':dialog.close();break;
 case 'reset':ask('恢复初始演示？','本次体验的所有变更将被清除。','恢复',()=>location.reload());break;
 case 'slot':{const hits=tasks.filter(x=>x.on&&ready(x)&&!paused(x)&&x.days.includes('7')&&(x.cloud?x.times.slice(0,1):x.times).includes(id.slice(0,2)+':'+id.slice(2)));if(hits.length===1)detail(hits[0]);else modal('同一时间的任务',join(hits.map(x=>btn(e(x.name),'detail:'+x.id,'Clock3'))));break}
 case 'detail':detail(t);break;
 case 'log':{const l=logs[+id];if(!l)return;const related=task(l.id);modal(l.name,row(taskIdentity(related)+' · '+l.time+' · '+l.via,place(related||{cloud:l.cloud})+'执行',result(l.state))+note({'待核实':'没有收到明确返回，请先核实站点记录。','成功':'执行成功，结果已记录。','需授权':'登录已失效，请在桌面端重新授权。','失败':'设备已断开，请检查连接。'}[l.state]||'任务处理中，请稍后查看。'),null,null,related?btn('任务详情','detail:'+related.id,'ArrowRight'):btn('关闭','close'));break}
 case 'verify':ask('核实签到记录','站点记录显示今天已签到。确认后更新演示结果，不会再次提交。','确认已签到',()=>{latest(t).state='成功';done('核实完成')},false);break;
 case 'run':if(dialog.open)dialog.close();run(t);break;
 case 'all':{const batch=tasks.filter(allowed);if(!batch.length)return toast('暂无可执行任务');ask('执行 '+batch.length+' 项任务？','跳过暂停、需授权、待核实和今天已有云端作业的任务。','全部执行',()=>batch.forEach(run),false);break}
 case 'new':case 'edit':draft=t?structuredClone(t):{name:'每日步数同步',steps:8800,times:['18:30'],days:every,account:1,cloud:false,on:true};wizard();break;
 case 'kind':{const presets={1:[1,'每日步数同步','zepp-step'],2:[2,'New API 签到','site-checkin'],3:[7,'WorkBuddy 每日签到','daily-checkin'],4:[2,'New API 签到提醒','manual-checkin']};const preset=presets[id]||presets[2];draft.account=preset[0];draft.name=preset[1];draft.kind=preset[2];wizard();break;}
 case 'place':draft.cloud=id==='1';wizard(3);break;
 case 'back':if(id==='2')captureTime();wizard(+id-1);break;
 case 'more':case 'minus':case 'fill':{
 captureTime();const start=draft.times[0];if(action==='minus')draft.times.splice(+id,1);
 else if(!start)return fail('请先填写执行时间');
 else if(action==='more')draft.times.push(String((+draft.times.at(-1).slice(0,2)+2)%24).padStart(2,'0')+start.slice(2));
 else{const gap=+dialog.querySelector('[name=interval]').value;if(!Number.isInteger(gap)||gap<1||gap>24)return fail('间隔应为 1 至 24 小时');draft.times=[];for(let i=+start.slice(0,2);i<24;i+=gap)draft.times.push(String(i).padStart(2,'0')+start.slice(2))}
 wizard(2);break}
 case 'delete':ask('删除任务？','删除「'+e(t.name)+'」及其计划，保留执行日志。','确认删除',()=>{tasks=tasks.filter(x=>x!==t);done('任务已删除')});break;
 case 'authorize':draft.name=dialog.querySelector('[name=name]').value;a.on=true;a.removed=false;checkZepp();wizard();break;
 case 'add':modal('添加 Zepp Life 账号',field('label','邮箱或手机号','demo@example.com')+field('password','Zepp Life 密码','','password')+note('账号保存在本机。站点签到授权在创建对应任务时完成；本地使用无需登录云端。'),'保存账号',v=>{accounts.push({id:nextId++,step:true,name:'Zepp Life',label:v.label,on:false});accountQuery='';done('账号已添加，请手动启用')});break;
 case 'renew':ask('绑定 '+a.name,'模拟在浏览器中登录 '+e(a.label)+'，完成后恢复授权。','完成登录',()=>{a.on=true;done('已授权')},false);break;
 case 'remove':ask(a.step?'移除账号？':'解除授权？','清除登录缓存并保留任务。无法继续执行的计划需要重新授权。','确认',()=>{a.on=false;if(a.step){a.removed=true;checkZepp()}else tasks.filter(x=>x.account===a.id).forEach(x=>x.cloud=false);done('账号已断开')});break;
 case 'sync':audit.unshift('书房电脑手动同步');done('计划和执行结果已同步');break;
 case 'refresh':ask('更新云端凭据',e(account(t).label)+' · 使用本机授权更新云端登录信息。','更新',()=>{audit.unshift('更新云端凭据');done('凭据已更新')},false);break;
 case 'revoke':ask('撤销凭据？','此任务将恢复为本机执行，电脑关闭时无法运行。','撤销',()=>{t.cloud=false;done('已切换为本机执行')});break;
 case 'disconnect':ask('断开 '+devices[id]+'？','将清除设备的任务镜像、排队作业和专属凭据。该电脑上的云端任务将恢复为本机执行。','确认断开',()=>{if(devices[id]==='书房电脑')localize();audit.unshift('吊销'+devices.splice(+id,1)[0]);done('已断开设备')});break;
 case 'code':pair=String(Math.floor(Math.random()*90000000+10000000));expires=Date.now()+600000;render();break;
 case 'pair':modal('连接云端',field('server','服务器地址','https://cloud.example.com','url')+field('code','8 位配对码',pair,'text','maxlength="8"')+note('在云端用户页的「设备」生成配对码，10 分钟内有效。'),'连接',v=>{if(!pair||v.code!==pair||Date.now()>expires)return fail('配对码无效或已过期，请重新生成');pair='';devices.unshift('书房电脑');audit.unshift('书房电脑配对成功');done('已配对并同步任务')},btn('获取配对码','go:1:设备'));break;
 case 'copy':try{await navigator.clipboard.writeText(id==='pair'?pair:invite);toast('已复制')}catch{toast('请选中代码手动复制')}break;
 case 'gap':modal('账号执行间隔',field('gap','间隔秒数',prefs.gap,'number','min="0"'),'保存',v=>{prefs.gap=v.gap;done('已保存')});break;
 case 'update':toast('演示版本 v0.2.2 已是最新');break;

 case 'channel':channel(id);break;
 case 'drop':ask('删除通知渠道？','此渠道将不再接收消息。','删除',()=>{channels.splice(+id,1);done('已删除渠道')});break;
 case 'test':if(!channels[id].on)return toast('请先启用此渠道');deliveries.unshift({time:now,name:channels[id].kind,content:'测试通知',ok:true});done('模拟投递成功');break;
 case 'retry':if(!channels.some(c=>c.kind===deliveries[id].name&&c.on))return toast('请先启用对应渠道');deliveries[id].ok=true;done('重试成功');break;
 case 'auth':auth=id;render();break;
 case 'otp':toast('演示验证码 635912');break;
 case 'export':{const link=document.createElement('a');link.href=URL.createObjectURL(new Blob([JSON.stringify({tasks:mirrored(),devices,logs:logs.filter(l=>l.shared)},null,2)],{type:'application/json'}));link.download='TimerBox-demo.json';link.click();setTimeout(()=>URL.revokeObjectURL(link.href),5000);break}
 case 'cancel':ask('注销演示账号？','移除演示设备、云端任务和通知，保留本机计划。','确认注销',()=>{localize();devices.length=channels.length=audit.length=deliveries.length=0;logs.forEach(l=>l.shared=false);auth='登录';done('演示账号已注销')});break;
 case 'invite':invite='TB-'+Math.random().toString(36).slice(2,10).toUpperCase();logAction('已生成邀请码');break;
 case 'ban':{const key=+id,verb=blocked.has(key)?'解封':'封禁';ask(verb+'用户？',people[key]+'@example.com 将'+(blocked.has(key)?'恢复':'失去')+'云端访问权限。',verb,()=>{if(blocked.has(key))blocked.delete(key);else blocked.add(key);logAction(verb+'用户 '+people[key])});break}
 case 'mode':modal('注册模式',select('mode','允许的注册方式',['关闭注册','邀请码注册','开放注册'].map(x=>[x,x]),mode)+note('开放注册使用邮箱验证码，依赖系统 SMTP。'),'保存',v=>{mode=v.mode;logAction('注册模式已更新为'+mode)});break;
 case 'quota':modal(sites[id].name,field('limit','每日配额',sites[id].limit,'number','min="1"'),'保存',v=>{sites[id].limit=v.limit;logAction('已调整 '+sites[id].name+' 配额')});break;
 case 'pause':{const site=sites[id],verb=site.on?'暂停':'恢复';ask(verb+' '+site.name+'？','仅影响该站点的云端作业。',verb,()=>{site.on=!site.on;logAction('已'+verb+' '+site.name)});break}
 case 'rotate':ask('轮换加密密钥？','模拟将凭据迁移至下一版本的加密密钥。','确认轮换',()=>{rotation++;logAction('已轮换密钥至 v'+rotation)});break;
 }
});
 document.addEventListener('input',ev=>{if(ev.target.matches('[data-account-search]')){const pos=ev.target.selectionStart;accountQuery=ev.target.value;render();const input=document.querySelector('[data-account-search]');input.focus();input.setSelectionRange(pos,pos);return;}if(ev.target.matches('[data-plan-search]')){const pos=ev.target.selectionStart;planQuery=ev.target.value;render();const input=document.querySelector('[data-plan-search]');input.focus();input.setSelectionRange(pos,pos);}});
dialog.addEventListener('change',ev=>{if(ev.target.name==='account'){
 const name=dialog.querySelector('[name=name]').value;draft.name=name===account(draft).name+' 签到'?ev.target.selectedOptions[0].text.split(' · ')[0]+' 签到':name;draft.account=+ev.target.value;wizard();
}});

// Upgrade layer for the reviewable 1:1 prototype. It decorates the existing
// product structure instead of creating a second navigation or data model.
function saveMark(key){
 savedState[key]=Date.now();
 setTimeout(()=>{if(savedState[key]&&Date.now()-savedState[key]>=2800){delete savedState[key];render()}},2900);
}
function savedLabel(key){return savedState[key]&&Date.now()-savedState[key]<2800?'<span class="saved-state">'+icon('CircleCheck')+'已保存</span>':''}
function attentionStrip(items){
 if(!items.length)return '';
 const names=items.slice(0,2).map(t=>e(t.name)).join('、')+(items.length>2?' 等任务':'');
 return '<div class="attention-strip"><span class="attention-icon">'+icon('CircleAlert')+'</span><div><strong>有 '+items.length+' 项需要处理</strong><p>'+names+' 当前不能按计划完成。</p></div><button class="btn btn-sm" data-a="filter:待处理">查看待处理</button></div>';
}
const basePlanView=plan;
plan=function(){
 const html=basePlanView();
 const attention=tasks.filter(t=>t.on&&problem(t)&&problem(t)!=='今日已执行');
 return html
  .replace('<div><span>全部任务</span>','<div role="button" tabindex="0" data-a="filter:全部"><span>全部任务</span>')
  .replace('<div><span>正常运行</span>','<div role="button" tabindex="0" data-a="filter:已启用"><span>正常运行</span>')
  .replace('<div class="attention"><span>待处理</span>','<div class="attention" role="button" tabindex="0" data-a="filter:待处理"><span>待处理</span>')
  .replace('<div><span>今日收益</span>','<div role="button" tabindex="0" data-a="go:0:执行日志"><span>今日收益</span>')
  .replace('<section class="board panel">',attentionStrip(attention)+'<section class="board panel">');
}
const baseListView=list;
list=function(data){
 const html=baseListView(data);
 return html.replace('<label class="inline-search">','<span class="list-hint">'+(filter==='全部'?'所有计划':'正在查看'+filter)+'</span><label class="inline-search">');
}
settings=function(){
 return head('设置','常用设置修改后会自动保存，页面内会保留完成状态。')+
 stack(
  panel('常用',
   row('开机自启动','登录 Windows 后启动 TimerBox '+savedLabel('auto'),toggle('开机自启动','auto',prefs.auto))+
   row('深色外观','应用于三个演示界面 '+savedLabel('dark'),toggle('深色外观','dark',dark))+
   row('界面动效','跟随系统的减少动态效果偏好 '+savedLabel('motion'),toggle('界面动效','motion',prefs.motion))
  ),
  panel('执行',row('任务内账号间隔','两次账号执行之间的等待时间 '+savedLabel('gap'),small(prefs.gap+' 秒','gap','Pencil'))),
  panel('关于',row('TimerBox · v0.2.2','桌面端交互演示',small('检查更新','update'))+row('恢复演示数据','清除本次体验中的修改',small('重置','reset','RotateCcw')))
 );
}
pages[0].计划=plan;
pages[0].设置=settings;
done=function(msg,key){
 if(key)saveMark(key);
 if(msg==='已保存')saveMark('gap');
 dialog.close();render();toast(msg);
}
const baseModal=modal;
modal=function(title,body,submit,action,extra='',risk=false){
 baseModal(title,body,submit,action,extra,risk);
 if((title==='新建任务'||title==='编辑任务')&&dialog.querySelector('.stepper')){
  const stepper=dialog.querySelector('.stepper');
  const context=document.createElement('div');context.className='wizard-context';
  stepper.parentNode.insertBefore(context,stepper);context.append(stepper);
  const label=document.createElement('span');label.className='draft-state';
  label.textContent=(title==='新建任务'?'新建计划':'编辑已有计划')+' · 未保存';context.append(label);
 }
}
document.addEventListener('change',ev=>{
 if(ev.target.matches&&ev.target.matches('[data-switch]'))saveMark(ev.target.dataset.switch);
},true);
render();
