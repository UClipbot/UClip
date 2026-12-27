// Vi commands operate on the native textarea caret, including the position after
// the last character. The editor keeps its own register, separate from UClip.
export type Register = { text: string; line: boolean };
type Edit = {
  pos: number;
  text?: string;
  insert?: boolean;
  register?: Register;
  column?: number;
};

function lineStart(text: string, pos: number) {
  return pos === 0 ? 0 : text.lastIndexOf('\n', pos - 1) + 1;
}
function lineEnd(text: string, pos: number) {
  const end = text.indexOf('\n', pos);
  return end < 0 ? text.length : end;
}
function right(text: string, pos: number) {
  return Math.min(text.length, pos + ((text.codePointAt(pos) ?? 0) > 0xffff ? 2 : 1));
}
function left(text: string, pos: number) {
  return Math.max(0, pos - (pos >= 2 && (text.codePointAt(pos - 2) ?? 0) > 0xffff ? 2 : 1));
}
function wordClass(text: string, pos: number) {
  const char = text.slice(pos, right(text, pos));
  return /\s/u.test(char) ? 0 : /[\p{L}\p{N}_]/u.test(char) ? 1 : 2;
}
function nextWord(text: string, pos: number) {
  const kind = wordClass(text, pos);
  while (pos < text.length && wordClass(text, pos) === kind) pos = right(text, pos);
  while (pos < text.length && !wordClass(text, pos)) pos = right(text, pos);
  return pos;
}
function previousWord(text: string, pos: number) {
  while (pos > 0 && !wordClass(text, left(text, pos))) pos = left(text, pos);
  const kind = wordClass(text, left(text, pos));
  while (pos > 0 && wordClass(text, left(text, pos)) === kind) pos = left(text, pos);
  return pos;
}

export function viEdit(
  text: string,
  pos: number,
  key: string,
  register?: Register,
  column?: number,
): Edit | undefined {
  // Keep single-character moves local even on a very long line.
  switch (key) {
    case 'h':
    case 'Backspace':
      return { pos: text[pos - 1] === '\n' ? pos : left(text, pos) };
    case 'l':
    case ' ':
      return { pos: text[pos] === '\n' ? pos : right(text, pos) };
    case 'gg':
      return { pos: 0 };
    case 'G':
      return { pos: text.length };
    case '0':
      return { pos: lineStart(text, pos) };
    case '$':
      return { pos: lineEnd(text, pos) };
    case 'w':
      return { pos: nextWord(text, pos) };
    case 'b':
      return { pos: previousWord(text, pos) };
    case 'i':
      return { pos, insert: true };
    case 'a':
      return { pos: text[pos] === '\n' ? pos : right(text, pos), insert: true };
    case 'A':
      return { pos: lineEnd(text, pos), insert: true };
  }
  const start = lineStart(text, pos);
  const end = lineEnd(text, pos);
  function replace(from: number, to: number, value: string, caret: number, insert = false): Edit {
    return { text: text.slice(0, from) + value + text.slice(to), pos: caret, insert };
  }
  switch (key) {
    case '^':
    case 'I': {
      const indent = text.slice(start, end).search(/\S/);
      return { pos: indent < 0 ? end : start + indent, insert: key === 'I' };
    }
    case 'j':
    case 'k': {
      const down = key === 'j';
      if (down ? end === text.length : start === 0) return { pos, column };
      const from = down ? end + 1 : lineStart(text, start - 1);
      const to = down ? lineEnd(text, from) : start - 1;
      const goal = column ?? pos - start;
      let target = Math.min(from + goal, to);
      if (target > from && (text.codePointAt(target - 1) ?? 0) > 0xffff) target--;
      return { pos: target, column: goal };
    }
    case 'O':
      return replace(start, start, '\n', start, true);
    case 'o':
      return replace(end, end, '\n', end + 1, true);
    case 'yy':
    case 'dd':
    case 'cc': {
      const line = { text: text.slice(start, end), line: true };
      if (key === 'yy') return { pos, register: line };
      if (key === 'cc') return { ...replace(start, end, '', start, true), register: line };
      const last = end === text.length;
      const from = last && start ? start - 1 : start;
      return {
        ...replace(from, last ? end : end + 1, '', last ? lineStart(text, from) : start),
        register: line,
      };
    }
    case 'x':
    case 'Delete':
    case 'X':
    case 'D':
    case 'C':
    case 'dw': {
      const from = key === 'X' ? Math.max(start, left(text, pos)) : pos;
      const to =
        key === 'X'
          ? pos
          : key === 'dw'
            ? nextWord(text, pos)
            : key === 'C' || key === 'D'
              ? end
              : Math.min(end, right(text, pos));
      if (from === to) return { pos, insert: key === 'C' };
      return {
        ...replace(from, to, '', from, key === 'C'),
        register: { text: text.slice(from, to), line: false },
      };
    }
    case 'p':
    case 'P': {
      if (!register) return { pos };
      const after = key === 'p';
      if (register.line)
        return after
          ? replace(end, end, '\n' + register.text, end + 1)
          : replace(start, start, register.text + '\n', start);
      const at = after ? Math.min(end, right(text, pos)) : pos;
      return replace(at, at, register.text, at);
    }
  }
}
