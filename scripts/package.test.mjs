import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  readdirSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  buildArguments,
  checkVersions,
  cliTargets,
  createTarGzArchive,
  packageOptions,
  tarArchiveName,
} from './package.mjs';
import {
  collectReleaseFiles,
  expectedReleaseArtifacts,
  expectedReleaseAssets,
  RELEASE_CHECKSUM_FILE,
  unassignedAppleSiliconJob,
  validateReleaseMetadata,
  verifyDownloadedAssets,
} from './release-ci.mjs';

test('preview retries only the unassigned Apple Silicon job', () => {
  const unassigned = {
    id: 42,
    labels: ['macos-latest'],
    conclusion: 'cancelled',
    runner_name: '',
    steps: [],
  };
  const passed = { id: 43, labels: ['windows-latest'], conclusion: 'success' };
  const skipped = { id: 44, conclusion: 'skipped' };
  assert.equal(unassignedAppleSiliconJob([passed, skipped, unassigned]), unassigned);
  assert.equal(unassignedAppleSiliconJob([passed, skipped]), undefined);
  assert.equal(
    unassignedAppleSiliconJob([unassigned, { ...passed, conclusion: 'failure' }]),
    undefined,
  );
  for (const observed of [
    { conclusion: 'failure' },
    { runner_name: 'GitHub Actions 8' },
    { steps: [{ name: 'Set up job' }] },
    { labels: ['ubuntu-22.04'] },
  ]) {
    assert.equal(unassignedAppleSiliconJob([{ ...unassigned, ...observed }]), undefined);
  }
});

test('native hosts select supported installer defaults and lock Cargo dependencies', () => {
  for (const [platform, bundles, tauriBundleArg] of [
    ['linux', ['deb', 'appimage', 'rpm', 'tar.gz'], 'deb,appimage,rpm'],
    ['win32', ['nsis'], 'nsis'],
    ['darwin', ['app', 'dmg'], 'app,dmg'],
  ]) {
    const options = packageOptions([], platform);
    assert.deepEqual(options.bundles, bundles);
    const args = buildArguments(options);
    assert.deepEqual(args.slice(-2), ['--', '--locked']);
    const config = JSON.parse(args[args.indexOf('--config') + 1]);
    assert.deepEqual(config.bundle, {
      active: true,
      externalBin: ['../target/uclip-package/uclip'],
    });
    assert.equal(args[args.indexOf('--bundles') + 1], tauriBundleArg);
    assert.ok(!args.includes('--debug'));
    assert.ok(!args.includes('src-tauri/tauri.dev.conf.json'));
  }
});

test('Linux can build tar.gz alone or alongside native bundles', () => {
  const tar = packageOptions(
    ['--debug', '--bundles', 'tar.gz', '--target', 'aarch64-unknown-linux-gnu'],
    'linux',
  );
  const args = buildArguments(tar);
  assert.ok(args.includes('--no-bundle'));
  assert.ok(!args.includes('--bundles'));
  assert.ok(args.includes('src-tauri/tauri.dev.conf.json'));
  assert.deepEqual(args.slice(-4), ['--target', tar.target, '--', '--locked']);

  const mixed = buildArguments(packageOptions(['--bundles', 'tar.gz,rpm,tar.gz'], 'linux'));
  assert.equal(mixed[mixed.indexOf('--bundles') + 1], 'rpm');
  assert.ok(!mixed.includes('--no-bundle'));

  for (const platform of ['win32', 'darwin']) {
    for (const format of ['tar.gz', 'rpm']) {
      assert.throws(() => packageOptions(['--bundles', format], platform));
    }
  }
});

test('debug installers isolate their identifier, and same-OS targets reach Tauri', () => {
  const args = buildArguments(
    packageOptions(['--debug', '--bundles', 'dmg', '--target', 'universal-apple-darwin'], 'darwin'),
  );
  assert.ok(args.includes('--debug'));
  assert.ok(args.includes('src-tauri/tauri.dev.conf.json'));
  assert.equal(args[args.indexOf('--target') + 1], 'universal-apple-darwin');
  assert.deepEqual(cliTargets('universal-apple-darwin'), [
    'x86_64-apple-darwin',
    'aarch64-apple-darwin',
  ]);
  assert.deepEqual(cliTargets('x86_64-pc-windows-msvc'), ['x86_64-pc-windows-msvc']);
});

test('Windows installers download WebView2 on demand and statically link the MSVC runtime', () => {
  const config = JSON.parse(
    readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'),
  );
  assert.equal(config.bundle.windows.webviewInstallMode.type, 'downloadBootstrapper');
  assert.equal(config.build.windows.staticVCRuntime, true);
});

test('invalid input fails before compiling or silently changing the requested format', () => {
  for (const argv of [
    ['--bundles', 'nsis'],
    ['--bundles', 'deb,'],
    ['--bundles', 'all'],
    ['--bundles'],
    ['--target', '--debug'],
    ['--target', 'x86_64-pc-windows-msvc'],
    ['--config', 'src-tauri/tauri.dev.conf.json'],
    ['--no-bundle'],
    ['--debug', '--debug'],
  ]) {
    assert.throws(() => packageOptions(argv, 'linux'));
  }
  assert.throws(() => packageOptions([], 'freebsd'));
  assert.deepEqual(packageOptions(['--bundles', 'msi,nsis,msi'], 'win32').bundles, ['msi', 'nsis']);
});

test('mismatched application versions stop packaging', () => {
  checkVersions('0.1.0', '0.1.0', '0.1.0', '0.1.0');
  for (let i = 0; i < 4; i += 1) {
    const versions = ['0.1.0', '0.1.0', '0.1.0', '0.1.0'];
    versions[i] = '0.2.0';
    assert.throws(() => checkVersions(...versions), /Version mismatch/);
  }
});

test('AppImage rejects cross-CPU packaging while deb, rpm, and tar.gz allow a configured cross toolchain', () => {
  assert.throws(
    () => packageOptions(['--target', 'aarch64-unknown-linux-gnu'], 'linux', 'x64'),
    /matching CPU/,
  );
  assert.doesNotThrow(() =>
    packageOptions(['--target', 'aarch64-unknown-linux-gnu'], 'linux', 'arm64'),
  );
  for (const bundles of ['deb', 'rpm', 'tar.gz', 'deb,rpm,tar.gz']) {
    assert.doesNotThrow(() =>
      packageOptions(
        ['--bundles', bundles, '--target', 'aarch64-unknown-linux-gnu'],
        'linux',
        'x64',
      ),
    );
  }
});

test('CLI dry-run works outside the repository without starting a build', () => {
  const result = spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL('./package.mjs', import.meta.url)),
      '--bundles',
      process.platform === 'win32' ? 'nsis' : process.platform === 'darwin' ? 'dmg' : 'tar.gz',
      '--dry-run',
    ],
    { cwd: tmpdir(), encoding: 'utf8' },
  );
  assert.equal(result.status, 0, result.stderr);
  const command = JSON.parse(result.stdout);
  assert.equal(command[0], process.execPath);
  assert.deepEqual(command.slice(-2), ['--', '--locked']);

  if (process.platform === 'linux') {
    assert.ok(command.includes('--no-bundle'));
    assert.match(result.stderr, /tar\.gz/);
  }
});

test('CLI invalid options return nonzero with an actionable error', () => {
  const result = spawnSync(
    process.execPath,
    [fileURLToPath(new URL('./package.mjs', import.meta.url)), '--no-bundle'],
    { encoding: 'utf8' },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Unknown option: --no-bundle/);
});

function temporaryDirectory(t) {
  const dir = mkdtempSync(join(tmpdir(), 'uclip-package-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test(
  'Linux tar.gz includes only the two executable files in a versioned directory',
  { skip: process.platform !== 'linux' },
  (t) => {
    const targetDirectory = temporaryDirectory(t);
    const stage = temporaryDirectory(t);
    assert.throws(
      () => tarArchiveName('1.2.3', 'i686-unknown-linux-gnu'),
      /Unsupported Linux archive/,
    );
    for (const [target, options, arch] of [
      ['x86_64-unknown-linux-gnu', {}, 'amd64'],
      ['aarch64-unknown-linux-gnu', { target: 'aarch64-unknown-linux-gnu', debug: true }, 'arm64'],
    ]) {
      const profile = join(
        targetDirectory,
        options.target ?? '',
        options.debug ? 'debug' : 'release',
      );
      const name = `UClip_1.2.3_${arch}`;
      mkdirSync(profile, { recursive: true });
      for (const file of ['uclip', 'uclip-desktop', 'extra.txt']) {
        writeFileSync(join(profile, file), file);
      }
      const archive = createTarGzArchive({
        targetDirectory,
        options,
        version: '1.2.3',
        target,
        stage,
      });
      assert.equal(archive, join(profile, 'bundle', 'tar.gz', name + '.tar.gz'));
      const dest = temporaryDirectory(t);
      execFileSync('tar', ['-xzf', archive, '-C', dest]);
      assert.deepEqual(readdirSync(dest), [name]);
      assert.deepEqual(readdirSync(join(dest, name)).sort(), ['uclip', 'uclip-desktop']);
      for (const file of ['uclip', 'uclip-desktop']) {
        const path = join(dest, name, file);
        assert.equal(readFileSync(path, 'utf8'), file);
        assert.ok(statSync(path).mode & 0o100);
      }
    }
  },
);

test('release checks require the six packages and their SHA-256 manifest', async (t) => {
  const version = '1.2.3';
  const names = expectedReleaseAssets(version);
  const rpm = 'UClip-1.2.3-1.x86_64.rpm';
  const tarball = 'UClip_1.2.3_amd64.tar.gz';
  assert.deepEqual(
    names.sort(),
    [
      rpm,
      'UClip_1.2.3_amd64.deb',
      'UClip_1.2.3_amd64.AppImage',
      tarball,
      'UClip_1.2.3_x64-setup.exe',
      'UClip_1.2.3_aarch64.dmg',
    ].sort(),
  );
  const release = {
    isDraft: false,
    isPrerelease: true,
    assets: [...names, RELEASE_CHECKSUM_FILE].map((name) => ({ name })),
  };
  const validate = (overrides) =>
    validateReleaseMetadata({ ...release, ...overrides }, 'v1.2.3', names);
  validate({});
  assert.throws(() => validate({ isDraft: true }));
  assert.throws(() => validate({ assets: release.assets.filter((asset) => asset.name !== rpm) }));
  assert.throws(() => validate({ assets: [...release.assets, { name: 'extra' }] }));

  const input = temporaryDirectory(t);
  const output = join(input, 'release-files');
  for (const { artifact, name } of expectedReleaseArtifacts(version)) {
    const dir = join(input, artifact, 'bundle');
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, name), name);
  }
  await collectReleaseFiles(input, output, version);
  assert.deepEqual(readdirSync(output).sort(), release.assets.map((asset) => asset.name).sort());
  await verifyDownloadedAssets(output, names);
  writeFileSync(join(output, rpm), 'tampered');
  await assert.rejects(verifyDownloadedAssets(output, names), /Checksum mismatch/);

  const linux = join(input, 'uclip-ubuntu-22.04');
  writeFileSync(join(linux, rpm), 'duplicate');
  await assert.rejects(collectReleaseFiles(input, join(input, 'duplicate'), version), /found 2/);
  rmSync(join(linux, rpm));
  rmSync(join(linux, 'bundle', tarball));
  writeFileSync(join(input, 'uclip-windows-latest', tarball), 'wrong platform');
  await assert.rejects(collectReleaseFiles(input, join(input, 'wrong'), version), /found 0/);
});
