import { useEffect, useState, useSyncExternalStore } from "react";
import { Bell, BellOff, ChevronRight, Footprints, MapPin, Moon, PanelsTopLeft, Pin, Play, RotateCcw, X } from "lucide-react";
import BaseDialog from "../BaseDialog";
import SettingRow from "../App/views/SettingRow";
import { loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage, type LocalPreferences } from "./localPreferences";
import { resetPetSpots, usePetSpots } from "./petSpots";
import { customPetPages } from "./petLayout";
import { PET_VIDEOS, petAvatar } from "./petClips";
import PetVideo from "./PetVideo";
import { panelHidden, reducedMotion, subscribe } from "./petStore";
import standing from "../assets/pet/body-base.png";
import "./companionSettings.css";

export const motionGroups = {
  日常: { "idle-loop": "待机", "look-user": "注视", tilt: "歪头", "greet-wave": "招手", "bye-wave": "告别", "hand-suck": "吮手", "roll-play": "打滚", "sit-toy": "玩玩具" },
  走动: { "walk-loop": "踏步", "walk-left": "向左走", "walk-right": "向右走", turn: "转身", jog: "小跑", "sit-down": "坐下", "stand-up": "站起来" },
  休息: { yawn: "打哈欠", "rub-eyes": "揉眼睛", rest: "趴着休息", sleep: "睡觉", stretch: "伸懒腰" },
  工作: { listen: "倾听", "think-read": "思考", "talk-loop": "说话", "working-loop": "执行", "wait-confirm": "等待确认", "point-guide": "引导", "notice-card": "提醒", celebrate: "庆祝", concerned: "关切" },
};
const groups = Object.entries(motionGroups).map(([label, clips]) => ({ label, clips: Object.entries(clips).filter(([key]) => PET_VIDEOS[key]) }));
const names = Object.fromEntries(groups.flatMap(group => group.clips));

function MotionPreview({ close }: { close: () => void }) {
  const [selected, select] = useState("idle-loop");
  const [replay, setReplay] = useState(0);
  const [hidden, setHidden] = useState(panelHidden);
  const reduced = useSyncExternalStore(subscribe, reducedMotion);
  // 偏好切换或窗口隐藏后，收回本次手动播放，不在恢复时自动重播。
  useEffect(() => { if (reduced || hidden) setReplay(0); }, [reduced, hidden]);
  useEffect(() => {
    const sync = () => setHidden(panelHidden());
    document.dispatchEvent(new Event("timerbox:motion-preview"));
    document.addEventListener("visibilitychange", sync);
    document.addEventListener("timerbox:panel-activity", sync);
    return () => {
      document.dispatchEvent(new Event("timerbox:motion-preview"));
      document.removeEventListener("visibilitychange", sync);
      document.removeEventListener("timerbox:panel-activity", sync);
    };
  }, []);
  // 预览直接选择素材，不向真实任务或陪伴状态机发送事件。
  return <BaseDialog className="motion-preview" aria-label="动作预览" onDismiss={close}>
    <div>
      <header><strong>动作预览</strong><span>{Object.keys(names).length} 个动作</span><button className="icon-btn" aria-label="关闭预览" onClick={close}><X size={17}/></button></header>
      <div className="motion-browser">
        <div className="motion-screen">
          <div className="motion-figure"><PetVideo src={PET_VIDEOS[selected]} still={hidden || (!replay && reduced)} loop={false} clipKey={selected + replay}/></div>
          <strong aria-live="polite">{names[selected]}</strong>
          <button className="btn btn-ghost btn-sm" onClick={() => setReplay(n => n + 1)}><RotateCcw size={14}/>重播</button>
        </div>
        <div className="motion-list">{groups.map(({ label: group, clips }) => <section key={group}>
          <h4>{group}</h4><div>{clips.map(([key, label]) => <button key={key} aria-pressed={selected === key} onClick={() => { select(key); setReplay(n => n + 1); }}>{label}</button>)}</div>
        </section>)}</div>
      </div>
    </div>
  </BaseDialog>;
}

const sizes = [[0.75, "小巧"], [1, "标准"], [1.2, "大号"]] as const;
const modes = { quiet: "安静陪伴", natural: "自然陪伴", lively: "活泼陪伴" } as const;
export default function CompanionSettings({ active, onChange }: { active: boolean; onChange?: () => void }) {
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  useEffect(() => subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences())), []);
  const [preview, setPreview] = useState(false);
  const [reset, setReset] = useState(false);
  const pages = customPetPages(usePetSpots());
  const change = (patch: Partial<LocalPreferences>) => {
    setPrefs(saveLocalPreferences(patch));
    onChange?.();
  };
  const quiet = prefs.companionMode === "quiet";
  useEffect(() => { if (!active) setPreview(false); }, [active]);
  const dnd = prefs.doNotDisturb;
  function toggle(name: "floatingPet" | "autoWalk" | "fixedPosition" | "proactiveReminders", label: string, disabled = false) {
    return <span className="switch">
      <input id={"pet-" + name} type="checkbox" role="switch" aria-label={label} checked={!!prefs[name]}
        disabled={disabled} onChange={e => change({ [name]: e.target.checked })} />
      <span className="track" />
    </span>;
  }
  function hour(key: "startHour" | "endHour", label: string) {
    return <select aria-label={label} value={dnd[key]}
      onChange={e => change({ doNotDisturb: { ...dnd, [key]: Number(e.target.value) } })}>
      {Array.from({ length: 24 }, (_, n) => <option key={n} value={n}>{String(n).padStart(2, "0")}:00</option>)}
    </select>;
  }
  const walking = !quiet && !prefs.fixedPosition;
  return <>
    <h2>陪伴方式</h2>
    <div className="panel settings-list">
      <div className="companion-options" data-setting="companion">
        <div className="companion-head">
          <img src={petAvatar} alt="" width="36" height="36" />
          <div><strong>陪伴模式</strong>
            <p>{quiet ? "保持静止，随时可以点她聊天。" : prefs.companionMode === "natural"
              ? "空闲时散步、玩耍，工作时安静陪你。" : "空闲时更常走动，也更喜欢玩耍。"}</p>
          </div>
          <button className="btn btn-sm" onClick={() => setPreview(true)}><Play size={14} />动作预览</button>
        </div>
        <div className="companion-modes" role="group" aria-label="陪伴模式" data-mode={prefs.companionMode}>
          {(Object.keys(modes) as (keyof typeof modes)[]).map(key => <button key={key}
            aria-pressed={prefs.companionMode === key} onClick={() => change({ companionMode: key })}>{modes[key]}</button>)}
        </div>
      </div>
      <div className="companion-size" data-setting="petSize">
        <div>
          <strong>人物大小</strong>
          <p>随窗口和可用空间自动调整。</p>
          <div className="companion-modes" role="group" aria-label="人物大小">
            {sizes.map(([scale, label]) => <button key={scale} aria-pressed={prefs.petScale === scale}
              onClick={() => change({ petScale: scale })}>{label}</button>)}
          </div>
        </div>
        <div className="companion-size-preview"><img src={standing} alt="玥玥大小预览" width={Math.round(96 * prefs.petScale)} /></div>
      </div>
      <SettingRow name="walk" icon={Footprints} title="自主走动" htmlFor="pet-autoWalk" hidden={!walking}>
        {toggle("autoWalk", "自主走动", !walking)}
      </SettingRow>
      <SettingRow name="area" icon={MapPin} title="活动范围" htmlFor="pet-area" hidden={!walking || !prefs.autoWalk}>
        <select id="pet-area" aria-label="活动范围" value={prefs.walkArea}
          onChange={e => change({ walkArea: e.target.value === "valley" ? "valley" : "window" })}>
          <option value="window">软件窗口内</option><option value="valley">仅山谷</option>
        </select>
      </SettingRow>
      <SettingRow name="sleep" icon={Moon} title="空闲后休息" htmlFor="pet-sleep" hidden={quiet}>
        <select id="pet-sleep" aria-label="空闲后休息" value={prefs.sleepMinutes}
          onChange={e => change({ sleepMinutes: Number(e.target.value) as 3 | 5 | 10 })}>
          {[3, 5, 10].map(n => <option key={n} value={n}>{n} 分钟</option>)}
        </select>
      </SettingRow>
      <details>
        <summary><ChevronRight size={16} />悬浮与位置{prefs.fixedPosition && <small>已固定</small>}</summary>
        <SettingRow name="float" icon={PanelsTopLeft} title="在其他页面悬浮显示" htmlFor="pet-floatingPet">
          {toggle("floatingPet", "在其他页面悬浮显示")}
        </SettingRow>
        <SettingRow name="fixed" icon={Pin} title="固定当前位置" htmlFor="pet-fixedPosition"
          hint={"固定后停止走动，仍可拖动。" + (pages ? "已自定义 " + pages + " 个页面。" : "当前都是默认位置。") }>
          <button className="btn btn-ghost btn-sm" disabled={!pages} onClick={() => { resetPetSpots(); setReset(true); }}>
            {reset && !pages ? "已恢复默认" : "恢复默认位置"}
          </button>
          {toggle("fixedPosition", "固定当前位置")}
        </SettingRow>
      </details>
    </div>
    <h2>提醒</h2>
    <div className="panel settings-list">
      <SettingRow name="reminders" icon={Bell} title="主动提醒" htmlFor="pet-proactiveReminders" hint="空闲后提醒待办、即将执行的任务和当前页异常，不发送给模型。">
        {toggle("proactiveReminders", "开启主动提醒")}
      </SettingRow>
      {prefs.proactiveReminders && <SettingRow name="quiet" icon={BellOff} title="免打扰时段" htmlFor="pet-quiet" hint="按本机时间暂停玥玥的主动提醒和动画。">
        {dnd.enabled && <div className="ai-local-schedule">
          {hour("startHour", "免打扰开始时间")} 至 {hour("endHour", "免打扰结束时间")}
        </div>}
        <span className="switch">
          <input id="pet-quiet" type="checkbox" role="switch" aria-label="开启免打扰" checked={dnd.enabled}
            onChange={e => change({ doNotDisturb: { ...dnd, enabled: e.target.checked } })} />
          <span className="track" />
        </span>
      </SettingRow>}
    </div>
    {preview && active && <MotionPreview close={() => setPreview(false)} />}
  </>;
}
