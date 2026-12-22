import { useState } from 'react';
import { t } from '../i18n';
import {
  aiPanelWidthBounds,
  readStoredAiPanelWidth,
  resolveAiPanelWidth,
  writeStoredAiPanelWidth,
} from '../platform/aiPanelWidth';
import { PanelResizer } from './PanelResizer';

export function AiPanelResizer() {
  const [preferred, setPreferred] = useState(() => readStoredAiPanelWidth());

  return (
    <PanelResizer
      panel="ai-panel"
      side="right"
      controls="ai-assistant-panel"
      label={t('ai_panel_resize')}
      title={t('ai_panel_resize_hint')}
      preferred={preferred}
      getBounds={aiPanelWidthBounds}
      resolveWidth={resolveAiPanelWidth}
      onChange={(next) => {
        setPreferred(next);
        writeStoredAiPanelWidth(next);
      }}
    />
  );
}
