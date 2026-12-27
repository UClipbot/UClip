import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, test } from 'vitest';
import { DavCertificateField } from '../components/DavCertificateField';
import { safeError } from './client';
import { isSingleDavCertificate, MAX_DAV_CERTIFICATE_BYTES } from './davCertificate';

const pem = '-----BEGIN CERTIFICATE-----\nYWJjZA==\n-----END CERTIFICATE-----';

test('WebDAV certificate input accepts a single PEM envelope, including Windows line endings', () => {
  expect(isSingleDavCertificate(pem)).toBe(true);
  expect(isSingleDavCertificate(pem.replaceAll('\n', '\r\n') + '\r\n')).toBe(true);
  for (const input of [
    '',
    pem + '\n' + pem,
    pem.replaceAll('CERTIFICATE', 'PRIVATE KEY'),
    pem + '\n-----BEGIN PRIVATE KEY-----',
    ' '.repeat(MAX_DAV_CERTIFICATE_BYTES) + pem,
  ]) {
    expect(isSingleDavCertificate(input)).toBe(false);
  }
  expect(safeError({ code: 'sync_certificate' }).message).toBe('sync_dav_certificate_failed');
});

test('WebDAV private trust is opt-in and exposes file, paste and error controls only when enabled', () => {
  const field = (enabled: boolean) =>
    renderToStaticMarkup(
      createElement(DavCertificateField, {
        enabled,
        invalid: enabled,
        pem: '',
        loading: false,
        disabled: false,
        onEnable() {},
        onPem() {},
        onFile() {},
      }),
    );
  expect(field(false)).not.toContain('checked=""');
  expect(field(false)).not.toContain('<textarea');
  const open = field(true);
  expect(open).toContain('id="sync-dav-cert-file"');
  expect(open).toContain('id="sync-dav-cert"');
  expect(open).toContain('aria-invalid="true"');
  expect(open).toContain('role="alert"');
});
