import {Plus,X,Clock3} from 'lucide-react';
import {parseTimes} from '../../src/timeEditor';
const pad=n=>String(n).padStart(2,'0');
export default function Times({times,onChange,raw,setRaw}){

  function update(index,part,value){
    const next=[...times];const bits=next[index].split(':');bits[part]=value;next[index]=bits.join(':');onChange(next);
  }
  function add(){
    for(let i=0;i<1440;i++){
      const at=(Number((times.at(-1)||'06:00').slice(0,2))*60+180+i*61)%1440;
      const value=pad(Math.floor(at/60))+':'+pad(at%60);
      if(!times.includes(value)){onChange([...times,value]);return}
    }
  }
  const batch=raw!==null;
  return <section><h4><Clock3/>执行时间<button className="ed-link push" disabled={batch&&!!parseTimes(raw).error} onClick={()=>{if(batch){onChange(parseTimes(raw).times);setRaw(null)}else setRaw(times.join(' '))}}>{batch?'完成':'批量编辑'}</button></h4>
  {batch?<input className="ed-input" autoFocus aria-label="批量编辑时间" placeholder="如 08:30 12:00 21:30" value={raw} onChange={e=>setRaw(e.target.value)}/>:<div className="ed-times">{times.map((t,i)=><div className="ed-time" key={i}>{t.split(':').map((bit,j)=>{
    const max=j?60:24;
    const adjust=n=>update(i,j,pad((Number(bit)+n+max)%max));
    return <span key={j}>{j?':':''}<input aria-label={'时点 '+(i+1)+(j?' 分钟':' 小时')} inputMode="numeric" maxLength={2} value={bit}
      onFocus={e=>e.target.select()} onClick={e=>e.target.select()} onWheel={e=>{if(e.currentTarget===document.activeElement)adjust(e.deltaY<0?1:-1)}}
      onKeyDown={e=>{if(['ArrowDown','ArrowUp'].includes(e.key)){e.preventDefault();adjust(e.key==='ArrowDown'?-1:1)}}}
      onChange={e=>{const n=e.target.value;if(/^\d{0,2}$/.test(n)&&Number(n)<max){update(i,j,n);if(!j&&n.length===2)e.target.parentElement.nextElementSibling.querySelector('input').focus()}}}
      onBlur={e=>{if(e.target.value.length<2)update(i,j,pad(Number(e.target.value)))}}/></span>})}<button aria-label={'删除 '+t} onClick={()=>onChange(times.filter((_,n)=>n!==i))}><X size={13}/></button></div>)}
      <button className="ed-add" onClick={add}><Plus size={14}/>添加</button></div>}
  </section>
}
