import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage } from '../../src/agent/localPreferences';
import { ArrowUpRight, Check, RefreshCw, ShieldCheck } from 'lucide-react';
import { resetPetSpots, usePetSpots } from '../../src/agent/petSpots';
import type { ThemeMode } from '../../src/theme';

export const SETTINGS_SECTIONS = [
  { id:'appearance', label:'应用与外观', summary:'启动、主题和通知', items:[['startup','开机启动','登录系统后自动启动 TimerBox'],['theme','界面主题','浅色、深色或跟随系统'],['motion','减少动画','降低界面动效'],['notification','任务通知','任务执行结束后提醒']] },
  { id:'execution', label:'任务执行', summary:'执行间隔与默认行为', items:[['gap','账号执行间隔','设置账号之间的等待时间']] },
  { id:'pet', label:'盒仔玥玥', summary:'模型、陪伴与安全记录', items:[['model','模型配置','查看当前模型和连接状态'],['position','盒仔玥玥位置','恢复默认位置'],['reminders','主动提醒','设置玥玥何时主动联系你'],['quiet','免打扰时段','安排不接收主动提醒的时间'],['history','AI 操作记录','查看本机安全历史和操作结果']] },
  { id:'cloud', label:'云端', summary:'连接、同步与配对', items:[['connection','连接状态','查看设备和账号连接情况'],['server','云端服务器','管理服务器地址和配对信息'],['sync','任务同步','查看云端同步入口']] },
  { id:'about', label:'关于与诊断', summary:'版本、更新和问题排查', items:[['version','软件版本','TimerBox v0.6.0'],['update','软件更新','查看更新状态和版本记录'],['diagnostics','诊断信息','了解本机服务运行情况']] },
] as const;

export type SettingsSectionId = typeof SETTINGS_SECTIONS[number]['id'];
export function Summary({ items }: { items: { label: string; value: string | number; hint: string; action?: () => void }[] }) {
  return <div className="upgrade-summary">{items.map(i => <button key={i.label} className="upgrade-stat" disabled={!i.action} onClick={i.action}><span>{i.label}</span><strong>{i.value}</strong><small>{i.hint}{i.action && <ArrowUpRight size={14}/>}</small></button>)}</div>;
}
type Props = { page: string; navigate: (p: string) => void; notify: (m: string) => void; reduce: boolean; setReduce: (v: boolean) => void; settingsSection: SettingsSectionId; settingsTarget: string; mode: ThemeMode; setMode: (mode: ThemeMode) => void };
export default function UpgradePages({ page, navigate, notify, reduce, setReduce, settingsSection, settingsTarget, mode, setMode }: Props) {
  const [tab, setTab] = useState('概览');
  const [adminTab, setAdminTab] = useState('运营总览');
  const [memberTab, setMemberTab] = useState('当前权益');
  const [busy, setBusy] = useState(false);
  const [synced, setSynced] = useState(false);
  const [notice, setNotice] = useState(true);
  const [query, setQuery] = useState('');
  const [code, setCode] = useState('');
  const [redeemed, setRedeemed] = useState(false);
  const [reviewed, setReviewed] = useState(false);
  const [autostart, setAutostart] = useState(true);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  useEffect(() => subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences())), []);
  const { proactiveReminders: proactive, doNotDisturb } = prefs;
  const quiet = doNotDisturb.enabled;
  const [gap, setGap] = useState('15');
  const customPages = Object.keys(usePetSpots()).length;
  const [settingsSaved, setSettingsSaved] = useState('');
  const settingsRoot = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!settingsTarget) return;
    const target = settingsRoot.current?.querySelector<HTMLElement>(`[data-setting-id="${CSS.escape(settingsTarget)}"]`);
    if (!target) return;
    target.tabIndex = -1;
    target.focus({ preventScroll:true });
    target.scrollIntoView({ block:'center', behavior:reduce ? 'auto' : 'smooth' });
    target.dataset.located = 'true';
    const timer = window.setTimeout(() => { delete target.dataset.located; }, 2400);
    return () => { window.clearTimeout(timer); delete target.dataset.located; };
  }, [settingsSection, settingsTarget]);
  if (!['cloud','membership','admin','settings'].includes(page)) return null;
  const tabs = (labels: string[], selected: string, select: (v: string) => void) => <div className="upgrade-tabs" role="group" aria-label="页面分区">{labels.map(l => <button key={l} aria-pressed={l === selected} onClick={() => select(l)}>{l}</button>)}</div>;
  const empty = (heading: string, description: string) => <div className="upgrade-empty"><ShieldCheck size={30}/><h3>{heading}</h3><p>{description}</p></div>;
  const detail = (labels: string[]) => labels.map(l => <details key={l}><summary>{l}</summary><p>未获取服务端数据。这里展示升级后的信息组织，真实规则以正式软件为准。</p></details>);
  const settingRow = (id: string, label: string, description: string, control: ReactNode) => <div className="upgrade-setting settings-item" id={'setting-' + id} data-setting-id={id} key={id}><div><strong>{label}</strong><p>{description}</p></div>{control}</div>;
  return <section className={'upgrade-page' + (page === 'settings' ? ' upgrade-page-settings' : '')}>
  {page === 'cloud' && <>
    <div className="upgrade-connection"><span className="upgrade-dot"/><strong>演示设备已连接</strong><span>Windows · 当前设备</span><small>{synced ? '刚刚完成演示同步' : '演示数据 · 未连接真实服务器'}</small><button onClick={() => navigate('membership')}>免费版 · 查看权益 <ArrowUpRight size={14}/></button><button disabled={busy} onClick={() => { setBusy(true); window.setTimeout(() => { setBusy(false); setSynced(true); notify('演示同步完成'); },600); }}><RefreshCw size={14}/>{busy ? '同步中…' : '同步状态'}</button></div>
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
  {page === 'settings' && <div className="settings-content upgrade-panel" ref={settingsRoot} aria-label={SETTINGS_SECTIONS.find(s => s.id === settingsSection)?.label}>
    {settingsSection === 'appearance' && <>{settingRow('startup','开机启动','登录系统后自动启动 TimerBox',<button className="upgrade-toggle" role="switch" aria-label="开机启动" aria-checked={autostart} onClick={() => { setAutostart(v => !v); setSettingsSaved('启动选项已保存'); }}>{autostart ? '已开启' : '已关闭'}</button>)}<div className="settings-item settings-theme-row" id="setting-theme" data-setting-id="theme"><div><strong>界面主题</strong><p>选择你偏好的明暗显示方式</p></div><div className="settings-theme-options" role="group" aria-label="界面主题">{(['light','dark','system'] as ThemeMode[]).map(value => <button key={value} aria-pressed={mode === value} onClick={() => { setMode(value); setSettingsSaved('主题已更新'); }}>{value === 'light' ? '浅色' : value === 'dark' ? '深色' : '跟随系统'}</button>)}</div></div>{settingRow('motion','减少动画','降低页面和面板的过渡效果',<button className="upgrade-toggle" role="switch" aria-label="减少动画" aria-checked={reduce} onClick={() => { setReduce(!reduce); setSettingsSaved('动画偏好已保存'); }}>{reduce ? '已开启' : '已关闭'}</button>)}{settingRow('notification','任务通知','任务结束或需要处理时提醒你',<button className="upgrade-toggle" role="switch" aria-label="任务通知" aria-checked={notice} onClick={() => { setNotice(v => !v); setSettingsSaved('通知偏好已保存'); }}>{notice ? '已开启' : '已关闭'}</button>)}</>}
    {settingsSection === 'execution' && <>{settingRow('gap','账号执行间隔','两次账号执行之间的等待时间',<label className="settings-unit"><select aria-label="账号执行间隔" value={gap} onChange={e => { setGap(e.target.value); setSettingsSaved('执行间隔已保存'); }}><option value="15">15 秒</option><option value="30">30 秒</option><option value="60">60 秒</option></select></label>)}<div className="settings-note">间隔较长时可减少连续请求；具体任务计划仍可在任务编辑页单独调整。</div></>}
    {settingsSection === 'pet' && <>{settingRow('model','当前模型','本地规则 · 演示数据',<button className="btn btn-ghost btn-sm" onClick={() => setSettingsSaved('模型设置入口已打开')}>模型设置</button>)}
      {settingRow('position','盒仔玥玥位置',customPages ? '已自定义 ' + customPages + ' 个页面，恢复后玥玥会回到计划卡和其他页面的默认位置。' : '当前所有页面都使用默认位置。',
        <button className="btn btn-ghost btn-sm" disabled={!customPages} onClick={() => { resetPetSpots(); setSettingsSaved('已恢复默认位置'); }}>恢复默认位置</button>)}
      {settingRow('reminders','主动提醒','玥玥只在你空闲且有待处理事项时提醒',<button className="upgrade-toggle" role="switch" aria-label="主动提醒" aria-checked={proactive} onClick={() => { saveLocalPreferences({ proactiveReminders: !proactive }); setSettingsSaved('提醒偏好已保存'); }}>{proactive ? '已开启' : '已关闭'}</button>)}{settingRow('quiet','免打扰时段','本机时间 ' + doNotDisturb.startHour + ':00 至 ' + doNotDisturb.endHour + ':00 隐藏主动提醒',<button className="upgrade-toggle" role="switch" aria-label="开启免打扰" aria-checked={quiet} onClick={() => { saveLocalPreferences({ doNotDisturb: { ...doNotDisturb, enabled: !quiet } }); setSettingsSaved('免打扰偏好已保存'); }}>{quiet ? '已开启' : '已关闭'}</button>)}{settingRow('history','AI 操作记录','查看本机保留的操作摘要和结果',<button className="btn btn-ghost btn-sm" onClick={() => setSettingsSaved('当前没有待处理的 AI 操作记录')}>查看记录</button>)}</>}
    {settingsSection === 'cloud' && <>{settingRow('connection','连接状态','演示设备已连接 · 未连接真实服务器',<span className="upgrade-badge">演示状态</span>)}{settingRow('server','服务器与配对','管理云端地址、账号和设备配对',<button className="btn btn-ghost btn-sm" onClick={() => navigate('cloud')}>打开云端中心</button>)}{settingRow('sync','任务同步','查看设备同步和云端执行状态',<button className="btn btn-ghost btn-sm" onClick={() => navigate('cloud')}>管理同步</button>)}</>}
    {settingsSection === 'about' && <>{settingRow('version','软件版本','TimerBox v0.6.0',<span className="upgrade-badge">当前版本</span>)}{settingRow('update','软件更新','更新状态和版本信息放在侧栏设置入口下方',<button className="btn btn-ghost btn-sm" onClick={() => setSettingsSaved('当前显示的是设计稿更新状态')}>查看更新状态</button>)}{settingRow('diagnostics','本机服务','本地任务服务运行正常',<span className="settings-health"><i/>运行正常</span>)}</>}
    {settingsSaved && <p className="upgrade-saved" role="status"><Check size={15}/>{settingsSaved} · 仅影响当前设计稿</p>}
  </div>}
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
