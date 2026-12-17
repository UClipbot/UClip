import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  copyFileSync,
  createReadStream,
  constants,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
export const RELEASE_CHECKSUM_FILE = 'SHA256SUMS.txt';

export function expectedReleaseArtifacts(version) {
  return [
    { artifact: 'uclip-ubuntu-22.04', name: `UClip_${version}_amd64.deb` },
    { artifact: 'uclip-ubuntu-22.04', name: `UClip_${version}_amd64.AppImage` },
    { artifact: 'uclip-ubuntu-22.04', name: `UClip-${version}-1.x86_64.rpm` },
    { artifact: 'uclip-ubuntu-22.04', name: `UClip_${version}_amd64.tar.gz` },
    { artifact: 'uclip-windows-latest', name: `UClip_${version}_x64-setup.exe` },
    { artifact: 'uclip-macos-latest', name: `UClip_${version}_aarch64.dmg` },
  ];
}

export function expectedReleaseAssets(version) {
  return expectedReleaseArtifacts(version).map(({ name }) => name);
}

function read(command, args) {
  return execFileSync(command, args, { cwd: root, encoding: 'utf8', timeout: 30000 }).trim();
}

export function isReleaseVersion(version) {
  return typeof version === 'string' && /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version);
}

export function githubOrigin() {
  const origin = read('git', ['remote', 'get-url', 'origin']);
  const repo =
    /^(?:https:\/\/github\.com\/|git@github\.com:|ssh:\/\/git@github\.com\/)([^/]+\/[^/]+?)(?:\.git)?\/?$/.exec(
      origin,
    )?.[1];
  if (!repo) throw new Error('The origin remote must point to a GitHub repository.');
  return repo;
}

export function packageCommitSubject(version) {
  return `Package UClip ${version}`;
}

export function findPackageTarget(version) {
  const subject = packageCommitSubject(version);
  const pattern = `^${subject.replaceAll('.', '\\.')}$`;
  const entries = read('git', [
    'log',
    '--first-parent',
    '--extended-regexp',
    `--grep=${pattern}`,
    '--format=%H%x09%s',
    'origin/main',
  ]);
  const commit = entries.split('\n').find((entry) => entry.endsWith(`\t${subject}`));
  if (commit) return { ref: 'main', head: commit.split('\t')[0] };

  // Installers built before main pushes could trigger packaging use a dedicated branch.
  const ref = `package/v${version}`;
  const remote = read('git', ['ls-remote', '--heads', 'origin', `refs/heads/${ref}`]);
  const head = remote.split('\t')[0];
  return head ? { ref, head } : undefined;
}

export async function watchWorkflow(
  repo,
  ref,
  head,
  { once = false, workflow = 'package.yml', retryUnassignedRunner = false } = {},
) {
  const registrationDeadline = Date.now() + 5 * 60_000;
  const label = `${workflow} (${ref}, ${head.slice(0, 7)})`;
  let previous;
  let lookupFailures = 0;
  let retriedAttempt = 0;
  while (true) {
    let output;
    try {
      output = read('gh', [
        'api',
        '--method',
        'GET',
        `repos/${repo}/actions/workflows/${workflow}/runs`,
        '-f',
        `branch=${ref}`,
        '-f',
        'event=push',
        '-f',
        `head_sha=${head}`,
        '-f',
        'per_page=1',
        '--jq',
        '(.workflow_runs[0] // empty) | {id,status,conclusion,attempt:.run_attempt,url:.html_url}',
      ]);
    } catch (error) {
      lookupFailures += 1;
      if (once || lookupFailures >= 3) throw error;
      await sleep(5000);
      continue;
    }
    lookupFailures = 0;
    const run = output ? JSON.parse(output) : null;
    const state = run ? `${run.conclusion || run.status} ${run.url}` : 'waiting for a run';
    if (previous !== state) console.log(`${label}: ${state}`);
    previous = state;
    if (run?.status === 'completed') {
      if (run.conclusion === 'success') return run;
      if (!once && retryUnassignedRunner && run.conclusion === 'failure') {
        // The list endpoint can briefly report the previous attempt after accepting a retry.
        if (run.attempt === retriedAttempt) {
          await sleep(20000);
          continue;
        }
        if (run.attempt < 3) {
          const jobs = JSON.parse(
            read('gh', [
              'api',
              `repos/${repo}/actions/runs/${run.id}/jobs?filter=latest&per_page=100`,
              '--jq',
              '.jobs',
            ]),
          );
          const job = unassignedAppleSiliconJob(jobs);
          if (job) {
            console.log(`Retrying ${job.name} (attempt ${run.attempt + 1} of 3).`);
            read('gh', ['api', '--method', 'POST', `repos/${repo}/actions/jobs/${job.id}/rerun`]);
            retriedAttempt = run.attempt;
            await sleep(20000);
            continue;
          }
        }
      }
      throw new Error(`${label} ended with ${run.conclusion || 'no conclusion'}. See ${run.url}`);
    }
    if (once) return;
    if (!run && Date.now() >= registrationDeadline)
      throw new Error(`No matching workflow run appeared for ${label}.`);
    await sleep(run ? 20000 : 5000);
  }
}

export function unassignedAppleSiliconJob(jobs) {
  const incomplete = jobs.filter((job) => !['success', 'skipped'].includes(job.conclusion));
  if (incomplete.length !== 1) return;
  const [job] = incomplete;
  if (
    job.conclusion === 'cancelled' &&
    job.labels.includes('macos-latest') &&
    !job.runner_name &&
    job.steps.length === 0
  ) {
    return job;
  }
}

async function sha256File(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

export async function collectReleaseFiles(artifactsDir, outputDir, version) {
  const packages = expectedReleaseArtifacts(version).map(({ artifact, name }) => {
    const matches = readdirSync(join(artifactsDir, artifact), {
      recursive: true,
      withFileTypes: true,
    }).filter((entry) => entry.isFile() && entry.name === name);
    if (matches.length !== 1) {
      throw new Error(`Expected exactly 1 ${name} in ${artifact}, found ${matches.length}.`);
    }
    return { name, source: join(matches[0].parentPath, name) };
  });

  // Only publish files copied from the expected platform's artifact in this run.
  mkdirSync(outputDir);
  for (const { name, source } of packages) {
    copyFileSync(source, join(outputDir, name), constants.COPYFILE_EXCL);
  }
  const rows = [];
  for (const name of packages.map(({ name }) => name).sort()) {
    rows.push(`${await sha256File(join(outputDir, name))}  ${name}`);
  }
  writeFileSync(join(outputDir, RELEASE_CHECKSUM_FILE), `${rows.join('\n')}\n`);
}

export function validateReleaseMetadata(release, tag, expectedAssets) {
  const names = new Set(release.assets.map((asset) => asset.name));
  if (
    release.isDraft ||
    !release.isPrerelease ||
    release.assets.length !== expectedAssets.length + 1 ||
    names.size !== expectedAssets.length + 1 ||
    ![...expectedAssets, RELEASE_CHECKSUM_FILE].every((name) => names.has(name))
  ) {
    throw new Error(
      `Published preview ${tag} is missing expected assets or has the wrong visibility.`,
    );
  }
}

export async function verifyDownloadedAssets(directory, expectedAssets) {
  const rows = readFileSync(join(directory, RELEASE_CHECKSUM_FILE), 'utf8').trim().split(/\r?\n/);
  const hashes = new Map(
    rows.map((line) => {
      const match = /^([a-f0-9]{64}) [ *](.+)$/.exec(line);
      if (!match) throw new Error(`Invalid row in ${RELEASE_CHECKSUM_FILE}.`);
      return [match[2], match[1]];
    }),
  );
  if (rows.length !== expectedAssets.length || hashes.size !== expectedAssets.length) {
    throw new Error(`${RELEASE_CHECKSUM_FILE} must list each release package once.`);
  }
  for (const name of expectedAssets) {
    const expectedHash = hashes.get(name);
    if (!expectedHash) throw new Error(`Missing checksum entry: ${name}`);
    if ((await sha256File(join(directory, name))) !== expectedHash) {
      throw new Error(`Checksum mismatch: ${name}`);
    }
  }
}

export async function verifyRelease(repo, tag, version) {
  const release = JSON.parse(
    read('gh', [
      'release',
      'view',
      tag,
      '--repo',
      repo,
      '--json',
      'url,isDraft,isPrerelease,assets',
    ]),
  );
  const packages = expectedReleaseAssets(version);
  validateReleaseMetadata(release, tag, packages);

  const directory = mkdtempSync(join(tmpdir(), 'uclip-release-'));
  try {
    execFileSync('gh', ['release', 'download', tag, '--repo', repo, '--dir', directory], {
      cwd: root,
      stdio: 'inherit',
    });
    await verifyDownloadedAssets(directory, packages);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
  console.log(`Verified ${packages.length} release packages: ${release.url}`);
  return release.url;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [version, flag, extra] = process.argv.slice(2);
    if (!isReleaseVersion(version) || (flag !== undefined && flag !== '--once') || extra) {
      throw new Error('Usage: npm run release:watch -- <major.minor.patch> [--once]');
    }
    const repo = githubOrigin();
    read('git', ['fetch', '--quiet', 'origin', 'main']);
    const target = findPackageTarget(version);
    if (!target) throw new Error(`No packaging commit found for UClip ${version}.`);
    await watchWorkflow(repo, target.ref, target.head, { once: flag === '--once' });
  } catch (error) {
    console.error(`Packaging check failed: ${error.message}`);
    process.exitCode = 1;
  }
}
