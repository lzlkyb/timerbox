import { useEffect, useRef, useState } from 'react';
import { usePetVisual } from './petStore';
import { PET_SHEETS } from './petClips';
import { loadLocalPreferences, subscribeLocalAgentStorage } from './localPreferences';
import { isDoNotDisturb } from './companionReminders';
import body from '../assets/pet/body-base.png?inline';
import blink from '../assets/pet/eyes-blink.png?inline';
import gaze from '../assets/pet/eyes-look.png?inline';

const frame = (url: string, count = 1, index = 0) => ({ backgroundImage: 'url("' + url + '")', backgroundSize: count * 100 + '% 100%', backgroundPosition: (index * 100 / Math.max(1, count - 1)) + '% 0' });
const wave = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
let introduced = false;

// 只让前景角色排下一次动作。时间轴只更新这个小组件，文字回答不驱动口型。
export default function Yue({ paused, portrait = false, social }: { paused: boolean; portrait?: boolean; social?: string }) {
  const { state, cue, reaction } = usePetVisual();
  const root = useRef<HTMLSpanElement>(null);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  const [hidden, setHidden] = useState(document.hidden);
  const [reduced, setReduced] = useState(() => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false);
  const [look, setLook] = useState(0);
  const [lid, setLid] = useState(0);
  const [tilt, setTilt] = useState(0);
  const [gesture, setGesture] = useState('');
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
    const refresh = () => { setHidden(document.hidden); setReduced(media?.matches ?? false); };
    document.addEventListener('visibilitychange', refresh);
    media?.addEventListener('change', refresh);
    const unsubscribe = subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences()));
    return () => { document.removeEventListener('visibilitychange', refresh); media?.removeEventListener('change', refresh); unsubscribe(); };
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
  useEffect(() => {
    const stage = root.current?.closest('button');
    if (!stage || portrait || still) return;
    let tiltTimer: number, returnTimer: number, hold: number, last = 0;
    function approach(e: MouseEvent | FocusEvent) {
      if (Date.now() - last < 2500) return;
      clearTimeout(returnTimer);
      last = Date.now();
      const rect = root.current!.getBoundingClientRect();
      setLook(e instanceof MouseEvent && e.clientX > rect.left + rect.width / 2 ? 1 : 2);
      tiltTimer = window.setTimeout(() => { setTilt(1); setLook(0); if (!introduced) { setHint(true); introduced = true; } }, 450);
    }
    function away() {
      clearTimeout(tiltTimer); setHint(false);
      returnTimer = window.setTimeout(() => { setLook(0); setTilt(0); }, 210);
    }
    function down(e: PointerEvent) {
      if (e.button !== 0) return;
      away();
      hold = window.setTimeout(() => { if (!stage!.classList.contains('is-dragging')) setGesture('pat'); }, 450);
    }
    const up = () => clearTimeout(hold);
    stage.addEventListener('mouseenter', approach); stage.addEventListener('focus', approach);
    stage.addEventListener('mouseleave', away); stage.addEventListener('blur', away);
    stage.addEventListener('pointerdown', down); window.addEventListener('pointerup', up); window.addEventListener('pointercancel', up);
    return () => {
      clearTimeout(tiltTimer); clearTimeout(returnTimer); up();
      stage.removeEventListener('mouseenter', approach); stage.removeEventListener('focus', approach);
      stage.removeEventListener('mouseleave', away); stage.removeEventListener('blur', away);
      stage.removeEventListener('pointerdown', down); window.removeEventListener('pointerup', up); window.removeEventListener('pointercancel', up);
      setLook(0); setTilt(0); setHint(false); setGesture('');
    };
  }, [portrait, still]);
  const act = still ? '' : gesture || social || (portrait && (reaction === 'night' || reaction === 'thanks') ? reaction : portrait ? state : cue === 'greet' || cue === 'bye' ? cue : state);
  useEffect(() => {
    setPose(null);
    const sequence = act === 'greet' || act === 'bye' ? wave : act === 'success' || act === 'thanks' || act === 'pat' ? [0, 1, 1, 1, 0] : [];
    if (!sequence.length) return;
    let timer: number;
    function play(i: number) {
      setPose(sequence[i] ?? null);
      if (i < sequence.length) timer = window.setTimeout(() => play(i + 1), [125, 160, 140, 180, 180, 150, 260, 150, 125, 105][i]);
      else setGesture('');
    }
    play(0);
    return () => clearTimeout(timer);
  }, [act]);
  const sheet = pose !== null && ['greet','bye','pat','success','thanks'].includes(act);
  const sleeping = act === 'sleep' || act === 'night';
  const turn = still ? 0 : portrait ? act === 'listening' || act === 'executing' || act === 'thinking' ? 3 : act === 'concern' ? 1 : 0 : tilt;
  const eyes = sleeping ? 2 : lid;
  // 底图包含头发，透明转头层擦不掉原轮廓。直接取同一动作的整身原帧。
  const standing = turn ? frame(PET_SHEETS['idle-loop'], 12, turn === 1 ? 2 : 7) : frame(body);
  const direction = portrait && act === 'waitConfirm' ? 2 : look;
  return <span ref={root} className={'pet-body-frame yue-art' + (portrait ? ' agent-mark-sprite' : '')} data-still={still} data-act={act} data-tilt={turn} data-look={look}
    style={sheet ? frame(PET_SHEETS[act === 'greet' ? 'greet-wave' : 'bye-wave'], 10, pose!) : standing}>
    {!sheet && !turn && !still && !!(eyes || direction) && <span className="yue-layer" style={eyes ? frame(blink, 6, eyes) : frame(gaze, 4, direction)}/>}
    {hint && !still && !sheet && !reaction && <span className="yue-hint">点我聊聊</span>}
  </span>;
}
