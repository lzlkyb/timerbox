import {useState,useEffect,useRef} from 'react';
import {createPortal} from 'react-dom';
import {X,ChevronLeft,ChevronRight,Plus,Clock3,CalendarDays,Cloud,Monitor,SlidersHorizontal,UserRound,Check,CheckCircle2,Ellipsis,Copy,Trash2,Pause,Play,ShieldCheck,TriangleAlert,Footprints,Pencil,KeyRound,ArrowRight} from 'lucide-react';
import {backend} from 'review-fixtures';
import {sync,record} from '@tauri-apps/api/core';
import {maskUser} from '../../src/api';
import {useModalFocus} from '../../src/useModalFocus';
import {parseTimes,previewSchedule} from '../../src/timeEditor';
import WeekdayPicker,{weekdayText} from '../../src/WeekdayPicker';
import {defaultStepSettings,stepSettingsOf,stepModeLabel,STEP_MODES} from '../../src/zeppPlan';
import {stepErrors,staggerTimes} from '../../src/zeppPresets';
import ZeppFields,{stepModePatch} from '../../src/TaskCard/ZeppFields';
import {Catalog,Logo,appOf,apps} from './Catalog';
import TaskCreateModal from '../../src/App/views/TaskCreateModal';
import Preview from './Preview';
import Times from './Times';
import './editor.css';

const days=[0,1,2,3,4,5,6];
function initial(app,task){
  const zepp=app.id==='zepp';
  const d=task?structuredClone(task):{...(zepp?defaultStepSettings():{}),kind:app.kind,name:app.label+' · '+app.note,enabled:true,cloud:false,
    ...(zepp?{}:app.kind==='site-checkin'?{template:app.id,connection:'c1'}:{site:app.id}),
    schedule:{weekdays:days,times:zepp?['08:30','12:39','22:49']:['09:00'],jitter_mins:zepp?10:0}};
  return {...d,picked:zepp?[task?.account_id||'acc-1']:[task?.binding_id||''],alias:task?.reviewAlias||task?.name.split(' · ')[1]||'演示账号'};
}
const delay=n=>n?'0–'+n+' 分钟':'准点';
const state=b=>b?'启用':'暂停';
const where=b=>b?'云端':'本地';
const id=()=>crypto.randomUUID();
function diff(a,b){
  if(!a.id)return [];
  const rows=[];
  const add=(key,from,to)=>{if(from!==to)rows.push([key,from+' → '+to])};
  add('名称',a.name,b.name);add('状态',state(a.enabled),state(b.enabled));add('位置',where(a.cloud),where(b.cloud));
  add('时间',a.schedule.times.join(' / '),b.schedule.times.join(' / '));
  add('重复',weekdayText(a.schedule.weekdays),weekdayText(b.schedule.weekdays));add('延迟',delay(a.schedule.jitter_mins),delay(b.schedule.jitter_mins));
  if(a.kind==='zepp-step'){
    const label=key=>maskUser(backend.config.accounts.find(c=>c.id===key)?.user||'');
    add('账号',label(a.picked[0]),label(b.picked[0]));
    if(JSON.stringify(stepSettingsOf(a))!==JSON.stringify(stepSettingsOf(b)))rows.push(['步数方案',stepModeLabel(b.step_mode)+' · 已调整']);
  }
  if(b.renewed)rows.push(['授权','已重新授权']);
  return rows;
}
export default function EditorReview(props){
  const {active,creating,tasks,taskPreset}=props;
  const [request,open]=useState(null);
  const launched=useRef(false);
  useEffect(()=>{
    if(!active||!tasks.length)return;
    function route(){
      const target=location.hash.slice(1);
      if(target==='plan'){open(null);return}
      const task=tasks.find(t=>t.id===({edit:'w1',expired:'site-checkin',quick:'w1'}[target]));
      open({app:task?appOf(task):apps.find(a=>a.id===target),task,quick:target==='quick',key:id()});
    }
    if(!launched.current){route();launched.current=true}window.addEventListener('hashchange',route);
    return ()=>{window.removeEventListener('hashchange',route)};
  },[active,!!tasks.length]);
  useEffect(()=>{
    if(!active)return;
    const handle=e=>{
      const hit=e.target.closest('.task-name,.task-meta,.expand-task,.task-identity .site-logo');
      if(!hit)return;
      const task=tasks.find(t=>t.id===hit.closest('[data-task-id]')?.dataset.taskId);
      if(!task||!appOf(task))return;
      e.stopPropagation();props.closeReceipt();open({task,app:appOf(task),quick:hit.matches('.task-meta'),anchor:hit.getBoundingClientRect(),menu:hit.matches('.expand-task'),key:id()});
    };
    document.addEventListener('click',handle,true);return ()=>document.removeEventListener('click',handle,true);
  },[active,tasks]);
  if(!active||(!request&&!creating))return null;
  const preset=taskPreset&&apps.find(a=>a.kind===taskPreset.kind&&(!taskPreset.dailySite||a.id===taskPreset.dailySite));
  return createPortal(<Studio key={request?.key||'new'} {...props} request={request||{app:preset,task:tasks.find(t=>t.id===taskPreset?.targetId)}} close={()=>{open(null);if(creating)props.onCloseAddTask()}}/>,document.querySelector('.app'));
}
function Studio({request,close,tasks,logs,accounts,cloud,reset,onReload,onNotify,...rest}){
  const [app,setApp]=useState(request.app),[base,setBase]=useState(()=>app&&initial(app,request.task));
  const [draft,setDraft]=useState(base),[quick,setQuick]=useState(request.quick),[page,setPage]=useState(request.menu?'menu':''),[raw,setRaw]=useState(null);
  const [busy,setBusy]=useState(false),[alias,setAlias]=useState(''),[now,setNow]=useState(new Date());
  const [errorMsg,fail]=useState('');
  const ref=useRef(null);
  useEffect(()=>{const h=setInterval(()=>setNow(new Date()),15000);return ()=>clearInterval(h)},[]);
  function choose(a,t=null,copy=false){
    const selected=initial(a,t);
    if(copy){delete selected.id;delete selected.binding_id;selected.name+=' 副本';selected.cloud=false;selected.picked=[a.id==='zepp'?'acc-2':''];selected.alias='新账号'}
    setApp(a);setBase(selected);setDraft(selected);setQuick(false);setPage('');setRaw(null);fail('');
  }
  function restore(){setDraft(base);setRaw(null);fail('')}
  function patch(data){setDraft(d=>({...d,...data}));fail('')}
  function schedule(data){setDraft(d=>({...d,schedule:{...d.schedule,...data}}));fail('')}
  const dirty=JSON.stringify(base)!==JSON.stringify(draft)||raw!==null;
  function leave(){if(page)setPage('');else if(dirty)setPage('discard');else close()}
  useModalFocus(ref,leave,busy,page!=='custom');
  const wrap=content=><div className={'ed-layer'+(quick?' ed-light':'')} onMouseDown={e=>{if(!busy&&e.target===e.currentTarget)leave()}}>
    <div className={'ed-box '+(!app?'ed-choose':quick?'ed-quick':'ed-full')} ref={ref} tabIndex={-1} role="dialog" aria-modal="true" aria-label={!app?'新建任务':quick?'调整执行计划':base.id?'编辑任务':'新建任务设置'}
      style={quick&&request.anchor?{left:Math.max(10,Math.min(innerWidth-410,request.anchor.left-122)),top:Math.max(10,Math.min(innerHeight-420,request.anchor.top-124))}:undefined}
      onKeyDown={e=>{if(quick&&!page&&e.key==='Enter'&&e.target.tagName==='INPUT'&&!error&&!busy){e.preventDefault();submit()}}}>{content}</div></div>;
  if(page==='custom')return <TaskCreateModal {...rest} tasks={tasks} accounts={accounts} preset={{kind:"site-checkin"}} onClose={close} onNotify={onNotify} onReload={onReload} reviewAdd/>;
  if(!app)return wrap(<Catalog tasks={tasks} logs={logs} select={choose} close={close} custom={()=>setPage('custom')}/>);
  const parsed=parseTimes(raw??draft.schedule.times.join(' '));
  const d={...draft,schedule:{...draft.schedule,times:parsed.times}};
  const zepp=app.id==='zepp',manual=app.kind==='manual-checkin',site=app.kind==='site-checkin',editing=!!base.id;
  const known=tasks.filter(t=>appOf(t)===app);
  const expired=site&&!d.renewed&&backend.config.site_connections.some(c=>c.id===d.connection&&c.auth_state!=='ok');
  const changes=diff(base,d);
  const next=d.enabled?previewSchedule(d.schedule,now):null;
  const plans=zepp?d.picked.map((key,i)=>({key,label:maskUser(backend.config.accounts.find(a=>a.id===key)?.user||''),times:staggerTimes(parsed.times,i,d.stagger_mins)})):[];
  const duplicate=!editing&&known.find(t=>zepp?d.picked.includes(t.account_id):manual||site||t.binding_id===d.picked[0]);
  const conflict=zepp&&d.cloud&&known.some(t=>t.id!==d.id&&t.cloud&&d.picked.includes(t.account_id));
  const error=errorMsg||parsed.error||(!parsed.times.length?'请添加执行时间':!d.name.trim()?'请填写任务名称':conflict?'此账号已有云端步数任务':zepp&&!plans.length?'请选择执行账号':zepp?stepErrors(d)[0]:null);
  const locationChanged=d.cloud!==!!base.cloud;
  const valid=!error&&!busy&&(!editing||changes.length>0);
  function submit(){
    if(!valid)return;
    if(expired&&d.enabled){setPage('renew');return}
    if(duplicate){setPage('duplicate');return}
    if(locationChanged){setPage('cloud');return}
    commit();
  }
  async function commit(remove=false){
    if(busy)return;setBusy(true);
    await new Promise(resolve=>setTimeout(resolve,300));
    const cfg=backend.config;
    const {picked,alias,renewed,...clean}=d;
    if(renewed)cfg.site_connections=cfg.site_connections.map(c=>c.id===d.connection?{...c,auth_state:'ok',paused_tasks:[]}:c);
    const result=(zepp?plans:[null]).map(plan=>{
      const row={...clean,id:d.id||id(),name:d.name.trim()};
      if(plan){row.account_id=plan.key;row.schedule={...d.schedule,times:plan.times};if(plans.length>1)row.name+=' · '+plan.label}
      if(app.kind==='daily-checkin'){
        row.binding_id=d.binding_id||picked[0]||id();row.reviewAlias=alias;
        if(!editing&&d.name===base.name)row.name=app.label+' · '+alias;
      }
      return row;
    });
    cfg.tasks=remove?cfg.tasks.filter(t=>t.id!==d.id):editing?cfg.tasks.map(t=>t.id===d.id?result[0]:t):[...result,...cfg.tasks];
    if(renewed&&!remove)backend.logs.unshift(record(result[0],0));
    sync();reset();await onReload();await cloud.refreshDashboard();close();
    onNotify(remove?'已删除演示任务':(editing?'已保存':'已创建 '+result.length+' 条任务')+(next?' · '+next.day+' '+next.time+' · '+where(d.cloud):' · 已暂停'));
    if(!remove)requestAnimationFrame(()=>{
      const row=document.querySelector('[data-task-id="'+result[0].id+'"]');row?.scrollIntoView({block:'nearest'});
      if(!matchMedia('(prefers-reduced-motion:reduce)').matches)row?.animate([{background:'var(--accent-soft)'},{background:'transparent'}],1600);
    });
  }
  const timeFields=<><Times times={draft.schedule.times} onChange={times=>schedule({times})} raw={raw} setRaw={setRaw}/>
    <section><h4><CalendarDays/>重复</h4><WeekdayPicker value={d.schedule.weekdays} onChange={weekdays=>schedule({weekdays})}/></section></>;
  const preview=<Preview {...{app,d,next,now,changes,restore,plans,error}}/>;
  const summary=next?next.day+' '+next.time+(next.delay?' 起':'')+' · '+where(d.cloud)+'执行':d.enabled?'请设置时间':'任务已暂停';
  const closeButton=<button className="ed-icon" aria-label="关闭" onClick={leave}><X/></button>;
  const primary=<button className="btn btn-primary" disabled={!valid} onClick={submit}>{busy?'正在保存…':quick?'保存':editing?changes.length?'保存 '+changes.length+' 项修改':'已保存':plans.length>1?'创建 '+plans.length+' 条任务':manual?'创建提醒':'创建任务'}</button>;
  const message=error?<small className="ed-warn" role="alert"><TriangleAlert size={15}/>{error}</small>:<small role="status"><CheckCircle2 size={15}/>{parsed.duplicates?'已合并重复时间':editing?changes.length?'保存后按新计划执行':'当前设置已保存':plans.length>1?'每个账号创建一条任务':'创建后可在计划页查看'}</small>;
  const panels={
    discard:['放弃未保存的修改？','退出后，这次填写的设置将被清除。','放弃修改',close],
    back:['返回软件选择？','将放弃本次填写的设置。','返回选择',()=>{setPage('');setApp(null)}],
    remove:['删除这条任务？',d.name+' 的计划将停止。','删除任务',()=>commit(true)],
    renew:['重新授权', '当前站点登录已过期。演示将模拟同一账号重新登录，保存后恢复计划。','模拟重新授权',()=>{patch({renewed:true,enabled:true});setPage('')}],
    duplicate:['已有相同账号的任务',duplicate&&duplicate.name+' · '+duplicate.schedule.times.join(' / '),'编辑已有任务',()=>choose(app,duplicate)],
    cloud:[d.cloud?'确认由云端执行？':'切回本地执行？',d.cloud?'正式使用时会加密上传'+(zepp?' Zepp 账号及密码':'该账号的授权凭据')+'，交接后本机不再执行。此处只模拟交接。':'交接完成后由本机执行，请保持电脑开机。',d.cloud?'确认云端执行':'确认切回本地',()=>commit()],
    add:['添加 '+app.label+' 账号','演示授权 · 无需输入真实凭据。'+app.auth,'模拟授权并选用',()=>{
      if(zepp){const key=id();backend.config.accounts.push({id:key,user:'1390000'+String(1000+backend.config.accounts.length),enabled:true,password:''});patch({picked:[key]})}
      else patch({alias:alias.trim()||'新账号 '+(known.length+1),picked:[id()]});
      setPage('');
    }],
  };
  const modal=panels[page];
  const overlay=modal&&<div className="ed-cover"><div><h3>{modal[0]}</h3><p>{modal[1]}</p>
    {page==='add'&&!zepp&&<input className="ed-input" autoFocus maxLength={24} placeholder="账号备注，例如：备用号" value={alias} onChange={e=>setAlias(e.target.value)}/>}
    <div className="ed-actions"><button className="btn btn-ghost" disabled={busy} onClick={()=>setPage('')}>{page==='discard'?'继续编辑':'取消'}</button>
    {page==='duplicate'&&<button className="btn btn-ghost" onClick={()=>locationChanged?setPage('cloud'):commit()}>仍然创建</button>}
    <button disabled={busy} className={'btn '+(['remove','discard'].includes(page)?'btn-danger':'btn-primary')} onClick={modal[3]}>{busy?'正在处理…':modal[2]}</button></div></div></div>;
  if(quick)return wrap(<><div inert={!!modal}><header><Logo app={app} small/><h3>{d.name}</h3><span className="push"/>{closeButton}</header>
    <div className="ed-body">{timeFields}<small>{error||'演示 · '+summary}</small></div>
    <footer><button className="ed-link" onClick={()=>setQuick(false)}>完整设置<ChevronRight size={14}/></button><span className="push"/>{primary}</footer></div>{overlay}</>);
  const modes=apps.filter(a=>a.label===app.label);
  function switchMode(a){
    const updated={...initial(a,null),schedule:d.schedule,cloud:a.cloud&&d.cloud};
    setApp(a);setBase(initial(a,null));setDraft(updated);
  }
  const menu=page==='menu';
  const more=page==='more';
  const advanced=page==='advanced';
  const options=page==='accounts';
  const sub=more||advanced||options||page==='preview';
  const title=more?'更多设置':options?'选择执行账号':advanced?'自定义步数':page==='preview'?'执行预览':editing?'编辑任务':'新建任务';
  const action=(value)=>{if(zepp&&!editing)patch({picked:d.picked.includes(value)?d.picked.filter(k=>k!==value):[...d.picked,value]});else{patch({picked:[value]});setPage('')}};
  const label=zepp?plans.map(p=>p.label).join('、')||'请选择账号':site?'ab***wxyz':d.alias;
  const account=<section><h4><UserRound/>执行账号{!site&&(!editing||zepp&&!base.cloud)&&<button className="ed-link push" onClick={()=>setPage('add')}><Plus size={14}/>添加账号</button>}</h4>
    <button disabled={site&&!expired||editing&&(!zepp&&!expired||zepp&&base.cloud)} className="ed-account" onClick={()=>setPage(expired?'renew':'accounts')}>
    <b>{label}</b>{expired?<small className="ed-warn push"><KeyRound size={14}/>重新授权</small>:<small className="push"><ShieldCheck size={15}/>{zepp?'已绑定':!editing&&!d.picked[0]&&!site?'演示授权':'已授权'}</small>}<ChevronRight size={16}/></button>
    {expired&&<small className="ed-warn">登录已过期，请重新授权后恢复计划。</small>}
    {editing&&zepp&&base.cloud&&<small>请先切回本地并保存，再更换账号。</small>}</section>;
  const input=(field,label)=><input type="number" className="ed-input" min="0" aria-label={label} value={d[field]||''} onChange={e=>patch({[field]:Number(e.target.value)})}/>;
  const target=zepp&&<section><h4><Footprints/>步数目标<button className="ed-link push" onClick={()=>setPage('advanced')}>自定义<ChevronRight size={14}/></button></h4>
    <div className="ed-target"><select className="ed-input" aria-label="步数模式" value={d.step_mode} onChange={e=>patch(stepModePatch(d,e.target.value))}>{STEP_MODES.map(m=><option key={m} value={m}>{stepModeLabel(m)}</option>)}</select>
    {d.step_mode==='fixed'?input('fixed_step','固定步数'):d.step_mode==='segments'?<button className="ed-link" onClick={()=>setPage('advanced')}>设置 {d.segments.length} 个时段</button>:<>{input(d.step_mode==='range'?'min_step':'inc_min','最少步数')}至{input(d.step_mode==='range'?'max_step':'inc_max','最多步数')}</>}步</div></section>;
  const toggle=<button className="ed-toggle" role="switch" aria-checked={d.enabled} onClick={()=>patch({enabled:!d.enabled})}><i/>{d.enabled?'已启用':'已暂停'}</button>;
  const jitter=<label className="ed-inline">随机延迟<select aria-label="随机延迟" value={d.schedule.jitter_mins} onChange={e=>schedule({jitter_mins:Number(e.target.value)})}>{[...new Set([0,5,10,15,30,60,d.schedule.jitter_mins])].map(n=><option key={n} value={n}>{delay(n)}</option>)}</select></label>;
  return wrap(<><div className="ed-shell" inert={!!modal||busy}>
    <header>{(sub||!editing)&&<button aria-label="返回" className="ed-icon" onClick={()=>sub?setPage(''):dirty?setPage('back'):setApp(null)}><ChevronLeft/></button>}
      <Logo app={app}/><div className="ed-identity"><h2>{editing?base.name:app.label}</h2><small>{title} · {app.note} · 演示数据</small></div>
      <div className="push"/>
      {app.cloud?<div className="ed-location">{[false,true].map(c=><button key={String(c)} aria-pressed={d.cloud===c} onClick={()=>patch({cloud:c})}>{c?<Cloud/>:<Monitor/>}{where(c)}</button>)}</div>:<small><Monitor size={15}/>仅本地执行</small>}
      {editing&&<button aria-label="更多操作" className="ed-icon" onClick={()=>setPage(menu?'':'menu')}><Ellipsis/></button>}{closeButton}
    </header>
    {menu&&<div className="ed-menu" onBlur={e=>{if(!e.currentTarget.contains(e.relatedTarget))setPage('')}}>
      <button autoFocus onClick={()=>setPage('')}><Pencil/>编辑任务</button><button onClick={()=>{patch({enabled:!d.enabled});setPage('')}}>{d.enabled?<Pause/>:<Play/>}{d.enabled?'暂停计划':'恢复计划'}</button>
      <button onClick={()=>choose(app,d,true)}><Copy/>复制任务</button><button className="ed-danger" onClick={()=>setPage('remove')}><Trash2/>删除任务</button></div>}
    <button className="ed-strip" onClick={()=>setPage(page==='preview'?'':'preview')}><Clock3 size={15}/>{summary}<span className="push"/>{page==='preview'?'返回编辑':'执行预览'}<ChevronRight size={14}/></button>
    <div className={'ed-layout'+(page==='preview'?' see':'')}>
      <div className="ed-body" key={sub?page:'main'}>
        {advanced?<ZeppFields spec={d} schedule={d.schedule} onChange={patch} onChangeSchedule={schedule} onCommit={()=>{}}/>:
         more?<><section><h4>任务名称</h4><input className="ed-input" aria-label="任务名称" value={d.name} maxLength={100} onChange={e=>patch({name:e.target.value})}/></section>
         <section><h4>计划状态</h4>{toggle}</section>
         {zepp&&<section><h4>多账号错峰</h4><label className="ed-inline">间隔分钟 {input('stagger_mins','间隔分钟')}</label><p>按选择顺序依次延后，单个账号不受影响。</p></section>}
         <section>{jitter}<p>在每个计划时点之后随机延迟，不超过下个时点。</p></section></>:
         options?<><h4>{zepp&&!editing?'多选后每个账号创建一条计划':'已绑定账号'}</h4>
         {(zepp?backend.config.accounts.filter(a=>a.enabled):known).map(t=>{
           const key=zepp?t.id:t.binding_id;
           const selected=d.picked.includes(key);
           const name=zepp?maskUser(t.user):t.reviewAlias||t.name.split(' · ')[1]||'演示账号';
           return <button className="ed-account" key={key} aria-pressed={selected} onClick={()=>{action(key);if(!zepp)patch({alias:name})}}>{name}<small className="push">{zepp?'已绑定':t.schedule.times.join(' / ')+' · 已有任务'}</small>{selected&&<Check size={16}/>}</button>
         })}<button className="ed-link" onClick={()=>setPage('add')}><Plus size={16}/>添加新账号</button></>:
        <>{!editing&&modes.length>1&&<div className="ed-modes">{modes.map(a=><button key={a.note} aria-pressed={a===app} onClick={()=>switchMode(a)}>{a.note}</button>)}</div>}
        {manual?<section><h4>手动签到提醒</h4><p>到点通知你前往 {app.label} 签到。无需授权，不会自动领取。</p></section>:account}
          {target}{timeFields}<div className="ed-bottom">{jitter}<button className="ed-link push" onClick={()=>setPage('more')}><SlidersHorizontal size={15}/>更多设置</button></div></>}
      </div>{preview}
    </div>
    <footer>{sub?<><small>{error||'返回后保留当前设置'}</small><span className="push"/><button className="btn btn-primary" onClick={()=>setPage('')}>返回任务</button></>:<>
      {editing&&!error?toggle:message}<span className="push"/>{editing&&changes.length>0&&<button className="ed-link ed-undo" onClick={restore}>恢复原设置</button>}
      <button className="btn btn-ghost" onClick={leave}>取消</button>{primary}</>}</footer>
    </div>{overlay}</>);
}
