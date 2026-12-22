import { describe, expect, test } from 'vitest';
import { translate } from '../i18n';
import { AI_COMMANDS, matchingAiCommands, parseAiCommand } from './aiCommands';

describe('aiCommands', () => {
  test('parses commands, Chinese args, inner spaces, case, double-slash, and unknown', () => {
    for (const q of ['', '  ', '总结一下', 'hi /list', '//list', '  //search 关键词', '///'])
      expect(parseAiCommand(q)).toBeNull();
    const cases: [string, string, string][] = [
      ['/', 'help', ''],
      ['  /  ', 'help', ''],
      ['/LIST', 'list', ''],
      ['/Search  中文  关键 词  ', 'search', '中文  关键 词'],
      ['/Model GPT-5.4-Mini', 'model', 'GPT-5.4-Mini'],
      ['/effort high', 'effort', 'high'],
      ['/image Red car', 'image', 'Red car'],
      ['/ocr 发票号码', 'ocr', '发票号码'],
      ['/ocr', 'ocr', ''],
      ['/history 5', 'history', '5'],
      ['/status', 'status', ''],
      ['/new', 'new', ''],
      ['/NEW', 'new', ''],
      ['/new extra', 'new', 'extra'],
      ['/clear', 'clear', ''],
      ['/foo', 'unknown', ''],
      ['/未知  参数 A', 'unknown', '参数 A'],
      ['/  bad', 'unknown', 'bad'],
      ['/toString', 'unknown', ''],
    ];
    for (const [input, name, argument] of cases)
      expect(parseAiCommand(input)).toEqual({ name, argument });
  });

  test('matches slash prefixes, shows all for / and /help, and hides after spaces', () => {
    for (const q of ['/', ' /', '/help', '/HELP'])
      expect(matchingAiCommands(q)).toEqual([...AI_COMMANDS]);
    expect(matchingAiCommands('/s')).toEqual(['search', 'status']);
    expect(matchingAiCommands('/H')).toEqual(['history', 'help']);
    expect(matchingAiCommands('/mo')).toEqual(['model']);
    expect(matchingAiCommands('/n')).toEqual(['new']);
    expect(matchingAiCommands('/NEW')).toEqual(['new']);
    expect(matchingAiCommands('/c')).toEqual(['clear']);
    for (const q of ['', 'hi', '//', '//list', '/ ', '/help ', '/search 中文', '/xyz', '/中文'])
      expect(matchingAiCommands(q)).toEqual([]);
  });

  test('provides bilingual translations for /new, /clear, and empty-thread hints', () => {
    for (const locale of ['en', 'zh-CN'] as const) {
      for (const key of [
        'ai_command_new',
        'ai_new_conversation',
        'ai_command_clear',
        'ai_thread_empty',
      ]) {
        const text = translate(locale, key);
        expect(text).not.toBe(key);
        expect(text.trim().length).toBeGreaterThan(0);
      }
      expect(translate(locale, 'ai_new_conversation')).toContain('/new');
      expect(translate(locale, 'ai_thread_empty')).toContain('/new');
    }
  });
});
