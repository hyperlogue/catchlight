"""Archive layout for the downloadable editor."""
from pathlib import Path
import plistlib
import tarfile
import tempfile
import unittest
import zipfile

from editor_app import TARGETS, asset_name, bundle, package


class EditorAppTests(unittest.TestCase):
    def test_every_archived_target_has_a_versionless_asset(self):
        names = {asset_name(target) for target in TARGETS if 'apple' not in target}
        self.assertIn('catchlight-editor-x86_64-pc-windows-msvc.zip', names)
        self.assertIn('catchlight-editor-aarch64-unknown-linux-gnu.tar.gz', names)
        for target in ['wasm32-unknown-unknown', 'aarch64-apple-darwin', 'x86_64-apple-darwin']:
            with self.assertRaises(ValueError):
                asset_name(target)

    def test_archives_hold_both_executables_and_the_notices(self):
        with tempfile.TemporaryDirectory() as temp:
            bins = Path(temp) / 'bin'
            bins.mkdir()
            for name in ['catchlight-editor', 'catchlight-editor-cli',
                         'catchlight-editor.exe', 'catchlight-editor-cli.exe']:
                (bins / name).write_bytes(b'\x7fELF')
            tar = package('x86_64-unknown-linux-gnu', bins, temp)
            with tarfile.open(tar) as archive:
                members = {m.name: m for m in archive.getmembers()}
            folder = 'catchlight-editor-x86_64-unknown-linux-gnu'
            self.assertEqual(members[f'{folder}/catchlight-editor'].mode, 0o755)
            self.assertEqual(members[f'{folder}/catchlight-editor-cli'].mode, 0o755)
            self.assertEqual(members[f'{folder}/README.md'].mode, 0o644)
            self.assertIn(f'{folder}/LICENSE-MIT', members)
            self.assertIn(f'{folder}/THIRD-PARTY-NOTICES.md', members)

            zipped = package('x86_64-pc-windows-msvc', bins, temp)
            with zipfile.ZipFile(zipped) as archive:
                names = archive.namelist()
            folder = 'catchlight-editor-x86_64-pc-windows-msvc'
            self.assertIn(f'{folder}/catchlight-editor.exe', names)
            self.assertIn(f'{folder}/catchlight-editor-cli.exe', names)

    def test_the_app_bundle_carries_both_executables_and_describes_itself(self):
        with tempfile.TemporaryDirectory() as temp:
            bins = Path(temp) / 'bin'
            bins.mkdir()
            for name in ['catchlight-editor', 'catchlight-editor-cli']:
                (bins / name).write_bytes(b'\xca\xfe\xba\xbe')
            # The real icon is in Git LFS, which this test's checkout may lack.
            icon = Path(temp) / 'AppIcon.icns'
            icon.write_bytes(b'icns\0\0\0\x08')
            with self.assertRaises(SystemExit):
                bundle(bins, temp, '1.2.3', icon=bins / 'catchlight-editor')
            app = bundle(bins, temp, '1.2.3', icon=icon)
            self.assertEqual(app.name, 'Catchlight Editor.app')
            files = {str(path.relative_to(app)) for path in app.rglob('*') if path.is_file()}
            self.assertEqual(files, {
                'Contents/Info.plist',
                'Contents/MacOS/catchlight-editor',
                'Contents/MacOS/catchlight-editor-cli',
                'Contents/Resources/AppIcon.icns',
                'Contents/Resources/LICENSE-MIT',
                'Contents/Resources/LICENSE-APACHE',
                'Contents/Resources/THIRD-PARTY-NOTICES.md',
            })
            self.assertEqual((app / 'Contents/MacOS/catchlight-editor-cli').stat().st_mode & 0o777, 0o755)
            self.assertEqual((app / 'Contents/Info.plist').stat().st_mode & 0o777, 0o644)
            self.assertEqual((app / 'Contents/Resources/AppIcon.icns').read_bytes()[:4], b'icns')
            with open(app / 'Contents/Info.plist', 'rb') as plist:
                info = plistlib.load(plist)
            self.assertEqual(info['CFBundleExecutable'], 'catchlight-editor')
            self.assertEqual(info['CFBundleIdentifier'], 'tech.hyperlogue.catchlight.editor')
            self.assertEqual(info['CFBundleName'], 'Catchlight Editor')
            self.assertEqual(info['CFBundleDisplayName'], 'Catchlight Editor')
            self.assertEqual(info['CFBundleShortVersionString'], '1.2.3')
            self.assertEqual(info['CFBundleVersion'], '1.2.3')
            self.assertEqual(info['CFBundlePackageType'], 'APPL')
            self.assertEqual(info['CFBundleIconFile'], 'AppIcon')
            self.assertIs(info['NSHighResolutionCapable'], True)
            self.assertEqual(info['LSApplicationCategoryType'], 'public.app-category.graphics-design')
            self.assertEqual(info['LSMinimumSystemVersion'], '11.0')

            # A rebuild replaces the bundle rather than nesting into it.
            bundle(bins, temp, '1.2.4', icon=icon)
            with open(app / 'Contents/Info.plist', 'rb') as plist:
                self.assertEqual(plistlib.load(plist)['CFBundleVersion'], '1.2.4')


if __name__ == '__main__':
    unittest.main()
