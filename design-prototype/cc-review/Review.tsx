import {useState,useSyncExternalStore,useLayoutEffect} from 'react';
import {ChevronDown,ChevronRight,CheckCircle2,Cloud,Monitor,ArrowUpRight,Clock,Download,TriangleAlert,Bell,RefreshCw} from 'lucide-react';
import {accountUsage} from '../../src/accountUsage';
import {localDay} from '../../src/App/views/AccountAssets';
import SiteLogo from '../../src/brand/SiteLogo';
import {siteBrand} from '../../src/brand/sites';
export function setReview(mode:string){document.documentElement.dataset.review=mode;window.dispatchEvent(new Event('review'))}
const sub=(f:()=>void)=>{window.addEventListener('review',f);return ()=>window.removeEventListener('review',f)};
export const useReview=()=>useSyncExternalStore(sub,()=>document.documentElement.dataset.review==='new');
export function useRoom(dock:HTMLElement|null){const [room,setRoom]=useState(false);useLayoutEffect(()=>{
  const area=dock?.parentElement;if(!area)return;const check=()=>setRoom(area.clientWidth>=1016);check();const obs=new ResizeObserver(check);obs.observe(area);return ()=>obs.disconnect();
},[dock]);return room}
export function Scenery(){return <svg aria-hidden="true" className="rv-scenery" viewBox="0 0 600 180" preserveAspectRatio="none">
 <defs><linearGradient id="haze" x2="0" y2="1"><stop stopColor="#f9b572"/><stop offset="1" stopColor="#fff5d9"/></linearGradient><linearGradient id="hill" x2="1" y2=".1"><stop stopColor="#e29754" stopOpacity="0"/><stop offset=".9" stopColor="#ed995a"/></linearGradient></defs>
 <circle cx="399" cy="77" r="106" fill="#fff6c9" opacity=".28"/><circle cx="399" cy="77" r="79" fill="#fff8de" opacity=".54"/><circle cx="399" cy="77" r="54" fill="#fff8df"/><path fill="url(#haze)" opacity=".85" d="M0 117 Q64 111 123 87 T222 83 Q269 102 318 76 T417 73 Q462 87 508 61 T600 41 V180H0Z"/>
 <path fill="url(#hill)" opacity=".6" d="M0 134 Q97 70 186 95 T337 97 Q422 121 481 82 T600 74 V180H0Z"/><path fill="url(#hill)" opacity=".48" d="M0 116 Q64 110 151 124 T332 111 Q438 104 492 117 T600 85V180H0Z"/>
 <g fill="none" stroke="#a46235" strokeWidth="1.6" strokeLinecap="round" opacity=".68"><path d="M244 45q6 -1 10 4q2 -6 9 -7M273 32q4 0 7 3q3 -5 8 -5M278 59q4 0 6 3q3 -4 7 -4"/></g></svg>}
export function Result({record,notice,headline,summary,time,tone,enabled}:any){
 const amount=record?.checkin?.balance?.reward,steps=record?.results[0]?.cloud_step;
 const ok=!notice&&tone==='ok';
 const label=ok&&amount?'+'+amount.amount+' '+amount.unit:ok&&steps?steps.toLocaleString('zh-CN')+' 步':notice||headline;
 return <><strong className={tone}>{ok?<CheckCircle2 size={14}/>:tone==='warn'?<TriangleAlert size={14}/>:<Clock size={14}/>}{label}</strong><span>{time||(!enabled?'已暂停':summary||'查看详情')}</span></>
}
export function Assets({tasks,logs,onViewLog,onViewTask,Expiry}:any){
 const groups=accountUsage(logs,localDay(),{tasks});
 return <div className="rv-assets panel">{tasks.map((task:any)=>{
 const group=groups.find(g=>g.records.some(r=>r.task_id===task.id&&r.binding_id===task.binding_id));
 const latest=group?.latest;const credits=latest?.checkin?.balance?.credits;
 const [unit,value]=group?[...group.rewards][0]||[]:[];
 return <details key={task.id}><summary><SiteLogo brand={siteBrand(task.site)!}/><span><b>{task.name}</b><small>{task.cloud?<Cloud size={13}/>:<Monitor size={13}/>}{task.cloud?'云端':'本地'} · {task.enabled?task.schedule.times.join(' / '):'已暂停'}</small></span>
 <span><small>今日获得</small><b className="rv-plus">{value?value.today===0?'0 '+unit:'+'+value.today+' '+unit:'—'}</b></span><span><small>{credits?'剩余积分 · '+credits.at.slice(11,16):'最近余额'}</small><b>{credits?credits.remaining.toLocaleString('zh-CN'):'—'}</b></span><ChevronDown size={15}/></summary>
 <div className="rv-detail"><div>{task.site.startsWith('workbuddy')&&<Expiry taskId={task.id}/>}{credits&&<p>积分更新于 {credits.at}　·　积分有效期未返回</p>}<p>近期 7 天 {value?'+'+value.week+' '+unit:'暂无收益记录'}　·　现有记录 {group?.totalRuns||0} 条</p></div><div>{latest&&<button className="btn btn-sm btn-ghost" onClick={()=>onViewLog(latest.id)}>执行明细</button>}<button className="btn btn-sm btn-ghost" onClick={()=>onViewTask(task.id)}>查看计划</button></div></div></details>})}</div>
}
export function MemberHeader({tab,select,unread,notices,refresh,busy,task}:any){
 const sections=[['overview','会员概览'],['plans','套餐对比'],['orders','订单记录'],['referral','推荐有礼']];
 return <>
   <header className="page-head">
     <strong className="rv-title" role="heading" aria-level={1}>会员中心</strong>
     <div className="page-actions">
       <button className="btn btn-sm btn-ghost" onClick={notices}><Bell size={14}/>通知记录{unread>0?' · '+unread:''}</button>
       <button className="btn btn-sm btn-ghost" disabled={!!busy} onClick={()=>refresh()}><RefreshCw size={14}/>{busy==='refresh'?'刷新中…':'刷新'}</button>
     </div>
   </header>
   {task&&<p className="hint">升级后将回到「{task}」继续设置云端执行。</p>}
   <nav className="rv-member-tabs task-filter" aria-label="会员分区">
     {sections.map(([id,label])=><button key={id} aria-pressed={id===tab} onClick={()=>select(id)}>{label}</button>)}
   </nav>
 </>
}
export function CloudSummary({dashboard:d,issues,showIssue,tasks,devices,member}:any){
 const m=d.membership,u=m?.usage,limit=m?.entitlements;
 return <div className="rv-cloud">
 {issues.map((r:any)=><div className="rv-issue" key={r.id}><TriangleAlert size={18}/><div><b>{r.account} · {r.detail}</b><small>{new Date(r.created_at*1000).toLocaleString()} · 云端执行失败</small></div><button className="btn btn-sm btn-ghost" onClick={()=>showIssue(r)}>查看回执 <ChevronRight size={14}/></button></div>)}
 {m&&<section className="rv-member"><header><div><b>{m.name} · {m.subtitle}</b><small>{m.current_period_end?new Date(m.current_period_end*1000).toLocaleDateString()+' 到期':'长期有效'}</small></div><button className="btn btn-sm btn-ghost" onClick={()=>member('overview')}>会员中心 <ArrowUpRight size={15}/></button></header>
 <div className="rv-limits">{[['托管任务',u.cloud_tasks,limit.cloud_tasks,tasks],['云端账号',u.cloud_accounts,limit.cloud_accounts,()=>member('overview')],['绑定设备',u.devices,limit.devices,devices],['今日执行',u.daily_cloud_runs.used,limit.daily_cloud_runs,()=>member('overview')]].map(([title,n,max,go]:any)=><button key={title} onClick={go}><small>{title}</small><b>{n}</b> / {max}<i><em style={{width:n/max*100+'%'}}/></i></button>)}</div></section>}
 <div className="panel rv-devices"><button onClick={tasks}><Cloud size={18}/>云端已启用 <b>{d.tasks.filter((t:any)=>t.enabled&&t.executor==='cloud').length} 项</b><ChevronRight size={16}/></button>{d.devices.map((device:any)=><button key={device.id} onClick={devices}><Monitor size={18}/>{device.name}<b>上次在线　{new Date(device.last_seen_at*1000).toLocaleString()}</b><ChevronRight size={16}/></button>)}</div>
 </div>
}
export function ExportMenu({children}:any){return <details className="rv-export" onBlur={e=>{if(!e.currentTarget.contains(e.relatedTarget))e.currentTarget.open=false}}><summary className="btn btn-ghost"><Download size={15}/>导出与管理<ChevronDown size={14}/></summary><div onClick={e=>{if(!(e.target as HTMLElement).closest('button')?.textContent?.includes('清空')) e.currentTarget.parentElement!.removeAttribute('open')}}>{children}</div></details>}
