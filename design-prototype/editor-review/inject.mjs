// Only the preview entry imports these replacements. Keep the desktop app and commands intact.
function swap(source,from,to){
  if(!source.includes(from)) throw Error('Review integration changed: '+from);
  return source.replace(from,to);
}
export function inject(name,source){
  if(name==='App/views/TaskCreateModal.tsx')return swap(swap(source,'upgrading = false,','upgrading = false, reviewAdd,'),'useState<Page | null>(null)', 'useState<Page | null>(reviewAdd?"add":null)');
  if(name==='App.tsx') return swap(swap(source,'}{service}', '}演示数据 · {service}'), 'const refreshed = await data.refreshConfig();','await Promise.all([data.refreshStatus(),data.refreshLogs()]); const refreshed = await data.refreshConfig();');
  if(name==='ScheduleOverview.tsx'&&!source.includes('export function Scenery()')) return swap(source,'function Scenery()', 'export function Scenery()');
  if(name!=='App/views/PlanView.tsx') return source;
  return 'import EditorReview from "../../../design-prototype/editor-review/Editor";\n'+swap(source,'{showAddTask && (',
    `<EditorReview {...{active, tasks, logs, accounts, onReload, cloud, reset, onNotify, taskPreset, onCloseAddTask, templates, onTemplates, newCheckin, onNewCheckin, onAddTask, onCreateCheckin, checkinForm}}
      creating={showAddTask && !newCheckin} closeReceipt={()=>setSelected(null)} />
    {showAddTask && newCheckin && (`);
}
export function native(source){
  const start=source.indexOf('    const dates=t.schedule');
  const end=source.indexOf('  backend.status.tasks',start);
  if(start<0||end<start)throw Error('Review schedule fixture changed');
  return 'import {previewSchedule} from "../../src/timeEditor";\n'+source.slice(0,start)+`
    const now=new Date();
    const slot=t.enabled && previewSchedule(t.schedule,now);
    const date=new Date(now);
    if(slot){
      const [h,m]=slot.time.split(':').map(Number);
      date.setHours(h,m,0,0);
      while(date<=now||!t.schedule.weekdays.includes(date.getDay())) date.setDate(date.getDate()+1);
    }
    return {task_id:t.id,has_retry:false,next_run_at:slot?+date/1000:null,next_run:slot?slot.day+' '+slot.time:''};
  });
  `+source.slice(end)+`
  backend.config.accounts.push({id:'acc-2',user:'18600008621',enabled:true,password:''});
  export {sync,record};`;
}
