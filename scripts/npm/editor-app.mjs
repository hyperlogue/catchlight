// Build the npm distribution of the editor app and its agents' client from
// release binaries.
//
//   node scripts/npm/editor-app.mjs <binaries-dir> [--verify]
//
// `<binaries-dir>/<rust target>/` holds `catchlight-editor[.exe]` and
// `catchlight-editor-cli[.exe]`, for any subset of platforms. Output lands in
// `dist/npm-app/`.
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';

const root = resolve(import.meta.dirname, '../..');
const [binaries, ...flags] = process.argv.slice(2);
if (!binaries || flags.some(f => f !== '--verify')) {
  throw new Error('Usage: node scripts/npm/editor-app.mjs <binaries-dir> [--verify]');
}
const version = execFileSync('python3', [resolve(root, 'scripts/release/check.py')], { encoding: 'utf8' }).trim();
// Rust target -> [process.platform, process.arch]; mirrors scripts/release/editor_app.py.
const targets = {
  'x86_64-unknown-linux-gnu': ['linux', 'x64'],
  'aarch64-unknown-linux-gnu': ['linux', 'arm64'],
  'aarch64-apple-darwin': ['darwin', 'arm64'],
  'x86_64-apple-darwin': ['darwin', 'x64'],
  'x86_64-pc-windows-msvc': ['win32', 'x64'],
};
// Each launcher package runs the binary of the same name from its platform
// package, `<package>-<platform>-<arch>`.
const products = [
  {
    package: 'editor', binary: 'catchlight-editor',
    what: 'The Catchlight Editor',
    description: 'The Catchlight Editor, a desktop app that local agents drive: run `npx @catchlight/editor`',
  },
  {
    package: 'editor-cli', binary: 'catchlight-editor-cli',
    what: 'The Catchlight editor client',
    description: 'The command-line client agents drive a running Catchlight Editor with: run `npx @catchlight/editor-cli guide`',
  },
];
const repository = { type: 'git', url: 'git+https://github.com/hyperlogue/catchlight.git' };
const notices = ['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY-NOTICES.md'];
const output = resolve(root, 'dist/npm-app');
rmSync(output, { recursive: true, force: true });
mkdirSync(output, { recursive: true });

const platforms = [];
const launchers = [];
for (const product of products) {
  const launcherName = `@catchlight/${product.package}`;
  let found = 0;
  for (const [target, [os, cpu]] of Object.entries(targets)) {
    const exe = os === 'win32' ? `${product.binary}.exe` : product.binary;
    const binary = resolve(binaries, target, exe);
    if (!existsSync(binary)) continue;
    const name = `${launcherName}-${os}-${cpu}`;
    const dir = resolve(output, `${product.package}-${os}-${cpu}`);
    mkdirSync(resolve(dir, 'bin'), { recursive: true });
    cpSync(binary, resolve(dir, 'bin', exe));
    chmodSync(resolve(dir, 'bin', exe), 0o755);
    for (const file of notices) cpSync(resolve(root, file), resolve(dir, file));
    writeFileSync(resolve(dir, 'README.md'),
      `# ${name}\n\nThe \`${product.binary}\` binary for ${os} ${cpu}. Install` +
      ` [\`${launcherName}\`](https://www.npmjs.com/package/${launcherName}) instead;` +
      ' it picks this package when it runs here.\n');
    writeFileSync(resolve(dir, 'package.json'), JSON.stringify({
      name, version,
      description: `${product.what} binary for ${os} ${cpu}`,
      license: 'MIT OR Apache-2.0', repository,
      os: [os], cpu: [cpu],
      files: ['bin', 'README.md', ...notices],
      preferUnplugged: true,
    }, null, 2) + '\n');
    platforms.push({ name, dir });
    found += 1;
  }
  if (found === 0) throw new Error(`No ${product.binary} binaries under ${binaries}`);

  const launcher = resolve(output, product.package);
  const script = `bin/${product.binary}.js`;
  mkdirSync(resolve(launcher, 'bin'), { recursive: true });
  cpSync(resolve(import.meta.dirname, 'editor-app/launcher.js'), resolve(launcher, script));
  chmodSync(resolve(launcher, script), 0o755);
  cpSync(resolve(import.meta.dirname, `editor-app/${product.package}/README.md`), resolve(launcher, 'README.md'));
  for (const file of notices) cpSync(resolve(root, file), resolve(launcher, file));
  writeFileSync(resolve(launcher, 'package.json'), JSON.stringify({
    name: launcherName, version,
    description: product.description,
    license: 'MIT OR Apache-2.0', repository,
    homepage: 'https://github.com/hyperlogue/catchlight#readme',
    bin: { [product.binary]: script },
    engines: { node: '>=18' },
    files: ['bin', 'README.md', ...notices],
    optionalDependencies: Object.fromEntries(
      Object.values(targets).map(([os, cpu]) => [`${launcherName}-${os}-${cpu}`, version])),
  }, null, 2) + '\n');
  launchers.push({ name: launcherName, dir: launcher });
}

// Platform packages first: a launcher's optional dependencies must resolve
// the moment it is published.
const releases = [];
for (const { name, dir } of [...platforms, ...launchers]) {
  const [{ filename }] = JSON.parse(execFileSync('npm', ['pack', '--json', '--pack-destination', output], {
    cwd: dir, encoding: 'utf8',
  }));
  const integrity = `sha512-${createHash('sha512').update(readFileSync(resolve(output, filename))).digest('base64')}`;
  releases.push({ name, version, filename, integrity });
}
writeFileSync(resolve(output, 'releases.json'), JSON.stringify(releases, null, 2) + '\n');
console.log(`Packed: ${releases.map(r => r.filename).join(', ')}`);

if (flags.includes('--verify')) {
  const here = `${process.platform}-${process.arch}`;
  const tarballs = [];
  for (const product of products) {
    for (const name of [`@catchlight/${product.package}-${here}`, `@catchlight/${product.package}`]) {
      const release = releases.find(r => r.name === name);
      if (!release) throw new Error(`No ${name} package to verify on this machine`);
      tarballs.push(resolve(output, release.filename));
    }
  }
  const dir = mkdtempSync(resolve(tmpdir(), 'catchlight-editor-npm-'));
  try {
    writeFileSync(resolve(dir, 'package.json'), JSON.stringify({ private: true }));
    execFileSync('npm', ['install', '--no-audit', '--no-fund', '--omit=optional', ...tarballs],
      { cwd: dir, stdio: 'inherit' });
    for (const product of products) {
      const bin = resolve(dir, 'node_modules/.bin', product.binary);
      const shown = execFileSync(bin, ['--version'], { encoding: 'utf8' });
      if (shown.trim() !== `${product.binary} ${version}`) throw new Error(`Unexpected version output: ${shown}`);
      console.log(`Verified @catchlight/${product.package} on ${here}: ${shown.trim()}`);
    }
    const guide = execFileSync(resolve(dir, 'node_modules/.bin/catchlight-editor-cli'), ['guide'], { encoding: 'utf8' });
    if (!guide.includes('catchlight-editor-cli session list')) throw new Error('The client carries no guide');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
