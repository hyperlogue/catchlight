"""Package and smoke-test one target's editor release binaries: the
`catchlight-editor` app and the `catchlight-editor-cli` client.

    python editor_app.py smoke <bin-dir>
    python editor_app.py package <target> <bin-dir> <out-dir>

`<bin-dir>` holds both binaries, as `cargo build --release` leaves them.

Runs on every release runner (Linux, macOS, Windows) with only the standard
library. Asset names carry the target but not the version, so
`releases/latest/download/<asset>` always names the newest build; the
`v<version>` tag on the release is what pins one.
"""
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
NAME = 'catchlight-editor'
CLIENT = 'catchlight-editor-cli'
# Rust target -> npm platform package suffix (`process.platform-process.arch`).
TARGETS = {
    'x86_64-unknown-linux-gnu': 'linux-x64',
    'aarch64-unknown-linux-gnu': 'linux-arm64',
    'aarch64-apple-darwin': 'darwin-arm64',
    'x86_64-apple-darwin': 'darwin-x64',
    'x86_64-pc-windows-msvc': 'win32-x64',
}
EXTRAS = ['README.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY-NOTICES.md']


def asset_name(target):
    if target not in TARGETS:
        raise ValueError(f'unknown target {target}')
    suffix = '.zip' if 'windows' in target else '.tar.gz'
    return f'{NAME}-{target}{suffix}'


def binary_name(name, windows):
    return f'{name}.exe' if windows else name


def package(target, bin_dir, out_dir):
    """Write `<asset>` holding `<name>-<target>/` with both binaries and the
    notices."""
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    folder = f'{NAME}-{target}'
    windows = 'windows' in target
    files = [(Path(bin_dir) / binary_name(name, windows), f'{folder}/{binary_name(name, windows)}')
             for name in (NAME, CLIENT)]
    files += [(ROOT / 'crates' / NAME / extra, f'{folder}/{extra}') for extra in EXTRAS]
    asset = out_dir / asset_name(target)
    if asset.name.endswith('.zip'):
        with zipfile.ZipFile(asset, 'w', zipfile.ZIP_DEFLATED) as archive:
            for source, name in files:
                archive.write(source.resolve(), name)
    else:
        with tarfile.open(asset, 'w:gz') as archive:
            for source, name in files:
                info = archive.gettarinfo(source.resolve(), name)
                info.mode = 0o755 if name.endswith((f'/{NAME}', f'/{CLIENT}')) else 0o644
                info.uid = info.gid = 0
                info.uname = info.gname = ''
                with open(source.resolve(), 'rb') as data:
                    archive.addfile(info, data)
    return asset


def smoke(bin_dir):
    """Run what needs no window or GPU: each binary's help and version, the
    client's guide, and the app's `config` reading no settings."""
    windows = sys.platform == 'win32'
    app = Path(bin_dir) / binary_name(NAME, windows)
    client = Path(bin_dir) / binary_name(CLIENT, windows)
    with tempfile.TemporaryDirectory() as temp:
        env = dict(os.environ, XDG_CONFIG_HOME=temp, XDG_RUNTIME_DIR=temp,
                   XDG_CACHE_HOME=temp, HOME=temp, APPDATA=temp, LOCALAPPDATA=temp)
        env.pop('OPENAI_API_KEY', None)

        def run(binary, *args):
            done = subprocess.run([binary, *args], env=env, capture_output=True, text=True,
                                  timeout=60)
            if done.returncode != 0:
                raise SystemExit(f'{binary.name} {" ".join(args)} failed:\n{done.stderr}')
            return done.stdout

        for binary, name in ((app, NAME), (client, CLIENT)):
            version = run(binary, '--version').strip()
            if version.split(' ')[0] != name:
                raise SystemExit(f'unexpected version from {binary}: {version!r}')
            print(version)
            if 'usage' not in run(binary, '--help').lower():
                raise SystemExit(f'{binary} --help printed no usage')
        if 'catchlight-editor-cli session list' not in run(client, 'guide'):
            raise SystemExit('the client carries no guide')
        if 'OpenAI API key: not set' not in run(app, 'config'):
            raise SystemExit('the app did not read its settings')
    print(f'{bin_dir}: both binaries run headless')


def main(argv):
    if argv[:1] == ['smoke'] and len(argv) == 2:
        smoke(argv[1])
    elif argv[:1] == ['package'] and len(argv) == 4:
        print(package(argv[1], argv[2], argv[3]))
    else:
        raise SystemExit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
