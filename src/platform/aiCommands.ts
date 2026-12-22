export const AI_COMMANDS = [
  'list',
  'search',
  'history',
  'image',
  'ocr',
  'model',
  'effort',
  'status',
  'new',
  'clear',
  'help',
] as const;
export type AiCommandName = (typeof AI_COMMANDS)[number];
const COMMAND_SET: ReadonlySet<string> = new Set(AI_COMMANDS);

export function parseAiCommand(
  input: string,
): { name: AiCommandName | 'unknown'; argument: string } | null {
  const trimmed = input.trim();
  if (!trimmed.startsWith('/') || trimmed.startsWith('//')) return null;
  const body = trimmed.slice(1);
  if (!body) return { name: 'help', argument: '' };
  const match = /^(\S+)(?:\s+([\s\S]*))?$/.exec(body);
  const raw = match?.[1]?.toLowerCase() ?? '';
  return {
    name: COMMAND_SET.has(raw) ? (raw as AiCommandName) : 'unknown',
    argument: match ? (match[2] ?? '') : body.trim(),
  };
}

export function matchingAiCommands(input: string): AiCommandName[] {
  const text = input.trimStart();
  if (!text.startsWith('/') || text.startsWith('//') || /\s/.test(text)) return [];
  const prefix = text.slice(1).toLowerCase();
  return !prefix || prefix === 'help'
    ? [...AI_COMMANDS]
    : AI_COMMANDS.filter((name) => name.startsWith(prefix));
}
