#!/usr/bin/env python3
import gzip
import hashlib
import importlib.util
import io
import os
import pathlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[4]
LINUX = REPO / 'scripts/linux'
VERSION = '0.2.44-nightly.3'


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


sys.dont_write_bytecode = True
packaging = module('packaging', LINUX / 'package.py')


def fake_engine(root):
    output, ui = root / 'out', root / 'ui'
    output.mkdir()
    ui.mkdir()
    for name in packaging.REQUIRED:
        if name == 'locales':
            (output / name).mkdir()
            (output / name / 'en-US.pak').write_bytes(b'locale')
        else:
            (output / name).write_bytes(b'runtime')
    (output / 'chrome').chmod(0o755)
    (ui / 'index.html').write_text('<html></html>')
    return output, ui


def fake_cli(directory, version=VERSION, platform='linux-x64', top=None, sidecar=True):
    directory.mkdir(parents=True, exist_ok=True)
    name = f'ardia-cli-{version}-{platform}.tar.gz'
    top = top or f'ardia-cli-{version}'
    tarball = directory / name
    with tarfile.open(tarball, 'w:gz') as packed:
        for member, body in ((f'{top}/bin/ardia', b'#!/bin/sh\necho ardia\n'), (f'{top}/python/README', b'python')):
            info = tarfile.TarInfo(member)
            info.size = len(body)
            info.mode = 0o755
            packed.addfile(info, io.BytesIO(body))
    if sidecar:
        digest = hashlib.sha256(tarball.read_bytes()).hexdigest()
        (directory / (name + '.sha256')).write_text(f'{digest}  {name}\n')
    return tarball


class PackageVersionAndCliTests(unittest.TestCase):
    def test_release_package_carries_version_cli_installer_and_digest(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            output, ui = fake_engine(root)
            tarball = fake_cli(root / 'cli')
            archive = packaging.package(output, ui, root / 'ardia.tar.xz', version=VERSION, cli=tarball)
            with tarfile.open(archive) as packed:
                version = packed.getmember('ardia/lib/ardia/VERSION')
                self.assertEqual(packed.extractfile(version).read().decode(), VERSION + '\n')
                self.assertEqual(version.mode & 0o777, 0o644)
                installer = packed.getmember('ardia/lib/ardia/cli/ardia-cli-install.sh')
                self.assertEqual(installer.mode & 0o777, 0o755)
                self.assertEqual(packed.extractfile(installer).read(), (REPO / 'apps/cli/install.sh').read_bytes())
                shipped = packed.getmember(f'ardia/lib/ardia/cli/{tarball.name}')
                self.assertEqual(shipped.mode & 0o777, 0o644)
                self.assertEqual(packed.extractfile(shipped).read(), tarball.read_bytes())
                digest = packed.extractfile('ardia/lib/ardia/cli/ardia-cli.sha256').read().decode().split()
                self.assertEqual(digest, [hashlib.sha256(tarball.read_bytes()).hexdigest(), tarball.name])
                self.assertEqual(packed.getmember('ardia/lib/ardia/cli').mode & 0o777, 0o755)

    def test_dev_package_has_neither_version_nor_cli(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            output, ui = fake_engine(root)
            archive = packaging.package(output, ui, root / 'dev.tar.xz')
            with tarfile.open(archive) as packed:
                names = packed.getnames()
            self.assertNotIn('ardia/lib/ardia/VERSION', names)
            self.assertFalse(any(name.startswith('ardia/lib/ardia/cli') for name in names))
            archive = packaging.package(output, ui, root / 'versioned.tar.xz', version='1.2.3')
            with tarfile.open(archive) as packed:
                self.assertEqual(packed.extractfile('ardia/lib/ardia/VERSION').read(), b'1.2.3\n')
                self.assertFalse(any(name.startswith('ardia/lib/ardia/cli') for name in packed.getnames()))

    def test_versions_follow_the_contract(self):
        for good in ('0.2.44', '0.2.44-nightly.3', '10.20.30-rc.1'):
            self.assertEqual(packaging.check_version(good), good)
        for bad in ('0.2', 'v0.2.44', '0.2.44-nightly', '0.2.44-Nightly.1', '0.2.44-nightly.1.2', '0.2.44\n', '', None):
            with self.assertRaises(ValueError):
                packaging.check_version(bad)

    def test_cli_tarball_must_match_version_platform_digest_and_layout(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            output, ui = fake_engine(root)
            cases = {
                'other version': (fake_cli(root / 'a', version='0.2.43'), 'not ardia-cli-0.2.44-nightly.3-linux-x64'),
                'mac tarball': (fake_cli(root / 'b', platform='macos-arm64'), 'linux-x64'),
                'stray top': (fake_cli(root / 'c', top='other'), 'outside ardia-cli-0.2.44-nightly.3/'),
            }
            for label, (tarball, message) in cases.items():
                with self.subTest(label), self.assertRaisesRegex(ValueError, message):
                    packaging.package(output, ui, root / f'{label}.tar.xz', version=VERSION, cli=tarball)
            with self.assertRaisesRegex(ValueError, 'needs --version'):
                packaging.package(output, ui, root / 'unversioned.tar.xz', cli=fake_cli(root / 'd'))
            tampered = fake_cli(root / 'e')
            (root / 'e' / (tampered.name + '.sha256')).write_text('0' * 64 + '  ' + tampered.name + '\n')
            with self.assertRaisesRegex(ValueError, 'says'):
                packaging.package(output, ui, root / 'tampered.tar.xz', version=VERSION, cli=tampered)
            unchecked = fake_cli(root / 'f', sidecar=False)
            self.assertTrue(packaging.package(output, ui, root / 'unchecked.tar.xz', version=VERSION, cli=unchecked).is_file())
            self.assertFalse((root / 'other version.tar.xz').exists())

    def test_command_line_requires_version_with_cli(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            output, ui = fake_engine(root)
            tarball = fake_cli(root / 'cli')
            base = [sys.executable, '-I', str(LINUX / 'package.py'), '--out', str(output), '--ui', str(ui)]
            refused = subprocess.run(base + ['--destination', str(root / 'a.tar.xz'), '--cli', str(tarball)], capture_output=True, text=True, timeout=60)
            self.assertEqual(refused.returncode, 2)
            self.assertIn('--cli needs --version', refused.stderr)
            bad = subprocess.run(base + ['--destination', str(root / 'b.tar.xz'), '--version', '1.2'], capture_output=True, text=True, timeout=60)
            self.assertEqual(bad.returncode, 2)
            self.assertIn('bad version', bad.stderr)
            made = subprocess.run(base + ['--destination', str(root / 'c.tar.xz'), '--version', VERSION, '--cli', str(tarball)], capture_output=True, text=True, timeout=120)
            self.assertEqual(made.returncode, 0, made.stderr)
            self.assertTrue((root / 'c.tar.xz').is_file())

    def test_system_install_carries_version_and_cli(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            output, ui = fake_engine(root)
            tarball = fake_cli(root / 'cli')
            archive = packaging.package(output, ui, root / 'ardia.tar.xz', version=VERSION, cli=tarball)
            with tarfile.open(archive) as packed:
                packed.extractall(root / 'extracted', filter='tar')
            result = subprocess.run([str(root / 'extracted/ardia/install.sh'), '--prefix', '/opt/ardia', '--destdir', str(root / 'stage')],
                                    capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            installed = root / 'stage/opt/ardia/lib/ardia'
            self.assertEqual((installed / 'VERSION').read_text(), VERSION + '\n')
            self.assertEqual((installed / 'cli/ardia-cli-install.sh').stat().st_mode & 0o777, 0o755)
            self.assertEqual((installed / f'cli/{tarball.name}').read_bytes(), tarball.read_bytes())
            self.assertTrue((installed / 'cli/ardia-cli.sha256').is_file())


class ArchPackageTests(unittest.TestCase):
    def source(self, pkgver):
        result = subprocess.run(['bash', '-c', 'source "$1" && pkgver=$2 && source <(grep "^source=" "$1") && printf "%s" "${source[0]}"',
                                 'bash', str(LINUX / 'arch/PKGBUILD'), pkgver], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def test_source_is_the_release_tarball_of_the_package_version(self):
        release = 'https://github.com/ardia-browser/ardia/releases/download'
        self.assertEqual(self.source('0.2.44nightly.3'), f'ardia-bin-0.2.44nightly.3.tar.xz::{release}/v{VERSION}/Ardia-{VERSION}-linux-x64.tar.xz')
        self.assertEqual(self.source('0.2.45'), f'ardia-bin-0.2.45.tar.xz::{release}/v0.2.45/Ardia-0.2.45-linux-x64.tar.xz')


@unittest.skipUnless(shutil.which('shasum') and shutil.which('gpg'), 'shasum and gpg')
class PublishLinuxAssetsTests(unittest.TestCase):
    STABLE = '0.2.48'
    NAMES = ('Ardia-{v}-linux-x64.tar.xz', 'Ardia-{v}-linux-x64.deb', 'Ardia-{v}-linux-x64.rpm', 'Ardia-{v}-linux-x64.AppImage',
             'Ardia-{v}-linux-x64.flatpak', 'ardia-bin-{v}.src.tar.gz', 'ardia-cli-{v}-linux-x64.tar.gz')

    def linux_section(self):
        script = (REPO / '.claude/skills/release/scripts/publish.sh').read_text()
        return script[script.index('linux="$dist/linux"'):script.index('windows="$dist/windows"')]

    FINGERPRINT = 'E9FD93B7F1EA6E95BEBF85B945F9731062B3F177'

    @classmethod
    def setUpClass(cls):
        cls.scratch_root = tempfile.TemporaryDirectory()
        root = pathlib.Path(cls.scratch_root.name)
        (root / 'scripts/linux/rpm').mkdir(parents=True)
        shutil.copyfile(LINUX / 'rpm/repodata.py', root / 'scripts/linux/rpm/repodata.py')
        cls.gnupg = root / 'gnupg'
        cls.gnupg.mkdir(mode=0o700)
        (cls.gnupg / 'gpg.conf').write_text('trust-model always\nno-auto-check-trustdb\n')
        made = subprocess.run([str(LINUX / 'rpm/new-signing-key.sh'), '--public', str(root / 'scripts/linux/rpm/ardia.asc'), '--private', str(root / 'key.asc')],
                              capture_output=True, text=True, timeout=120)
        assert made.returncode == 0, made.stderr
        subprocess.run(['gpg', '--homedir', str(cls.gnupg), '--batch', '--quiet', '--import', str(root / 'key.asc')], check=True, capture_output=True, timeout=60)
        cls.root = root
        cls.no_gpg = root / 'no-gpg'
        cls.no_gpg.mkdir()
        for folder in ('/usr/local/bin', '/usr/bin', '/bin'):
            for tool in pathlib.Path(folder).iterdir() if pathlib.Path(folder).is_dir() else ():
                link = cls.no_gpg / tool.name
                if not tool.name.startswith('gpg') and not link.exists() and not link.is_symlink():
                    link.symlink_to(tool)

    @classmethod
    def tearDownClass(cls):
        subprocess.run(['gpgconf', '--homedir', str(cls.gnupg), '--kill', 'all'], capture_output=True, timeout=30)
        cls.scratch_root.cleanup()

    def signature(self, data):
        with tempfile.TemporaryDirectory() as scratch:
            source = pathlib.Path(scratch) / 'data'
            source.write_bytes(data)
            subprocess.run(['gpg', '--homedir', str(self.gnupg), '--batch', '--yes', '--quiet', '--armor', '--detach-sign', '--output', f'{source}.asc', str(source)],
                           check=True, capture_output=True, timeout=60)
            return pathlib.Path(f'{source}.asc').read_bytes()

    def publish(self, dist, version=STABLE):
        script = 'die() { echo "error: $*" >&2; exit 1; }\nassets=()\n' + self.linux_section() + 'printf "asset %s\\n" "${assets[@]##*/}"\n'
        channel = 'nightly' if '-' in version else 'stable'
        return subprocess.run(['bash', '-c', script], capture_output=True, text=True, timeout=60,
                              env={**os.environ, 'dist': str(dist), 'version': version, 'channel': channel, 'root': str(self.root),
                                   'REPO_URL': 'https://github.com/ardia-browser/ardia'}, cwd=dist)

    def assets(self, result):
        return {line.split(' ', 1)[1] for line in result.stdout.splitlines() if line.startswith('asset ') and line != 'asset '}

    @staticmethod
    def sha256(data):
        return hashlib.sha256(data).hexdigest()

    def repodata(self, folder, version, rpm_digest):
        packaged = version.replace('-', '~')
        primary = (f'<?xml version="1.0" encoding="UTF-8"?>\n<metadata xmlns="http://linux.duke.edu/metadata/common" '
                   f'xmlns:rpm="http://linux.duke.edu/metadata/rpm" packages="1"><package type="rpm"><name>ardia</name>'
                   f'<arch>x86_64</arch><version epoch="0" ver="{packaged}" rel="1"/><checksum type="sha256" pkgid="YES">{rpm_digest}</checksum>'
                   f'<location xml:base="https://github.com/ardia-browser/ardia/releases/download/v{version}/" href="Ardia-{version}-linux-x64.rpm"/>'
                   '</package></metadata>\n')
        contents = {'primary': primary, 'filelists': f'<filelists packages="1" v="{version}"/>', 'other': f'<otherdata packages="1" v="{version}"/>'}
        data = []
        for kind, xml in contents.items():
            raw = xml.encode()
            packed = gzip.compress(raw, mtime=0)
            name = f'{self.sha256(packed)}-{kind}.xml.gz'
            (folder / f'ardia-rpm-repodata-{name}').write_bytes(packed)
            data.append(f'<data type="{kind}"><checksum type="sha256">{self.sha256(packed)}</checksum><open-checksum type="sha256">{self.sha256(raw)}'
                        f'</open-checksum><location href="repodata/{name}"/><size>{len(packed)}</size></data>')
        repomd = f'<?xml version="1.0" encoding="UTF-8"?>\n<repomd xmlns="http://linux.duke.edu/metadata/repo"><revision>{version}</revision>{"".join(data)}</repomd>\n'.encode()
        (folder / 'ardia-rpm-repodata-repomd.xml').write_bytes(repomd)
        (folder / 'ardia-rpm-repodata-repomd.xml.asc').write_bytes(self.signature(repomd))
        return self.repodata_names(folder)

    def repo_line(self, linux):
        pair = [self.sha256((linux / f'ardia-rpm-repodata-repomd.xml{suffix}').read_bytes()) for suffix in ('', '.asc')]
        return f'rpm repo {pair[0]} {pair[1]}\n'

    def repodata_names(self, folder):
        return {path.name for path in folder.glob('ardia-rpm-repodata-*')}

    def dist(self, scratch, provenance_extra='', version=STABLE):
        dist = pathlib.Path(scratch)
        linux = dist / 'linux'
        linux.mkdir()
        for template in self.NAMES:
            name = template.format(v=version)
            (linux / name).write_bytes(name.encode())
            (linux / f'{name}.sha256').write_text(f'{self.sha256(name.encode())}  {name}\n')
        rpm_digest = self.sha256(f'Ardia-{version}-linux-x64.rpm'.encode())
        self.repodata(linux, version, rpm_digest)
        (linux / 'provenance.txt').write_text(f'engine key {"a" * 40} (exact), from /engine\nrpm signed {self.FINGERPRINT} {rpm_digest}\n'
                                              f'{self.repo_line(linux)}{provenance_extra}')
        return dist, linux

    def test_every_linux_asset_and_its_digest_join_the_release(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            result = self.publish(dist)
            self.assertEqual(result.returncode, 0, result.stderr)
            expected = {template.format(v=self.STABLE) + suffix for template in self.NAMES for suffix in ('', '.sha256')}
            self.assertEqual(self.assets(result), expected | self.repodata_names(linux))
            self.assertEqual(len(self.repodata_names(linux)), 5)

    def test_an_unsigned_rpm_never_ships(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            provenance = linux / 'provenance.txt'
            provenance.write_text(''.join(line for line in provenance.read_text().splitlines(True) if not line.startswith('rpm signed')))
            result = self.publish(dist)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("isn't signed", result.stderr)
            self.assertIn('scripts/linux/rpm/sign-release.sh', result.stderr)

    def test_an_rpm_rebuilt_after_signing_never_ships_even_with_a_matching_sha256(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            name = f'Ardia-{self.STABLE}-linux-x64.rpm'
            (linux / name).write_bytes(b'rebuilt')
            (linux / f'{name}.sha256').write_text(f'{self.sha256(b"rebuilt")}  {name}\n')
            result = self.publish(dist)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("isn't the .rpm that was signed", result.stderr)

    def test_a_stable_needs_the_whole_repository_of_its_signed_rpm(self):
        def refused(change, message):
            with tempfile.TemporaryDirectory() as scratch:
                dist, linux = self.dist(scratch)
                change(linux)
                result = self.publish(dist)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

        def stale(linux):
            for path in linux.glob('ardia-rpm-repodata-*'):
                path.unlink()
            self.repodata(linux, self.STABLE, 'ef' * 32)

        def older(linux):
            for path in linux.glob('ardia-rpm-repodata-*'):
                path.unlink()
            self.repodata(linux, '0.2.47', self.sha256(f'Ardia-{self.STABLE}-linux-x64.rpm'.encode()))

        def changed(linux):
            path = next(linux.glob('ardia-rpm-repodata-*-other.xml.gz'))
            path.write_bytes(gzip.compress(b'<otherdata/>', mtime=0))

        refused(stale, 'not ' + self.sha256(f'Ardia-{self.STABLE}-linux-x64.rpm'.encode()) + ', the signed one')
        refused(older, f'offers Ardia 0.2.47, not {self.STABLE}')
        refused(changed, 'does not match the checksum repomd.xml lists')
        refused(lambda linux: next(linux.glob('ardia-rpm-repodata-*-filelists.xml.gz')).unlink(), 'there is no ardia-rpm-repodata-')
        refused(lambda linux: (linux / 'ardia-rpm-repodata-repomd.xml.asc').unlink(), 'there is no ardia-rpm-repodata-repomd.xml.asc')

    def test_a_stable_ships_only_the_repomd_pair_sign_release_verified(self):
        def refused(change, message):
            with tempfile.TemporaryDirectory() as scratch:
                dist, linux = self.dist(scratch)
                change(linux)
                result = self.publish(dist)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

        def swapped_signature(linux):
            (linux / 'ardia-rpm-repodata-repomd.xml.asc').write_bytes(self.signature(b'another repomd.xml'))

        def no_repo_line(linux):
            provenance = linux / 'provenance.txt'
            provenance.write_text(''.join(line for line in provenance.read_text().splitlines(True) if not line.startswith('rpm repo ')))

        def recorded_bad_signature(linux):
            swapped_signature(linux)
            provenance = linux / 'provenance.txt'
            kept = ''.join(line for line in provenance.read_text().splitlines(True) if not line.startswith('rpm repo '))
            provenance.write_text(kept + self.repo_line(linux))

        refused(swapped_signature, "aren't the pair sign-release.sh verified")
        refused(no_repo_line, 'has no "rpm repo <sha256> <sha256>" line')
        refused(recorded_bad_signature, "repomd.xml.asc doesn't verify with scripts/linux/rpm/ardia.asc")

    def test_a_nightly_ships_its_signed_rpm_without_the_repository(self):
        nightly = '0.2.49-nightly.2'
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch, version=nightly)
            result = self.publish(dist, nightly)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f'Ardia-{nightly}-linux-x64.rpm', self.assets(result))
            self.assertFalse(self.assets(result) & self.repodata_names(linux))

    def test_a_dropped_rpm_ships_no_repository(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch, 'rpm dropped: the linux-rpm-sign job ended failure, so it isn\'t signed\n')
            result = self.publish(dist)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(self.assets(result) & self.repodata_names(linux))
            self.assertNotIn(f'Ardia-{self.STABLE}-linux-x64.rpm', self.assets(result))

    def test_the_arch_source_package_is_required(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            (linux / f'ardia-bin-{self.STABLE}.src.tar.gz').unlink()
            result = self.publish(dist)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f'has no ardia-bin-{self.STABLE}.src.tar.gz', result.stderr)

    def test_a_missing_deb_fails_unless_the_release_dropped_it(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            (linux / f'Ardia-{self.STABLE}-linux-x64.deb').unlink()
            (linux / f'Ardia-{self.STABLE}-linux-x64.deb.sha256').unlink()
            result = self.publish(dist)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f'has no Ardia-{self.STABLE}-linux-x64.deb', result.stderr)
            with (linux / 'provenance.txt').open('a') as provenance:
                provenance.write('deb dropped: it failed scripts/linux/deb-install-test.sh in run 1\n')
            result = self.publish(dist)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(f'Ardia-{self.STABLE}-linux-x64.deb', self.assets(result))
            self.assertIn(f'Ardia-{self.STABLE}-linux-x64.AppImage', self.assets(result))
            self.assertIn('ships without the .deb', result.stdout)

    def test_a_missing_rpm_or_flatpak_fails_unless_the_release_dropped_it(self):
        for suffix, reason in (('rpm', 'it failed scripts/linux/rpm-install-test.sh in run 1'), ('flatpak', 'building it failed (flatpak-build.log)')):
            with self.subTest(suffix), tempfile.TemporaryDirectory() as scratch:
                dist, linux = self.dist(scratch)
                name = f'Ardia-{self.STABLE}-linux-x64.{suffix}'
                (linux / name).unlink()
                (linux / f'{name}.sha256').unlink()
                result = self.publish(dist)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f'has no {name}', result.stderr)
                with (linux / 'provenance.txt').open('a') as provenance:
                    provenance.write(f'{suffix} dropped: {reason}\n')
                result = self.publish(dist)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertNotIn(name, self.assets(result))
                self.assertIn(f'Ardia-{self.STABLE}-linux-x64.deb', self.assets(result))
                self.assertIn(f'ships without the .{suffix}', result.stdout)

    PREVIOUS = '0.2.47'
    PREVIOUS_RPM = b'the 0.2.47 rpm'

    def releases(self, scratch):
        releases = pathlib.Path(scratch) / 'releases'
        previous = releases / f'v{self.PREVIOUS}'
        previous.mkdir(parents=True)
        (previous / f'Ardia-{self.PREVIOUS}.dmg').write_bytes(b'dmg')
        (previous / f'Ardia-{self.PREVIOUS}-linux-x64.rpm').write_bytes(self.PREVIOUS_RPM)
        names = self.repodata(previous, self.PREVIOUS, self.sha256(self.PREVIOUS_RPM))
        return releases, previous, names

    def carry(self, dist, releases, gpg=True, download_from=None, download_fails=False):
        script = (REPO / '.claude/skills/release/scripts/publish.sh').read_text()
        start = 'stable_tag="$(latest_stable_tag)"\n'
        carry = script[script.index(start) + len(start):script.index('merged="$feed"')]
        fakes = ('gh() {\n'
                 '  if [ "$1" = api ]; then\n'
                 '    local tag="${2##*/}" file\n'
                 '    [ -d "$FAKE_RELEASES/$tag" ] || return 1\n'
                 '    for file in "$FAKE_RELEASES/$tag"/*; do printf \'%s sha256:%s\\n\' "${file##*/}" "$(shasum -a 256 "$file" | cut -d" " -f1)"; done\n'
                 '  elif [ "$1 $2" = "release download" ]; then\n'
                 '    local tag=$3 dir=""\n'
                 '    shift 3\n'
                 '    while [ $# -gt 0 ]; do [ "$1" = -D ] && dir=$2; shift; done\n'
                 '    [ -z "$FAKE_DOWNLOAD_FAILS" ] || return 1\n'
                 '    cp "${FAKE_DOWNLOAD_FROM:-$FAKE_RELEASES/$tag}"/ardia-rpm-repodata-* "$dir"/\n'
                 '  fi\n'
                 '}\nsleep() { :; }\n')
        harness = ('die() { echo "error: $*" >&2; exit 1; }\nassets=()\n' + fakes + self.linux_section() + f'stable_tag=v{self.PREVIOUS}\n' + carry
                   + 'printf "asset %s\\n" "${assets[@]##*/}"\n')
        env = {**os.environ, 'dist': str(dist), 'version': self.STABLE, 'channel': 'stable', 'work': str(dist), 'root': str(self.root),
               'FAKE_RELEASES': str(releases), 'FAKE_DOWNLOAD_FROM': str(download_from or ''), 'FAKE_DOWNLOAD_FAILS': '1' if download_fails else '',
               'REPO': 'ardia-browser/ardia', 'REPO_URL': 'https://github.com/ardia-browser/ardia'}
        if not gpg:
            env['PATH'] = str(self.no_gpg)
        return subprocess.run(['bash', '-c', harness], capture_output=True, text=True, timeout=60, env=env, cwd=dist)

    def assert_not_carried(self, result, warning):
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.assets(result), set())
        self.assertIn(warning, result.stdout)
        self.assertIn('https://ardia.dev/rpm/stable/ is empty until', result.stdout)

    def test_a_stable_without_linux_keeps_the_last_repository_once_its_signature_and_package_check(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, _, names = self.releases(scratch)
            result = self.carry(pathlib.Path(scratch), releases)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(self.assets(result), names)
            self.assertIn('repomd.xml.asc verified with scripts/linux/rpm/ardia.asc', result.stdout)

    def test_without_gpg_a_carried_repository_is_checked_against_the_release_digests(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, _, names = self.releases(scratch)
            result = self.carry(pathlib.Path(scratch), releases, gpg=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(self.assets(result), names)
            self.assertIn('no gpg here', result.stdout)

    def test_a_carried_repository_whose_signature_fails_is_left_behind_without_blocking(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, previous, _ = self.releases(scratch)
            (previous / 'ardia-rpm-repodata-repomd.xml.asc').write_bytes(self.signature(b'another repomd.xml'))
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases), "repomd.xml.asc doesn't verify")

    def test_a_carried_repository_whose_rpm_changed_on_its_release_is_left_behind(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, previous, _ = self.releases(scratch)
            (previous / f'Ardia-{self.PREVIOUS}-linux-x64.rpm').write_bytes(b'replaced')
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases), f"isn't the sha256 {self.sha256(self.PREVIOUS_RPM)}")

    def test_a_carried_repository_whose_rpm_is_gone_is_left_behind(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, previous, _ = self.releases(scratch)
            (previous / f'Ardia-{self.PREVIOUS}-linux-x64.rpm').unlink()
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases), "or isn't there")

    def test_a_carried_file_that_isnt_the_release_asset_is_left_behind(self):
        with tempfile.TemporaryDirectory() as scratch, tempfile.TemporaryDirectory() as other:
            releases, previous, _ = self.releases(scratch)
            shutil.copytree(previous, other, dirs_exist_ok=True)
            changed = next(pathlib.Path(other).glob('ardia-rpm-repodata-*-other.xml.gz'))
            changed.write_bytes(b'changed in transit')
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases, download_from=other), "doesn't match the digest v0.2.47 lists")

    def test_an_incomplete_carried_repository_is_left_behind(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases, previous, _ = self.releases(scratch)
            next(previous.glob('ardia-rpm-repodata-*-primary.xml.gz')).unlink()
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases), "aren't a whole repository")

    def test_a_previous_release_that_wont_list_is_left_behind(self):
        with tempfile.TemporaryDirectory() as scratch:
            self.assert_not_carried(self.carry(pathlib.Path(scratch), pathlib.Path(scratch) / 'nothing'), "couldn't list v0.2.47's assets")

    def test_a_stable_without_linux_or_an_earlier_repository_ships_none(self):
        with tempfile.TemporaryDirectory() as scratch:
            releases = pathlib.Path(scratch) / 'releases'
            (releases / f'v{self.PREVIOUS}').mkdir(parents=True)
            (releases / f'v{self.PREVIOUS}' / f'Ardia-{self.PREVIOUS}.dmg').write_bytes(b'dmg')
            self.assert_not_carried(self.carry(pathlib.Path(scratch), releases), 'has no dnf and zypper repository')

    def test_a_new_stable_keeps_the_last_ones_metadata_files_for_clients_mid_refresh(self):
        with tempfile.TemporaryDirectory() as scratch, tempfile.TemporaryDirectory() as elsewhere:
            dist, linux = self.dist(scratch)
            new = self.repodata_names(linux)
            releases, _, old = self.releases(elsewhere)
            result = self.carry(dist, releases)
            self.assertEqual(result.returncode, 0, result.stderr)
            kept = old - {'ardia-rpm-repodata-repomd.xml', 'ardia-rpm-repodata-repomd.xml.asc'}
            self.assertEqual(len(kept), 3)
            self.assertTrue(new <= self.assets(result))
            self.assertTrue(kept <= self.assets(result))
            self.assertIn("v0.2.47's 3 metadata file(s) stay beside", result.stdout)

    def test_a_new_stable_ships_its_repository_when_the_last_ones_wont_download(self):
        with tempfile.TemporaryDirectory() as scratch, tempfile.TemporaryDirectory() as elsewhere:
            dist, linux = self.dist(scratch)
            releases, _, old = self.releases(elsewhere)
            result = self.carry(dist, releases, download_fails=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(self.repodata_names(linux) <= self.assets(result))
            self.assertFalse((old - self.repodata_names(linux)) & self.assets(result))
            self.assertIn("wouldn't download", result.stdout)
            self.assertIn('goes out without', result.stdout)

    def test_a_wrong_digest_fails(self):
        with tempfile.TemporaryDirectory() as scratch:
            dist, linux = self.dist(scratch)
            (linux / f'ardia-bin-{self.STABLE}.src.tar.gz').write_bytes(b'changed')
            result = self.publish(dist)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("don't match their .sha256 files", result.stderr)


class ReleaseScriptTests(unittest.TestCase):
    def run_release(self, *args):
        return subprocess.run(['bash', str(LINUX / 'release.sh'), *args], capture_output=True, text=True, timeout=60, cwd=REPO)

    def test_help_and_argument_errors(self):
        usage = self.run_release('--help')
        self.assertEqual(usage.returncode, 0)
        for text in ('--engine exact', '--allow-dirty', 'gh release upload', 'dist/<version>/linux'):
            self.assertIn(text, usage.stdout)
        self.assertEqual(self.run_release().returncode, 64)
        self.assertEqual(self.run_release('0.2.44', '--bogus').returncode, 64)
        self.assertIn('neither a stable', self.run_release('0.2.44-rc.1').stderr)
        self.assertIn('MARKETING_VERSION', self.run_release('99.0.0').stderr)
        self.assertIn('needs exact, nearest or a directory', self.run_release('99.0.0', '--engine').stderr)

    def test_script_is_valid_bash_without_comments(self):
        source = (LINUX / 'release.sh').read_text()
        self.assertEqual(subprocess.run(['bash', '-n', str(LINUX / 'release.sh')]).returncode, 0)
        lines = [line.strip() for line in source.splitlines()[1:]]
        self.assertFalse([line for line in lines if line.startswith('#')])
        self.assertTrue(os.access(LINUX / 'release.sh', os.X_OK))


STUB_PYTHON = {
    'scripts/release/official-plugins.py': '''
import hashlib, pathlib, sys
if sys.argv[1] == 'describe':
    print('plugin cli 0.0.0 fixture')
    sys.exit(0)
out = pathlib.Path(sys.argv[3])
out.write_bytes(b'cli')
pathlib.Path(f'{out}.sha256').write_text(f'{hashlib.sha256(b"cli").hexdigest()}  {out.name}\\n')
''',
    'scripts/linux/runtime_files.py': 'import sys\nsys.exit(0)\n',
    'scripts/linux/package.py': '''
import pathlib, sys
args = sys.argv[1:]
for flag in ('--destination', '--deb', '--appimage', '--rpm'):
    if flag in args:
        pathlib.Path(args[args.index(flag) + 1]).write_bytes(flag.encode())
''',
    'scripts/linux/linux_formats.py': '''
import os, pathlib, sys
args = sys.argv[1:]
for flag, fails in (('--rpm', 'FAKE_RPM_BUILD'), ('--flatpak', 'FAKE_FLATPAK_BUILD')):
    if flag in args:
        if os.environ.get(fails) == 'fail':
            print(f'{flag} build failed', file=sys.stderr)
            sys.exit(1)
        pathlib.Path(args[args.index(flag) + 1]).write_bytes(flag.encode())
''',
}

STUB_NODE = {
    'scripts/lib/release-note.mjs': 'process.exit(0);\n',
    'scripts/linux/smoke.mjs': '''
import { mkdirSync } from "node:fs";
const args = process.argv.slice(2);
const pkg = args[args.indexOf("--package") + 1];
mkdirSync(args[args.indexOf("--results") + 1], { recursive: true });
const failing = (process.env.FAKE_SMOKE_FAILS ?? "").split(",").filter(Boolean);
process.exit(failing.some((suffix) => pkg.endsWith(suffix)) ? 1 : 0);
''',
    'scripts/linux/sign-update.mjs': '''
import { writeFileSync } from "node:fs";
const args = process.argv.slice(2);
writeFileSync(`${args[args.indexOf("--dir") + 1]}/Ardia-${args[args.indexOf("--version") + 1]}-linux-update.txt`, "manifest\\n");
''',
}

STUB_SHELL = {
    'engine/engine-key.sh': 'echo fixturekey\n',
    'scripts/linux/update-verify.sh': 'echo "$(cd "$(dirname "$0")" && pwd)/update-verify.sh"\n',
    'scripts/linux/fetch-ubo.sh': 'echo "$(cd "$(dirname "$0")" && pwd)"\n',
    'scripts/linux/arch/update-pkgbuild.sh': 'while [ $# -gt 0 ]; do [ "$1" = --out ] && out=$2; shift; done\nmkdir -p "$out"\necho pkgbuild > "$out/PKGBUILD"\n',
}

REAL_TOOLS = ('bash', 'sh', 'env', 'node', 'python3', 'sha256sum', 'tar', 'xz', 'gzip', 'git', 'sed', 'awk', 'cut', 'grep', 'mktemp',
              'dirname', 'basename', 'ls', 'rm', 'mkdir', 'find', 'du', 'cat', 'sort', 'head', 'tail', 'cp', 'mv', 'chmod', 'tr', 'wc', 'pwd', 'timeout')
RPM_TOOLS = ('rpmbuild', 'rpm', 'rpm2cpio', 'cpio')


@unittest.skipUnless(all(shutil.which(tool) for tool in ('node', 'git', 'sha256sum', 'xz')), 'needs node, git, sha256sum and xz')
class ReleaseOptionalRpmTests(unittest.TestCase):
    VERSION = '0.2.44-nightly.3'

    def fake_repo(self, root):
        repo = root / 'repo'
        (repo / 'scripts/lib').mkdir(parents=True)
        (repo / 'scripts/linux').mkdir()
        shutil.copy(LINUX / 'release.sh', repo / 'scripts/linux/release.sh')
        shutil.copy(REPO / 'scripts/lib/releases.sh', repo / 'scripts/lib/releases.sh')
        pbx = repo / 'apps/browser/macos/Ardia.xcodeproj/project.pbxproj'
        pbx.parent.mkdir(parents=True)
        pbx.write_text(f'MARKETING_VERSION = {self.VERSION};\n')
        notes = repo / f'docs/release-notes/{self.VERSION}.md'
        notes.parent.mkdir(parents=True)
        notes.write_text('notes\n')
        for stubs in (STUB_PYTHON, STUB_NODE, STUB_SHELL):
            for name, body in stubs.items():
                path = repo / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(('#!/usr/bin/env bash\n' if stubs is STUB_SHELL else '') + body.lstrip('\n'))
                path.chmod(0o755)
        engine = root / 'engine'
        engine.mkdir()
        (engine / 'manifest.json').write_text('{"engine_key": "fixturekey", "chromium_version": "157.0.0.0", "source_commit": "abc"}')
        git = ['git', '-C', str(repo), '-c', 'user.name=fixture', '-c', 'user.email=fixture@example.invalid']
        subprocess.run([*git, 'init', '-q'], check=True)
        subprocess.run([*git, 'add', '-A'], check=True)
        subprocess.run([*git, 'commit', '-q', '-m', 'fixture'], check=True)
        return repo, engine

    def tools(self, root, rpm_tools=True):
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        for tool in REAL_TOOLS:
            found = shutil.which(tool)
            if found:
                (bin_dir / tool).symlink_to(found)
        for tool in ('pnpm', 'dpkg-deb', 'readelf', *(RPM_TOOLS if rpm_tools else ())):
            (bin_dir / tool).write_text('#!/bin/sh\nexit 0\n')
            (bin_dir / tool).chmod(0o755)
        return bin_dir

    def release(self, rpm_tools=True, **fails):
        root = pathlib.Path(tempfile.mkdtemp(prefix='ardia-release-rpm-'))
        self.addCleanup(shutil.rmtree, root, True)
        repo, engine = self.fake_repo(root)
        out = root / 'out'
        env = {'PATH': str(self.tools(root, rpm_tools)), 'HOME': str(root), **{key: value for key, value in fails.items()}}
        result = subprocess.run(['bash', str(repo / 'scripts/linux/release.sh'), self.VERSION, '--engine', str(engine), '--out', str(out)],
                                capture_output=True, text=True, timeout=120, cwd=repo, env=env)
        provenance = (out / 'provenance.txt').read_text() if (out / 'provenance.txt').exists() else ''
        return result, out, provenance

    def name(self, suffix):
        return f'Ardia-{self.VERSION}-linux-x64.{suffix}'

    def uploads(self, result):
        return [line for line in result.stdout.splitlines() if line.startswith('  gh release upload ')]

    def main_upload(self, result):
        lines = result.stdout.splitlines()
        return lines[lines.index(next(line for line in lines if line.startswith('publish it on the v'))) + 1]

    def assert_rest_ships(self, result, out, provenance):
        self.assertEqual(result.returncode, 0, result.stderr)
        for suffix in ('tar.xz', 'deb', 'AppImage', 'flatpak'):
            self.assertTrue((out / self.name(suffix)).is_file(), suffix)
            self.assertTrue((out / f'{self.name(suffix)}.sha256').is_file(), suffix)
            self.assertIn(self.name(suffix), self.main_upload(result))
        self.assertNotIn(self.name('rpm'), self.main_upload(result))
        self.assertTrue((out / f'Ardia-{self.VERSION}-linux-update.txt').is_file(), 'the update manifest is written')
        self.assertRegex(provenance, r'(?m)^deb [0-9a-f]{64}  ')

    def assert_rpm_dropped(self, result, out, provenance, reason):
        self.assert_rest_ships(result, out, provenance)
        self.assertFalse((out / self.name('rpm')).exists())
        self.assertFalse((out / f'{self.name("rpm")}.sha256').exists())
        self.assertIn(f'rpm dropped: {reason}', provenance)
        self.assertNotRegex(provenance, r'(?m)^rpm [0-9a-f]{64}')
        self.assertFalse(any(self.name('rpm') in line for line in self.uploads(result)))
        self.assertNotIn('sign-release.sh', result.stdout)
        self.assertIn('the .rpm is left out of this release', result.stderr)

    def test_a_good_rpm_ships_with_the_rest(self):
        result, out, provenance = self.release()
        self.assert_rest_ships(result, out, provenance)
        self.assertTrue((out / self.name('rpm')).is_file())
        self.assertRegex(provenance, rf'(?m)^rpm [0-9a-f]{{64}}  {self.name("rpm")}$')
        signing = result.stdout.index('scripts/linux/rpm/sign-release.sh --dir')
        later = [line for line in self.uploads(result) if result.stdout.index(line) > signing]
        self.assertEqual(len(later), 1, result.stdout)
        self.assertIn(f'{self.name("rpm")} ', later[0])
        self.assertIn(f'{self.name("rpm")}.sha256', later[0])
        self.assertNotIn('ardia-rpm-repodata-', later[0])

    def test_an_rpm_that_fails_to_build_is_left_out_and_the_rest_ships(self):
        self.assert_rpm_dropped(*self.release(FAKE_RPM_BUILD='fail'), 'building it failed (rpm-build.log)')

    def test_an_rpm_that_fails_the_smoke_gate_is_left_out_and_the_rest_ships(self):
        self.assert_rpm_dropped(*self.release(FAKE_SMOKE_FAILS='.rpm'), 'it failed the smoke gate (smoke-rpm/results.json)')

    def test_without_the_rpm_tools_the_rpm_is_left_out_and_the_rest_ships(self):
        self.assert_rpm_dropped(*self.release(rpm_tools=False), 'building it needs rpmbuild rpm rpm2cpio cpio')

    def test_a_deb_that_fails_the_smoke_gate_still_stops_the_release(self):
        result, out, _ = self.release(FAKE_SMOKE_FAILS='.deb')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('the smoke gate failed for the .deb', result.stderr)
        self.assertFalse((out / f'Ardia-{self.VERSION}-linux-update.txt').exists())


if __name__ == '__main__':
    unittest.main()
