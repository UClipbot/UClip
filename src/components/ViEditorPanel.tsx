import type { RefObject } from 'react';
import { t } from '../i18n';
import './viEditor.css';

export type ViEditorMode = 'normal' | 'insert' | 'visual' | 'line' | 'block' | 'replace';

type ViEditorPanelProps = {
  hostRef: RefObject<HTMLDivElement | null>;
  mode: ViEditorMode;
  line: number;
  column: number;
  lines: number;
  keys: string;
};

const MAX_PENDING_KEYS_LENGTH = 16;

const MODE_LABELS: Record<ViEditorMode, string> = {
  normal: 'editor_vi_normal',
  insert: 'editor_vi_insert',
  visual: 'editor_vi_visual',
  line: 'editor_vi_visual_line',
  block: 'editor_vi_visual_block',
  replace: 'editor_vi_replace',
};

const MODE_HINTS: Record<ViEditorMode, string> = {
  normal: 'editor_vi_panel_normal_hint',
  insert: 'editor_vi_insert_hint',
  visual: 'editor_vi_panel_visual_hint',
  line: 'editor_vi_panel_visual_hint',
  block: 'editor_vi_panel_visual_hint',
  replace: 'editor_vi_panel_replace_hint',
};

function formatPendingKeys(keys: string): string {
  if (keys.length <= MAX_PENDING_KEYS_LENGTH) return keys;
  return `…${keys.slice(-(MAX_PENDING_KEYS_LENGTH - 1))}`;
}

export function ViEditorPanel({ hostRef, mode, line, column, lines, keys }: ViEditorPanelProps) {
  const pendingKeys = keys ? formatPendingKeys(keys) : '';
  const linesLabel =
    lines === 1 ? t('editor_vi_total_lines_one') : t('editor_vi_total_lines', { 0: lines });

  return (
    <div className="vi-editor-panel">
      <div className="vi-editor-host" ref={hostRef} data-testid="vi-editor" />
      <div className="vi-editor-status">
        <span
          className="vi-editor-mode"
          data-testid="editor-vi-mode"
          data-mode={mode}
          role="status"
          aria-live="polite"
          aria-atomic="true"
        >
          {t(MODE_LABELS[mode])}
        </span>
        {pendingKeys && (
          <span className="vi-editor-keys" title={keys}>
            {pendingKeys}
          </span>
        )}
        <span className="vi-editor-meta">
          <span className="vi-editor-position">
            {t('editor_vi_position', { 0: line, 1: column })}
          </span>
          <span className="vi-editor-sep" aria-hidden="true">
            ·
          </span>
          <span className="vi-editor-lines">{linesLabel}</span>
        </span>
      </div>
      <p className="vi-editor-hint">{t(MODE_HINTS[mode])}</p>
    </div>
  );
}
