import { useState } from 'react';
import { ArrowUpRight, Check, RefreshCw, ShieldCheck } from 'lucide-react';
export function Summary({ items }: { items: { label: string; value: string | number; hint: string; action?: () => void }[] }) {
  return <div className="upgrade-summary">{items.map(i => <button key={i.label} className="upgrade-stat" disabled={!i.action} onClick={i.action}><span>{i.label}</span><strong>{i.value}</strong><small>{i.hint}{i.action && <ArrowUpRight size={14}/>}</small></button>)}</div>;
}
type Props = { page: string; navigate: (p: string) => void; notify: (m: string) => void; reduce: boolean; setReduce: (v: boolean) => void };
export default function UpgradePages({ page, navigate, notify, reduce, setReduce }: Props) {
  const [tab, setTab] = useState('概览');
  const [adminTab, setAdminTab] = useState('运营总览');
  const [settingsTab, setSettingsTab] = useState('常用');
  const [memberTab, setMemberTab] = useState('当前权益');
  const [busy, setBusy] = useState(false);
  const [synced, setSynced] = useState(false);
  const [notice, setNotice] = useState(true);
  const [saved, setSaved] = useState(false);
  const [query, setQuery] = useState('');
  const [code, setCode] = useState('');
  const [redeemed, setRedeemed] = useState(false);
  const [reviewed, setReviewed] = useState(false);
  const titles: Record<string,string[]> = { cloud:['云端中心','任务、设备与执行状态，集中在一个地方。'],membership:['会员中心','当前权益、额度和订单，按需要查看。'],admin:['管理工作台','先处理异常，再进入具体业务。'],settings:['设置','常用选项集中管理，修改后就地确认。'] };
  const title = titles[page];
  if (!title) return null;
  const tabs = (labels: string[], selected: string, select: (v: string) => void) => <div className="upgrade-tabs" role="group" aria-label="页面分区">{labels.map(l => <button key={l} aria-pressed={l === selected} onClick={() => select(l)}>{l}</button>)}</div>;
  const empty = (heading: string, description: string) => <div className="upgrade-empty"><ShieldCheck size={30}/><h3>{heading}</h3><p>{description}</p></div>;
  const detail = (labels: string[]) => labels.map(l => <details key={l}><summary>{l}</summary><p>未获取服务端数据。这里展示升级后的信息组织，真实规则以正式软件为准。</p></details>);
  return <section className="upgrade-page"><div className="upgrade-head"><div><span className="upgrade-eyebrow">TimerBox · {page === 'admin' ? '管理端演示' : '工作空间'}</span><h1>{title[0]}</h1><p>{title[1]}</p></div>{page === 'cloud' ? <button className="btn btn-primary" disabled={busy} onClick={() => { setBusy(true); window.setTimeout(() => { setBusy(false); setSynced(true); notify('演示同步完成'); },600); }}><RefreshCw size={16}/>{busy ? '同步中…' : '同步状态'}</button> : page === 'membership' ? <button className="btn btn-ghost" onClick={() => navigate('cloud')}>返回云端</button> : <span className="upgrade-badge">仅本地预览</span>}</div>
  {page === 'cloud' && <>
    <div className="upgrade-connection"><span className="upgrade-dot"/><strong>演示设备已连接</strong><span>Windows · 当前设备</span><small>{synced ? '刚刚完成演示同步' : '演示数据 · 未连接真实服务器'}</small><button onClick={() => navigate('membership')}>免费版 · 查看权益 <ArrowUpRight size={14}/></button></div>
    {tabs(['概览','任务','设备','执行记录','云端作业','管理'],tab,setTab)}
    {tab === '概览' ? <><Summary items={[{label:'云端任务',value:0,hint:'查看云端任务',action:() => setTab('任务')},{label:'在线设备',value:1,hint:'查看设备状态',action:() => setTab('设备')},{label:'今日用量',value:'未获取',hint:'额度以服务器为准'},{label:'待处理异常',value:0,hint:'当前演示没有异常'}]}/><div className="upgrade-two"><div className="upgrade-panel"><h2>把适合的任务交给云端</h2><p>云端接管后，可以关闭电脑。任务执行位置在任务编辑页管理。</p><button className="btn btn-ghost" onClick={() => navigate('plan')}>前往任务计划 <ArrowUpRight size={15}/></button></div><div className="upgrade-panel"><h2>会员权益一目了然</h2><p>免费版 · 无自动扣款</p><p>额度、兑换码和订单进度集中查看。</p><button className="btn btn-ghost" onClick={() => navigate('membership')}>打开会员中心</button></div></div></> :
    tab === '任务' ? <div className="upgrade-panel">{empty('暂无云端任务','本地任务照常运行。AgentRouter 云端入口保持隐藏。')}<button className="btn btn-ghost" onClick={() => navigate('plan')}>管理本地任务</button></div> :
    tab === '设备' ? <div className="upgrade-panel"><h2>已连接设备</h2><div className="upgrade-setting"><div><strong>当前 Windows 设备</strong><p>在线 · 演示设备</p></div><span className="upgrade-badge">当前设备</span></div></div> :
    tab === '管理' ? <div className="upgrade-panel"><h2>管理工作台</h2><p>运营总览、用户会员、订单资金和审计统一管理。</p><button className="btn btn-primary" onClick={() => navigate('admin')}>进入管理端演示</button></div> :
    empty('暂无' + tab,'完成云端执行后，结果和处理入口会出现在这里。')}
  </>}
  {page === 'membership' && <>
    <div className="upgrade-member"><div><span className="upgrade-eyebrow">当前套餐 · 演示</span><h2>免费版 <span>本地任务照常运行</span></h2><p>无自动扣款 · 本地功能不受会员到期影响</p></div><ShieldCheck size={46}/></div>
    <Summary items={[{label:'云端额度',value:'待获取',hint:'尚未读取服务端配置'},{label:'已连接设备',value:1,hint:'当前为演示设备'},{label:'需要处理',value:0,hint:'没有待保留任务'}]}/>
    {tabs(['当前权益','套餐比较','订单与通知'],memberTab,setMemberTab)}
    {memberTab === '当前权益' ? <div className="upgrade-two"><div className="upgrade-panel"><h2>兑换会员码</h2><p>体验填写、验证与完成反馈。</p><form onSubmit={e => { e.preventDefault(); if(code.trim()) { setRedeemed(true); notify('演示兑换成功，未变更真实会员'); } }}><label className="field"><span>演示兑换码</span><input required value={code} placeholder="输入任意演示码" onChange={e => { setCode(e.target.value); setRedeemed(false); }}/></label><button className="btn btn-primary">演示兑换</button></form>{redeemed && <p className="upgrade-saved" role="status"><Check size={15}/>兑换成功 · 仅交互预览</p>}</div><div className="upgrade-panel"><h2>权益明细</h2>{detail(['权益来源','待生效区间','推荐有礼'])}</div></div> :
    memberTab === '套餐比较' ? <div className="upgrade-panel"><h2>按需要选择云端能力</h2><table><thead><tr><th>能力</th><th>免费版 · 当前</th><th>付费会员</th></tr></thead><tbody><tr><td>本地任务</td><td>可用</td><td>可用</td></tr><tr><td>云端额度</td><td>待获取</td><td>待获取</td></tr><tr><td>价格与有效期</td><td>免费</td><td>以服务端为准</td></tr></tbody></table><p>未连接服务端，不展示虚构价格和购买入口。</p></div> : empty('暂无订单与通知','支付进度、会员变更与到期提醒在此集中展示。')}
  </>}
  {page === 'settings' && <div className="upgrade-split"><aside>{['常用','执行','云端','AI 管家与诊断'].map(l => <button key={l} aria-pressed={settingsTab === l} onClick={() => setSettingsTab(l)}>{l}</button>)}</aside><div className="upgrade-panel"><h2>{settingsTab}</h2>
    {settingsTab === '常用' ? <>{[{label:'任务完成通知',value:notice,action:() => setNotice(!notice),hint:'执行结束后在应用内提醒'},{label:'减少动画',value:reduce,action:() => setReduce(!reduce),hint:'关闭页面与抽屉的非必要过渡'}].map(i => <div className="upgrade-setting" key={i.label}><div><strong>{i.label}</strong><p>{i.hint}</p></div><button className="upgrade-toggle" role="switch" aria-label={i.label} aria-checked={i.value} onClick={() => { i.action(); setSaved(true); }}>{i.value ? '已开启' : '已关闭'}</button></div>)}</> :
    settingsTab === '执行' ? <div className="upgrade-setting"><div><strong>账号执行间隔</strong><p>每个账号依次执行</p></div><select aria-label="账号执行间隔" onChange={() => setSaved(true)}><option>15 秒</option><option>30 秒</option><option>60 秒</option></select></div> :
    settingsTab === '云端' ? <div className="upgrade-setting"><div><strong>演示设备已连接</strong><p>真实服务器连接未启用</p></div><button className="btn btn-ghost" onClick={() => navigate('cloud')}>管理云端</button></div> : <><p>盒仔玥玥 · 本地演示运行时</p>{detail(['模型配置','版本信息','诊断信息'])}</>}
    {saved && <p className="upgrade-saved" role="status"><Check size={15}/>已保存 · 仅影响当前设计稿</p>}
  </div></div>}
  {page === 'admin' && <>
    {tabs(['运营总览','用户与会员','订单与资金','运营工具','系统设置','安全审计'],adminTab,setAdminTab)}
    {adminTab === '运营总览' ? <><Summary items={[{label:'待核对订单',value:reviewed ? 0 : 1,hint:'进入订单与资金',action:() => setAdminTab('订单与资金')},{label:'执行失败',value:0,hint:'当前无异常'},{label:'服务状态',value:'正常',hint:'演示状态，未连接监控'}]}/><div className="upgrade-panel"><h2>待办事项</h2><div className="upgrade-setting"><div><strong>{reviewed ? '订单核对已完成' : '1 笔订单需要核对'}</strong><p>核对付款与订单信息，再确认权益</p></div><button className="btn btn-ghost" onClick={() => setAdminTab('订单与资金')}>查看订单</button></div></div></> :
    adminTab === '用户与会员' ? <div className="upgrade-panel"><h2>用户与会员</h2><input aria-label="搜索管理用户" placeholder="搜索演示用户" value={query} onChange={e => setQuery(e.target.value)}/>{'演示用户'.includes(query) ? <div className="upgrade-setting"><div><strong>演示用户</strong><p>免费版 · 已连接 1 台设备</p></div><button className="btn btn-ghost" onClick={() => navigate('membership')}>查看权益</button></div> : empty('没有匹配用户','尝试其他关键词。')}</div> :
    adminTab === '订单与资金' ? <div className="upgrade-panel"><h2>待核对订单</h2><div className="upgrade-setting"><div><strong>DEMO-001</strong><p>{reviewed ? '已核对 · 未产生真实权益' : '演示付款记录 · 等待人工核对'}</p></div><button className="btn btn-primary" disabled={reviewed} onClick={() => { setReviewed(true); notify('演示核对已完成'); }}>{reviewed ? '已核对' : '演示确认核对'}</button></div></div> :
    adminTab === '安全审计' ? <div className="upgrade-panel"><h2>变更记录</h2><p>{reviewed ? '当前会话 · 演示管理员 · 核对 DEMO-001' : '当前会话暂无管理变更'}</p></div> :
    <div className="upgrade-panel"><h2>{adminTab}</h2>{detail(adminTab === '运营工具' ? ['兑换码','批次赠送','推荐规则','故障补偿'] : ['注册方式','会员开关','统一时区','站点配额'])}</div>}
  </>}
  </section>;
}
