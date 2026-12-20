import PetStage from './PetStage';
import { usePetVisual } from './petStore';
import { PET_STATE_LABEL, type PetState } from '../../src/api/agent';

/** 角色旁常驻的短状态语：待机时按当前页面说，其它状态按状态说 */
export function petStatus(visual: { state: PetState; cue: string | null }, view: string): string {
  if (visual.cue) return '陪你等一会儿';
  if (visual.state === 'idle') {
    return (
      ({ plan: '我在看今天的安排', accounts: '我在看账号状态', logs: '我在看执行记录' } as Record<string, string>)[view] ??
      '告诉我想做什么'
    );
  }
  return PET_STATE_LABEL[visual.state];
}

/** 只有需要用户注意时才出现的气泡 */
export function petSpeech(visual: { state: PetState }) {
  return visual.state === 'success' ? '耶，完成啦！' : visual.state === 'concern' ? '我来帮你看看' : null;
}

/**
 * 跟着状态机走的舞台。只有它订阅玥玥的状态：换动作时重绘的是这一小块，
 * 任务列表、编辑器这些不跟着重画。
 */
export default function PetStageLive({ view, floating = false, onGreet, onOpen }: {
  view: string;
  floating?: boolean;
  onGreet: () => void;
  onOpen: () => void;
}) {
  const visual = usePetVisual();
  return (
    <PetStage
      state={visual.state}
      cue={visual.cue}
      status={petStatus(visual, view)}
      speech={petSpeech(visual)}
      floating={floating}
      onGreet={onGreet}
      onOpen={onOpen}
    />
  );
}