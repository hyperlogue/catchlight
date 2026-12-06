// Build standalone npm artifacts without changing workspace source exports.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { resolve } from 'node:path';
import { execFileSync } from 'node:child_process';

const root = resolve(import.meta.dirname, '../..');
process.chdir(root);
execFileSync('python3', ['scripts/release/check.py'], { stdio: 'inherit' });
// Always rebuild from this checkout in release mode: a leftover debug binary
// in packages/wasm must never silently become an npm release.
execFileSync('cargo', ['xtask', 'build-wasm', '--release'], { stdio: 'inherit' });
// As `cargo xtask build-wasm` does: a dependency's panic messages keep its
// source path, which lies under the home directory and names the user.
const given = process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f') ?? process.env.RUSTFLAGS?.split(/\s+/) ?? [];
const rustflags = [...given.filter(Boolean), `--remap-path-prefix=${homedir()}=~`].join('\x1f');
const targetDir = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'],
  { encoding: 'utf8' })).target_directory;
const target = 'wasm32-unknown-unknown';
const profile = 'wasm-release';
const output = resolve('dist/npm');
rmSync(output, { recursive: true, force: true });
mkdirSync(output, { recursive: true });
const paths = {};
const releases = [];
for (const name of ['player', 'player-webgpu', 'editor-core', 'editor-web']) {
  const sourceName = name === 'player-webgpu' ? 'player' : name;
  const source = resolve('packages', sourceName);
  const dest = resolve(output, name);
  mkdirSync(dest, { recursive: true });
  const config = resolve(output, `tsconfig-${name}.json`);
  writeFileSync(config, JSON.stringify({
    extends: resolve(source, 'tsconfig.json'),
    compilerOptions: { noEmit: false, declaration: true, types: [],
      lib: ['ES2022', 'DOM', 'DOM.Iterable', 'ESNext.Disposable'],
      rootDir: resolve(source, 'src'), outDir: resolve(dest, 'dist'), paths },
    include: [resolve(source, 'src/**/*.ts'), resolve(source, 'src/**/*.tsx')],
    exclude: [resolve(source, 'src/**/*.test.*'), resolve(source, 'src/test/**')],
  }));
  execFileSync(process.execPath, ['node_modules/typescript/bin/tsc', '-p', config], { stdio: 'inherit' });
  rmSync(config);
  const pkg = JSON.parse(readFileSync(resolve(source, 'package.json'), 'utf8'));
  if (pkg.name !== `@catchlight/${sourceName}` || pkg.private || releases.some(p => p.version !== pkg.version)) {
    throw new Error('Expected the public @catchlight packages with matching versions');
  }
  if (name === 'player-webgpu') {
    pkg.name = '@catchlight/player-webgpu';
    pkg.description = 'Load and play Catchlight characters in WebGPU browsers';
  }
  const exports = {};
  for (const [key, value] of Object.entries(pkg.exports)) {
    const target = value.replace('./src/', './dist/');
    exports[key] = target.endsWith('.ts')
      ? { types: target.replace(/\.ts$/, '.d.ts'), import: target.replace(/\.ts$/, '.js'), default: target.replace(/\.ts$/, '.js') }
      : target;
  }
  pkg.main = './dist/index.js';
  pkg.types = './dist/index.d.ts';
  pkg.exports = exports;
  pkg.files = ['dist', 'README.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY-NOTICES.md'];
  pkg.sideEffects = name === 'editor-web' ? ['**/*.css'] : false;
  if (name !== 'editor-web') {
    const crate = sourceName === 'player' ? 'catchlight-player-wasm' : 'catchlight-editor-wasm';
    if (sourceName === 'player') {
      // Both player builds write the same Cargo artifact. Bind each before building the next.
      const args = ['build', '--locked', '--profile', profile, '--target', target, '-p', crate];
      if (name === 'player-webgpu') args.push('--no-default-features');
      execFileSync('cargo', args, { stdio: 'inherit', env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: rustflags } });
    }
    const wasmDir = resolve(dest, 'dist/wasm');
    execFileSync('wasm-bindgen', [
      '--target', 'web', '--remove-name-section', '--out-dir', wasmDir, '--out-name', 'catchlight',
      resolve(targetDir, target, profile, `${crate.replaceAll('-', '_')}.wasm`),
    ], { stdio: 'inherit' });
    pkg.exports['./wasm'] = {
      types: './dist/wasm/catchlight.d.ts',
      import: './dist/wasm/catchlight.js',
      default: './dist/wasm/catchlight.js',
    };
    pkg.exports['./wasm/catchlight_bg.wasm'] = './dist/wasm/catchlight_bg.wasm';
    // Keep any wasm-bindgen snippets whose top-level initialization matters.
    pkg.sideEffects = ['dist/wasm/**/*.js'];
  }
  for (const [peer, range] of Object.entries(pkg.peerDependencies ?? {})) {
    if (range === 'workspace:*') {
      const dependency = releases.find(p => p.name === peer);
      if (!dependency) throw new Error(`Missing release dependency: ${peer}`);
      pkg.peerDependencies[peer] = `^${dependency.version}`;
    }
  }
  delete pkg.devDependencies;
  delete pkg.scripts;
  writeFileSync(resolve(dest, 'package.json'), JSON.stringify(pkg, null, 2) + '\n');
  cpSync(resolve(source, 'README.md'), resolve(dest, 'README.md'));
  for (const file of ['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY-NOTICES.md']) {
    cpSync(file, resolve(dest, file));
  }
  if (name === 'editor-web') {
    cpSync(resolve(source, 'src/theme.css'), resolve(dest, 'dist/theme.css'));
    cpSync('assets/logo-transparent.svg', resolve(dest, 'dist/editor/logo.svg'));
  }
  paths[pkg.name] = [resolve(dest, 'dist/index.d.ts')];
  if (name !== 'editor-web') paths[`${pkg.name}/fakes`] = [resolve(dest, 'dist/fakes.d.ts')];
  const packed = JSON.parse(execFileSync('npm', ['pack', '--json', '--ignore-scripts', '--pack-destination', output], { cwd: dest, encoding: 'utf8' }))[0];
  releases.push({ name: pkg.name, version: pkg.version, filename: packed.filename, integrity: packed.integrity });
}
writeFileSync(resolve(output, 'releases.json'), JSON.stringify(releases, null, 2) + '\n');
console.log('Packed:', releases.map(p => p.filename).join(', '));
