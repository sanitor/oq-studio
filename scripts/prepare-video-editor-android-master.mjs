import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runNativeBuild as run, verifiedAndroidSource } from './android-native-source.mjs';

const version = '8.1.3';
const url = `https://ffmpeg.org/releases/ffmpeg-${version}.tar.gz`;
const sha256 = 'bd458826a039b48a9606e794554c75eb4c4984b84173f7afa3128eae89336f2b';

export function prepareAndroidMaster({ cache, ndk, bin, destination, notice }) {
  const source = verifiedAndroidSource(cache, `ffmpeg-${version}`, url, sha256, 'configure');
  const build = join(cache, `master-${version}-${basename(ndk)}`);
  const clang = join(bin, 'aarch64-linux-android29-clang');
  const libraries = ['avformat', 'avcodec', 'swscale', 'avutil'].map(name =>
    join(build, `lib${name}`, `lib${name}.a`));
  const configure = [
    '--target-os=android', '--arch=aarch64', '--enable-cross-compile',
    `--cc=${clang}`, `--ar=${join(bin, 'llvm-ar')}`, `--nm=${join(bin, 'llvm-nm')}`,
    `--ranlib=${join(bin, 'llvm-ranlib')}`, `--strip=${join(bin, 'llvm-strip')}`,
    '--enable-pic', '--disable-shared', '--disable-gpl', '--disable-nonfree',
    '--disable-doc', '--disable-programs', '--disable-autodetect', '--disable-everything',
    '--disable-avdevice', '--disable-avfilter', '--disable-swresample', '--disable-network',
    '--enable-encoder=prores_ks', '--enable-muxer=mov', '--enable-protocol=file',
  ];
  if (!libraries.every(path => existsSync(path))) {
    mkdirSync(build, { recursive: true });
    const buildCommand = (command, args) => execFileSync(command, args, { cwd: build, stdio: 'inherit' });
    buildCommand(join(source, 'configure'), configure);
    buildCommand('make', ['-j4', ...libraries.map(path => path.slice(build.length + 1))]);
  }
  const wrapper = fileURLToPath(new URL('../apps/open_quartz_video_editor/platform/android/software_master.c', import.meta.url));
  run(clang, ['-shared', '-fPIC', '-O2', '-I', source, '-I', build, wrapper, '-Wl,--exclude-libs,ALL',
    '-Wl,--start-group', ...libraries, '-Wl,--end-group', '-lm', '-ldl', '-llog', '-o', destination]);
  copyFileSync(join(source, 'COPYING.LGPLv2.1'), notice);
  writeFileSync(`${notice}.source.txt`, `FFmpeg ${version} is used for Android ProRes MOV encoding.\n`
    + `Complete FFmpeg source: ${url}\nSHA-256: ${sha256}\n`
    + 'Build recipe and replaceable native library wrapper are in the Studio source at\n'
    + 'scripts/prepare-video-editor-android-master.mjs and\n'
    + 'apps/open_quartz_video_editor/platform/android/software_master.c.\n');
}
