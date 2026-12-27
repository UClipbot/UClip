// Both editors use LF-normalized UTF-16 offsets. Never store text or paths.
type Place = { id: string; field: number; offset: number; top: number };
const storageKey = 'history.editorCarets';
const limit = 100;
let cached: Place[] | undefined;

function places(): Place[] {
  if (cached) return cached;
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '[]');
    if (Array.isArray(saved)) {
      return (cached = saved
        .filter(
          (entry) =>
            typeof entry?.id === 'string' &&
            [entry.field, entry.offset, entry.top].every((n) => Number.isSafeInteger(n) && n >= 0),
        )
        .slice(0, limit));
    }
  } catch {
    // Storage may be unavailable in a private window.
  }
  return (cached = []);
}

export function editorCaret(id: string) {
  return places().find((entry) => entry.id === id);
}

export function rememberEditorCaret(id: string, field: number, input: HTMLTextAreaElement) {
  const offset =
    input.selectionDirection === 'backward' ? input.selectionStart : input.selectionEnd;
  rememberPosition(id, field, offset, input.scrollTop);
}

export function rememberPosition(id: string, field: number, offset: number, scrollTop: number) {
  const top = Math.max(0, Math.round(scrollTop));
  cached = [{ id, field, offset, top }, ...places().filter((entry) => entry.id !== id)].slice(
    0,
    limit,
  );
  try {
    localStorage.setItem(storageKey, JSON.stringify(cached));
  } catch {
    // Keep recently visited positions in memory even if the write failed.
  }
}

export function placeEditorCaret(input: HTMLTextAreaElement, offset: number, top?: number) {
  const text = input.value;
  let pos = Math.min(offset, text.length);
  if (pos > 0 && (text.codePointAt(pos - 1) ?? 0) > 0xffff) pos--;
  input.setSelectionRange(pos, pos);
  if (pos === text.length) input.scrollTop = input.scrollHeight;
  else if (pos === 0) input.scrollTop = 0;
  else if (top !== undefined) input.scrollTop = top;
  else if (input.scrollHeight > input.clientHeight && input === document.activeElement) {
    // WebKit doesn't reveal a programmatic selection until the field gains focus.
    // Use native wrapping and scrolling without measuring a copy of a large clip.
    input.blur();
    input.focus();
  }
}
