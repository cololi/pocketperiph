import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parent
CACHE = ROOT / '.cache'
VENV = ROOT / '.venv'
NAME = 'webrtc-audio-processing-2.1'
HASH = 'ae9302824b2038d394f10213cab05312c564a038434269f11dbf68f511f9f9fe'
URL = 'https://gstreamer.freedesktop.org/src/mirror/webrtc-audio-processing/' + NAME + '.tar.xz'
SOURCE = CACHE / NAME
FACTORY = ROOT / 'echo_factory.cc'
ABIS = {'arm64-v8a': ('aarch64', 'aarch64-linux-android'),
        'armeabi-v7a': ('arm', 'armv7a-linux-androideabi'),
        'x86_64': ('x86_64', 'x86_64-linux-android')}


def run(*args):
    subprocess.run(args, check=True)


def prepare():
    if not (VENV / 'bin/python').exists():
        run(sys.executable, '-m', 'venv', VENV)
    os.environ['PATH'] = str(VENV / 'bin') + os.pathsep + os.environ['PATH']
    run(VENV / 'bin/python', '-m', 'pip', 'install', '--disable-pip-version-check',
        'meson==1.7.2', 'ninja==1.11.1.4')
    archive = CACHE / 'webrtc.tar.xz'
    if not archive.exists() or hashlib.sha256(archive.read_bytes()).hexdigest() != HASH:
        run('curl', '-fLsS', '--retry', '3', URL, '-o', archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != HASH:
        sys.exit('WebRTC archive checksum mismatch')
    if not (SOURCE / '.verified').exists():
        run('tar', 'xf', archive, '-C', CACHE)
        (SOURCE / '.verified').touch()
    module = SOURCE / 'webrtc/modules/audio_processing'
    shutil.copyfile(FACTORY, module / FACTORY.name)
    manifest = module / 'meson.build'
    sources = manifest.read_text()
    anchor = "  'aec3/echo_canceller3.cc',"
    if FACTORY.name not in sources:
        if sources.count(anchor) != 1:
            sys.exit('Unexpected AEC3 source manifest')
        manifest.write_text(sources.replace(anchor, anchor + f"\n  '{FACTORY.name}',"))


def build(target, extra):
    out = ROOT / 'out' / target
    stamp = out / '.built'
    fingerprint = HASH + hashlib.sha256(Path(__file__).read_bytes()).hexdigest() + platform.machine()
    fingerprint += hashlib.sha256(FACTORY.read_bytes()).hexdigest()
    if stamp.exists() and stamp.read_text() == fingerprint and (out / 'lib/libwebrtc-audio-processing-2.a').exists():
        return out
    work = CACHE / ('build-' + target.replace('/', '-'))
    run('meson', 'setup', *(['--wipe'] if (work / 'meson-private/coredata.dat').exists() else []),
        work, SOURCE, '--buildtype=release', '--default-library=static', '--libdir=lib',
        '--prefix', out, '--force-fallback-for=abseil-cpp', *extra)
    run('meson', 'compile', '-C', work, '-j', os.environ.get('AEC_JOBS', '8'), 'webrtc-audio-processing-2')
    run('meson', 'install', '--no-rebuild', '-C', work)
    stamp.write_text(fingerprint)
    return out


def android():
    sdk = Path(os.environ.get('ANDROID_HOME') or os.environ['ANDROID_SDK_ROOT'])
    tag = {'Darwin': 'darwin-x86_64', 'Linux': 'linux-x86_64'}[platform.system()]
    tools = sdk / 'ndk/28.2.13676358/toolchains/llvm/prebuilt' / tag / 'bin'
    for abi, (family, triple) in ABIS.items():
        cross = CACHE / (abi + '.ini')
        cross.write_text(f"""[binaries]
c = '{tools}/{triple}29-clang'
cpp = '{tools}/{triple}29-clang++'
ar = '{tools}/llvm-ar'
strip = '{tools}/llvm-strip'
[host_machine]
system = 'android'
cpu_family = '{family}'
cpu = '{triple.split('-')[0]}'
endian = 'little'
[built-in options]
c_args = ['-fPIC', '-fvisibility=hidden']
cpp_args = ['-fPIC', '-fvisibility=hidden', '-include', 'cstdint']
cpp_link_args = ['-Wl,-z,max-page-size=16384']
""")
        build('android/' + abi, ['--cross-file', cross, '-Dgnustl=disabled'])


def host(test):
    if shutil.which('clang++') and 'CXX' not in os.environ:
        os.environ.update(CC='clang', CXX='clang++')
    # Newer libstdc++ no longer pulls <cstdint> in transitively; webrtc 2.1 relies on it.
    out = build('host', ['-Dcpp_args=-include cstdint'])
    flags = ['-framework', 'Foundation'] if sys.platform == 'darwin' else ['-pthread', '-lrt', '-ldl']
    run(os.environ.get('CXX', 'c++'), '-O2', '-std=c++17', '-DWEBRTC_POSIX',
        '-I', out / 'include', '-I', out / 'include/webrtc-audio-processing-2',
        ROOT / 'test/erle_test.cc', out / 'lib/libwebrtc-audio-processing-2.a',
        *flags, '-o', out / 'erle_test')
    if test:
        run(out / 'erle_test')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('target', choices=['android', 'host'])
    parser.add_argument('--test', action='store_true')
    args = parser.parse_args()
    CACHE.mkdir(exist_ok=True)
    with (CACHE / 'build.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        prepare()
        android() if args.target == 'android' else host(args.test)
