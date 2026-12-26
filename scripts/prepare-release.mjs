import { execFileSync } from 'node:child_process';
import { appendFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const root = process.cwd();

function git(args, options = {}) {
  return execFileSync('git', args, {
    cwd: root,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    ...options,
  }).trim();
}

function readJson(path) {
  return JSON.parse(readFileSync(resolve(root, path), 'utf8'));
}

function writeJson(path, value) {
  writeFileSync(resolve(root, path), `${JSON.stringify(value, null, 2)}\n`);
}

function parseVersion(value) {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(value);
  if (!match) throw new Error(`Expected a stable MAJOR.MINOR.PATCH version, got: ${value}`);
  return match.slice(1).map(Number);
}

function latestVersionTag() {
  const tags = git(['tag', '--list', 'v[0-9]*', '--sort=-version:refname'])
    .split(/\r?\n/)
    .filter((tag) => /^v\d+\.\d+\.\d+$/.test(tag));
  return tags[0] ?? null;
}

function getCommitRange(tag) {
  if (tag) return `${tag}..HEAD`;

  const before = process.env.GITHUB_EVENT_BEFORE;
  if (before && !/^0+$/.test(before)) {
    git(['merge-base', '--is-ancestor', before, 'HEAD']);
    return `${before}..HEAD`;
  }

  const parent = git(['rev-parse', '--verify', 'HEAD^'], { stdio: ['ignore', 'pipe', 'ignore'] });
  return `${parent}..HEAD`;
}

function commitEntries(range) {
  const rows = git(['log', '--first-parent', '--format=%H%x09%s', range]);
  if (!rows) throw new Error('No commits were found for this automatic release.');

  return rows.split(/\r?\n/).map((row) => {
    const separator = row.indexOf('\t');
    const hash = row.slice(0, separator);
    let subject = row.slice(separator + 1).trim();

    if (/^Merge pull request #\d+\b/.test(subject)) {
      try {
        subject = git(['log', '-1', '--format=%s', `${hash}^2`]);
      } catch {
        // Keep the merge subject when the second parent is unavailable.
      }
    }

    return { hash: hash.slice(0, 7), subject };
  });
}

function categorize(subject) {
  const match = /^(feat|fix|perf|refactor|security|revert|docs|test|chore|build|ci|style)(?:\([^)]*\))?!?:\s*(.+)$/i.exec(subject);
  if (!match) return { heading: 'Other changes', text: subject };

  const type = match[1].toLowerCase();
  const headingByType = {
    feat: 'Added',
    fix: 'Fixed',
    perf: 'Changed',
    refactor: 'Changed',
    security: 'Security',
    revert: 'Reverted',
    docs: 'Other changes',
    test: 'Other changes',
    chore: 'Other changes',
    build: 'Other changes',
    ci: 'Other changes',
    style: 'Other changes',
  };

  return { heading: headingByType[type], text: match[2] };
}

function buildReleaseNotes(version, date, commits) {
  const groups = new Map();
  for (const commit of commits) {
    const { heading, text } = categorize(commit.subject);
    const entries = groups.get(heading) ?? [];
    entries.push(`- ${text} (`${commit.hash}`)`);
    groups.set(heading, entries);
  }

  const order = ['Added', 'Fixed', 'Changed', 'Security', 'Reverted', 'Other changes'];
  const sections = order
    .filter((heading) => groups.has(heading))
    .map((heading) => `### ${heading}\n\n${groups.get(heading).join('\n')}`);

  return `## [${version}] - ${date}\n\n${sections.join('\n\n')}`;
}

const packageJson = readJson('package.json');
const tauriConfig = readJson('src-tauri/tauri.conf.json');
const cargoTomlPath = resolve(root, 'src-tauri/Cargo.toml');
const cargoLockPath = resolve(root, 'src-tauri/Cargo.lock');
const packageLockPath = resolve(root, 'package-lock.json');
const cargoToml = readFileSync(cargoTomlPath, 'utf8');
const cargoLock = readFileSync(cargoLockPath, 'utf8');

const currentVersions = [packageJson.version, tauriConfig.version];
const cargoVersionMatch = /^version\s*=\s*"([^"]+)"/m.exec(cargoToml);
if (!cargoVersionMatch) throw new Error('Could not find the app version in src-tauri/Cargo.toml.');
currentVersions.push(cargoVersionMatch[1]);

const packageLock = readJson('package-lock.json');
const lockRootVersion = packageLock.packages?.['']?.version;
if (!lockRootVersion) throw new Error('Could not find the root package version in package-lock.json.');
currentVersions.push(lockRootVersion);

const cargoLockPackage = /^\[\[package\]\]\r?\nname = "mobile-shop-system"\r?\nversion = "([^"]+)"/m.exec(cargoLock);
if (!cargoLockPackage) throw new Error('Could not find mobile-shop-system in src-tauri/Cargo.lock.');
currentVersions.push(cargoLockPackage[1]);

if (new Set(currentVersions).size !== 1) {
  throw new Error(`Version manifests disagree: ${currentVersions.join(', ')}`);
}

const tag = latestVersionTag();
const baseline = tag ? tag.slice(1) : packageJson.version;
const [major, minor, patch] = parseVersion(baseline);
const version = `${major}.${minor}.${patch + 1}`;
const date = new Date().toISOString().slice(0, 10);
const commits = commitEntries(getCommitRange(tag));
const releaseNotes = buildReleaseNotes(version, date, commits);

packageJson.version = version;
packageLock.version = version;
packageLock.packages[''].version = version;
tauriConfig.version = version;
writeJson('package.json', packageJson);
writeJson('package-lock.json', packageLock);
writeJson('src-tauri/tauri.conf.json', tauriConfig);

const updatedCargoToml = cargoToml.replace(
  /^version\s*=\s*"[^"]+"/m,
  `version = "${version}"`,
);
if (updatedCargoToml === cargoToml) throw new Error('Cargo.toml version was not updated.');
writeFileSync(cargoTomlPath, updatedCargoToml);

const updatedCargoLock = cargoLock.replace(
  /^(\[\[package\]\]\r?\nname = "mobile-shop-system"\r?\nversion = ")[^"]+("\s*)$/m,
  (_, prefix, suffix) => `${prefix}${version}${suffix}`,
);
if (updatedCargoLock === cargoLock) throw new Error('Cargo.lock version was not updated.');
writeFileSync(cargoLockPath, updatedCargoLock);

const changelogPath = resolve(root, 'CHANGELOG.md');
const previousChangelog = existsSync(changelogPath)
  ? readFileSync(changelogPath, 'utf8').replace(/^# Changelog\s*/i, '').trim()
  : '';
const changelog = `# Changelog\n\n${releaseNotes}${previousChangelog ? `\n\n${previousChangelog}` : ''}\n`;
writeFileSync(changelogPath, changelog);

const releaseNotesPath = process.env.RELEASE_NOTES_PATH;
if (!releaseNotesPath) throw new Error('RELEASE_NOTES_PATH must point to the release notes output file.');
writeFileSync(releaseNotesPath, `${releaseNotes}\n`);

const githubOutput = process.env.GITHUB_OUTPUT;
if (!githubOutput) throw new Error('GITHUB_OUTPUT must be set by the workflow.');
appendFileSync(githubOutput, `version=${version}\n`);

console.log(`Prepared automatic release v${version} from ${commits.length} commit(s).`);
