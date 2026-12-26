import { ArrowLeft, Search, X, SlidersHorizontal, BrainCircuit, Sparkles, Cloud, Info } from "lucide-react";
import { useRef, useState } from "react";

export const SETTINGS_CATEGORIES = [
  { id: "general", label: "通用", items: [
    ["startup", "开机自启动", "启动与托盘 登录系统 自动启动"],
    ["notification", "本机任务异常通知", "任务通知 发送测试通知 系统通知权限 失败提醒"],
    ["gap", "账号执行间隔", "任务执行 任务内账号间隔 等待时间"],
    ["theme", "界面主题", "应用与外观 浅色 深色 跟随系统"],
    ["sky", "山谷光线", "计划 执行回放 天空 跟随本地时间 晨光 暖阳 晚霞 星夜"],
    ["motion", "减少动画", "界面动效"],
  ] },
  { id: "pet", label: "玥玥陪伴", items: [
    ["companion", "陪伴模式", "盒仔玥玥 动作预览 安静 自然 活泼"],
    ["petSize", "人物大小", "玥玥 尺寸 缩放 小巧 标准 大号"],
    ["walk", "自主走动", "走路 散步"], ["area", "活动范围", "窗口 山谷"], ["sleep", "空闲后休息", "睡觉"],
    ["float", "悬浮显示", "在其他页面悬浮显示"], ["fixed", "固定当前位置", "悬浮位置 恢复默认位置 拖动"],
    ["reminders", "主动提醒", "陪伴提醒"], ["quiet", "免打扰时段", "勿扰 静音"],
  ] },
  { id: "ai", label: "AI 与隐私", items: [
    ["service", "模型服务", "官方 AI 测试模型 每日额度"], ["send", "发送任务描述", "隐私 本地规则 数据"],
    ["model", "自定义模型", "模型配置 模型服务地址 自定义服务"], ["key", "API Key", "模型密钥"],
    ["timeout", "模型超时", "模型等待时间"], ["safe", "本机安全历史", "清除记录"], ["history", "AI 操作记录", "操作结果"],
  ] },
  { id: "cloud", label: "云端连接", items: [
    ["connection", "连接状态", "设备 账号 登录 云端中心"], ["server", "云端服务器", "服务器地址 云端版本 测试连接"],
    ["pair", "设备配对", "配对码"], ["sync", "任务同步", "同步任务计划"],
  ] },
  { id: "about", label: "关于与更新", items: [
    ["version", "软件版本", "TimerBox 更新历史"], ["update", "软件更新", "检查更新"],
    ["preload", "自动预下载更新", "后台下载安装包"], ["diagnostics", "诊断日志", "关于与诊断 导出诊断 打开日志文件"],
  ] },
] as const;

type Category = typeof SETTINGS_CATEGORIES[number];
export type SettingsCategory = Category["id"];
export interface SettingsLocation { target: Category["items"][number][0] }
const icons = { general: SlidersHorizontal, ai: BrainCircuit, pet: Sparkles, cloud: Cloud, about: Info };
const shortLabels = { general: "通用", ai: "AI", pet: "陪伴", cloud: "云端", about: "关于" };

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
  // 回车直达首项。分类名称只作兜底，否则“主题”会先跳到同组的开机启动。
  const matches = SETTINGS_CATEGORIES.flatMap(({ id, label, items }) =>
    items.map(([target, name, description]) => ({ id, label, name, target,
      rank: [name, description, label].findIndex(text => text.toLowerCase().includes(filter)),
    }))).filter(item => item.rank >= 0).sort((a, b) => a.rank - b.rank);
  const results = matches[0]?.rank < 2 ? matches.filter(item => item.rank < 2) : matches;

  return <div className="settings-sidebar-mode">
    <button className="settings-back" onClick={onBack} aria-label="返回工作区">
      <ArrowLeft size={17} /><span>返回工作区</span>
    </button>
    {collapsed ? <button className="settings-search-collapsed" aria-label="搜索设置" onClick={() => {
      onExpand();
      requestAnimationFrame(() => input.current?.focus());
    }}><Search size={17} /></button> : <div className="settings-search">
      <Search size={15} />
      <input ref={input} aria-label="搜索设置" type="search" placeholder="搜索设置" value={query}
        onChange={event => setQuery(event.target.value)} onKeyDown={event => {
          if (event.key === "Escape") setQuery("");
          if (event.key === "Enter" && !event.nativeEvent.isComposing && filter && results.length) {
            // 焦点会移到找到的按钮，阻止同一次回车继续触发按钮的默认动作。
            event.preventDefault();
            onSelect(results[0].id, results[0].target);
            setQuery("");
          }
        }} />
      {query && <button aria-label="清空设置搜索" onClick={() => { setQuery(""); input.current?.focus(); }}><X size={12} /></button>}
    </div>}
    <nav className="settings-directory" aria-label="设置目录">
      {!filter ? SETTINGS_CATEGORIES.map(({ id, label }) => {
        const Icon = icons[id];
        return <button key={id} className="settings-directory-item" aria-current={category === id ? "page" : undefined}
          aria-label={label} onClick={() => { setQuery(""); onSelect(id); }}>
          <Icon size={17} /><span>{collapsed ? shortLabels[id] : label}</span>
        </button>;
      }) : results.map(({ id, target, label, name }) => (
        <button key={target} className="settings-directory-item settings-search-result" aria-label={"搜索结果：" + name}
          onClick={() => { setQuery(""); onSelect(id, target); }}><Search size={15} /><span>{name}</span><small>{label}</small></button>
      ))}
      {!matches.length && <p className="settings-search-empty" role="status">没有匹配项，试试“主题”或“免打扰”。</p>}
    </nav>
  </div>;
}
