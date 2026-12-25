import {CalendarClock,CalendarDays,Cloud,Monitor,Clock3,Check,Undo2} from 'lucide-react';
import {Scenery} from '../../src/ScheduleOverview';
import Yue from '../../src/agent/Yue';
import {weekdayText} from '../../src/WeekdayPicker';
import {planToday,formatRange,parseHhmm24} from '../../src/zeppPlan';
import {Logo} from './Catalog';

export default function Preview({app,d,next,now,changes,restore,plans,error}){
  const hr=Number(next?.time.slice(0,2));
  const period=hr<6||hr>=20?'night':hr>=17?'sunset':hr>=11?'noon':'morning';
  const times=d.schedule.times;
  const steps=app.id==='zepp'&&next&&!error?planToday({settings:d,schedule:d.schedule,now,taskId:d.id}):null;
  const many=plans.length>1;
  const rows=changes.length?changes:many?plans.map(p=>[p.label,p.times.join(' / ')]):steps?steps.slots.map(slot=>[slot.time,slot.skip||(slot.addLo!=null?'+'+formatRange(slot.addLo,slot.addHi):formatRange(slot.lo,slot.hi,slot.exact))]):null;
  const once=d.kind==='manual-checkin';
  const details=app.id==='agentrouter'?'只核对余额与流水，不领取奖励。':app.id==='agentrouter-claim'?'先查流水，未到账再领取。':once?'到点通知你，自行完成签到。':d.kind==='site-checkin'?'在本机浏览器中核对签到流水。':d.cloud?'云端接管计划，电脑关机也能执行。':'请在执行时保持电脑开机、服务运行。';
  const markers=times.filter((t,i)=>i===0||parseHhmm24(t)-parseHhmm24(times[i-1])>180);
  return <aside className="ed-preview">
    <div className="ed-scenery" data-period={period}>
      <Scenery/><div className="ed-pet"><Yue paused={false} portrait/></div>
      <small><CalendarClock size={15}/>{many?'首个账号计划':once?'下次提醒':'下次执行'}</small>
      <strong key={next?.time}>{!d.enabled?'已暂停':next?.time||'--:--'}</strong>
      <span>{!d.enabled?'恢复后按计划执行':next?next.day+' · '+(next.delay?'延迟 0–'+next.delay+' 分钟':'准点'):'请检查执行时间'}</span>
      <div className="ed-axis">{[0,6,12,18,24].map(n=><i key={n} style={{left:n/24*100+'%'}}>{('0'+n).slice(-2)}</i>)}
        {d.enabled&&markers.map((t,i)=><div key={i} title={t} style={{left:parseHhmm24(t)/14.4+'%'}}><Logo app={app} small/></div>)}</div>
    </div>
    <div className="ed-details">
      {rows?<><h4>{changes.length?'本次修改':many?'按账号创建':'预计步数'}{changes.length>0&&<button className="ed-link push" onClick={restore}><Undo2 size={14}/>恢复原设置</button>}</h4>
      {rows.map(([k,v],i)=><div key={i}><span>{k}</span><b>{v}</b></div>)}
      {steps&&!changes.length&&!many&&<p>{d.step_mode==='incremental'?'以已有 0 步估算追加量。':'各时点为目标总步数，不累加。'}</p>}
      {many&&!changes.length&&<p>按账号拆分，跨午夜的时点跳过；全部跨日则沿用原计划。</p>}</>:<>
        <div><span><CalendarDays/>重复</span><b>{weekdayText(d.schedule.weekdays)}</b></div>
        <div><span><Clock3/>执行频率</span><b>每个执行日 {times.length} 次</b></div>
        <div><span>{d.cloud?<Cloud/>:<Monitor/>}执行位置</span><b>{d.cloud?'云端':'本地'}</b></div>
        <p><Check size={15}/>{details}</p></>}
    </div>
  </aside>
}
