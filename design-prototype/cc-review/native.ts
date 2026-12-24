import plans from "./plans.json";
import {backend, resetBackend, answer, config, status, signed, tpl, zepp, connection, checkin, cloudState, member, adminOverview} from 'review-fixtures';
import type {TaskConfig,RunRecord} from '../../src/api';
const listeners=new Map<string,Set<Function>>();
export async function listen(name:string, cb:Function){
  if(!listeners.has(name)) listeners.set(name,new Set());
  const set=listeners.get(name)!; set.add(cb); return ()=>set.delete(cb);
}
const emit=(name:string,payload:any)=>listeners.get(name)?.forEach(cb=>cb({payload}));
const delay=(ms:number)=>new Promise(r=>setTimeout(r,ms));
export const isTauri=()=>false;
export const openUrl=async()=>window.parent.postMessage('external','*');
export const getCurrentWindow=()=>({isMaximized:async()=>false,onResized:async()=>()=>{},startDragging:async()=>{},toggleMaximize:async()=>parent.postMessage('maximize','*'),close:openUrl,minimize:openUrl});
const now=new Date();
const unix=Math.floor(+now/1000);
const stamp=(date:Date)=>new Date(+date-date.getTimezoneOffset()*60000).toISOString().slice(0,19).replace('T',' ');
const schedule=(...times:string[])=>({times,weekdays:[0,1,2,3,4,5,6],jitter_mins:0});
const daily=(id:string,site:string,name:string,time:string,cloud=true)=>({id,kind:'daily-checkin',name,site,enabled:true,cloud,binding_id:'b-'+id,schedule:schedule(time)});
const tasks=[daily('w1','workbuddy','WorkBuddy · 工作号','09:00'),{...zepp,name:'每日步数',min_step:12000,max_step:16000,schedule:schedule('07:20','12:40','21:20')},
  {...checkin,schedule:schedule('10:00'),enabled:false},daily('w2','workbuddy','WorkBuddy · 个人号','09:05'),daily('ms','modelscope','魔搭 ModelScope','08:30',false),daily('mm','minimax','MiniMax Code','15:30',false),{...daily('wi','workbuddy-ai','WorkBuddy 国际版','18:00'),enabled:false}];
const products={workbuddy:'WorkBuddy','workbuddy-ai':'WorkBuddy 国际版',modelscope:'魔搭 ModelScope',minimax:'MiniMax Code'};
const expired={...connection,auth_state:'needs-auth',paused_tasks:[checkin.id]};
let runId=0;
function record(t:any,minutes:number,failed=false,manual=false):RunRecord {
  const time=stamp(new Date(Date.now()-60000*minutes)),day=time.slice(0,10);
  const base={id:t.id+'-'+time+'-'+(++runId),time,trigger:t.cloud?'云端':manual?'手动':'定时',task_id:t.id,task_name:t.name,success:failed?0:1,failed:failed?1:0,results:[]};
  if(t.kind==='zepp-step')return {...base,results:[{user:'138***1234',success:true,step:12864,cloud_step:12864,reading:{before:4320,business_day:day,before_at:time,after_at:time},device:'Zepp Life',elapsed_ms:820,from_cache:false,message:'已同步'}]};
  const site=t.site, agent=t.kind==='site-checkin';
  const reward=site==='modelscope'?{amount:200,unit:'魔粒'}:{amount:100,unit:'积分'};
  const balance=agent||failed||site==='minimax'?null:{reward:manual?null:reward,credits:site==='workbuddy'?{remaining:t.id==='w1'?3260:1820,at:time}:null};
  return {...base,binding_id:t.binding_id,connection_id:t.connection,checkin:{...signed,site:products[site]||'AgentRouter',account:agent?connection.account_label:t.name.split(' · ')[1]||'演示账号',template_id:agent?tpl.id:site+'-checkin',business_day:day,balance,
    outcome:failed?(agent?{code:'needs-auth',reason:'登录已过期'}:{code:'retryable',detail:'站点连接超时'}):manual?{code:'already-checked-in',evidence:'今日已签到'}:{code:'checked-in',receipt:'签到已确认'}}};
}
const logs=[record(tasks[2],6,true),record(tasks[0],17),record(tasks[3],22),record(tasks[1],39),record(tasks[4],52),record(tasks[5],64),record(tasks[3],1480,true),record(tasks[0],1510),record(tasks[6],1520)];
const email='demo@example.com';
const quota={used:2,limit:200,timezone:'Asia/Shanghai',reset_at:unix+36000};
const membership=member({tier:'plus',name:'Plus',subtitle:'个人版',subscription_tier:'plus',current_period_end:unix+86400*23,alipay_qr:null,entitlements:{cloud_tasks:15,cloud_accounts:20,devices:3,daily_cloud_runs:200,log_retention_days:30,webhook:true,batch_create:true,ai_daily_limit:200},usage:{cloud_tasks:3,cloud_accounts:3,devices:1,daily_cloud_runs:quota}});
resetBackend({config:config({tasks,site_connections:[expired],daily_bindings:Object.fromEntries(tasks.filter(t=>t.binding_id).map(t=>[t.id,t.binding_id]))}),templates:[tpl],logs,status:status(),
  cloud:cloudState({account_email:email,account_is_admin:true,logged_in:true,paired:true,origin:'https://demo.example.com',device_id:1,device_name:'我的电脑',last_sync:unix-100}),
  cloudDashboard:{email,is_admin:true,admin_api:true,tasks:[],devices:[{id:1,name:'我的电脑',created_at:unix-86400*20,last_seen_at:unix-40}],jobs:[],runs:[],membership,cloud_run_quota:quota},
  membershipPlans:plans,membershipStatus:membership,cloudAdmin:adminOverview({trends:[11,18,12,15,21,17,20,13,18,22,19,24,26,2].map((runs,i)=>({day:stamp(new Date(+now-(13-i)*86400000)).slice(0,10),runs,tenants:2,successful_runs:runs-(i===12?1:0),failed_runs:i===12?1:0}))}),aiCloud:{model:'agnes-3.0-flash',dailyLimit:300}});
function sync(){
  const rows=backend.config.tasks.map(t=>{
    const dates=t.schedule.times.map(time=>{const d=new Date(stamp(new Date()).slice(0,10)+'T'+time); if(+d<=Date.now())d.setDate(d.getDate()+1);return +d});
    const next=t.enabled&&dates.length?Math.min(...dates):null;
    return {task_id:t.id,has_retry:false,next_run_at:next?next/1000:null,next_run:next?(stamp(new Date(next)).slice(0,10)===stamp(new Date()).slice(0,10)?'今天 ':'明天 ')+stamp(new Date(next)).slice(11,16):''};
  });
  backend.status.tasks=rows;backend.status.last=backend.logs[0];
  const admin=backend.cloudAdmin;
  const lastWeek=admin.trends.slice(-7).reduce((sum,r)=>sum+r.runs,0);
  Object.assign(admin.stats,{cloud_tasks:backend.config.tasks.filter(t=>t.enabled&&t.cloud).length,runs_7d:lastWeek,successful_runs_7d:lastWeek-1,attention_runs_7d:0});
  const dashboard=backend.cloudDashboard;
  dashboard.tasks=backend.config.tasks.filter(t=>t.cloud).map(t=>({...t,local_id:t.id,device_id:1,device_name:'我的电脑',executor:'cloud',next_run_at:rows.find(r=>r.task_id===t.id).next_run_at,timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,updated_at:unix}));
  membership.usage.cloud_tasks=dashboard.tasks.length;
  membership.usage.cloud_accounts=dashboard.tasks.length;
  dashboard.runs=backend.logs.filter(r=>r.trigger==='云端').map(r=>({id:r.id,device_id:1,task_local_id:r.task_id,account:r.task_name,business_day:r.time.slice(0,10),outcome:r.failed?'failed':'checked-in',detail:r.failed?'站点连接超时':'签到成功',trigger:'scheduled',created_at:Date.parse(r.time.replace(' ','T'))/1000}));
}
export async function invoke(name:string,args:any={}){
  if(name==='workbuddy_login_state')return args.taskId==='w2'?2:7;
  if(name==='agent_send'){
    emit('agent-progress',{step:'thinking'});await delay(450);
    const list=backend.config.tasks.filter(t=>t.enabled).sort((a,b)=>a.schedule.times[0].localeCompare(b.schedule.times[0]));
    return {mode:'local',outcome:'answered',reply:'这是交互演示。当前有 '+list.length+' 项已启用的计划，其中 '+list.filter(t=>t.cloud).length+' 项由云端执行。点击下方任务可以查看详情。',results:[{tool:'task.list',title:'当前计划',fetchedAt:stamp(new Date()).slice(11,16),rows:list.map(t=>({id:t.id,title:t.name,value:t.schedule.times[0],subtitle:t.cloud?'云端':'本地'}))}]};
  }
  if(name==='start_site_bind'){
    setTimeout(()=>{backend.config.site_connections=[connection];const task=backend.config.tasks.find(t=>t.id===checkin.id);if(task){task.enabled=true;backend.logs.unshift(record(task,0))}emit('site-bind-complete',{ok:true,site:'AgentRouter',template:tpl.id,task:checkin.id,reauth:true,account:connection.account_label,receipt:signed.outcome})},650);return null;
  }
  if(name==='preview_run_now')return backend.config.tasks.filter(t=>t.enabled&&!t.cloud).map(t=>t.id);
  if(['run_task','run_now','trigger_cloud_task'].includes(name)){
    const rows=backend.config.tasks.filter(t=>name==='run_now'?args.taskIds?.includes(t.id):t.id===(args.id||args.taskId));
    for(const task of rows){emit('run-start',{});await delay(430);if(task.cloud){quota.used++;backend.cloudAdmin.trends.at(-1).runs++;backend.cloudAdmin.trends.at(-1).successful_runs++;backend.cloudAdmin.stats.runs_today++}const r=record(task,0,false,true);backend.logs.unshift(r);emit('run-complete',r)}
    return {status:'queued'};
  }
  if(name==='set_task_cloud')await delay(400);
  sync();
  return structuredClone(await answer(name,args));
}
