import {backend} from 'review-fixtures';
import plans from '../cc-review/plans.json';
import {firstEligible,periodPriceCents,projectedEnd,tierName,tierSub,tierRank,fmtDate} from '../../src/App/views/membershipModel';

const day = 86400;
export const now = () => Math.floor(Date.now()/1000);
const plan = (tier:string) => plans.find(p=>p.tier===tier) ?? plans[4];
function assign(tier:string,end:number|null,source:string){
  const p=plan(tier), s=backend.membershipStatus;
  Object.assign(s,{tier,name:tierName(tier),subtitle:tierSub(tier),subscription_tier:tier,subscription_source:source,
    current_period_end:end,entitlements:{cloud_tasks:p.max_tasks,cloud_accounts:p.max_accounts,devices:p.max_devices,
    daily_cloud_runs:p.daily_runs,log_retention_days:p.log_retention_days,webhook:p.webhook,batch_create:p.batch_create,ai_daily_limit:p.ai_daily_limit}});
  s.usage.daily_cloud_runs.limit=p.daily_runs;
  backend.cloudDashboard.membership=s;
  backend.cloudDashboard.cloud_run_quota=s.usage.daily_cloud_runs;
}
function notice(title:string,body:string){
  const page=backend.membershipNotices;
  page.notices.unshift({id:page.notices.length+1,kind:'membership',title,body,read_at:null,created_at:now()});page.unread++;
}
function record(kind:string,label:string,tier:string,created_at:number,days:number,old_end_at:number|null,new_end_at:number){
  const history=backend.membershipHistory;
  history.unshift({id:history.length+1,kind,label,tier,tier_name:tierName(tier),days,old_end_at,new_end_at,created_at});
}
function order(tier:string,months:number,paidAt?:number){
  const p=plan(tier), first=!paidAt && firstEligible(backend.membershipStatus,months);
  const amount=periodPriceCents(p,months,first), created=paidAt||now();
  const row={order_no:'TB'+created+backend.membershipOrders.length,tier,tier_name:p.name,tier_subtitle:p.subtitle,months,channel:'alipay',
    list_price_cents:periodPriceCents(p,months,false),pay_cents:amount,price_kind:first?'first':'regular',status:paidAt?'paid':'pending',
    created_at:created,expires_at:created+900,paid_at:paidAt??null,remaining_seconds:paidAt?0:900};
  backend.membershipOrders.unshift(row);
  return row;
}
export function setup(scene:number){
  const t=now(),s=backend.membershipStatus;
  const tier=['plus','free','starter','pro','max','starter','plus','free','plus','legacy_pro','plus'][scene]||'plus';
  const end=scene===1||scene===9?null:t+day*(scene===6?2:scene===7?-2:scene===10?26:23);
  assign(tier,end,scene===5?'grant':scene===9?'legacy':scene===10?'compensation':tier==='free'?null:'purchase');
  s.first_purchase_used=![1,5,9].includes(scene);
  if(scene===5)s.subscription_source_ref='register_gift_demo';
  if(scene===7)s.subscription_tier='plus';
  const u=s.usage;
  u.cloud_tasks=scene===8?15:tier==='free'?1:3;
  if(tier==='free')backend.config.tasks.filter(task=>task.cloud).slice(1).forEach(task=>task.cloud=false);
  u.daily_cloud_runs.used=12;
  u.daily_cloud_runs.reset_at=(Math.floor((t+28800)/day)+1)*day-28800;
  s.achievements={total_success:1286,streak_days:36,today_done:12,hosted_tasks:u.cloud_tasks};
  backend.membershipOrders=[];backend.membershipHistory=[];backend.membershipNotices={notices:[],unread:0};
  if(end){
    const prior=scene===7?'plus':tier,until=scene===10?end-3*day:end;
    const start=projectedEnd(null,1,t)-t;
    if(scene!==5)order(prior,1,until-start);
    record(scene===5?'grant':'purchase',scene===5?'注册赠送':'购买会员',prior,until-start,Math.round(start/day),null,until);
    if(scene===10)backend.myCompensations=[{batch_id:1,batch_key:'demo',incident_title:'服务故障补偿',tier,tier_name:tierName(tier),days:3,months:0,ends_at:end,notified_at:t-3600,unread:true}];
    if(scene===10)record('compensation','服务故障补偿',tier,t-3600,3,until,end);
    if([5,6,7,10].includes(scene))notice(({5:'注册赠送已到账',6:'会员即将到期',7:'会员已到期',10:'服务故障补偿 · 已赠送 3 天'})[scene],scene===7?'已恢复免费版，超出额度的云端任务将暂停。':tierName(tier)+' 有效期至 '+fmtDate(end));
  }
  const invited=scene===0||scene===3||scene===4;
  const relations=invited?['lin***@example.com','lu***@example.com','bo***@example.com'].map((invitee,i)=>({
    id:i+1,invitee,status:i?'achieved':'pending',achievement_by:['','device','cloud_task'][i],reward_status:i?'granted':'pending',
    reward_tier:'starter',reward_days:7,achieved_at:i?t-i*day:null,reward_start_at:i?end+(2-i)*day*7:null,reward_end_at:i?end+(3-i)*day*7:null
  })):[];
  backend.referralSummary={enabled:true,eligible:true,code:null,link:null,relations,
    rule:{version:'v1',tier:'starter',tier_name:'Starter',days:7,monthly_limit:5,month_timezone:'Asia/Shanghai'},
    stats:invited?{invited:3,pending:1,achieved:2,rewarded:2,rewarded_this_month:2,remaining_this_month:3,total_reward_days:14}:
      {invited:0,pending:0,achieved:0,rewarded:0,rewarded_this_month:0,remaining_this_month:5,total_reward_days:0}};
  for(const r of relations.slice(1).reverse())record('referral','邀请奖励','starter',r.achieved_at,7,r.reward_start_at,r.reward_end_at);
}
export function demoCommand(name:string,args:any){
  if(name==='create_membership_order')return order(args.tier,args.months);
  if(name==='list_membership_orders')for(const o of backend.membershipOrders){
    if(o.status==='pending' && o.expires_at<=now())o.status='expired';
  }
}
export function activate(tier:string,months:number,no?:string){
  const s=backend.membershipStatus;
  if(tierRank(s.tier)<0 || tierRank(s.tier)>tierRank(tier))return '当前权益更高，请重新选择套餐';
  if(no){
    const row=backend.membershipOrders.find(o=>o.order_no===no);
    if(!row||row.status!=='pending'||row.expires_at<=now())return '订单已失效，请重新下单';
    Object.assign(row,{status:'paid',paid_at:now(),remaining_seconds:0});
    s.first_purchase_used=true;
  }else if(backend.membershipHistory.some(h=>h.kind==='code'))return '此演示码已兑换，请重置后再试';
  const old=s.current_period_end, end=projectedEnd(old,months), kind=no?'purchase':'code';
  const title=no?'支付成功':'兑换成功';
  assign(tier,end,kind);
  record(kind,no?'购买会员':'兑换会员',tier,now(),Math.round((end-Math.max(old??0,now()))/day),old,end);
  for(const r of backend.referralSummary.relations)if(r.reward_start_at){
    const h=backend.membershipHistory.find(h=>h.kind==='referral'&&h.new_end_at===r.reward_end_at);
    r.reward_start_at+=end-old;r.reward_end_at+=end-old;
    if(h)Object.assign(h,{old_end_at:r.reward_start_at,new_end_at:r.reward_end_at});
  }
  notice(title,tierName(tier)+' 有效期至 '+fmtDate(end));
}
