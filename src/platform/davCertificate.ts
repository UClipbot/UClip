import { useRef, useState } from 'react';
import type { SyncRemoteSettings } from '../generated/contracts';

// Fits alongside the URL and credentials in the 16 KiB sync profile.
export const MAX_DAV_CERTIFICATE_BYTES = 8192;

export function isSingleDavCertificate(pem: string) {
  // This checks the envelope only. Rustls validates the actual certificate before storage.
  return (
    pem.length <= MAX_DAV_CERTIFICATE_BYTES &&
    /^-----BEGIN CERTIFICATE-----\r?\n[A-Za-z0-9+/=\r\n]+\r?\n-----END CERTIFICATE-----$/.test(
      pem.trim(),
    )
  );
}

function origin(url: string) {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
}

type Draft = { enabled: boolean; pem: string; loading?: boolean; failed?: boolean };

export function useDavCertificate(remote: SyncRemoteSettings | null | undefined) {
  const saved = remote?.kind === 'webdav' ? remote : null;
  const [draft, setDraft] = useState<Draft | null>(null);
  const generation = useRef(0);
  const currentUrl = useRef<string | null>(null);
  const savedPem = saved?.trustedCertificatePem ?? '';
  const { enabled, pem, loading = false, failed } = draft ?? { enabled: !!savedPem, pem: savedPem };
  const invalid = !!failed || (!!pem && !isSingleDavCertificate(pem));

  function reset() {
    generation.current++;
    currentUrl.current = null;
    setDraft(null);
  }

  function onEnable(value: boolean) {
    generation.current++;
    setDraft({ enabled: value, pem: '' });
  }

  function changeUrl(value: string) {
    const previous = origin(currentUrl.current ?? saved?.url ?? '');
    currentUrl.current = value;
    if (previous && previous !== origin(value)) onEnable(false);
  }

  function onPem(value: string) {
    generation.current++;
    const failed = /PRIVATE KEY/.test(value);
    setDraft({ enabled: true, pem: failed ? '' : value, failed });
  }

  async function onFile(file: File) {
    const request = ++generation.current;
    setDraft({ enabled: true, pem: '', loading: true });
    let text = '';
    try {
      if (file.size <= MAX_DAV_CERTIFICATE_BYTES) text = (await file.text()).trim();
    } catch {
      // A failed import must not silently reuse the previous certificate.
    }
    if (request !== generation.current) return;
    const valid = isSingleDavCertificate(text);
    setDraft({ enabled: true, pem: valid ? text : '', failed: !valid });
  }

  return {
    field: { enabled, pem, invalid, loading, onEnable, onPem, onFile },
    blocked: enabled && (loading || invalid || !pem.trim()),
    changeUrl,
    reset,
  };
}
