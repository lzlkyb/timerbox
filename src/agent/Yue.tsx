import { useEffect, useMemo, useRef, useState } from 'react';
import { usePetVisual } from './petStore';
import { PET_SHEETS } from './petClips';
import { loadLocalPreferences, subscribeLocalAgentStorage } from './localPreferences';
import { isDoNotDisturb } from './companionReminders';
import { nextGazeDirection, pickEyeOverlay, sequenceSpec, type GazeDirection } from './yueMotion';
import body from '../assets/pet/body-base.png?inline';
import blink from '../assets/pet/eyes-blink.png?inline';
import gaze from '../assets/pet/eyes-look.png?inline';

const frame = (url: string, count = 1, index = 0) => ({ backgroundImage: 'url("' + url + '")', backgroundSize: count * 100 + '% 100%', backgroundPosition: (index * 100 / Math.max(1, count - 1)) + '% 0' });
let introduced = false;

// 只让前景角色排下一次动作。时间轴只更新这个小组件，文字回答不驱动口型。
export default function Yue({ paused, portrait = false, social }: { paused: boolean; portrait?: boolean; social?: string }) {
  const { state, cue, reaction } = usePetVisual();
  const root = useRef<HTMLSpanElement>(null);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  const [hidden, setHidden] = useState(document.hidden || document.documentElement.hasAttribute('data-panel-paused'));
  const [reduced, setReduced] = useState(() => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false);
  const [look, setLook] = useState<GazeDirection>(0);
  const [lid, setLid] = useState(0);
  const [hint, setHint] = useState(false);
  const [pose, setPose] = useState<number | null>(null);
  const [limited, setLimited] = useState(false);
  useEffect(() => {
    const settings = document.querySelector('#view-settings');
    if (!settings) return;
    const update = () => setLimited(settings.getAttribute('data-reduced-motion') === 'true');
    update();
    const observer = new MutationObserver(update);
    observer.observe(settings, { attributes: true, attributeFilter: ['data-reduced-motion'] });
    return () => observer.disconnect();
  }, []);
  const still = limited || paused || hidden || reduced || prefs.companionMode === 'quiet' || isDoNotDisturb(Date.now(), prefs);
  useEffect(() => {
    const media = window.matchMedia?.('(prefers-reduced-motion: reduce)');
    const refresh = () => { setHidden(document.hidden || document.documentElement.hasAttribute('data-panel-paused')); setReduced(media?.matches ?? false); };
    document.addEventListener('visibilitychange', refresh);
    document.addEventListener('timerbox:panel-activity', refresh);
    media?.addEventListener('change', refresh);
    const unsubscribe = subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences()));
    return () => { document.removeEventListener('timerbox:panel-activity', refresh); document.removeEventListener('visibilitychange', refresh); media?.removeEventListener('change', refresh); unsubscribe(); };
  }, []);
  useEffect(() => {
    setLid(0);
    if (still) return;
    let timer: number;
    const rest = () => { timer = window.setTimeout(() => close(0), 3000 + Math.random() * 4000); };
    function close(i: number) {
      setLid([1, 2, 1, 0][i]);
      if (i < 3) timer = window.setTimeout(() => close(i + 1), i === 1 ? 80 : 45);
      else rest();
    }
    rest();
    return () => clearTimeout(timer);
  }, [still]);

  const act = still ? '' : social || (reaction === 'pat' ? 'pat' : '') || (portrait && (reaction === 'night' || reaction === 'thanks') ? reaction : cue === 'guide' || cue === 'greet' || cue === 'bye' || cue === 'look' ? cue : state);
  const sleeping = act === 'sleep' || act === 'night';
  // 悬停注视只在非整身动作、非睡眠的待机分层态下启用；进入整身动作或睡眠时清掉旧视线，避免动作结束后突然跳回
  const hoverable = !still && !portrait && act === 'idle' && !sleeping;

  useEffect(() => {
    setLook(0);
    setHint(false);
    if (!hoverable) return;
    const stage = root.current?.closest('button');
    if (!stage) return;
    let hintTimer: number | undefined;
    function scheduleHint() {
      if (introduced) return;
      window.clearTimeout(hintTimer);
      hintTimer = window.setTimeout(() => {
        setHint(true);
        introduced = true;
      }, 450);
    }
    function point(e: Event) {
      const el = root.current;
      if (!el || !(e instanceof MouseEvent)) return;
      const r = el.getBoundingClientRect();
      const x = e.clientX;
      setLook((prev) => nextGazeDirection(prev, x, r.left, r.width));
    }
    function enter(e: Event) {
      point(e);
      scheduleHint();
    }
    function away() {
      window.clearTimeout(hintTimer);
      setLook(0);
      setHint(false);
    }
    stage.addEventListener('mouseenter', enter);
    stage.addEventListener('mousemove', point);
    stage.addEventListener('focus', point);
    stage.addEventListener('mouseleave', away);
    stage.addEventListener('blur', away);
    return () => {
      window.clearTimeout(hintTimer);
      stage.removeEventListener('mouseenter', enter);
      stage.removeEventListener('mousemove', point);
      stage.removeEventListener('focus', point);
      stage.removeEventListener('mouseleave', away);
      stage.removeEventListener('blur', away);
    };
  }, [hoverable]);

  const spec = useMemo(() => sequenceSpec(still ? '' : act), [act, still]);
  useEffect(() => {
    if (!spec || still) { setPose(null); return; }
    let i = 0;
    let timer: number | undefined;
    setPose(spec.seq[0]);
    function next() {
      // 停在末帧直到动作结束；中途 setPose(null) 会让整身序列中途闪回站姿底图
      if (!spec || (!spec.loop && i >= spec.seq.length - 1)) return;
      timer = window.setTimeout(() => {
        i = (i + 1) % spec.seq.length;
        setPose(spec.seq[i]);
        next();
      }, spec.delays[i]);
    }
    next();
    return () => window.clearTimeout(timer);
  }, [spec, still]);

  const sheet = pose !== null && spec !== null;
  const portraitTurn = act === 'listening' || act === 'executing' || act === 'thinking' ? 3 : act === 'concern' ? 1 : 0;
  const turn = still || sheet || sleeping ? 0 : portrait ? portraitTurn : hoverable ? look : 0;
  // 只保留原生坐标对齐的眼部叠层（eyes-look / eyes-blink）：底图固定 body-base 不换、整个人物不旋转，
  // 不叠差值转头层（head-turn 会留下旧头发轮廓光晕）也不叠口型层。
  const standing = portrait && turn ? frame(PET_SHEETS['idle-loop'], 12, turn === 1 ? 2 : 7) : frame(body);
  const direction: GazeDirection = portrait && act === 'waitConfirm' ? 2 : look;
  const overlay = pickEyeOverlay({ lid, gaze: direction, sleeping, hidden: sheet || (portrait && turn !== 0) || still });
  const baseStyle = sheet ? frame(PET_SHEETS[spec.sheet], spec.frames, pose ?? 0) : standing;

  return <span ref={root} className={'pet-body-frame yue-art' + (portrait ? ' agent-mark-sprite' : '')} data-still={still} data-act={act} data-tilt={turn} data-look={direction}
    style={{ ...baseStyle }}>
    {overlay && <span className="yue-layer" data-eye={overlay.kind} data-frame={overlay.index} style={overlay.kind === 'blink' ? frame(blink, 6, overlay.index) : frame(gaze, 4, overlay.index)}/>}
    {hint && hoverable && !reaction && <span className="yue-hint">点我聊聊</span>}
  </span>;
}
