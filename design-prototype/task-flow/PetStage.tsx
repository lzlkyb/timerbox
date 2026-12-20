import type { CSSProperties } from 'react';
import { type PetState } from '../../src/api/agent';
import { clipFor, type PetCue } from './petClips';
import './pet.css';

export type PetStageProps = {
  state: PetState;
  /** 叠在待机上的彩蛋或招呼 */
  cue?: PetCue | null;
  /** 角色旁常驻的一行短状态语 */
  status: string;
  /** 需要用户注意时才出现的一句话；平时只有悬停或聚焦时的提示 */
  speech?: string | null;
  /** 不在计划页时固定在页面右上 */
  floating?: boolean;
  onOpen: () => void;
  /** 鼠标或键盘靠近：打一次招呼 */
  onGreet: () => void;
};

/**
 * 首页角色舞台。舞台和人物容器的位置固定，切帧只改 `.pet-body-frame` 的 background-position；
 * 呼吸和影子各自一层，换动作不会把整个人挪一下。
 */
export default function PetStage({ state, cue = null, status, speech = null, floating = false, onOpen, onGreet }: PetStageProps) {
  const clip = clipFor(state, cue);
  const frame = {
    backgroundImage: 'url("' + clip.src + '")',
    // 循环动作按「帧数」走 jump-none：最后一帧也占一格，不会被 steps 跳过
    '--pet-frames': clip.frames,
    '--pet-duration': clip.duration + 's',
  } as CSSProperties;
  return <button type="button" className={'pet-stage ' + (floating ? 'is-floating' : 'is-anchored')} data-state={state} data-clip={clip.key}
    aria-label={'和盒仔玥玥聊天。' + status} onClick={onOpen}
    onMouseEnter={onGreet} onFocus={onGreet}>
    <span className="pet-status" role="status"><i aria-hidden="true"/>{status}</span>
    <span className="pet-character" aria-hidden="true">
      <span className="pet-shadow"/>
      <span className="pet-breathe">
        <span key={clip.key} className={'pet-body-frame pet-clip-' + (clip.loop ? 'loop' : 'once')} style={frame}/>
      </span>
    </span>
    <span className={'pet-speech' + (speech ? ' is-on' : '')}>{speech ?? '点我聊天'}</span>
  </button>;
}
