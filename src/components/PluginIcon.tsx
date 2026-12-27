import type { ReactNode } from 'react';
import { Icon } from './Icon';

export type PluginIconTone =
  'accent' | 'blue' | 'green' | 'lavender' | 'peach' | 'danger' | 'neutral';

type PluginIconSpec = {
  tone: PluginIconTone;
  render: () => ReactNode;
};

function Svg({ children }: { children: ReactNode }) {
  return (
    <svg
      width={18}
      height={18}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

const OFFICIAL_ICONS: Readonly<Record<string, PluginIconSpec>> = {
  'app.uclip.base64': {
    tone: 'lavender',
    render: () => (
      <Svg>
        <rect x="3.5" y="4.5" width="7" height="7" rx="1.5" />
        <rect x="13.5" y="12.5" width="7" height="7" rx="1.5" />
        <path d="M13.5 7.5h4a2 2 0 0 1 2 2v1" />
        <path d="m17.5 8.5 2 2 2-2" />
        <path d="M10.5 16.5h-4a2 2 0 0 1-2-2v-1" />
        <path d="m6.5 15.5-2-2-2 2" />
      </Svg>
    ),
  },
  'app.uclip.clip-item-encode': {
    tone: 'accent',
    render: () => (
      <Svg>
        <rect x="3.5" y="3.5" width="6.5" height="6.5" rx="1.2" />
        <rect x="14" y="3.5" width="6.5" height="6.5" rx="1.2" />
        <rect x="3.5" y="14" width="6.5" height="6.5" rx="1.2" />
        <path d="M14 14h2.5v2.5H14zM19 14h1.5M14 19.5h2.5M19 17.5v3h1.5" />
      </Svg>
    ),
  },
  'app.uclip.color': {
    tone: 'peach',
    render: () => (
      <Svg>
        <path d="M12 3.2 6.8 10.6a6.4 6.4 0 1 0 10.4 0L12 3.2Z" />
        <path d="M9.6 15.2a2.8 2.8 0 0 0 3.4 2.1" />
      </Svg>
    ),
  },
  'app.uclip.config': {
    tone: 'blue',
    render: () => (
      <Svg>
        <path d="M4 6.5h4.5M13.5 6.5H20" />
        <circle cx="11" cy="6.5" r="2.2" />
        <path d="M4 12h9.5M18.5 12H20" />
        <circle cx="16" cy="12" r="2.2" />
        <path d="M4 17.5h2.5M11.5 17.5H20" />
        <circle cx="9" cy="17.5" r="2.2" />
      </Svg>
    ),
  },
  'app.uclip.copy-file': {
    tone: 'peach',
    render: () => (
      <Svg>
        <path d="M13.5 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9l-5.5-5.5Z" />
        <path d="M13.5 3.5V9H19" />
        <path d="M9.5 14.5h5m-2-2 2 2-2 2" />
      </Svg>
    ),
  },
  'app.uclip.extract': {
    tone: 'green',
    render: () => (
      <Svg>
        <path d="M4 5h16l-6.2 7.2v5.3l-3.6 1.8v-7.1L4 5Z" />
      </Svg>
    ),
  },
  'app.uclip.hash': {
    tone: 'lavender',
    render: () => (
      <Svg>
        <path d="M9.5 4.5 7.5 19.5M16.5 4.5l-2 15M4.5 9.5h15M3.5 14.5h15" />
      </Svg>
    ),
  },
  'app.uclip.image': {
    tone: 'green',
    render: () => <Icon name="image" size={18} />,
  },
  'app.uclip.json': {
    tone: 'accent',
    render: () => (
      <Svg>
        <path d="M8.5 4.5C6.5 4.5 6 5.7 6 7.5v2.2c0 1.2-.8 2.3-2 2.3 1.2 0 2 1.1 2 2.3v2.2c0 1.8.5 3 2.5 3" />
        <path d="M15.5 4.5c2 0 2.5 1.2 2.5 3v2.2c0 1.2.8 2.3 2 2.3-1.2 0-2 1.1-2 2.3v2.2c0 1.8-.5 3-2.5 3" />
        <circle cx="12" cy="9.5" r="0.9" fill="currentColor" stroke="none" />
        <circle cx="12" cy="14.5" r="0.9" fill="currentColor" stroke="none" />
      </Svg>
    ),
  },
  'app.uclip.jwt': {
    tone: 'peach',
    render: () => (
      <Svg>
        <circle cx="8.2" cy="12" r="3.7" />
        <path d="M12 12h8.5M17.5 12v3M20.5 12v2.2" />
      </Svg>
    ),
  },
  'app.uclip.list': {
    tone: 'blue',
    render: () => (
      <Svg>
        <path d="M9 6h11M9 12h11M9 18h11" />
        <circle cx="4.5" cy="6" r="1.2" fill="currentColor" stroke="none" />
        <circle cx="4.5" cy="12" r="1.2" fill="currentColor" stroke="none" />
        <circle cx="4.5" cy="18" r="1.2" fill="currentColor" stroke="none" />
      </Svg>
    ),
  },
  'app.uclip.naming': {
    tone: 'lavender',
    render: () => (
      <Svg>
        <path d="m3.5 17 3.6-10 3.6 10M4.8 14h4.6" />
        <path d="M14.2 12.2a2.4 2.4 0 0 1 4.4 1.3V17m0-2.5h-2.3a1.8 1.8 0 0 0 0 3.5c1.1 0 2-.7 2.3-1.5" />
        <path d="M13.5 6.5h6m-2-2 2 2-2 2" />
      </Svg>
    ),
  },
  'app.uclip.ocr': {
    tone: 'green',
    render: () => (
      <Svg>
        <path d="M4 8.5V5.5A1.5 1.5 0 0 1 5.5 4h3M15.5 4h3A1.5 1.5 0 0 1 20 5.5v3M20 15.5v3a1.5 1.5 0 0 1-1.5 1.5h-3M8.5 20h-3A1.5 1.5 0 0 1 4 18.5v-3" />
        <path d="M7.5 8.5h9M7.5 12h9M7.5 15.5h5.5" />
      </Svg>
    ),
  },
  'app.uclip.path': {
    tone: 'peach',
    render: () => (
      <Svg>
        <path d="M3.5 7.5V6a1.5 1.5 0 0 1 1.5-1.5h4.2l1.8 2H19a1.5 1.5 0 0 1 1.5 1.5v10a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5V7.5Z" />
        <path d="m10 15.5 4-5" />
      </Svg>
    ),
  },
  'app.uclip.qr-scanner': {
    tone: 'green',
    render: () => (
      <Svg>
        <path d="M4 8.5V5.5A1.5 1.5 0 0 1 5.5 4h3M15.5 4h3A1.5 1.5 0 0 1 20 5.5v3M20 15.5v3a1.5 1.5 0 0 1-1.5 1.5h-3M8.5 20h-3A1.5 1.5 0 0 1 4 18.5v-3" />
        <path d="M6.5 12h11" />
      </Svg>
    ),
  },
  'app.uclip.radix': {
    tone: 'lavender',
    render: () => (
      <Svg>
        <rect x="4" y="4.5" width="5" height="6.5" rx="2.2" />
        <path d="M14 5.5 15.8 4.5V11M13.8 11h4" />
        <path d="M4.5 19.5V14h4.2M4.5 16.8h3.2" />
        <path d="m14.2 14.5 4.8 4.8m0-4.8-4.8 4.8" />
      </Svg>
    ),
  },
  'app.uclip.redact': {
    tone: 'danger',
    render: () => (
      <Svg>
        <path d="M12 3.5 19 6v5.5c0 4.6-7 8.8-7 8.8s-7-4.2-7-8.8V6l7-2.5Z" />
        <path d="M8.5 11.8h7" />
        <path d="M9.5 14.8h5" />
      </Svg>
    ),
  },
  'app.uclip.sql': {
    tone: 'blue',
    render: () => (
      <Svg>
        <ellipse cx="12" cy="6.2" rx="7" ry="2.7" />
        <path d="M5 6.2v11.6c0 1.5 3.1 2.7 7 2.7s7-1.2 7-2.7V6.2" />
        <path d="M5 12c0 1.5 3.1 2.7 7 2.7s7-1.2 7-2.7" />
      </Svg>
    ),
  },
  'app.uclip.table': {
    tone: 'green',
    render: () => (
      <Svg>
        <rect x="3.5" y="4.5" width="17" height="15" rx="2" />
        <path d="M3.5 9.5h17M3.5 14.5h17M9.5 9.5v10M15 9.5v10" />
      </Svg>
    ),
  },
  'app.uclip.text-cleanup': {
    tone: 'accent',
    render: () => (
      <Svg>
        <path d="M4 7h9M4 12h7M4 17h6" />
        <path d="m17 5 1 2.7L20.7 8.7 18 9.7 17 12.4l-1-2.7-2.7-1L16 7.7 17 5Z" />
        <path d="m15.5 15 1.5 1.5 3-3" />
      </Svg>
    ),
  },
  'app.uclip.timestamp': {
    tone: 'blue',
    render: () => (
      <Svg>
        <circle cx="12" cy="12" r="8.2" />
        <path d="M12 7.5V12l3.2 2" />
      </Svg>
    ),
  },
  'app.uclip.translate': {
    tone: 'accent',
    render: () => <Icon name="translate" size={18} />,
  },
  'app.uclip.unicode': {
    tone: 'lavender',
    render: () => (
      <Svg>
        <path d="M5 5.5v6.2a4.3 4.3 0 0 0 8.6 0V5.5" />
        <path d="M16.5 11.5h5M19 9v5" />
        <path d="M5 19h14" />
      </Svg>
    ),
  },
  'app.uclip.url': {
    tone: 'blue',
    render: () => <Icon name="link" size={18} />,
  },
};

function iconSpec(pluginId: string) {
  return Object.prototype.hasOwnProperty.call(OFFICIAL_ICONS, pluginId)
    ? OFFICIAL_ICONS[pluginId]
    : undefined;
}

export function PluginGlyph({ pluginId }: { pluginId: string }) {
  return iconSpec(pluginId)?.render() ?? <Icon name="puzzle" size={18} />;
}

export function PluginIcon({
  pluginId,
  badge = null,
}: {
  pluginId: string;
  badge?: 'update' | 'local' | 'online' | null;
}) {
  const tone = iconSpec(pluginId)?.tone ?? 'neutral';

  return (
    <span
      className={`pm-icon pm-icon-${tone}`}
      data-testid={`plugin-icon-${pluginId}`}
      aria-hidden="true"
    >
      <PluginGlyph pluginId={pluginId} />
      {badge ? <span className={`pm-icon-dot pm-icon-dot-${badge}`} /> : null}
    </span>
  );
}
