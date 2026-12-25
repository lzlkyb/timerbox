import {useState} from 'react';
import {Cloud,Search,Globe,ChevronRight,X,History,Plus} from 'lucide-react';
import {dailyPlatforms} from '../../src/App/views/CreateSitePicker';
import {siteBrand} from '../../src/brand/sites';
import SiteLogo from '../../src/brand/SiteLogo';
import candidates from '../../src-tauri/assets/sites/签到候选.json';

export const apps=[
  ...Object.entries(dailyPlatforms).map(([id,[label,auth]])=>({id,label,auth,kind:'daily-checkin',
    note:id.startsWith('agentrouter')?auth:'自动签到',cloud:!id.startsWith('agentrouter')})),
  {id:'zepp',label:'Zepp Life',kind:'zepp-step',note:'每日步数',auth:'运动账号',cloud:true},
  {id:'agentrouter.daily-login',label:'AgentRouter',kind:'site-checkin',note:'浏览器绑定',auth:'GitHub 登录',cloud:false},
  ...candidates.map(c=>({id:c.id,label:c.label,kind:'manual-checkin',note:'手动提醒',auth:'无需授权',cloud:false}))
];
export function appOf(t){return apps.find(a=>a.kind===t.kind && (a.id===(t.site||t.template)||a.id==='zepp'))}
export function Logo({app,small=false}){
  const brand=siteBrand(app.id);
  return brand?<SiteLogo brand={brand} size={small?'sm':'md'}/>:<Globe size={23}/>;
}
const filters=['全部','自动签到','运动健康','手动提醒','站点签到'];
export function Catalog({select,close,tasks,logs,custom}){
  const [q,search]=useState(''), [tab,filter]=useState(0);
  const recent=[...new Set(logs.filter(r=>!r.failed).map(r=>tasks.find(t=>t.id===r.task_id)).filter(Boolean).map(appOf))].filter(Boolean).slice(0,3);
  const results=apps.filter(a=>(!tab||a.kind===['','daily-checkin','zepp-step','manual-checkin','site-checkin'][tab]) &&
   [a.label,a.id,a.note,a.auth,a.id==='zepp'?'刷步 运动 小米':'',a.id.startsWith('workbuddy')?'工作伙伴':''].join(' ').toLowerCase().includes(q.trim().toLowerCase()));
  const choices=tab||q?results:results.filter((a,i)=>results.findIndex(b=>a.label===b.label)===i);
  function tile(a){
    const count=tasks.filter(t=>appOf(t)===a).length;
    return <button className="ed-tile" key={a.kind+a.id} onClick={()=>select(a)}><Logo app={a}/><span><b>{a.label}</b><small>{a.note}{count?' · '+count+' 个计划':''}</small></span>{a.cloud?<Cloud size={15} aria-label="支持云端"/>:<ChevronRight size={15}/>}</button>
  }
  return <><header><h2>新建任务</h2><small>演示数据</small><button className="ed-icon push" aria-label="关闭" onClick={close}><X/></button></header>
    <div className="ed-catalog">
      <label className="ed-find"><Search size={18}/><input autoFocus placeholder="搜索软件或用途，如 WorkBuddy、刷步" value={q} onChange={e=>search(e.target.value)} onKeyDown={e=>{if(e.key==='Enter'&&results.length)select(results[0])}}/>{q&&<button onClick={()=>search('')} aria-label="清空搜索"><X size={16}/></button>}</label>
      {!q&&!tab&&<><div className="ed-recent"><History size={15}/>最近使用</div><div className="ed-grid recent">{recent.map(tile)}</div></>}
      <div className="ed-tabs">{filters.map((f,i)=><button key={f} aria-pressed={i===tab} onClick={()=>filter(i)}>{f}</button>)}<small className="push"><Cloud size={15}/>支持云端</small></div>
      <div className="ed-grid">{choices.map(tile)}{(!tab||tab===4)&&!q&&<button className="ed-tile" onClick={custom}><Plus size={18}/>添加其他站点</button>}</div>
      {!results.length&&<p>没有找到匹配的软件。<button className="ed-link" onClick={()=>{search('');filter(0)}}>查看全部</button></p>}
    </div></>
}
