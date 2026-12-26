import { ArrowLeft, Search, X, SlidersHorizontal, Timer, Sparkles, Cloud, Info } from "lucide-react";
import { useRef, useState } from "react";

export const SETTINGS_CATEGORIES = [
  { id:'appearance', label:'应用与外观', summary:'启动、主题和通知', items:[['startup','开机启动','登录系统后开机自启动与托盘'],['theme','界面主题','浅色、深色或跟随系统'],['sky','山谷光线','计划与执行回放的天空，跟随本地时间、晨光、暖阳、晚霞或星夜'],['motion','减少动画','降低界面动效'],['notification','任务通知','发送测试通知、系统通知权限']] },
  { id:'execution', label:'任务执行', summary:'账号之间的等待时间', items:[['gap','账号执行间隔','设置账号之间的等待时间']] },
  { id:'pet', label:'盒仔玥玥', summary:'模型、陪伴与安全记录', items:[['model','模型配置','模型服务地址'],['key','API Key','模型密钥'],['timeout','模型超时','模型等待时间'],['companion','陪伴模式','动作预览、自主走动、活动范围、悬浮位置与空闲休息'],['petSize','人物大小','玥玥 尺寸 缩放 小巧 标准 大号'],['reminders','主动提醒','设置玥玥何时主动联系你'],['quiet','免打扰时段','安排不接收主动提醒的时间'],['history','AI 操作记录','查看本机安全历史和操作结果']] },
  { id:'cloud', label:'云端', summary:'连接、同步与配对', items:[['connection','连接状态','查看设备和账号连接情况'],['server','云端服务器','管理服务器地址'],['pair','设备配对','输入配对码'],['sync','任务同步','查看云端同步入口']] },
  { id:'about', label:'关于与诊断', summary:'版本、更新和问题排查', items:[['version','软件版本','TimerBox 版本与更新历史'],['update','软件更新','检查更新和版本记录'],['preload','自动预下载更新','后台下载安装包'],['diagnostics','诊断信息','导出诊断、打开日志文件']] },
] as const;

type Category = typeof SETTINGS_CATEGORIES[number];
export type SettingsCategory = Category["id"];
export interface SettingsLocation { target: Category["items"][number][0] }
const icons = { appearance: SlidersHorizontal, execution: Timer, pet: Sparkles, cloud: Cloud, about: Info };

interface Props {
  category: SettingsCategory;
  collapsed: boolean;
  onExpand: () => void;
  onBack: () => void;
  onSelect: (category: SettingsCategory, target?: SettingsLocation["target"]) => void;
}

export default function SettingsDirectory({ category, collapsed, onExpand, onBack, onSelect }: Props) {
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const filter = collapsed ? "" : query.trim().toLowerCase();
  // 回车直达首项。分类简介只作兜底，否则“主题”会先跳到同组的开机启动。
  const matches = SETTINGS_CATEGORIES.flatMap(({ id, label, summary, items }) =>
    items.map(([target, name, description]) => ({ id, label, name, target,
      rank: [name, description, label, summary].findIndex(text => text.toLowerCase().includes(filter)),
    }))).filter(item => item.rank >= 0).sort((a, b) => a.rank - b.rank);
  const results = matches[0]?.rank < 2 ? matches.filter(item => item.rank < 2) : matches;

  return <div className="settings-sidebar-mode">
    <button className="settings-back" onClick={onBack} aria-label="返回工作区" title="返回工作区">
      <ArrowLeft size={17} /><span>返回工作区</span>
    </button>
    {collapsed ? <button className="settings-search-collapsed" aria-label="搜索设置" title="搜索设置" onClick={() => {
      onExpand();
      requestAnimationFrame(() => input.current?.focus());
    }}><Search size={17} /></button> : <div className="settings-search">
      <Search size={15} />
      <input ref={input} aria-label="搜索设置" type="search" placeholder="搜索设置…" value={query}
        onChange={event => setQuery(event.target.value)} onKeyDown={event => {
          if (event.key === "Enter" && !event.nativeEvent.isComposing && filter && results.length) {
            // 焦点会移到找到的按钮，阻止同一次回车继续触发按钮的默认动作。
            event.preventDefault();
            onSelect(results[0].id, results[0].target);
          }
        }} />
      {query && <button aria-label="清空设置搜索" onClick={() => { setQuery(""); input.current?.focus(); }}><X size={12} /></button>}
    </div>}
    <nav className="settings-directory" aria-label="设置目录">
      {!filter ? SETTINGS_CATEGORIES.map(({ id, label, summary }) => {
        const Icon = icons[id];
        return <button key={id} className="settings-directory-item" aria-current={category === id ? "page" : undefined}
          aria-label={label} title={label} onClick={() => { setQuery(""); onSelect(id); }}>
          <Icon size={17} /><span>{label}</span><small aria-hidden="true">{summary}</small>
        </button>;
      }) : results.map(({ id, target, label, name }) => (
        <button key={target} className="settings-directory-item settings-search-result" aria-label={"搜索结果：" + name}
          onClick={() => onSelect(id, target)}><Search size={15} /><span>{name}</span><small>{label}</small></button>
      ))}
      {!matches.length && <p className="settings-search-empty" role="status">没有匹配项，试试“主题”或“免打扰”。</p>}
    </nav>
  </div>;
}
