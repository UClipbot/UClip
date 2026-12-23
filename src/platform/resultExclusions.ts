import { useMemo, useState } from 'react';
import type { Clip } from '../demo/clips';

export interface ResultMask {
  generation: number;
  ids: string[];
}

type State = { scope: string; groups: Clip[][]; generation: number };
type Action =
  { type: 'exclude'; items: Clip[] } | { type: 'restore'; id?: string } | { type: 'undo' };

let nextGeneration = 0;
function generation() {
  nextGeneration = Math.max(
    nextGeneration + 1,
    Math.floor((performance.timeOrigin + performance.now()) * 1000),
  );
  return nextGeneration;
}

export function forResult(state: State, scope: string): State {
  return state.scope === scope ? state : { scope, groups: [], generation: 0 };
}

// One undo step corresponds to one click, including a multi-selection. Restoring
// a single item also removes it from its group so undo cannot bring it back twice.
export function changeExclusions(state: State, action: Action, version: number): State {
  let groups: Clip[][];
  if (action.type === 'exclude') {
    const seen = new Set(state.groups.flat().map((item) => item.id));
    const fresh = action.items.filter((item) => {
      if (seen.has(item.id)) return false;
      seen.add(item.id);
      return true;
    });
    if (!fresh.length) return state;
    groups = [...state.groups, fresh];
  } else if (action.type === 'undo') {
    groups = state.groups.slice(0, -1);
  } else {
    groups =
      action.id === undefined
        ? []
        : state.groups
            .map((group) => group.filter((item) => item.id !== action.id))
            .filter((group) => group.length);
  }
  return { ...state, groups, generation: version };
}

export function useResultExclusions(scope: string) {
  const [saved, setSaved] = useState<State>({ scope, groups: [], generation: 0 });
  const state = forResult(saved, scope);
  if (state !== saved) setSaved(state);
  const excluded = useMemo(() => state.groups.flat(), [state.groups]);
  const mask = useMemo(
    () =>
      excluded.length
        ? {
            generation: state.generation,
            ids: excluded.map((item) => item.id),
          }
        : undefined,
    [excluded, state.generation],
  );
  function update(action: Action) {
    const version = generation();
    setSaved((current) =>
      current.scope === scope ? changeExclusions(current, action, version) : current,
    );
  }
  return { excluded, mask, update };
}
