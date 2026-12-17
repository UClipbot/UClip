import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const cli = fileURLToPath(new URL('../node_modules/@tauri-apps/cli/tauri.js', import.meta.url));
const linuxBundles = ['deb', 'appimage', 'rpm', 'tar.gz'];
const platforms = {
  linux: { defaults: linuxBundles, bundles: linuxBundles },
  win32: { defaults: ['nsis'], bundles: ['nsis', 'msi'] },
  darwin: { defaults: ['app', 'dmg'], bundles: ['app', 'dmg'] },
};

const help = `Usage: npm run package -- [options]

Build desktop packages that include the uclip CLI (release by default).
  --bundles <list>  Comma-separated formats; Linux: deb,appimage,rpm,tar.gz;
                    Windows: nsis,msi; macOS: app,dmg
  --target <triple> Rust target on the same OS (or universal-apple-darwin)
  --debug           Debug build with the isolated development app identifier
  --dry-run         Preview the build without running it
  --help            Show this help

Defaults: Linux deb,appimage,rpm,tar.gz; Windows nsis; macOS app,dmg.
Windows installers download WebView2 Evergreen during setup if it is missing.
Install dependencies with npm ci first. Cargo always uses --locked.
Outputs: target/[<target>/]<release|debug>/bundle/ (unless Cargo overrides it).
`;

export function packageOptions(argv, platform = process.platform, arch = process.arch) {
  const supported = platforms[platform];
  if (!supported) throw new Error(`Unsupported packaging host: ${platform}`);
  const options = { bundles: supported.defaults, debug: false, dryRun: false };
  const seen = new Set();
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (seen.has(flag)) throw new Error(`Repeated option: ${flag}`);
    seen.add(flag);
    switch (flag) {
      case '--debug':
        options.debug = true;
        break;
      case '--dry-run':
        options.dryRun = true;
        break;
      case '--bundles':
      case '--target': {
        const value = argv[++i];
        if (!value || value.startsWith('-')) throw new Error(`Missing value for ${flag}`);
        if (flag === '--bundles') options.bundles = value.split(',');
        else options.target = value;
        break;
      }
      default:
        throw new Error(`Unknown option: ${flag}. Use --help for supported options.`);
    }
  }
  if (options.bundles.some((bundle) => !supported.bundles.includes(bundle))) {
    throw new Error(`Bundle formats on ${platform}: ${supported.bundles.join(',')}`);
  }
  options.bundles = [...new Set(options.bundles)];
  if (options.target) {
    const patterns = {
      linux: /^(x86_64|aarch64)-unknown-linux-gnu$/,
      win32: /^(x86_64|aarch64|i686)-pc-windows-msvc$/,
      darwin: /^(x86_64|aarch64|universal)-apple-darwin$/,
    };
    if (!patterns[platform].test(options.target)) {
      throw new Error(
        `Unsupported target ${options.target} on ${platform}; use a native desktop target.`,
      );
    }
    // linuxdeploy does not support packaging AppImages for a different CPU.
    const nativeCpu = { x64: 'x86_64', arm64: 'aarch64' }[arch];
    if (
      platform === 'linux' &&
      options.bundles.includes('appimage') &&
      !options.target.startsWith(`${nativeCpu}-`)
    ) {
      throw new Error('AppImage must be packaged on the matching CPU architecture.');
    }
  }
  return options;
}

export function buildArguments(options, cliPath = '../target/uclip-package/uclip') {
  const args = ['build', '--ci'];
  if (options.debug) args.push('--debug', '--config', 'src-tauri/tauri.dev.conf.json');
  const bundles = options.bundles.filter((bundle) => bundle !== 'tar.gz');
  if (bundles.length > 0) {
    args.push('--config', JSON.stringify({ bundle: { active: true, externalBin: [cliPath] } }));
    args.push('--bundles', bundles.join(','));
  } else {
    args.push('--no-bundle');
  }
  if (options.target) args.push('--target', options.target);
  args.push('--', '--locked');
  return args;
}

export function cliTargets(target) {
  return target === 'universal-apple-darwin'
    ? ['x86_64-apple-darwin', 'aarch64-apple-darwin']
    : [target];
}

export function tarArchiveName(version, target) {
  const arch = { x86_64: 'amd64', aarch64: 'arm64' }[target.split('-')[0]];
  if (!arch) throw new Error(`Unsupported Linux archive architecture for target: ${target}`);
  return `UClip_${version}_${arch}`;
}

function run(executable, args, options = {}) {
  const result = spawnSync(executable, args, { cwd: root, stdio: 'inherit', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${executable} exited with status ${result.status}`);
  return result.stdout;
}

export function createTarGzArchive({ targetDirectory, options, version, target, stage }) {
  const profile = options.debug ? 'debug' : 'release';
  const source = join(targetDirectory, options.target ?? '', profile);
  const name = tarArchiveName(version, target);
  const directory = join(stage, name);
  mkdirSync(directory);
  for (const binary of ['uclip-desktop', 'uclip']) {
    copyFileSync(join(source, binary), join(directory, binary));
  }

  // Keep the builder's username and umask out of the archive.
  const archive = `${name}.tar.gz`;
  const staged = join(stage, archive);
  run('tar', [
    '--owner=0',
    '--group=0',
    '--numeric-owner',
    '--mode=755',
    '-czf',
    staged,
    '-C',
    stage,
    name,
  ]);
  const outputDir = join(source, 'bundle', 'tar.gz');
  mkdirSync(outputDir, { recursive: true });
  const output = join(outputDir, archive);
  copyFileSync(staged, output);
  return output;
}

function stageCli(options, targetDirectory, stage, minimumMacVersion) {
  const host = /^host: (\S+)$/m.exec(
    run('rustc', ['-vV'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }),
  )?.[1];
  if (!host) throw new Error('Could not determine the Rust host target.');
  const target = options.target ?? host;
  const profile = options.debug ? 'debug' : 'release';
  const extension = process.platform === 'win32' ? '.exe' : '';
  const env = { ...process.env };
  if (process.platform === 'darwin') {
    env.MACOSX_DEPLOYMENT_TARGET = minimumMacVersion;
  }
  const binaries = cliTargets(target).map((architecture) => {
    const args = ['build', '--locked', '-p', 'uclip-cli', '--bin', 'uclip'];
    if (!options.debug) args.push('--release');
    if (options.target) args.push('--target', architecture);
    run('cargo', args, { env });
    const built = join(
      targetDirectory,
      options.target ? architecture : '',
      profile,
      `uclip${extension}`,
    );
    if (options.bundles.length === 1 && options.bundles[0] === 'tar.gz') return built;
    const staged = join(stage, `uclip-${architecture}${extension}`);
    copyFileSync(built, staged);
    return staged;
  });
  if (binaries.length > 1) {
    run('lipo', ['-create', ...binaries, '-output', join(stage, `uclip-${target}`)]);
  }
  return target;
}

export function checkVersions(npmVersion, lockVersion, appVersion, rustVersion) {
  if (![lockVersion, appVersion, rustVersion].every((version) => version === npmVersion)) {
    throw new Error(
      `Version mismatch: package.json=${npmVersion}, package-lock.json=${lockVersion}, tauri.conf.json=${appVersion}, Cargo workspace=${rustVersion}. Update versions together.`,
    );
  }
}

function main() {
  if (process.argv.includes('--help')) {
    process.stdout.write(help);
    return 0;
  }
  const options = packageOptions(process.argv.slice(2));
  if (options.dryRun) {
    // JSON preserves spaces and quotes on every host; this is a preview, not shell code.
    console.log(JSON.stringify([process.execPath, cli, ...buildArguments(options)], null, 2));
    if (options.bundles.includes('tar.gz')) {
      console.error('Then create bundle/tar.gz/ with uclip-desktop and uclip.');
    }
    return 0;
  }
  if (!existsSync(cli)) throw new Error('Local Tauri CLI is missing. Run npm ci first.');
  const metadata = spawnSync(
    'cargo',
    ['metadata', '--no-deps', '--format-version', '1', '--locked'],
    {
      cwd: root,
      encoding: 'utf8',
    },
  );
  if (metadata.error) throw metadata.error;
  if (metadata.status !== 0) {
    process.stderr.write(metadata.stderr);
    return metadata.status ?? 1;
  }
  const json = (path) => JSON.parse(readFileSync(new URL(path, pathToFileURL(root)), 'utf8'));
  const workspace = JSON.parse(metadata.stdout);
  const rustPackage = workspace.packages.find((pkg) => pkg.name === 'uclip-desktop');
  const config = json('src-tauri/tauri.conf.json');
  checkVersions(
    json('package.json').version,
    json('package-lock.json').packages[''].version,
    config.version,
    rustPackage?.version,
  );
  console.log(
    `Packaging ${options.bundles.join(', ')} (${options.debug ? 'debug/dev' : 'release'})…`,
  );
  // Each package build gets its own staging paths, including for universal macOS builds.
  const stageRoot = join(root, 'target');
  mkdirSync(stageRoot, { recursive: true });
  const stage = mkdtempSync(join(stageRoot, 'uclip-package-'));
  try {
    const target = stageCli(
      options,
      workspace.target_directory,
      stage,
      config.bundle.macOS.minimumSystemVersion,
    );
    const cliPath = relative(join(root, 'src-tauri'), join(stage, 'uclip')).split(sep).join('/');
    run(process.execPath, [cli, ...buildArguments(options, cliPath)]);
    if (options.bundles.includes('tar.gz')) {
      const archive = createTarGzArchive({
        targetDirectory: workspace.target_directory,
        options,
        version: config.version,
        target,
        stage,
      });
      console.log(`Created ${archive}`);
    }
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(`Packaging failed: ${error.message}`);
    process.exitCode = 1;
  }
}
