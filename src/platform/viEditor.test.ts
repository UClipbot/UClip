import { describe, expect, it } from 'vitest';
import { viEdit } from './viEditor';

describe('Vi in the record editor', () => {
  it('moves between logical lines without jumping through blank lines or losing the target column', () => {
    const text = '春夏秋冬\n\nabcdef';
    const blank = viEdit(text, 3, 'j')!;
    expect(blank).toEqual({ pos: 5, column: 3 });
    expect(viEdit(text, blank.pos, 'j', undefined, blank.column)?.pos).toBe(9);
    expect(viEdit(text, 5, 'l')?.pos).toBe(5);
    expect(viEdit(text, 5, 'h')?.pos).toBe(5);
    expect(viEdit(text, 2, 'k')?.pos).toBe(2);
    expect(viEdit(text, 7, 'j')?.pos).toBe(7);
    expect(viEdit(text, 8, '0')?.pos).toBe(6);
    expect(viEdit(text, 0, '$')?.pos).toBe(4);
    expect(viEdit(text, 8, 'gg')?.pos).toBe(0);
    expect(viEdit(text, 8, 'G')?.pos).toBe(text.length);
    expect(viEdit('\nA', 0, '0')?.pos).toBe(0);
  });

  it('keeps emoji intact when moving, inserting and deleting', () => {
    const text = '甲🙂乙';
    expect(viEdit(text, 3, 'h')?.pos).toBe(1);
    expect(viEdit(text, 1, 'l')?.pos).toBe(3);
    expect(viEdit(text, 1, 'a')).toEqual({ pos: 3, insert: true });
    expect(viEdit(text, 1, 'x')).toMatchObject({ pos: 1, text: '甲乙' });
    expect(viEdit(text, 3, 'X')).toMatchObject({ pos: 1, text: '甲乙' });
    expect(viEdit('aa\n🙂', 1, 'j')?.pos).toBe(3);
    expect(viEdit('abc 中文', 1, 'w')?.pos).toBe(4);
    expect(viEdit('abc 中文', 4, 'b')?.pos).toBe(0);
  });

  it('opens insert mode at the cursor, indentation, end or a new line', () => {
    const text = '  abc\ndef';
    expect(viEdit(text, 3, 'i')).toEqual({ pos: 3, insert: true });
    expect(viEdit(text, 3, 'I')).toEqual({ pos: 2, insert: true });
    expect(viEdit(text, 3, 'A')).toEqual({ pos: 5, insert: true });
    expect(viEdit(text, 3, 'o')).toMatchObject({ pos: 6, text: '  abc\n\ndef', insert: true });
    expect(viEdit(text, 3, 'O')).toMatchObject({ pos: 0, text: '\n  abc\ndef', insert: true });
    expect(viEdit(text, 3, 'C')).toMatchObject({ pos: 3, text: '  a\ndef', insert: true });
    expect(viEdit(text, 3, 'cc')).toMatchObject({ pos: 0, text: '\ndef', insert: true });
    expect(viEdit('', 0, 'i')).toEqual({ pos: 0, insert: true });
  });

  it('keeps linewise operations scoped to the draft, including first and last lines', () => {
    const text = 'one\ntwo\nthree';
    expect(viEdit(text, 0, 'dd')).toMatchObject({ pos: 0, text: 'two\nthree' });
    const cut = viEdit(text, text.length, 'dd')!;
    expect(cut).toMatchObject({ pos: 4, text: 'one\ntwo' });
    expect(viEdit(cut.text!, cut.pos, 'p', cut.register)?.text).toBe(text);
    const copy = viEdit(text, 4, 'yy')!;
    expect(copy.text).toBeUndefined();
    expect(viEdit(text, 0, 'P', copy.register)?.text).toBe('two\n' + text);
    expect(viEdit('only', 4, 'dd')).toMatchObject({ pos: 0, text: '' });
    expect(viEdit('a\n', 2, 'dd')).toMatchObject({ pos: 0, text: 'a' });
    expect(viEdit('abc', 2, 'q')).toBeUndefined();
  });
});
