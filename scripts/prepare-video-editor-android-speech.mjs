import { copyFileSync, existsSync } from 'node:fs';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runNativeBuild as run, verifiedAndroidSource } from './android-native-source.mjs';

const version = '1.8.3';
const sha256 = '870ba21409cdf66697dc4db15ebdb13bc67037d76c7cc63756c81471d8f1731a';

export function prepareAndroidSpeech({ cache, ndk, bin, destination, notice }) {
  const source = verifiedAndroidSource(cache, `whisper.cpp-${version}`,
    `https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/refs/tags/v${version}`, sha256);
  const build = join(cache, `speech-${version}-${basename(ndk)}`);
  const whisper = join(build, 'src/libwhisper.a');
  if (!existsSync(whisper)) {
    run('cmake', ['-S', source, '-B', build, `-DCMAKE_TOOLCHAIN_FILE=${join(ndk, 'build/cmake/android.toolchain.cmake')}`,
      '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=29', '-DCMAKE_BUILD_TYPE=Release',
      '-DCMAKE_POSITION_INDEPENDENT_CODE=ON', '-DBUILD_SHARED_LIBS=OFF',
      '-DWHISPER_BUILD_TESTS=OFF', '-DWHISPER_BUILD_EXAMPLES=OFF', '-DWHISPER_BUILD_SERVER=OFF',
      '-DGGML_NATIVE=OFF', '-DGGML_OPENMP=OFF', '-DGGML_BLAS=OFF']);
    run('cmake', ['--build', build, '--target', 'whisper', '--parallel', '4']);
  }
  const wrapper = fileURLToPath(new URL('../apps/open_quartz_video_editor/platform/android/software_speech.c', import.meta.url));
  const object = `${destination}.o`;
  const sources = ['ggml', 'ggml-base', 'ggml-cpu'].map(name => join(build, 'ggml/src', `lib${name}.a`));
  run(join(bin, 'aarch64-linux-android29-clang'), ['-c', '-fPIC', '-O2', '-I', join(source, 'include'),
    '-I', join(source, 'ggml/include'), wrapper, '-o', object]);
  run(join(bin, 'aarch64-linux-android29-clang++'), ['-shared', object, '-Wl,--start-group',
    whisper, ...sources, '-Wl,--end-group', '-lm', '-ldl', '-llog', '-o', destination]);
  copyFileSync(join(source, 'LICENSE'), notice);
}
