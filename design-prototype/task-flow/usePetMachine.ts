import { useEffect, useReducer } from 'react';
import { dueOf, initialPet, reducePet, type PetEvent, type PetMachine } from './petState';

/**
 * 把状态机接到页面上：整个首页只有这一个定时器，等状态机给出的下一个时刻。
 * 到点派发 tick；如果该出彩蛋了，就从里面挑一个。
 */
export function usePetMachine(): [PetMachine, (event: PetEvent) => void] {
  const [machine, dispatch] = useReducer(reducePet, undefined, () => initialPet(Date.now()));
  const due = dueOf(machine);
  useEffect(() => {
    if (due === null) return;
    const timer = window.setTimeout(() => dispatch({ type: 'tick', now: Date.now() }), Math.max(0, due - Date.now()));
    return () => window.clearTimeout(timer);
  }, [machine]);

  useEffect(() => {
    if (!machine.cuePending) return;
    const cue = ['walk', 'sitToy', 'handSuck', 'roll'][Math.floor(Math.random() * 4)] as 'walk' | 'sitToy' | 'handSuck' | 'roll';
    dispatch({ type: 'cue', cue, now: Date.now() });
  }, [machine.cuePending]);

  return [machine, dispatch];
}
