#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [platform, device, ...args] = process.argv.slice(2);
if (!['ios', 'android'].includes(platform) || !device || (args.length && args[0] !== '--')) {
  throw Error('Usage: test-video-editor-mobile-unit.mjs <ios|android> <simulator UDID|booted|adb serial> [-- LIBTEST_ARGS...]');
}
const root = fileURLToPath(new URL('../', import.meta.url));
const manifest = join(root, 'apps/open_quartz_video_editor/Cargo.toml');
const fixtures = join(root, 'tests/fixtures');
const output = resolve(process.env.VIDEO_EDITOR_TEST_OUTPUT || join(root, 'test-results/mobile-unit', platform));
mkdirSync(output, { recursive: true });
const testArgs = args.length ? args.slice(1) : ['--test-threads=1', '--include-ignored'];
const shellQuote = value => "'" + value.replaceAll("'", "'\\''") + "'";

function invoke(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
    timeout: command === 'cargo' ? undefined : 120_000,
    ...options,
  });
  if (result.error) throw result.error;
  return result;
}

function checked(result, message) {
  if (result.status !== 0) throw Error(`${message} (${result.signal || result.status})\n${result.stderr}`);
  return result.stdout;
}

function androidToolchain(target) {
  const sdk = process.env.ANDROID_HOME || process.env.ANDROID_SDK_ROOT || join(homedir(), 'Library/Android/sdk');
  const installed = join(sdk, 'ndk');
  const ndk = process.env.ANDROID_NDK_HOME || process.env.ANDROID_NDK_ROOT ||
    join(installed, readdirSync(installed).sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).at(-1));
  const prebuilt = join(ndk, 'toolchains/llvm/prebuilt');
  const host = readdirSync(prebuilt).find(name => name.startsWith(process.platform === 'darwin' ? 'darwin-' : 'linux-'));
  if (!host) throw Error(`Cannot find the Android NDK toolchain in ${prebuilt}`);
  const bin = join(prebuilt, host, 'bin');
  const clang = join(bin, `${target}26-clang`);
  const ccTarget = target.replaceAll('-', '_');
  const linker = `CARGO_TARGET_${ccTarget.toUpperCase()}_LINKER`;
  const studioJava = '/Applications/Android Studio.app/Contents/jbr/Contents/Home';
  return {
    adb: process.env.VIDEO_EDITOR_ADB || join(sdk, 'platform-tools/adb'),
    env: {
      ...(existsSync(studioJava) ? { JAVA_HOME: studioJava } : {}),
      ...process.env,
      ANDROID_HOME: sdk,
      ANDROID_NDK_HOME: ndk,
      [linker]: process.env[linker] || clang,
      [`CC_${ccTarget}`]: process.env[`CC_${ccTarget}`] || clang,
      [`AR_${ccTarget}`]: process.env[`AR_${ccTarget}`] || join(bin, 'llvm-ar'),
    },
  };
}

function buildHarness(target, env) {
  const build = invoke('cargo', [
    'test', '--locked', '--manifest-path', manifest, '--target', target, '--bin', 'open_quartz_video_editor',
    ...(platform === 'ios' ? ['--features', 'ui-automation'] : []),
    '--no-run', '--message-format=json-render-diagnostics',
  ], { env });
  writeFileSync(join(output, 'build.jsonl'), build.stdout);
  writeFileSync(join(output, 'build.log'), build.stderr);
  checked(build, `Unable to build the Rust test harness for ${target}`);
  const artifact = build.stdout.trim().split('\n').map(line => JSON.parse(line)).find(event =>
    event.reason === 'compiler-artifact' && event.profile.test && event.target.name === 'open_quartz_video_editor' && event.executable
  );
  if (!artifact) throw Error(`Cargo returned no test executable for ${target}`);
  return artifact.executable;
}

function runIos(binary) {
  const temp = mkdtempSync(join(tmpdir(), 'oq-ios-unit-'));
  const app = join(temp, 'StudioUnitTests.app');
  mkdirSync(app);
  const id = `org.openquartz.StudioUnitTests.p${process.pid}`;
  copyFileSync(binary, join(app, 'StudioUnitTests'));
  chmodSync(join(app, 'StudioUnitTests'), 0o755);
  writeFileSync(join(app, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${id}</string>
<key>CFBundleExecutable</key><string>StudioUnitTests</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
</dict></plist>
`);
  const simctl = (...args) => invoke('xcrun', ['simctl', ...args]);
  let installed = false;
  try {
    checked(simctl('install', device, app), 'Cannot install iOS test app');
    installed = true;
    const data = checked(simctl('get_app_container', device, id, 'data'), 'Cannot locate iOS test sandbox').trim();
    const staged = join(data, 'Documents', 'fixtures');
    mkdirSync(staged, { recursive: true });
    for (const entry of readdirSync(fixtures, { withFileTypes: true })) {
      if (entry.isFile()) copyFileSync(join(fixtures, entry.name), join(staged, entry.name));
    }
    return invoke('xcrun', ['simctl', 'launch', '--console', device, id, ...testArgs], {
      env: { ...process.env, SIMCTL_CHILD_OPEN_QUARTZ_TEST_FIXTURE_DIR: staged,
        SIMCTL_CHILD_OPEN_QUARTZ_SIMULATOR_VIDEO_DECODE: '1' },
    });
  } finally {
    if (installed) simctl('uninstall', device, id);
    rmSync(temp, { recursive: true, force: true });
  }
}

function runAndroid(binary, adb) {
  const command = (...args) => invoke(adb, ['-s', device, ...args]);
  const dir = checked(command('shell', 'mktemp -d /data/local/tmp/oq-studio-unit.XXXXXX'), 'Cannot create Android test directory').trim();
  if (!/^\/data\/local\/tmp\/oq-studio-unit\.[a-z0-9]+$/i.test(dir)) throw Error('Unexpected Android test directory');
  try {
    checked(command('push', binary, `${dir}/tests`), 'Cannot upload Android test executable');
    checked(command('push', fixtures, `${dir}/fixtures`), 'Cannot upload Android test fixtures');
    checked(command('shell', `chmod 700 ${dir}/tests`), 'Cannot make Android test executable runnable');
    return command('shell', `cd ${dir} && TMPDIR=${dir} HOME=${dir} OPEN_QUARTZ_TEST_FIXTURE_DIR=${dir}/fixtures ./tests ${testArgs.map(shellQuote).join(' ')}`);
  } finally {
    command('shell', `rm -r ${dir}`);
  }
}

const androidAbi = process.env.VIDEO_EDITOR_ANDROID_TEST_ABI || 'aarch64';
if (platform === 'android' && !['aarch64', 'x86_64'].includes(androidAbi)) {
  throw Error(`Unsupported Android test ABI ${androidAbi}`);
}
const target = platform === 'android' ? `${androidAbi}-linux-android` : 'aarch64-apple-ios-sim';
const android = platform === 'android' ? androidToolchain(target) : undefined;
const iosBuild = { WHISPER_DONT_GENERATE_BINDINGS: '1', IPHONEOS_DEPLOYMENT_TARGET: '17.0', ...process.env };
const result = android ? runAndroid(buildHarness(target, android.env), android.adb) : runIos(buildHarness(target, iosBuild));
writeFileSync(join(output, 'unit.log'), result.stdout + result.stderr);
const desktopLog = process.env.VIDEO_EDITOR_DESKTOP_UNIT_LOG;
let missingTests = [];
if (!args.length && desktopLog) {
  const testNames = log => [...log.matchAll(/^test ([\w:]+) \.\.\. /gm)].map(match => match[1]);
  const desktop = testNames(readFileSync(desktopLog, 'utf8'));
  assertBaseline(desktop);
  const observed = new Set(testNames(result.stdout));
  missingTests = desktop.filter(name => !observed.has(name));
  writeFileSync(join(output, 'unit-parity.json'), JSON.stringify({ desktop: desktop.length, observed: observed.size, missingTests }, null, 2) + '\n');
}
process.stdout.write(result.stdout);
process.stderr.write(result.stderr);
checked(result, `Unit tests on ${platform} failed. See ${output}`);
if (missingTests.length) throw Error(`${missingTests.length} desktop unit tests did not execute on ${platform}. See ${output}`);
if (!args.length && (!/^test result: ok\./m.test(result.stdout) || !/; 0 ignored;/.test(result.stdout))) {
  throw Error(`Could not verify that the full native test run passed. See ${output}`);
}

function assertBaseline(tests) {
  if (!tests.length || new Set(tests).size !== tests.length) throw Error('Desktop unit log has an empty or duplicate test inventory');
}
