import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runNativeBuild as run, verifiedAndroidSource } from './android-native-source.mjs';

const revision = '6040962bed5cc68c5ad01234c38c08b8b2822068';
const archiveSha256 = '12fd0f8f63627c8ce7c8e8398c0dddbaa9e3c7bec9d9af9260f45447c4d56fae';

export function prepareAndroidHevc({ cache, ndk, bin, destination, notice }) {
  const source = verifiedAndroidSource(cache, `kvazaar-${revision}`,
    `https://codeload.github.com/ultravideo/kvazaar/tar.gz/${revision}`, archiveSha256);
  const build = join(cache, `main10-${revision}-${basename(ndk)}-rdcost`);
  const staticLibrary = join(build, 'libkvazaar.a');
  if (!existsSync(staticLibrary)) {
    // The upstream close path destroys global diagnostic mutexes even when
    // sampling was disabled. Android aborts on the second export in a process.
    const encoder = join(source, 'src/encoder.c');
    const unconditional = '  kvz_close_rdcost_outfiles();';
    const guarded = '  if (encoder->cfg.fastrd_sampling_on || encoder->cfg.fastrd_accuracy_check_on) {\n'
      + '    kvz_close_rdcost_outfiles();\n  }';
    const code = readFileSync(encoder, 'utf8');
    if (!code.includes(guarded)) {
      if (code.split(`\n${unconditional}\n`).length !== 2) throw Error('Kvazaar diagnostic teardown patch no longer matches');
      const pending = `${encoder}.${process.pid}.tmp`;
      try {
        writeFileSync(pending, code.replace(`\n${unconditional}\n`, `\n${guarded}\n`));
        renameSync(pending, encoder);
      } finally {
        rmSync(pending, { force: true });
      }
    }
    run('cmake', ['-S', source, '-B', build, `-DCMAKE_TOOLCHAIN_FILE=${join(ndk, 'build/cmake/android.toolchain.cmake')}`,
      '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=29', '-DCMAKE_BUILD_TYPE=Release',
      '-DCMAKE_C_FLAGS=-DKVZ_BIT_DEPTH=10', '-DCMAKE_POSITION_INDEPENDENT_CODE=ON', '-DBUILD_SHARED_LIBS=OFF',
      '-DBUILD_TESTS=OFF', '-DBUILD_KVAZAAR_BINARY=OFF', '-DGIT_SUBMODULE=OFF']);
    run('cmake', ['--build', build, '--target', 'kvazaar', '--parallel', '4']);
  }
  mkdirSync(dirname(destination), { recursive: true });
  const wrapper = fileURLToPath(new URL('../apps/open_quartz_video_editor/platform/android/software_hevc.c', import.meta.url));
  run(join(bin, 'aarch64-linux-android29-clang'), ['-shared', '-fPIC', '-O2', '-DKVZ_BIT_DEPTH=10',
    '-I', join(source, 'src'), wrapper, staticLibrary, '-lm', '-o', destination]);
  copyFileSync(join(source, 'LICENSE'), notice);
}
