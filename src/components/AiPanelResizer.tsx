import { useState } from 'react';
import { t } from '../i18n';
import {
  aiPanelWidthBounds,
  readStoredAiPanelWidth,
  resolveAiPanelWidth,
  writeStoredAiPanelWidth,
} from '../platform/aiPanelWidth';
import { PanelResizer } from './PanelResizer';

export function AiPanelResizer({ reservedWidth }: { reservedWidth: number }) {
  const [preferred, setPreferred] = useState(() => readStoredAiPanelWidth());

  return (
    <PanelResizer
      panel="ai-panel"
      side="right"
      controls="right-inspector-panel"
      label={t('ai_panel_resize')}
      title={t('ai_panel_resize_hint')}
      preferred={preferred}
      getBounds={(available) => aiPanelWidthBounds(available - reservedWidth)}
      resolveWidth={(width, available, viewport) =>
        resolveAiPanelWidth(width, available - reservedWidth, viewport)
      }
      onChange={(next) => {
        setPreferred(next);
        writeStoredAiPanelWidth(next);
      }}
    />
  );
}
