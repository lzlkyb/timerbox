import { useEffect, useState } from "react";
import { Play, RotateCcw, X } from "lucide-react";
import BaseDialog from "../BaseDialog";
import { saveLocalPreferences, type LocalPreferences } from "./localPreferences";
import { resetPetSpots, usePetSpots } from "./petSpots";
import { customPetPages } from "./petLayout";
import { PET_VIDEOS, petAvatar } from "./petClips";
import PetVideo from "./PetVideo";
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
  const [hidden, setHidden] = useState(document.hidden);
  useEffect(() => {
    const sync = () => setHidden(document.hidden || document.documentElement.hasAttribute("data-panel-paused"));
    document.dispatchEvent(new Event("timerbox:motion-preview"));
    document.addEventListener("visibilitychange", sync);
    document.addEventListener("timerbox:panel-activity", sync);
    return () => {
      document.dispatchEvent(new Event("timerbox:motion-preview"));
      document.removeEventListener("visibilitychange", sync);
      document.removeEventListener("timerbox:panel-activity", sync);
    };
  }, []);
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches || !!document.querySelector('[data-reduced-motion="true"], html[data-reduce-motion="true"]');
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
export default function CompanionSettings({ prefs, active, onChange }: { prefs: LocalPreferences; active: boolean; onChange: (prefs: LocalPreferences) => void }) {
  const [preview, setPreview] = useState(false);
  const [reset, setReset] = useState(false);
  const pages = customPetPages(usePetSpots());
  const change = (patch: Partial<LocalPreferences>) => onChange(saveLocalPreferences(patch));
  const quiet = prefs.companionMode === "quiet";
  useEffect(() => { if (!active) setPreview(false); }, [active]);
  function toggle(name: "floatingPet" | "autoWalk" | "fixedPosition", label: string, disabled = false) {
    return <label className="secondary-line">{label}<span className="switch"><input type="checkbox" role="switch" aria-label={label} checked={!!prefs[name]} disabled={disabled} onChange={e => change({ [name]: e.target.checked })}/><span className="track"/></span></label>;
  }
  return <>
    <div className="setting-row companion-options" data-setting="companion">
      <div className="companion-head"><img src={petAvatar} alt="" width="36" height="36"/><div><strong>陪伴模式</strong><p>{quiet ? "保持静止，随时可以点她聊天。" : prefs.companionMode === "natural" ? "空闲时散步、玩耍，工作时安静陪你。" : "空闲时更常走动，也更喜欢玩耍。"}</p></div>
        <button className="btn btn-sm" onClick={() => setPreview(true)}><Play size={14}/>动作预览</button></div>
      <div className="companion-modes" role="group" aria-label="陪伴模式">{(Object.keys(modes) as (keyof typeof modes)[]).map(key => <button key={key} aria-pressed={prefs.companionMode === key} onClick={() => change({ companionMode: key })}>{modes[key]}</button>)}</div>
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
      <div className="companion-prefs">
        {toggle("autoWalk", "自主走动", quiet || prefs.fixedPosition)}
        <label>活动范围<select aria-label="活动范围" value={prefs.walkArea} disabled={quiet || prefs.fixedPosition || !prefs.autoWalk} onChange={e => change({ walkArea: e.target.value === "valley" ? "valley" : "window" })}><option value="window">软件窗口内</option><option value="valley">仅山谷</option></select></label>
        <label>空闲后休息<select aria-label="空闲后休息" disabled={quiet} value={prefs.sleepMinutes} onChange={e => change({ sleepMinutes: Number(e.target.value) as 3 | 5 | 10 })}>{[3,5,10].map(n => <option key={n} value={n}>{n} 分钟</option>)}</select></label>
      </div>
      <div className="companion-prefs">{toggle("floatingPet", "在其他页面悬浮显示")}{toggle("fixedPosition", "固定当前位置")}<button className="btn btn-ghost btn-sm" disabled={!pages} onClick={() => { resetPetSpots(); setReset(true); }}>{reset && !pages ? "已恢复默认" : "恢复默认位置"}</button></div>
      <p>{prefs.fixedPosition ? "固定后停止自主走动，仍可手动拖动。" : "拖动可调整位置，松手后停留至少 3 分钟。"}{pages ? `已自定义 ${pages} 个页面。` : "当前都是默认位置。"}</p>
    </div>
    {preview && active && <MotionPreview close={() => setPreview(false)}/>}
  </>;
}
