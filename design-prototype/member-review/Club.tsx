import {useEffect,useState} from 'react';
import {Bell,Ticket,RefreshCw,ChevronRight,ArrowUpRight,Cloud,Leaf,Crown,Gem,Sparkles,Medal,Check,CalendarDays,Layers,Users,Monitor,Zap,History,Webhook,Copy,Headphones,Bot,Flame,CheckCircle2,Gift,Share2,ReceiptText,X,Clock,ChevronDown,ArrowRight,LockKeyhole} from 'lucide-react';
import BaseDialog from '../../src/BaseDialog';
import {tierRank,tierName,tierSub,isLegacyTier,PERIODS,periodOf,periodPriceCents,firstEligible,planDelta,fmtDate,fmtDateTime,daysLeft,orderStatusLabel,orderPending,clock,projectedEnd,yuan} from '../../src/App/views/membershipModel';
import yue from '../../src/assets/pet/body-base.png';
import {backend,answer} from 'review-fixtures';
import {activate,now} from './demo';

export function useProposed(){
  const [on,set]=useState(document.documentElement.dataset.review==='new');
  useEffect(()=>{
    function toggle(e:MessageEvent){
      if(e.source!==parent||!['new','old'].includes(e.data))return;
      document.documentElement.dataset.review=e.data;set(e.data==='new');
    }
    window.addEventListener('message',toggle);return ()=>window.removeEventListener('message',toggle);
  },[]);
  return on;
}
const emblem=(tier:string)=>[Cloud,Leaf,Crown,Gem,Sparkles][tierRank(tier)]??Medal;
function Panorama(){
  return <div className="ma-art" aria-hidden="true">
    <svg viewBox="0 0 760 200" preserveAspectRatio="xMaxYMid slice">
      <defs>
        <linearGradient id="ridge" x2="0" y2="1"><stop stopColor="var(--mount)"/><stop offset="1" stopColor="var(--mist)"/></linearGradient>
        <radialGradient id="halo"><stop stopColor="#fffbe0" stopOpacity=".96"/><stop offset="1" stopColor="#ffe9b6" stopOpacity="0"/></radialGradient>
      </defs>
      <circle fill="url(#halo)" cx="564" cy="102" r="141"/>
      <g fill="none" stroke="var(--gold)" strokeWidth=".8" transform="translate(578 111)">
        {[77,94,99,131].map(r=><circle r={r} key={r} opacity={r>100?.4:.8}/>)}
        {Array.from({length:60},(_,i)=><path key={i} transform={'rotate('+i*6+')'} d={i%5?'M0 -93v4':'M0 -93v11'} strokeWidth={i%5?.9:1.7}/>)}
        <ellipse rx="207" ry="62" transform="rotate(-18)"/><ellipse rx="207" ry="62" transform="rotate(-15)" opacity=".4"/>
      </g>
      <circle cx="578" cy="111" r="75" fill="#fff9da" opacity=".5"/>
      <path fill="url(#ridge)" opacity=".55" d="M190 204L340 157 388 155 450 116 468 123 497 107 531 135 628 108 678 132 751 84 790 109V205Z"/>
      <path fill="url(#ridge)" d="M219 201L337 173 381 168 428 145 475 159 497 147 564 180 671 128 699 137 736 110 770 95V205Z"/>
      <path fill="var(--mount)" opacity=".65" d="M261 201Q352 153 489 176T701 159L770 127V202Z"/>
      {Array.from({length:18},(_,i)=><path key={i} transform={'translate(0 '+i*2.7+')'} d={'M140 207Q300 '+(144+i)+' 460 177T773 '+(132-i*1.6)} fill="none" stroke="var(--shine)" strokeWidth=".8" opacity={1-i*.045}/>)}
      {[[492,50,1],[718,69,.9],[412,113,.65],[669,25,.55],[451,76,.45],[534,113,.48],[743,31,.4],[650,133,.65]].map(([x,y,k])=><path key={x} transform={'translate('+x+' '+y+')scale('+k+')'} d="M0 -10Q1 -1 8 0Q1 1 0 10Q-1 1 -8 0Q-1 -1 0 -10" fill="var(--gold)"/>)}
    </svg><img src={yue} alt=""/>
  </div>;
}
function Count({n}){
  const [v,set]=useState(n);
  useEffect(()=>{
    if(matchMedia('(prefers-reduced-motion:reduce)').matches){set(n);return}
    let id;const start=performance.now();
    function frame(t){const x=Math.max(0,Math.min(1,(t-start)/520));set(Math.round(n*(1-(1-x)**3)));if(x<1)id=requestAnimationFrame(frame)}
    id=requestAnimationFrame(frame);return ()=>cancelAnimationFrame(id);
  },[n]);
  return <b>{v.toLocaleString('en-US')}</b>;
}
function Overview({status:s,effTier:t,select,goTab,expiredHint,source,expiryWillPause}){
  const e=s.entitlements,u=s.usage,a=s.achievements;
  const Icon=emblem(t),legacy=isLegacyTier(t),free=t==='free',end=s.current_period_end,left=daysLeft(end);
  const full=u.cloud_tasks>=e.cloud_tasks,upgrade=tierRank(t)<4&&!legacy;
  const next=free?'plus':['starter','plus','pro','max'][tierRank(t)];
  const metrics=[[CheckCircle2,'累计成功',a.total_success,'次'],[Flame,'连续正常运行',a.streak_days,'天'],[Zap,'今日完成',a.today_done,'次'],[Layers,'托管任务',a.hosted_tasks,'个']];
  const quotas=[[Layers,'云端任务',u.cloud_tasks,e.cloud_tasks],[Users,'云端账号',u.cloud_accounts,e.cloud_accounts],[Monitor,'绑定设备',u.devices,e.devices],[Zap,'今日执行',u.daily_cloud_runs.used,e.daily_cloud_runs]];
  const aiDaily=e.ai_daily_limit||0;const benefits=[[History,'日志留存',e.log_retention_days+' 天'],[Webhook,'Webhook',e.webhook?'已开通':'未包含'],[Copy,'批量创建',e.batch_create?'已开通':'未包含'],...(aiDaily>0?[[Bot,'云端 AI 次数',aiDaily+' 次/日']]:[])];
  return <>
    <section className="ma-hero" data-tier={t} onPointerMove={ev=>{const el=ev.currentTarget;el.style.setProperty('--light',ev.clientX-el.getBoundingClientRect().left+'px')}}>
      <Panorama/>
      <div className="ma-identity"><span className="ma-seal"><Icon size={26}/></span><div><div className="ma-brand">TIMERBOX MEMBER</div>
        <div className="ma-name">{tierName(t)} <span>{legacy?'永久会员':tierSub(t)}</span></div></div>
        <small>{legacy?'长期有效':expiredHint?'已过期':free?'基础权益':source==='register'?'注册赠送':source==='compensation'?'补偿到账':left<=3?'即将到期':'生效中'}</small></div>
      <div className="ma-valid"><CalendarDays size={15}/>{legacy?'历史会员权益长期有效':expiredHint?'Plus 已于 '+fmtDate(end)+' 到期':free?'本地功能不限量 · 可体验云端托管':fmtDate(end)+' 到期 · 剩余 '+left+' 天 · 不自动续费'}</div>
      <div className="ma-line"><button className="ma-main" onClick={()=>select(legacy?t:free?'plus':full&&upgrade?next:t)}>{legacy?'查看权益':expiredHint?'恢复会员':free?firstEligible(s,1)?'首购优惠':'开通会员':full&&upgrade?'扩充额度':'续费会员'}<ChevronRight size={15}/></button>
      {!legacy&&<button className="ma-soft" onClick={()=>upgrade?select(free?'free':next):goTab('orders')}>{upgrade?free?'比较套餐':'升级套餐':'订单记录'}<ArrowUpRight size={14}/></button>}</div>
    </section>
    {(expiredHint||left<=3&&!legacy&&!free||full&&!free||source==='compensation')&&<div className="ma-alert">{expiredHint?'已恢复免费版，超出额度的云端任务暂停，本地任务照常执行。':full?'云端任务已满，可切回本地或升级套餐。':source==='compensation'?'服务故障补偿已到账，有效期已延长 3 天。':'到期后恢复免费版，'+(expiryWillPause||Math.max(0,u.cloud_tasks-1))+' 个超额任务将暂停。'}</div>}
    <div className="ma-title"><h2>云端成果</h2><button onClick={()=>document.querySelector<HTMLButtonElement>('button[title="执行日志"]')?.click()}>执行日志<ChevronRight/></button></div>
    <div className="ma-box ma-four ma-stats">{metrics.map(([I,label,n,unit])=><div key={label}><span><I/>{label}</span><Count n={n}/> {unit}</div>)}</div>
    <div className="ma-title"><h2>额度用量</h2><span>执行次数每日 00:00 重置（北京时间）</span></div>
    <div className="ma-box ma-four ma-usage">{quotas.map(([I,label,n,max])=><div key={label} className={n>=max?'ma-full':''} title={label==='云端账号'?'每条凭据占用一个账号名额':undefined}><span><I/>{label}</span><b>{n}</b> / {max}<i><em style={{width:Math.min(100,n/max*100)+'%'}}/></i>{n>=max?'已满':'剩余 '+(max-n)}</div>)}</div>
    <div className="ma-title"><h2>我的权益</h2><button onClick={()=>select(t)}>全部权益<ChevronRight/></button></div>
    <div className="ma-four ma-perks">{benefits.map(([I,label,v])=><div key={label}><I/><div><strong>{label}</strong>{v}</div></div>)}</div>
  </>;
}
function Plans({plans,status,effTier,chosen,setChosen,buy,busyKey}){
  const [m,period]=useState(1), current=plans.find(p=>p.tier===effTier);
  const p=plans.find(p=>p.tier===chosen)||plans.at(-1),first=firstEligible(status,m),price=q=>periodPriceCents(q,m,first);
  const amount=price(p),saving=p.monthly_price_cents*m-amount,legacy=isLegacyTier(effTier),lower=tierRank(p.tier)<tierRank(effTier);
  const action=legacy?'永久会员无需购买':lower?'暂不支持降级':p.tier==='free'?'当前免费版':p===current?'立即续费':'开通 '+p.name;
  const allRows=[['云端任务','max_tasks'],['云端账号','max_accounts'],['绑定设备','max_devices'],['每日执行','daily_runs'],['日志留存','log_retention_days'],['Webhook','webhook'],['批量创建','batch_create'],['云端 AI 次数','ai_daily_limit']];const rows=allRows.filter(([,k])=>k!=='ai_daily_limit'||plans.some(q=>(q.ai_daily_limit||0)>0));
  const cell=(q,k)=>typeof q[k]==='boolean'?q[k]?<Check aria-label="支持"/>:'—':k==='ai_daily_limit'?q[k]?q[k]+' 次/日':'—':q[k]+(k==='log_retention_days'?' 天':'');
  return <><div className="ma-title ma-billing"><strong>{first?'首次月付专享价':'选择付费周期'}</strong><div className="ma-switch">{PERIODS.map(o=><button key={o.months} aria-pressed={m===o.months} onClick={()=>period(o.months)}>{o.label}{o.discount&&<small>{o.discount}</small>}</button>)}</div></div>
    <div className="ma-levels">{plans.map(q=>{const I=emblem(q.tier);return <button data-tier={q.tier} key={q.tier} aria-pressed={q===p} onClick={()=>setChosen(q.tier)}>
      <span><I/>{q.name}</span>{q.subtitle}{q===current?' · 当前':''}<b>{yuan(price(q)??0)}</b>
    </button>})}</div>
    <div className="ma-summary"><div><strong>{p.subtitle} · {p.tier==='free'?'免费使用':periodOf(m).short+' '+yuan(amount)}</strong>{saving>0&&<small>省 {yuan(saving)}</small>}
    <span>{legacy?'历史权益长期保留':planDelta(p,current)||(!amount?'本地功能不受云端额度限制':'折合 '+yuan(Math.round(amount/m))+' / 月 · 不自动续费')}</span></div>
    <button className="ma-main" disabled={!amount||!!busyKey||legacy||lower||!status.membership_enabled} onClick={()=>buy(p,m)}>{action}{!!amount&&!lower&&!legacy&&<ChevronRight/>}</button></div>
    <table className="ma-box ma-compare"><thead><tr><th>权益对比</th>{plans.map(q=><th key={q.tier} data-pick={q===p}>{q.name}</th>)}</tr></thead><tbody>{rows.map(([label,k])=><tr key={k}><td>{label}</td>{plans.map(q=><td key={q.tier} data-pick={q===p}>{cell(q,k)}</td>)}</tr>)}</tbody></table>
  </>;
}
function Orders({orders,history,setDialog,cancelOrder,appeals}){
  const [filter,set]=useState('all');
  const list=orders.filter(o=>filter==='all'||o.status===filter);
  return <><div className="ma-title"><h2>我的订单</h2><div className="ma-switch">{[['all','全部'],['pending','待支付'],['paid','已支付']].map(([k,l])=><button key={k} aria-pressed={k===filter} onClick={()=>set(k)}>{l}</button>)}</div></div>
    <div className="ma-box ma-list">{!list.length&&<div className="ma-empty">暂无{filter==='all'?'':orderStatusLabel(filter)}订单</div>}
      {list.map(o=><details key={o.order_no}><summary><ReceiptText/><div><strong>{o.tier_name} {o.tier_subtitle} · {o.months} 个月</strong>{fmtDateTime(o.created_at)}</div><strong>{yuan(o.pay_cents)}</strong><span>{orderStatusLabel(o.status)}</span><ChevronDown/></summary>
        <div className="ma-extra">订单号 {o.order_no} · {o.price_kind==='first'?'首购优惠':'标准价'}<div className="ma-line">
         {orderPending(o)&&<><button className="ma-main" onClick={()=>setDialog({kind:'pay',order:o})}>继续支付</button><button onClick={()=>cancelOrder(o.order_no)}>关闭订单</button></>}
         <button onClick={()=>setDialog({kind:'appeal',appeal:{kind:o.status==='paid'?'refund_request':'not_credited',order:o}})}>{o.status==='paid'?'申请退款':'付款未到账'}</button></div></div>
      </details>)}
    </div>
    {appeals.length>0&&<div className="ma-alert">我的申诉 · {appeals.length} 条记录</div>}
    <div className="ma-title"><h2>权益变动</h2><span>购买、赠送与补偿</span></div>
    <div className="ma-box ma-history">{history.length===0&&<div className="ma-empty">暂无权益变动</div>}{history.map(h=><div key={h.id}><span>{fmtDate(h.created_at)}</span><strong>{h.label} · {h.tier_name}</strong><b>+{h.days} 天</b><span>{h.old_end_at>now()&&h.kind==='referral'?fmtDate(h.old_end_at)+' 生效':fmtDate(h.new_end_at)+' 到期'}</span></div>)}</div>
  </>;
}
function Referral({notify}){
  const [data,set]=useState({...backend.referralSummary});const {stats,rule}=data;
  async function copy(text){try{await navigator.clipboard.writeText(text);notify('已复制演示内容')}catch{window.prompt('请手动复制演示内容',text)}}
  return <><section className="ma-hero" data-tier="plus"><Panorama/><div className="ma-brand">TIMERBOX REWARDS</div><h2>邀请好友，赢 {rule.days} 天轻享版</h2>
    <p>好友注册后首次绑定设备或完成一次云端任务即可达成。</p>
    {data.code?<div className="ma-line"><button className="ma-main" onClick={()=>copy(data.link)}><Share2/>复制邀请链接</button><button className="ma-soft" onClick={()=>copy(data.code)}>{data.code}<Copy/></button></div>:<button className="ma-main" onClick={async()=>set(await answer('create_referral_code',{}))}><Gift/>生成邀请码</button>}
    </section>
    <div className="ma-title"><h2>本月奖励</h2>累计获得 {stats.total_reward_days} 天</div>
    <section className="ma-box ma-prizes">{Array.from({length:rule.monthly_limit},(_,i)=><div key={i} data-got={i<stats.rewarded_this_month}><Gift/>+{rule.days} 天<span>{i<stats.rewarded_this_month?'已获得':'待邀请'}</span></div>)}</section>
    <div className="ma-title"><h2>邀请记录</h2><span>已达成 {stats.achieved} 人 · 待达成 {stats.pending} 人</span></div>
    <div className="ma-box ma-history">{!data.relations.length&&<div className="ma-empty">还没有邀请记录</div>}{data.relations.map(r=><div key={r.id}><strong>{r.invitee}</strong><span>{r.status==='pending'?'待达成':r.achievement_by==='device'?'绑定设备':'完成云端任务'}</span><b>{r.reward_start_at?'+7 天':'—'}</b><span>{r.reward_start_at?fmtDate(r.reward_start_at)+' 生效':'等待好友操作'}</span></div>)}</div>
    <details className="ma-rules"><summary>奖励何时生效？</summary>每月最多奖励 5 次，按北京时间计算。已有更高等级会员时，轻享版奖励在高等级会员到期后依次生效。好友仍可享受注册福利。</details></>;
}
function Checkout({dialog,setDialog,status:s,effTier,orderPaid,afterChange,cancelOrder,done}){
  const order=dialog.order, [code,input]=useState(''),[error,fail]=useState(''),[busy,block]=useState(false);
  const [time,tick]=useState(now);
  useEffect(()=>{if(order){const id=setInterval(()=>tick(now()),1000);return ()=>clearInterval(id)}},[order]);
  const tier=order?.tier??(tierRank(effTier)>2?effTier:'plus'),months=order?.months??1;
  const demo='DEMO-'+tier.toUpperCase(),valid=order||code.trim().toUpperCase()===demo;
  const left=order?.expires_at-time, close=()=>setDialog(null),title=order?'确认订单':'兑换会员码';
  const end=projectedEnd(s.current_period_end,months);
  async function submit(){
    block(true);const message=activate(tier,months,order?.order_no);
    if(message){fail(message);block(false);return}
    if(order)await orderPaid(order);else{close();await afterChange()}
    done({tier,end});
  }
  return <BaseDialog className="location-dialog ma-dialog" aria-label={title} onDismiss={close} blocked={busy}><section>
    <div className="ma-title"><h2>{title}</h2><button aria-label="关闭" disabled={busy} onClick={close}><X/></button></div>
    {!order&&<div className="ma-line"><input aria-label="演示兑换码" value={code} placeholder="请输入演示兑换码" onChange={e=>input(e.target.value)}/><button onClick={()=>input(demo)}>填入演示码</button></div>}
    {valid?<div className="ma-quote"><strong>{tierName(tier)} {tierSub(tier)} · {months} 个月</strong>
      {order&&<b>{yuan(order.pay_cents)}</b>}<div>{s.current_period_end>time?fmtDate(s.current_period_end):'今日'} <ArrowRight/> {fmtDate(end)}</div></div>:code&&<span>演示码不匹配，请点击「填入演示码」。</span>}
    {order&&<div className="ma-line"><Clock/>{left>0?'剩余支付时间 '+clock(left):'订单已过期'}</div>}
    {error&&<div role="alert">{error}</div>}<div className="ma-line"><LockKeyhole/>离线演示，不会扣款或变更真实账户。</div>
    <div className="ma-line"><button className="ma-main" disabled={busy||!valid||left<=0} onClick={submit}>{order?'模拟支付成功':'确认兑换'}</button>
      <button disabled={busy} onClick={()=>order?cancelOrder(order.order_no,true):close()}>{order?'关闭订单':'取消'}</button></div>
  </section></BaseDialog>;
}
export default function Club(props){
  const {tab,goTab,openNotices,refreshAll,busyKey,header,unread,dialog,setDialog,effTier,returnTaskName,onReturnTask,error,msg}=props;
  const [chosen,setChosen]=useState(effTier==='free'?'plus':effTier),[success,done]=useState(null);
  const select=t=>{setChosen(t);goTab('plans')};
  const tabs=[['overview','会员概览'],['plans','套餐与权益'],['orders','订单与记录'],['referral','邀请有礼']];
  return <div className="ma">
    <header className="page-head" ref={header}><h1 className="workspace-title">会员中心</h1><div className="ma-line">
      <button className="btn btn-sm btn-ghost" onClick={openNotices}><Bell/>通知{unread>0&&<b>{unread}</b>}</button>
      {!isLegacyTier(effTier)&&<button className="btn btn-sm btn-ghost" onClick={()=>setDialog({kind:'redeem'})}><Ticket/>兑换码</button>}
      <button className="btn btn-sm btn-ghost" title="刷新会员信息" disabled={!!busyKey} onClick={refreshAll}><RefreshCw/></button></div></header>
    <nav aria-label="会员分区">{tabs.map(([k,label])=><button key={k} aria-pressed={tab===k} onClick={()=>goTab(k)}>{label}</button>)}</nav>
    {returnTaskName&&<button onClick={onReturnTask}>返回「{returnTaskName}」</button>}
    {(msg||error)&&<div className="ma-alert" role="status">{error||msg}</div>}
    <div key={tab} className="ma-page">
      {tab==='overview'?<Overview {...props} select={select}/>:tab==='plans'?<Plans {...props} chosen={chosen} setChosen={setChosen}/>:tab==='orders'?<Orders {...props}/>:<Referral {...props}/>}
    </div>
    {['pay','redeem'].includes(dialog?.kind)&&<Checkout {...props} done={result=>{setChosen(result.tier);done(result)}}/>}
    {success&&<BaseDialog className="location-dialog ma-dialog" aria-label="会员已生效" onDismiss={()=>done(null)}><section className="ma-done"><Crown/><h2>{tierName(success.tier)} 会员已生效</h2>有效期至 {fmtDate(success.end)} · 演示数据<button className="ma-main" onClick={()=>{done(null);goTab('overview')}}>查看我的权益</button></section></BaseDialog>}
  </div>;
}
