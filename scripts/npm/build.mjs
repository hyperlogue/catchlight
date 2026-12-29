// Build standalone npm artifacts without changing workspace source exports.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { execFileSync } from 'node:child_process';

const root = resolve(import.meta.dirname, '../..');
process.chdir(root);
execFileSync('python3', ['scripts/release/check.py'], { stdio: 'inherit' });
// Always rebuild from this checkout in release mode: a leftover debug binary
// in packages/wasm must never silently become an npm release.
execFileSync('cargo', ['xtask', 'build-wasm', '--release'], { stdio: 'inherit' });
const target = 'wasm32-unknown-unknown';
const profile = 'wasm-release';
const targetDir = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'],
  { encoding: 'utf8' })).target_directory;
// The editor's module has everything in the player's.
const wasmOf = { player: 'player', 'editor-core': 'catchlight' };
const output = resolve('dist/npm');
rmSync(output, { recursive: true, force: true });
mkdirSync(output, { recursive: true });
const paths = {};
const releases = [];
for (const name of ['player', 'editor-core', 'editor-web']) {
  const source = resolve('packages', name);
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
  if (pkg.name !== `@catchlight/${name}` || pkg.private || releases.some(p => p.version !== pkg.version)) {
    throw new Error('Expected the public @catchlight packages with matching versions');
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
  if (name in wasmOf) {
    const wasmDir = resolve(dest, 'dist/wasm');
    const loader = `./dist/wasm/${wasmOf[name]}`;
    pkg.exports['./wasm'] = { types: `${loader}.d.ts`, import: `${loader}.js`, default: `${loader}.js` };
    pkg.exports['./wasm/catchlight_bg.wasm'] = `${loader}_bg.wasm`;
    if (name === 'player') {
      // Already built for the web, with a loader that chooses between two files.
      for (const file of ['player.js', 'player.d.ts', 'player_bg.wasm', 'player_bg.wasm.d.ts', 'player_simd_bg.wasm']) {
        cpSync(resolve('packages/wasm', file), resolve(wasmDir, file));
      }
      pkg.exports['./wasm/catchlight_simd_bg.wasm'] = `${loader}_simd_bg.wasm`;
    }
    if (name === 'editor-core') {
      execFileSync('wasm-bindgen', [
        '--target', 'web', '--remove-name-section', '--out-dir', wasmDir, '--out-name', 'catchlight',
        resolve(targetDir, target, profile, 'catchlight_editor_wasm.wasm'),
      ], { stdio: 'inherit' });
      // Its own module, loaded only to read or write a .clp file.
      execFileSync('wasm-bindgen', [
        '--target', 'web', '--remove-name-section', '--out-dir', wasmDir, '--out-name', 'clp',
        resolve(targetDir, target, profile, 'catchlight_project_wasm.wasm'),
      ], { stdio: 'inherit' });
      pkg.exports['./clp'] = {
        types: './dist/wasm/clp.d.ts',
        import: './dist/wasm/clp.js',
        default: './dist/wasm/clp.js',
      };
      pkg.exports['./clp/clp_bg.wasm'] = './dist/wasm/clp_bg.wasm';
      // What `runConformance` holds a ProjectStore to, for a store of one's own.
      cpSync('crates/catchlight-project/src/conformance/cases.json',
        resolve(dest, 'dist/project-conformance-cases.json'));
      pkg.exports['./project-conformance-cases.json'] = './dist/project-conformance-cases.json';
    }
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
  if (name in wasmOf) paths[`${pkg.name}/fakes`] = [resolve(dest, 'dist/fakes.d.ts')];
  const packed = JSON.parse(execFileSync('npm', ['pack', '--json', '--ignore-scripts', '--pack-destination', output], { cwd: dest, encoding: 'utf8' }))[0];
  releases.push({ name: pkg.name, version: pkg.version, filename: packed.filename, integrity: packed.integrity });
}
writeFileSync(resolve(output, 'releases.json'), JSON.stringify(releases, null, 2) + '\n');
console.log('Packed:', releases.map(p => p.filename).join(', '));
