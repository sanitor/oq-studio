#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { prepareAndroidHevc } from './prepare-video-editor-android-hevc.mjs';
import { prepareAndroidSpeech } from './prepare-video-editor-android-speech.mjs';
import { prepareAndroidMaster } from './prepare-video-editor-android-master.mjs';

const [libraryPath, outputPath, mode, ...extra] = process.argv.slice(2);
if (!libraryPath || !outputPath || extra.length || (mode && !['--emulator', '--release'].includes(mode))) {
  throw Error('Usage: package-video-editor-android-test.mjs <NativeActivity .so> <APK> [--release|--emulator]');
}
const release = mode === '--release';
const emulator = mode === '--emulator';
const library = resolve(libraryPath);
const output = resolve(outputPath);
const version = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')).version;
const parts = /^(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/.exec(version);
if (release && (!parts || parts.slice(1, 4).some(part => Number(part) > 99) ||
    (parts[4] !== undefined && (Number(parts[4]) < 1 || Number(parts[4]) > 98)))) {
  throw Error(`Invalid Studio version for Android: ${version}`);
}
const versionCode = release
  ? Number(parts[1]) * 1_000_000 + Number(parts[2]) * 10_000 + Number(parts[3]) * 100 + Number(parts[4] ?? 99)
  : 1;
if (release && (!process.env.STUDIO_ANDROID_KEYSTORE || !process.env.STUDIO_ANDROID_KEY_ALIAS ||
    !process.env.STUDIO_ANDROID_STORE_PASSWORD || !process.env.STUDIO_ANDROID_KEY_PASSWORD)) {
  throw Error('Release APK requires the persistent Studio Android signing key');
}
const sdk = process.env.ANDROID_HOME || process.env.ANDROID_SDK_ROOT || join(homedir(), 'Library/Android/sdk');
const latest = path => readdirSync(path).sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).at(-1);
const tools = join(sdk, 'build-tools', process.env.STUDIO_ANDROID_BUILD_TOOLS || latest(join(sdk, 'build-tools')));
const platform = join(sdk, 'platforms', process.env.STUDIO_ANDROID_PLATFORM || latest(join(sdk, 'platforms')), 'android.jar');
const ndkDir = join(sdk, 'ndk');
const ndk = process.env.ANDROID_NDK_HOME || process.env.ANDROID_NDK_ROOT || join(ndkDir, latest(ndkDir));
const prebuilt = join(ndk, 'toolchains', 'llvm', 'prebuilt');
const host = readdirSync(prebuilt).find(name => name.startsWith(process.platform === 'darwin' ? 'darwin-' : 'linux-'));
if (!host) throw Error(`Cannot find the Android NDK toolchain in ${prebuilt}`);
const studio = '/Applications/Android Studio.app/Contents/jbr/Contents/Home';
const javaHome = process.env.JAVA_HOME || (existsSync(studio) ? studio : undefined);
const env = { ...process.env, ...(javaHome ? { JAVA_HOME: javaHome } : {}) };
const work = mkdtempSync(join(tmpdir(), 'oq-mobile-apk-'));
const pending = `${output}.${process.pid}.tmp`;
const run = (command, args) => execFileSync(command, args, { cwd: work, env, stdio: 'inherit' });
try {
  const manifest = join(work, 'AndroidManifest.xml');
  writeFileSync(manifest, `<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="${release ? 'org.openquartz.studio' : 'org.openquartz.studio.mobiletest'}"
    android:versionCode="${versionCode}" android:versionName="${release ? version : '1'}">
  <uses-sdk android:minSdkVersion="29" android:targetSdkVersion="34"/>
  <uses-permission android:name="android.permission.INTERNET"/>
  <application android:label="${release ? 'OpenQuartz Studio' : 'OpenQuartz Studio E2E'}"
      android:icon="@mipmap/ic_launcher" android:debuggable="${!release}"
      android:extractNativeLibs="true">
    <activity android:name="android.app.NativeActivity" android:exported="true"
        android:configChanges="orientation|screenSize|keyboardHidden">
      <meta-data android:name="android.app.lib_name" android:value="open_quartz_video_editor_android"/>
      <intent-filter>
        <action android:name="android.intent.action.MAIN"/>
        <category android:name="android.intent.category.LAUNCHER"/>
      </intent-filter>
    </activity>
  </application>
</manifest>
`);
  const abi = emulator ? 'x86_64' : 'arm64-v8a';
  const native = `lib/${abi}/libopen_quartz_video_editor_android.so`;
  const main10 = 'lib/arm64-v8a/liboq_mobile_hevc.so';
  const master = 'lib/arm64-v8a/liboq_mobile_master.so';
  const speech = 'lib/arm64-v8a/liboq_mobile_speech.so';
  const cxx = `lib/${abi}/libc++_shared.so`;
  const hevcNotice = 'licenses/kvazaar.txt';
  const speechNotice = 'licenses/whisper.txt';
  const masterNotice = 'licenses/ffmpeg.txt';
  mkdirSync(join(work, dirname(native)), { recursive: true });
  run(join(prebuilt, host, 'bin/llvm-strip'), ['--strip-debug', '-o', native, library]);
  const triple = emulator ? 'x86_64-linux-android' : 'aarch64-linux-android';
  copyFileSync(join(prebuilt, host, 'sysroot/usr/lib', triple, 'libc++_shared.so'), join(work, cxx));
  const entries = [native, cxx, 'classes.dex'];
  if (!emulator) {
    mkdirSync(join(work, dirname(hevcNotice)), { recursive: true });
    const nativeBuild = { cache: join(dirname(output), 'android-codecs'), ndk, bin: join(prebuilt, host, 'bin') };
    prepareAndroidHevc({ ...nativeBuild, destination: join(work, main10), notice: join(work, hevcNotice) });
    prepareAndroidSpeech({ ...nativeBuild, destination: join(work, speech), notice: join(work, speechNotice) });
    prepareAndroidMaster({ ...nativeBuild, destination: join(work, master), notice: join(work, masterNotice) });
    entries.push(main10, speech, master, hevcNotice, speechNotice, masterNotice, `${masterNotice}.source.txt`);
  }
  const sources = ['HardwareVideoDecoder.java', 'HardwareVideoEncoder.java', 'StudioHevcEncoder.java',
    'StudioAudioOutput.java', 'StudioAudioDecoder.java', 'StudioAudioEncoder.java', 'StudioHdrWindow.java'].map(file =>
    fileURLToPath(new URL(`../apps/open_quartz_video_editor/platform/android/${file}`, import.meta.url)));
  const buildOptions = join(work, 'StudioBuildOptions.java');
  writeFileSync(buildOptions, `package org.openquartz.studio;
final class StudioBuildOptions {
    static final boolean EMULATOR_CODECS = ${!release && (emulator || process.env.OPEN_QUARTZ_CI_SOFTWARE_RENDERING === '1')};
    private StudioBuildOptions() {}
}
`);
  sources.push(buildOptions);
  const javac = javaHome ? join(javaHome, 'bin/javac') : 'javac';
  mkdirSync(join(work, 'classes'));
  run(javac, ['-source', '8', '-target', '8', '-classpath', platform, '-d', 'classes', ...sources]);
  const classes = readdirSync(join(work, 'classes/org/openquartz/studio'))
    .filter(name => name.endsWith('.class'))
    .map(name => join('classes/org/openquartz/studio', name));
  run(join(tools, 'd8'), ['--min-api', '29', '--lib', platform, '--output', work, ...classes]);
  const res = fileURLToPath(new URL('../apps/open_quartz_video_editor/platform/android/res', import.meta.url));
  const aapt2 = join(tools, 'aapt2');
  run(aapt2, ['compile', '--dir', res, '-o', 'resources.zip']);
  run(aapt2, ['link', '--manifest', manifest, '-I', platform, '-o', 'unsigned.apk', 'resources.zip']);
  run('zip', ['-q', '-6', 'unsigned.apk', ...entries]);
  run(join(tools, 'zipalign'), ['-f', '4', 'unsigned.apk', 'aligned.apk']);
  const signing = release
    ? ['--ks', resolve(env.STUDIO_ANDROID_KEYSTORE), '--ks-key-alias', env.STUDIO_ANDROID_KEY_ALIAS,
      '--ks-pass', 'env:STUDIO_ANDROID_STORE_PASSWORD', '--key-pass', 'env:STUDIO_ANDROID_KEY_PASSWORD']
    : ['--ks', 'e2e.keystore', '--ks-pass', 'pass:android'];
  if (!release) {
    const keytool = javaHome ? join(javaHome, 'bin/keytool') : 'keytool';
    run(keytool, ['-genkeypair', '-keystore', 'e2e.keystore', '-storepass', 'android', '-keypass', 'android',
      '-alias', 'e2e', '-keyalg', 'RSA', '-keysize', '2048', '-validity', '30', '-dname', 'CN=OpenQuartz E2E']);
  }
  mkdirSync(dirname(output), { recursive: true });
  run(join(tools, 'apksigner'), ['sign', ...signing,
    '--v4-signing-enabled', 'false', '--out', pending, 'aligned.apk']);
  run(join(tools, 'apksigner'), ['verify', pending]);
  renameSync(pending, output);
} finally {
  rmSync(pending, { force: true });
  rmSync(work, { recursive: true, force: true });
}
