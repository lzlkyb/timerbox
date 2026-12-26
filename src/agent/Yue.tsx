import { useContext, useEffect, useRef, useState } from 'react';
import { PET_EXTRA_CLIP, PET_STATE_CLIP, type PetState } from '../api/agent';
import { usePetVisual } from './petStore';
import { StrideContext } from './petRoam';
import { PET_VIDEOS } from './petClips';
import PetVideo from './PetVideo';
import { loadLocalPreferences, subscribeLocalAgentStorage } from './localPreferences';
import { isDoNotDisturb } from './companionReminders';

let introduced = false;

function isHidden() {
  return document.hidden || document.documentElement.hasAttribute('data-panel-paused') || !!document.querySelector('.motion-preview[open]');
}

/** 当前动作 → 视频素材名。状态机与彩蛋定义不变，只换渲染层。 */
function sheetFor(act: string): { sheet: string; loop: boolean } {
  if (act === 'walk-left' || act === 'walk-right' || act === 'jog' || act === 'rest' || act === 'turn') return { sheet: act, loop: act !== 'turn' };
  if (act === 'pat' || act === 'thanks' || act === 'success') return { sheet: 'celebrate', loop: false };
  if (act === 'night') return { sheet: 'sleep', loop: true };
  if (act === 'guide') return { sheet: 'point-guide', loop: false };
  const extra = PET_EXTRA_CLIP[act as keyof typeof PET_EXTRA_CLIP];
  if (extra) return extra;
  return PET_STATE_CLIP[(act || 'idle') as PetState] ?? PET_STATE_CLIP.idle;
}

// 只让前景角色排下一次动作。时间轴只更新这个小组件，文字回答不驱动口型。
// 眨眼已烘焙进视频，旧的眼睛叠层（blink/look）在视频模式下停用。
export default function Yue({ paused, portrait = false, social, onConcernEnded }: {
  paused: boolean; portrait?: boolean; social?: string; onConcernEnded?: () => void;
}) {
  const { state, cue, reaction } = usePetVisual();
  const root = useRef<HTMLSpanElement>(null);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  const [hidden, setHidden] = useState(isHidden);
  const [reduced, setReduced] = useState(() => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false);
  const [hint, setHint] = useState(false);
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
  // 小窗口会折叠任务预览或隐藏停靠区，页面本身仍可见。
  const [offscreen, setOffscreen] = useState(false);
  useEffect(() => {
    if (!root.current || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(([entry]) => setOffscreen(!entry.isIntersecting));
    observer.observe(root.current);
    return () => observer.disconnect();
  }, []);
  const still = offscreen || limited || paused || hidden || reduced || prefs.companionMode === 'quiet' || isDoNotDisturb(Date.now(), prefs);
  useEffect(() => {
    const media = window.matchMedia?.('(prefers-reduced-motion: reduce)');
    const refresh = () => { setHidden(isHidden()); setReduced(media?.matches ?? false); };
    document.addEventListener('visibilitychange', refresh);
    document.addEventListener('timerbox:motion-preview', refresh);
    document.addEventListener('timerbox:panel-activity', refresh);
    media?.addEventListener('change', refresh);
    const unsubscribe = subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences()));
    return () => { document.removeEventListener('timerbox:motion-preview', refresh); document.removeEventListener('timerbox:panel-activity', refresh); document.removeEventListener('visibilitychange', refresh); media?.removeEventListener('change', refresh); unsubscribe(); };
  }, []);

  const stride = useContext(StrideContext);
  const [rest, setRest] = useState(false);
  const fallingAsleep = state === 'sleep' && !portrait && !still;
  useEffect(() => { if (!fallingAsleep) setRest(false); }, [fallingAsleep]);
  const action = cue === 'walk' ? (portrait ? null : stride ?? cue) : cue;
  const response = reaction === 'pat' || reaction === 'tilt' || (portrait && (reaction === 'night' || reaction === 'thanks')) ? reaction : null;
  const act = (!portrait && stride) || social || response || action || (fallingAsleep && rest ? 'rest' : state);
  const hoverable = !still && !portrait && act === 'idle';

  useEffect(() => {
    setHint(false);
    if (!hoverable || introduced) return;
    const stage = root.current?.closest('button');
    if (!stage) return;
    let hintTimer: number | undefined;
    const enter = () => {
      window.clearTimeout(hintTimer);
      hintTimer = window.setTimeout(() => { setHint(true); introduced = true; }, 450);
    };
    const away = () => { window.clearTimeout(hintTimer); setHint(false); };
    stage.addEventListener('mouseenter', enter);
    stage.addEventListener('mouseleave', away);
    stage.addEventListener('blur', away);
    return () => {
      window.clearTimeout(hintTimer);
      stage.removeEventListener('mouseenter', enter);
      stage.removeEventListener('mouseleave', away);
      stage.removeEventListener('blur', away);
    };
  }, [hoverable]);

  const clip = sheetFor(still ? 'idle' : act);

  return <span ref={root} className={'pet-body-frame yue-art' + (portrait ? ' agent-mark-sprite' : '')} data-still={still} data-act={act} data-sheet={clip.sheet}>
    <PetVideo src={PET_VIDEOS[clip.sheet]} loop={clip.loop && !(fallingAsleep && !rest)} clipKey={still ? 'still' : act} still={still}
      onEnded={act === 'concern' ? onConcernEnded : fallingAsleep && !rest ? () => setRest(true) : undefined} />
    {hint && hoverable && !reaction && <span className="yue-hint">点我聊聊</span>}
  </span>;
}
