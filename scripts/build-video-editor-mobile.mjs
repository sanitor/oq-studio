#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync,
  renameSync, rmSync, symlinkSync,
} from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const app = join(root, 'apps/open_quartz_video_editor');
const args = process.argv.slice(2);
const release = args.includes('--release');
const emulator = args.includes('--emulator');
const [platform, output, ...extra] = args.filter(arg => arg !== '--release' && arg !== '--emulator');
const native = release || output === '--native';
const apk = output && output !== '--native' ? output : undefined;
if (extra.length || !['android', 'ios', 'ios-sim'].includes(platform) ||
    (apk && platform !== 'android') || (platform === 'android' && !apk && !native) ||
    (release && (platform === 'ios-sim' || (platform === 'android' && !apk))) ||
    (emulator && (platform !== 'android' || native || !apk))) {
  throw Error('Usage: build-video-editor-mobile.mjs android <APK|--native> [--release|--emulator] | ios [--native|--release] | ios-sim [--native]');
}
const profile = release ? 'release' : 'debug';
const target = {
  android: emulator ? 'x86_64-linux-android' : 'aarch64-linux-android',
  ios: 'aarch64-apple-ios', 'ios-sim': 'aarch64-apple-ios-sim',
}[platform];
const cache = resolve(process.env.VIDEO_EDITOR_MOBILE_BUILD_DIR || join(root, 'test-results/mobile-build'));
const targetDirectory = resolve(process.env.CARGO_TARGET_DIR || join(app, 'target'));
const patch = join(app, 'platform/open-quartz-mobile-inference.patch');
const dependency = /^open_quartz = \{ git = "([^"]+)", rev = "([0-9a-f]+)"/m
  .exec(readFileSync(join(app, 'Cargo.toml'), 'utf8'));
if (!dependency) throw Error('Cannot identify the locked Open Quartz SDK revision');
const [, repository, revision] = dependency;
const digest = createHash('sha256').update(readFileSync(patch)).digest('hex');
const sdk = join(cache, `open-quartz-${revision}-${digest.slice(0, 16)}`);
const env = { ...process.env, CARGO_TARGET_DIR: targetDirectory };
if (emulator) env.OPEN_QUARTZ_CI_SOFTWARE_RENDERING = '1';
const run = (command, args, options = {}) => execFileSync(command, args, { env, stdio: 'inherit', ...options });
mkdirSync(cache, { recursive: true });

if (!existsSync(sdk)) {
  const staging = mkdtempSync(join(cache, 'open-quartz-sdk-'));
  try {
    run('git', ['init', '--quiet', staging]);
    run('git', ['-C', staging, 'fetch', '--quiet', '--depth', '1',
      process.env.VIDEO_EDITOR_CORE_SOURCE || repository, revision]);
    run('git', ['-C', staging, 'checkout', '--quiet', '--detach', 'FETCH_HEAD']);
    run('git', ['-C', staging, 'apply', '--unidiff-zero', '--check', patch]);
    run('git', ['-C', staging, 'apply', '--unidiff-zero', patch]);
    try {
      renameSync(staging, sdk);
    } catch (error) {
      if (!existsSync(sdk)) throw error;
    }
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

if (platform === 'android') {
  const android = env.ANDROID_HOME || env.ANDROID_SDK_ROOT || join(homedir(), 'Library/Android/sdk');
  const latest = path => readdirSync(path).sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).at(-1);
  const ndk = env.ANDROID_NDK_HOME || env.ANDROID_NDK_ROOT || join(android, 'ndk', latest(join(android, 'ndk')));
  const prebuilt = join(ndk, 'toolchains/llvm/prebuilt');
  const host = readdirSync(prebuilt).find(name => name.startsWith(process.platform === 'darwin' ? 'darwin-' : 'linux-'));
  if (!host) throw Error(`Cannot find the Android NDK's host toolchain in ${prebuilt}`);
  const bin = join(prebuilt, host, 'bin');
  const clang = join(bin, `${target}26-clang`);
  const cargoTarget = target.replaceAll('-', '_').toUpperCase();
  const ccTarget = target.replaceAll('-', '_');
  const studioJava = '/Applications/Android Studio.app/Contents/jbr/Contents/Home';
  env.ANDROID_HOME = android;
  env.ANDROID_NDK_HOME = ndk;
  env.ANDROID_NDK_ROOT = ndk;
  env[`CARGO_TARGET_${cargoTarget}_LINKER`] ||= clang;
  env[`CC_${ccTarget}`] ||= clang;
  env[`AR_${ccTarget}`] ||= join(bin, 'llvm-ar');
  if (existsSync(studioJava)) env.JAVA_HOME ||= studioJava;
} else {
  env.IPHONEOS_DEPLOYMENT_TARGET ||= '17.0';
  env.WHISPER_DONT_GENERATE_BINDINGS ||= '1';
}

// Cargo changes the source IDs of locally patched crates in its lockfile.
// Keep an independent lockfile while building the same Studio source files.
const overlay = mkdtempSync(join(cache, 'studio-build-'));
try {
  const apps = join(overlay, 'apps');
  const buildApp = join(apps, 'open_quartz_video_editor');
  mkdirSync(buildApp, { recursive: true });
  for (const file of ['Cargo.toml', 'Cargo.lock']) copyFileSync(join(app, file), join(buildApp, file));
  symlinkSync(join(root, 'apps/open_quartz_slint'), join(apps, 'open_quartz_slint'), 'dir');
  for (const directory of ['src', 'ui', 'assets', 'platform', 'vendor'])
    symlinkSync(join(app, directory), join(buildApp, directory), 'dir');
  symlinkSync(join(app, 'build.rs'), join(buildApp, 'build.rs'), 'file');
  const [name, cratePath] = platform === 'android'
    ? ['open_quartz', 'crates/open_quartz']
    : ['oq-inference', 'crates/oq-inference'];
  const override = `patch.${JSON.stringify(repository)}.${name}.path=${JSON.stringify(join(sdk, cratePath))}`;
  const manifest = ['--config', override, '--manifest-path', join(buildApp, 'Cargo.toml')];
  run('cargo', ['metadata', '--format-version', '1', '--filter-platform', target, ...manifest], { stdio: ['ignore', 'ignore', 'inherit'] });
  const features = [platform === 'android' ? 'android-app' : '', native ? '' : 'ui-automation'].filter(Boolean);
  const build = ['--locked', ...manifest, '--target', target];
  if (release) build.push('--release');
  if (features.length) build.push('--features', features.join(','));
  if (platform === 'android') {
    run('cargo', ['rustc', ...build, '--lib', '--crate-type', 'cdylib']);
    const library = join(targetDirectory, target, profile, 'libopen_quartz_video_editor_android.so');
    if (apk) {
      run(process.execPath, [join(root, 'scripts/package-video-editor-android-test.mjs'), library, resolve(apk),
        ...(release ? ['--release'] : emulator ? ['--emulator'] : [])]);
    }
    console.log(apk ? resolve(apk) : library);
  } else {
    run('cargo', ['build', ...build, '--bin', 'open_quartz_video_editor']);
    console.log(join(targetDirectory, target, profile, 'open_quartz_video_editor'));
  }
} finally {
  rmSync(overlay, { recursive: true, force: true });
}
