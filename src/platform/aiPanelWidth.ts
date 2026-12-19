export const AI_PANEL_WIDTH_STORAGE_KEY = 'uclip-ai-panel-width-v1';
export const AI_PANEL_DEFAULT_WIDTH = 360;
export const AI_PANEL_MIN_WIDTH = 240;
export const AI_PANEL_NARROW_MIN_WIDTH = 196;
const AI_PANEL_NARROW_MAX_DEFAULT_WIDTH = 248;
export const LEFT_PANEL_MIN_WIDTH = 240;
export const LEFT_PANEL_NARROW_MIN_WIDTH = 200;
const AI_PANEL_NARROW_BREAKPOINT = 520;

const AI_PANEL_MAX_STORED_WIDTH = 8192;

export type WidthStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

export function aiPanelWidthBounds(workspaceWidth: number) {
  const available = Math.floor(workspaceWidth);
  if (!Number.isFinite(available) || available <= 0) return { min: 0, max: 0 };
  if (available < AI_PANEL_NARROW_MIN_WIDTH + LEFT_PANEL_NARROW_MIN_WIDTH) {
    const fallback = Math.min(AI_PANEL_NARROW_MIN_WIDTH, Math.round(available * 0.47));
    return { min: fallback, max: fallback };
  }
  // Leave a usable drag range even in the 480px minimum desktop window.
  const scaledMin = Math.round(available * 0.42);
  const min = Math.min(AI_PANEL_MIN_WIDTH, Math.max(AI_PANEL_NARROW_MIN_WIDTH, scaledMin));
  const minLeft = Math.min(LEFT_PANEL_MIN_WIDTH, Math.max(LEFT_PANEL_NARROW_MIN_WIDTH, scaledMin));
  return { min, max: Math.max(min, available - minLeft) };
}

export function defaultAiPanelWidth(workspaceWidth: number, viewportWidth?: number): number {
  const available = Math.floor(workspaceWidth);
  if (!Number.isFinite(available) || available <= 0) return 0;
  const bounds = aiPanelWidthBounds(available);
  const narrow = (viewportWidth ?? available) <= AI_PANEL_NARROW_BREAKPOINT;
  const natural = narrow
    ? Math.min(
        AI_PANEL_NARROW_MAX_DEFAULT_WIDTH,
        Math.max(AI_PANEL_NARROW_MIN_WIDTH, Math.round(available * 0.47)),
      )
    : Math.min(AI_PANEL_DEFAULT_WIDTH, Math.round(available * 0.46));
  return Math.min(bounds.max, Math.max(bounds.min, natural));
}

export function clampAiPanelWidth(desiredWidth: number, workspaceWidth: number): number {
  const bounds = aiPanelWidthBounds(workspaceWidth);
  if (bounds.max <= 0) return 0;
  if (!Number.isFinite(desiredWidth)) return defaultAiPanelWidth(workspaceWidth);
  return Math.min(bounds.max, Math.max(bounds.min, Math.round(desiredWidth)));
}

export function resolveAiPanelWidth(
  preferredWidth: number | null,
  workspaceWidth: number,
  viewportWidth?: number,
): number {
  if (preferredWidth === null || !Number.isFinite(preferredWidth)) {
    return defaultAiPanelWidth(workspaceWidth, viewportWidth);
  }
  return clampAiPanelWidth(preferredWidth, workspaceWidth);
}

export function parseAiPanelWidth(raw: string | null): number | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!/^\d+(?:\.\d+)?$/.test(trimmed)) return null;
  const value = Math.round(Number(trimmed));
  if (
    !Number.isFinite(value) ||
    value < AI_PANEL_NARROW_MIN_WIDTH ||
    value > AI_PANEL_MAX_STORED_WIDTH
  ) {
    return null;
  }
  return value;
}

export function readStoredAiPanelWidth(storage?: WidthStorage | null): number | null {
  try {
    const target = storage === undefined ? localStorage : storage;
    return parseAiPanelWidth(target?.getItem(AI_PANEL_WIDTH_STORAGE_KEY) ?? null);
  } catch {
    return null;
  }
}

export function writeStoredAiPanelWidth(
  width: number | null,
  storage?: WidthStorage | null,
): boolean {
  try {
    const target = storage === undefined ? localStorage : storage;
    if (!target) return false;
    if (width === null) {
      target.removeItem(AI_PANEL_WIDTH_STORAGE_KEY);
    } else {
      const normalized = parseAiPanelWidth(String(width));
      if (normalized === null) return false;
      target.setItem(AI_PANEL_WIDTH_STORAGE_KEY, String(normalized));
    }
    return true;
  } catch {
    // A blocked WebView storage area must not prevent resizing for this session.
    return false;
  }
}
