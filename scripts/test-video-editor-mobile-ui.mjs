#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createServer } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { SlintUiClient } from './slint-ui-client.mjs';
import { decodePng } from './slint-ui-scenarios.mjs';
import { addIosAppIcon } from './video-editor-ios-icon.mjs';
import { openIosDevice } from './video-editor-ios-device.mjs';

const [target, device, artifact, ...options] = process.argv.slice(2);
const auditOnly = target === '--audit' && !device;
const auditDesktop = target === '--audit-desktop' && device && artifact && !options.length;
const hosted = options[0] === '--hosted';
const caseArgs = hosted ? options.slice(1) : options;
if (!auditOnly && !auditDesktop && (!['ios', 'ios-device', 'android'].includes(target) || !device || !artifact ||
    (hosted && target === 'ios-device') || caseArgs.length % 2 ||
    caseArgs.some((arg, index) => index % 2 ? !arg : arg !== '--case'))) {
  throw Error('Usage: test-video-editor-mobile-ui.mjs --audit | --audit-desktop <timeline report> <node report> | <ios|ios-device|android> <device> <artifact> [--hosted] [--case "exact case title"...]');
}
const selectedCases = new Set(caseArgs.filter((_, index) => index % 2));
const platform = target === 'ios-device' ? 'ios' : target;
const simulator = target === 'ios';
const simulatorVideo = simulator && process.env.OPEN_QUARTZ_SIMULATOR_VIDEO_DECODE !== '0';
const iPhoneOnly = new Map([
  ['Play and pause hardware video with linked AAC audio', 'playback with a hardware-decoded video and linked device audio'],
  ['Import PQ and HLG and inspect the hardware tone-mapped monitor', '10-bit hardware decode and tone mapping'],
  ['Import red on hardware and place clip', 'verified H.264 and HEVC hardware decoding'],
  ['Relink matching original and restore hardware image', 'relink and restore the hardware video decode session'],
  ['Create two real hardware-decoded clips through the native UI', 'two clips created with hardware video decode'],
]);
const mobileOnly = new Set(['Touch dropdown commits the shader enum code and restores it on reopen']);
const root = fileURLToPath(new URL('../', import.meta.url));
const output = resolve(process.env.VIDEO_EDITOR_TEST_OUTPUT || join(root, 'test-results/mobile-ui-native', target));
if (!auditOnly && !auditDesktop) mkdirSync(output, { recursive: true });
const readSource = name => readFileSync(join(root, 'scripts', name), 'utf8');
const id = platform === 'ios' ? `org.openquartz.StudioMobileE2E.p${process.pid}` : 'org.openquartz.studio.mobiletest';
let port = 49183;
const report = { platform, target, device, cases: [] };
if (simulator) report.videoDecode = simulatorVideo ? 'simulator-videotoolbox' : 'hardware-required';
const simctl = (...args) => execFileSync('xcrun', ['simctl', ...args], { encoding: 'utf8', timeout: 60_000 }).trim();
const sdk = process.env.ANDROID_HOME || process.env.ANDROID_SDK_ROOT || join(homedir(), 'Library/Android/sdk');
const adb = (...args) => execFileSync(join(sdk, 'platform-tools/adb'), ['-s', device, ...args],
  { encoding: 'utf8', timeout: 60_000, maxBuffer: 64 * 1024 * 1024 }).trim();

async function screenshot(path) {
  if (simulator) {
    // GPU images can publish after the Slint snapshot's CPU painter caches an
    // empty image. Read what the simulated display actually presented.
    const destination = path ?? join(output, 'simulator-monitor.png');
    execFileSync('xcrun', ['simctl', 'io', device, 'screenshot', destination],
      { stdio: 'pipe', timeout: 12_000 });
    return readFileSync(destination);
  }
  if (platform !== 'android') return client.screenshot(path);
  // The Slint snapshot re-renders through a CPU canvas. Capture the
  // Android compositor so assertions see the presented Vulkan image.
  const png = execFileSync(join(sdk, 'platform-tools/adb'), ['-s', device, 'exec-out', 'screencap', '-p'],
    { maxBuffer: 16 * 1024 * 1024, timeout: 12_000 });
  if (path) writeFileSync(path, png);
  return png;
}

async function signalScreenshot() {
  if (simulator) return screenshot();
  // System display filters can change captured RGB values. Let Android
  // present the surface before taking the window snapshot for signal checks.
  if (platform === 'android') await screenshot();
  return client.screenshot();
}

// These are the literal case IDs already written to the desktop test reports.
// Keep the audit complete even when a desktop run stops at its first failure.
const desktopCases = new Set();
for (const script of ['test-video-editor-ui.mjs', 'test-video-editor-nodes-ui.mjs']) {
  for (const line of readSource(script).split('\n').filter(line => /\bawait step\(/.test(line))) {
    const titleExpression = line.match(/\bawait step\((.*?),\s*async\b/)?.[1];
    assert(titleExpression, `Unrecognized test declaration in ${script}: ${line}`);
    const titles = [...titleExpression.matchAll(/'([^'\\]*)'/g)].map(match => match[1]);
    assert(titles.length, `Unrecognized desktop case ID in ${script}: ${titleExpression}`);
    for (const title of titles) {
      assert(!desktopCases.has(title), `Duplicate desktop case ID: ${title}`);
      desktopCases.add(title);
    }
  }
}

let installed = false, temporary, forwarded = false, directory, iosDocuments, client, iosDevice;
let uiTimeout = 12_000;
function installIos() {
  temporary = mkdtempSync(join(tmpdir(), 'oq-mobile-ui-'));
  const app = join(temporary, 'StudioMobileTest.app');
  mkdirSync(app);
  copyFileSync(artifact, join(app, 'StudioMobileTest'));
  writeFileSync(join(app, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${id}</string>
<key>CFBundleExecutable</key><string>StudioMobileTest</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
<key>UISupportedInterfaceOrientations</key><array>
<string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string>
</array>
<key>UILaunchScreen</key><dict/>
</dict></plist>
`);
  addIosAppIcon(app, 'iphonesimulator');
  simctl('install', device, app);
  installed = true;
  iosDocuments = join(simctl('get_app_container', device, id, 'data'), 'Documents');
}

function installAndroid() {
  if (adb('shell', 'pm', 'list', 'packages', id).split('\n').includes(`package:${id}`)) {
    throw Error(`The Android test package ${id} is already installed on ${device}`);
  }
  adb('install', '--no-streaming', artifact);
  installed = true;
  port = Number(adb('forward', 'tcp:0', 'tcp:49182'));
  assert(Number.isInteger(port) && port > 0, 'ADB did not allocate a local port');
  forwarded = true;
  directory = `/data/user/0/${id}/files`;
  adb('shell', 'run-as', id, 'mkdir', '-p', directory);
}

function stage(local, name) {
  if (iosDevice) {
    iosDevice.stage(local, name);
  } else if (platform === 'ios') {
    copyFileSync(local, join(directory, name));
  } else {
    const input = openSync(local, 'r');
    try {
      execFileSync(join(sdk, 'platform-tools/adb'), [
        '-s', device, 'shell', '-T', 'run-as', id, 'tee', `${directory}/${name}`,
      ], { stdio: [input, 'ignore', 'pipe'], timeout: 180_000 });
    } finally {
      closeSync(input);
    }
  }
  return `${directory}/${name}`;
}

function readDeviceFile(path) {
  return iosDevice ? iosDevice.read(path) : platform === 'ios'
    ? readFileSync(path, 'utf8') : adb('shell', '-T', 'run-as', id, 'cat', path);
}

const projectData = path => JSON.parse(readDeviceFile(path)).data;

function stageDirectory(local, name = basename(local)) {
  const path = join(directory, name);
  if (iosDevice) iosDevice.stage(local, name);
  else if (platform === 'ios') cpSync(local, path, { recursive: true });
  else {
    adb('shell', 'run-as', id, 'mkdir', '-p', path);
    for (const item of readdirSync(local, { withFileTypes: true })) {
      const source = join(local, item.name);
      const target = join(name, item.name);
      if (item.isDirectory()) stageDirectory(source, target);
      else stage(source, target);
    }
  }
  return path;
}

function downloadDeviceFile(path, name) {
  const local = join(output, name);
  if (iosDevice) {
    iosDevice.download(path, local);
  } else if (platform === 'ios') {
    copyFileSync(path, local);
  } else {
    const bytes = execFileSync(join(sdk, 'platform-tools/adb'),
      ['-s', device, 'shell', '-T', 'run-as', id, 'cat', path], { maxBuffer: 64 * 1024 * 1024, timeout: 60_000 });
    writeFileSync(local, bytes);
  }
  return local;
}

function deviceFileExists(path) {
  return deviceFiles(dirname(path)).includes(basename(path));
}

function deviceFiles(parent = directory) {
  const names = iosDevice ? iosDevice.files(parent) : platform === 'ios' ? readdirSync(parent)
    : adb('shell', '-T', 'run-as', id, 'ls', '-a', parent).split('\n');
  return names.filter(name => name !== '.' && name !== '..' && !/^[\da-f-]{36}\.response$/.test(name)).sort();
}

async function launch(project, { portrait = false, automaticWorkspace = false, parameterPresentation } = {}) {
  if (iosDevice) {
    await iosDevice.launch(undefined, { parameterPresentation, compactWorkspace: !automaticWorkspace });
  } else if (platform === 'ios') {
    execFileSync('xcrun', ['simctl', 'launch', '--terminate-running-process', device, id,
      ...(automaticWorkspace ? [] : ['--mobile-ui']),
      ...(parameterPresentation ? ['--parameter-presentation', parameterPresentation] : [])],
    { env: { ...process.env, SIMCTL_CHILD_SLINT_MCP_PORT: String(port),
      SIMCTL_CHILD_OPEN_QUARTZ_SIMULATOR_VIDEO_DECODE: simulatorVideo ? '1' : '0',
      SIMCTL_CHILD_OPEN_QUARTZ_EDITOR_RECOVERY_DIR: join(directory, 'recovery'),
      SIMCTL_CHILD_OPEN_QUARTZ_RENDER_QUEUE_DIR: join(directory, 'queue'),
      SIMCTL_CHILD_OPEN_QUARTZ_STUDIO_MODEL_DIR: join(directory, 'Models'),
      SIMCTL_CHILD_OPEN_QUARTZ_PROXY_CACHE_DIR: join(directory, 'proxies') } });
  } else {
    adb('shell', 'am', 'start', '-S', '-n', `${id}/android.app.NativeActivity`,
      ...(portrait ? ['--ez', 'studio_test_portrait', 'true'] : []),
      ...(automaticWorkspace ? [] : ['--ez', 'studio_test_compact_workspace', 'true']),
      ...(parameterPresentation ? ['--es', 'studio_test_parameter_presentation', parameterPresentation] : []));
  }
  client = new SlintUiClient(`http://127.0.0.1:${port}/mcp`, {
    timeoutMs: uiTimeout,
    fetchResponse: iosDevice?.fetchResponse ?? (platform === 'android' ? fetchAndroidUi : undefined),
    bulkTreeQueries: true,
    headers: platform === 'android' ? { Connection: 'close' } : undefined,
  });
  let startupError;
  try {
    await client.waitFor(async () => {
      try {
        await client.init();
        const window = await client.useWindow();
        return window.size.width > 0 && window.size.height > 0;
      } catch (error) {
        startupError = error;
        return false;
      }
    }, { timeoutMs: 20000, description: `${platform} Studio window` });
  } catch (error) {
    throw Error(`${error.message}${startupError ? ` (${startupError.message})` : ''}`);
  }
  if (project) {
    const expected = projectData(project);
    await click('Project menu');
    await fileAction('Open project', project, 'Open project');
    await client.waitFor(async () => {
      const current = await state();
      return current.includes('Project opened') || ((expected.assets.length > 0 || clipsOf(expected).length > 0) &&
        current.includes(`Project ${expected.name}; assets ${expected.assets.length}; clips ${clipsOf(expected).length};`));
    }, { description: 'opened project content' });
  }
}

async function fetchAndroidUi(url, options) {
  const request = JSON.parse(options.body);
  const tool = request.params?.name;
  const readOnly = /^(?:get_|query_|find_|list_|take_screenshot$)/.test(tool ?? '');
  for (let attempt = 0; ; attempt++) {
    try {
      return await fetch(url, options);
    } catch (error) {
      if (readOnly && attempt < 2 && error.name === 'TypeError' && !options.signal.aborted) continue;
      if (tool) throw Error(`${tool}: ${error.message}`, { cause: error });
      throw error;
    }
  }
}

async function activate(resolveControl) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await client.activate(await resolveControl());
    } catch (error) {
      if (attempt === 3 || !/element.*(?:destroyed|stale)|stale.*element/i.test(error.message)) throw error;
    }
  }
}

async function control(label, role = 'Button', last = false) {
  return client.waitFor(async () => {
    const results = await client.byLabel(label, { role });
    return last ? results.at(-1) : results[0];
  }, { description: label });
}
const click = async (label, last = false) => activate(() => label === 'Properties' || label === 'Parameters' || label === 'Apply shader'
  ? client.waitFor(async () => (await client.byLabel(label, { role: 'Button', enabled: true }))[0],
    { description: `enabled button ${label}` })
  : control(label, 'Button', last));
const field = async (label, value) => client.setValue(await control(label, 'TextInput'), value);
const state = async () => (await client.properties(client.rootHandle)).accessibleDescription;
const waitState = text => client.waitFor(async () => (await state()).includes(text), { description: text });
const waitForPipeline = () => client.waitFor(async () => !(await state()).includes('Pipeline preparation in progress'),
  { description: 'the pipeline finishes preparing the edit' });

async function fileAction(action, path, submit) {
  await click(action);
  await field('File path', path);
  await click(submit, true);
}

async function enter(label, value) {
  const input = await control(label, 'TextInput');
  await client.click(input);
  await client.setValue(input, String(value));
  await client.key('\n');
}

async function seek(frame) {
  await click(/^Go to frame /);
  await enter('Sequence frame', frame);
  await waitState(`playhead ${frame} frames`);
}

const videoDecodeError = /No hardware (?:VideoToolbox|MediaCodec) decoder|Cannot start (?:hardware|simulator) VideoToolbox|(?:Hardware|Simulator) VideoToolbox frame failed|Verified hardware decoding requires|VideoToolbox did not confirm hardware/i;
const gpuOnlyVideo = state => platform === 'ios' || state.includes('platform hardware decode (GPU surfaces)')
  || (platform === 'android' && process.env.OPEN_QUARTZ_TEST_REQUIRE_ANDROID_GPU_SURFACES === '1');

async function waitForDecodedFirstFrame() {
  await client.waitFor(async () => {
    const current = await state();
    if (videoDecodeError.test(current)) throw Error(current);
    const firstFrame = /source PTS 0 ns · CPU image bytes (\d+)/.exec(current);
    if (!firstFrame) return false;
    if (gpuOnlyVideo(current)) {
      assert.equal(Number(firstFrame[1]), 0, `${platform} preview must keep decoded pixels on the GPU`);
    }
    return true;
  }, { description: 'decoded first video frame' });
}

async function verifyAndroid4KPlayback(fixture) {
  await launch();
  await importVideoFile(fixture, 'android-4k30.mp4');
  await click('Add selected media');
  await waitState('clips 1');
  const { data } = await saveProject('android-4k30-playback');
  const asset = data.assets.find(asset => asset.name === 'android-4k30.mp4');
  assert.equal(asset?.width, 3840, '4K acceptance requires a 3840-pixel video source');
  assert.equal(asset.height, 2160, '4K acceptance requires a 2160-line video source');
  const readMetrics = async () => {
    const status = await state();
    const prefix = '; Playback metrics ';
    const start = status.lastIndexOf(prefix);
    assert(start >= 0, 'Android 4K acceptance requires native playback counters');
    return JSON.parse(status.slice(start + prefix.length));
  };
  const baseline = await readMetrics();
  const started = performance.now();
  await click('Play');
  const samples = [];
  let running = false;
  await client.waitFor(async () => {
    const metrics = await readMetrics();
    samples.push({ ms: performance.now() - started, ...metrics });
    running ||= metrics.playing && !metrics.preparing;
    return running && !metrics.playing && !metrics.preparing;
  }, { description: '20-second 4K30 monitor playback completes', timeoutMs: 30_000, intervalMs: 250 });
  const final = samples.at(-1);
  const active = samples.filter(sample => sample.playing && !sample.preparing && sample.ticket === final.ticket);
  const first = active[0];
  const last = active.at(-1);
  const displayed = final.displayed - baseline.displayed;
  const fps = first && last && last.ms > first.ms ? 1000 * (last.displayed - first.displayed) / (last.ms - first.ms) : 0;
  writeFileSync(join(output, 'android-4k30-playback.json'), JSON.stringify({ displayed, fps, baseline, samples }, null, 2));
  assert.equal(final.displayed_frame, 599, 'The 20-second 30 fps fixture must reach frame 599');
  assert(displayed >= 594, `4K30 monitor delivered ${displayed} of 600 frames`);
  assert(fps >= 29, `4K30 monitor delivered ${fps.toFixed(2)} fps`);
  assert(samples.every(sample => sample.cpu_copy_bytes === 0), '4K30 preview must keep decoded pixels on the GPU');
}

function videoFixture(name, color, seconds = 3, size = '320x180', fps = 30) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `color=c=${color}:s=${size}:r=${fps}:d=${seconds}`,
    '-vf', 'scale=in_color_matrix=bt601:out_color_matrix=bt709',
    '-an', '-pix_fmt', 'yuv420p', '-color_primaries', 'bt709', '-colorspace', 'bt709', '-color_trc', 'bt709',
    '-c:v', 'libx264', '-threads', '2', '-y', local]);
  return local;
}

async function importVideo(name, color, seconds = 3, size = '320x180') {
  await importVideoFile(videoFixture(name, color, seconds, size), name);
}

function hdrFixture(name, transfer, luma = '509') {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i',
    `nullsrc=s=320x180:r=30,format=yuv420p10le,geq=lum='${luma}':cb=512:cr=512`,
    '-frames:v', '24', '-c:v', 'libx265', '-x265-params', 'pools=1:frame-threads=1:log-level=error',
    '-pix_fmt', 'yuv420p10le', '-tag:v', 'hvc1', '-color_range', 'tv',
    '-colorspace', 'bt2020nc', '-color_primaries', 'bt2020', '-color_trc', transfer, '-y', local],
  { stdio: ['ignore', 'pipe', 'pipe'] });
  return local;
}

function hostedColorFixture(name, transfer, matrix, luma) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i',
    `nullsrc=s=320x180:r=30,format=yuv420p,geq=lum='${luma}':cb=128:cr=128`,
    '-frames:v', '24', '-c:v', 'libx264', '-threads', '2', '-color_range', 'tv',
    '-colorspace', matrix, '-color_primaries', matrix === 'bt709' ? matrix : 'bt2020',
    '-color_trc', transfer, '-y', local]);
  return local;
}

async function importVideoFile(local, name) {
  const path = stage(local, name);
  await click('Media');
  await click('Media actions');
  await fileAction('Import media', path, 'Import media');
  await selectMediaCard(name, { video: true });
  await waitForDecodedFirstFrame();
}

async function selectMediaCard(name, { video = false } = {}) {
  let atTop = false;
  const media = await client.waitFor(async () => {
    const [library] = await client.byId('EditorWindow::media_asset_scroll');
    const card = (await client.byLabel(name, { role: 'Button', visible: false, root: library }))
      .find(item => item.typeNamesAndIds?.some(type => type.typeName === 'AssetCard'));
    if (card) return card;
    if (video) {
      const current = await state();
      if (videoDecodeError.test(current)) throw Error(current);
    }
    if (library?.size.height > 48) {
      await scrollElement(library, 0, atTop ? -Math.floor(library.size.height * 0.75) : 10000);
      atTop = true;
    }
    return undefined;
  }, { description: `media card for ${name}` });
  await client.activate(media);
  return media;
}

async function seedLinkedVideo(name, { color = 'red', seconds = 5, hz = 440, offset = 0 } = {}) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `color=c=${color}:s=320x180:r=30:d=${seconds}`,
    '-itsoffset', String(offset), '-f', 'lavfi', '-i',
    `sine=frequency=${hz}:sample_rate=48000:duration=${seconds - offset}`, '-c:v', 'libx264',
    '-vf', 'scale=in_color_matrix=bt601:out_color_matrix=bt709',
    '-pix_fmt', 'yuv420p', '-color_primaries', 'bt709', '-colorspace', 'bt709', '-color_trc', 'bt709',
    '-threads', '2', '-c:a', 'aac', '-y', local]);
  await importVideoFile(local, name);
  await click('Add selected media');
  await waitState('audio clips 1');
}

async function seedWav(name, { seconds = 3, hz = 880, expectedTracks = 1, source } = {}) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', source || `sine=frequency=${hz}:sample_rate=44100:duration=${seconds}`,
    '-c:a', 'pcm_s16le', '-y', local]);
  const path = stage(local, name);
  await click('Media');
  await click('Media actions');
  await fileAction('Import media', path, 'Import media');
  await control(name);
  await click('Add selected media');
  await waitState(`audio clips ${expectedTracks}`);
}

async function seedMixedAudio(seconds = 3) {
  await launch();
  await click('Sequence settings');
  await field('Sequence width', '320');
  await field('Sequence height', '180');
  await click('Apply settings');
  await seedLinkedVideo('linked-tone.mp4', { seconds, offset: 0.25 });
  await seedWav('independent-tone.wav', { seconds, expectedTracks: 2 });
}

async function openAudioRangeFixture(name, offline = false) {
  await seedMixedAudio();
  const blueName = `${name}-blue.mp4`;
  await importVideo(blueName, 'blue');
  await click('Add selected media');
  await waitState('clips 2');
  const seed = await saveProject(`${name}-seed`);
  const envelope = JSON.parse(readDeviceFile(seed.path));
  const data = envelope.data;
  const blueAsset = data.assets.find(asset => asset.name === blueName);
  const base = data.tracks.find(track => track.clips.some(clip => clip.asset_id === blueAsset.id));
  const blueClip = base.clips.find(clip => clip.asset_id === blueAsset.id);
  base.clips = base.clips.filter(clip => clip.id !== blueClip.id);
  data.tracks.unshift({ ...base, id: 'range-overlay', clips: [{ ...blueClip, timeline_start: 18, duration: 4 }] });
  const wav = data.audio_tracks.flatMap(track => track.clips).find(clip => clip.placement.kind === 'independent');
  wav.placement.start = 32000;
  if (offline) data.assets.find(asset => asset.id === wav.asset_id).path = 'missing-scheduled-audio.wav';
  const file = `${name}.oqvideo.json`;
  const local = join(output, file);
  writeFileSync(local, JSON.stringify(envelope));
  await launch(stage(local, file));
  await waitState('clips 2');
}

async function beginMp4Range(path, start, end) {
  await click('Delivery');
  await click('Export MP4');
  await field('Export start frame', String(start));
  await field('Export end frame (exclusive)', String(end));
  await field('File path', path);
  await click('Export MP4');
}

async function beginProfileExport(path, frames, index) {
  await click('Delivery');
  await click('Export MP4');
  const labels = ['SDR Rec.709', 'HDR10', 'HLG'];
  const profile = () => control('Export color profile', 'Combobox');
  const combo = await profile();
  const current = labels.findIndex(label => combo.accessibleValue.startsWith(label));
  assert(current >= 0);
  if (index !== current) {
    await client.click(combo);
    for (let point = 0; point < Math.abs(index - current); point++) {
      await client.key(index > current ? '\uf701' : '\uf700');
    }
    await client.key('\n');
  }
  assert((await profile()).accessibleValue.startsWith(labels[index]));
  await field('Export end frame (exclusive)', frames);
  await field('File path', path);
  await click('Export MP4');
}

async function prepareHdrPicture(name, transfer) {
  await launch();
  await click('Sequence settings');
  await field('Sequence width', '320');
  await field('Sequence height', '180');
  await click('Apply settings');
  const input = `${name}.mp4`;
  const picture = hostedAndroid && name === 'managed-exposure-pq'
    ? hostedColorFixture(input, transfer, 'bt2020nc', 'if(lt(X,160),127,180)')
    : hdrFixture(input, transfer, 'if(lt(X,160),509,720)');
  await importVideoFile(picture, input);
  await click('Add selected media');
  await waitState('clips 1');
}

function decodeHdr(path, frames, transfer) {
  const file = downloadDeviceFile(path, basename(path));
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const probe = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-vf', 'showinfo', '-f', 'null', '-'], { encoding: 'utf8' });
  assert.equal(probe.status, 0, probe.stderr);
  assert.match(probe.stderr, /Video: hevc \(Main 10\).*yuv420p10le.*bt2020nc\/bt2020/);
  assert(probe.stderr.includes(transfer), probe.stderr);
  assert.match(probe.stderr, /n:\s*0\s+pts:\s*0\s+pts_time:0/);
  const pixels = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-an', '-vsync', '0', '-pix_fmt', 'yuv420p10le',
    '-f', 'rawvideo', '-']);
  assert.equal(pixels.length, 320 * 180 * 3 * frames);
  return { file, pixels };
}

function assertHdrLuma(pixels, frames, expectation) {
  for (let frame = 0; frame < frames; frame++) {
    for (const [x, code] of [[100, 509], [220, 720]]) {
      const actual = pixels.readUInt16LE(frame * 320 * 180 * 3 + (90 * 320 + x) * 2);
      assert(Math.abs(actual - expectation(code)) <= 5, `HDR luma at x=${x}, frame=${frame}: ${actual}`);
    }
  }
}

async function verifyTrackedMask(renderDelivery) {
  await launch();
  await click('Sequence settings');
  await field('Sequence width', '320');
  await field('Sequence height', '180');
  await click('Apply settings');
  const name = renderDelivery ? 'moving-mask-export.mp4' : 'moving-mask-monitor.mp4';
  const input = join(output, name);
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i',
    "nullsrc=s=320x180:r=30,geq=lum='if(between(X,40+N*4,79+N*4)*between(Y,65,115),235,16)':cb=128:cr=128",
    '-frames:v', '36', '-pix_fmt', 'yuv420p', '-c:v', 'libx264', '-threads', '2',
    '-color_range', 'tv', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-y', input]);
  await importVideoFile(input, name);
  await click('Add selected media');
  await waitState('clips 1');
  await client.click(await timelineClip(name));
  const openMask = async () => {
    await click('Properties');
    await click('Expand');
    await click('Mask');
  };
  const maskAction = async label => client.activate(await revealProperty('clip_properties', label, 'Button'));
  await openMask();
  await client.click(await revealProperty('clip_properties', 'Mask shape', 'Combobox'));
  await client.key('\uf701');
  await client.key('\n');
  for (const [label, value] of [['center X', 18.75], ['width', 18], ['height', 50]]) {
    await setClipProperty(`Mask ${label} (%)`, value);
  }
  await maskAction('Track mask forward');
  await maskAction('Cancel mask tracking');
  await waitState('Mask tracking cancelled');
  await maskAction('Track mask forward');
  await waitState('Mask tracking complete');
  await click('Close inspector');
  const { data } = await saveProject('tracked-mask-initial');
  const initial = clipsOf(data)[0].mask_tracking;
  assert.equal(initial.length, 36);
  assert(initial[17].x > 0.38 && initial[17].x < 0.42);
  assert(Math.abs(initial[17].y - 0.5) < 0.03);
  await seek(17);
  const isWhite = white => client.waitFor(async () => {
    const color = await readPreviewPixel(0.4, 0.5);
    return white ? color[0] > 210 : color[0] < 20;
  }, { description: white ? 'moving patch remains in the tracking mask' : 'patch is outside the mask' });
  await isWhite(true);
  await openMask();
  await setClipProperty('Mask center X (%)', 70);
  await click('Close inspector');
  await isWhite(false);
  const corrected = clipsOf((await saveProject('tracked-mask-corrected')).data)[0].mask_tracking;
  assert.equal(corrected.length, 36);
  assert(Math.abs(corrected[17].x - 0.7) < 0.01);
  assert.equal(corrected[0].x, initial[0].x);
  await click('Undo');
  await isWhite(true);
  await openMask();
  await maskAction('Clear mask tracking');
  await click('Close inspector');
  await isWhite(false);
  await click('Undo');
  await isWhite(true);
  if (renderDelivery) {
    const frames = await exportRgb(`${directory}/tracked-mask.mp4`, 36);
    assert(framePixel(frames[17], 128, 90)[0] > 210);
  }
  await seek(0);
  await openMask();
  await maskAction('Track scale and rotation');
  await waitState('Mask tracking complete');
  await click('Close inspector');
  await saveProject('tracked-mask-similarity');
}

function decodeStereo(file) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const bytes = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-map', '0:a:0', '-f', 'f32le', '-ac', '2',
    '-ar', '48000', '-'], { maxBuffer: 4 * 1024 * 1024 });
  return new Float32Array(bytes.buffer, bytes.byteOffset, bytes.length / 4);
}

function toneAmplitude(samples, seconds, frequency, count = 4800) {
  const start = Math.round(seconds * 48000);
  assert((start + count) * 2 <= samples.length, 'Audio analysis window fits the emitted PCM');
  let real = 0, imaginary = 0;
  for (let index = 0; index < count; index++) {
    const phase = 2 * Math.PI * index * frequency / 48000;
    const sample = samples[(start + index) * 2];
    real += sample * Math.cos(phase);
    imaginary += sample * Math.sin(phase);
  }
  return 2 * Math.hypot(real, imaginary) / count;
}

async function scrollArea(id, deltaX, deltaY) {
  const view = await client.find({ id: `EditorWindow::${id}` });
  await scrollElement(view, deltaX, deltaY);
}

async function scrollElement(view, deltaX, deltaY, xFraction = 0.5) {
  await client.value('dispatch_pointer_scroll', {
    windowHandle: client.windowId, deltaX, deltaY,
    position: {
      x: (view.absolutePosition.x ?? 0) + view.size.width * xFraction,
      y: (view.absolutePosition.y ?? 0) + view.size.height / 2,
    },
  });
}

async function chooseMobileCommand(label) {
  await activate(async () => {
    const menu = await client.waitFor(async () =>
      (await client.byId('MobileToolGrid::tools_scroll'))[0] ||
      (await client.byId('MobileCommands::commands_scroll'))[0], { description: 'mobile tool panel' });
    for (let step = 0; step < 6; step++) {
      const [button] = await client.byLabel(label, { role: 'Button', root: menu });
      if (button) {
        if (!button.accessibleEnabled) {
          return client.waitFor(async () => (await client.byLabel(label, { role: 'Button', root: menu, enabled: true }))[0],
            { description: `enabled command ${label}` });
        }
        return button;
      }
      await scrollElement(menu, 0, -Math.floor(menu.size.height * 0.75));
    }
    throw Error(`Mobile menu did not expose ${label}`);
  });
}

const audioClip = name => control(`Audio clip ${name}`);
const showAudioLanes = () => scrollArea('timeline_scroll', 0, -170);
const audioRange = (name, description) => client.waitFor(async () => (await audioClip(name)).accessibleDescription.startsWith(description),
  { description: `${name} ${description}` });

async function revealProperty(panel, label, role = 'TextInput') {
  const view = await client.waitFor(async () => (await client.byId(`EditorWindow::${panel}`))[0],
    { description: `${panel} inspector` });
  const lookup = async () => (await client.byLabel(label, { role, root: view })).find(item => {
    const y = item.absolutePosition.y + item.size.height / 2;
    return y >= view.absolutePosition.y + 16 && y <= view.absolutePosition.y + view.size.height - 16;
  });
  const visible = await lookup();
  if (visible) return visible;
  await scrollArea(panel, 0, 1000);
  for (let step = 0; step < 8; step++) {
    const item = await lookup();
    if (item) return item;
    await scrollArea(panel, 0, -Math.floor(view.size.height * 0.55));
  }
  throw Error(`The inspector does not expose ${label}`);
}

const revealAudioProperty = (label, role) => revealProperty('audio_properties', label, role);

async function openAudioProperties() {
  await click('Properties');
  await click('Expand');
}

async function setAudioProperty(label, value) {
  await setClipProperty(label, value, 'audio_properties');
}

async function setClipProperty(label, value, panel = 'clip_properties') {
  const item = await revealProperty(panel, label);
  const apply = `Apply ${label}`;
  if ((await client.byLabel(apply, { role: 'Button', visible: false })).length) {
    await client.setValue(item, value);
    const button = await revealProperty(panel, apply, 'Button');
    if (button.accessibleEnabled) await client.activate(button);
    return;
  }
  await client.click(item);
  await client.setValue(item, value);
  await client.key('\n');
}

async function openAudioEditFixture(name, edit) {
  await seedMixedAudio();
  const { path } = await saveProject(`${name}-media`);
  const envelope = JSON.parse(readDeviceFile(path));
  edit(envelope.data);
  const file = `${name}.oqvideo.json`;
  const local = join(output, file);
  writeFileSync(local, JSON.stringify(envelope));
  await launch(stage(local, file));
  await waitState('audio clips 2');
  await fitTimeline();
  await showAudioLanes();
}

async function saveProject(name) {
  const path = `${directory}/${name}.oqvideo.json`;
  await click('Project menu');
  await fileAction('Save project as', path, 'Save project');
  await waitState('Project saved');
  const source = readDeviceFile(path);
  writeFileSync(join(output, basename(path)), source);
  return { path, data: JSON.parse(source).data };
}

async function openExportFixture(name, { offline = false, still = false } = {}) {
  await launch();
  const mediaName = color => still ? visualFixtureName(`${name}-${color}`) : `${name}-${color}.mp4`;
  const importFixture = still ? importVisualFixture : importVideo;
  await importFixture(mediaName('blue'), 'blue');
  await click('Add selected media');
  await waitState('clips 1');
  await importFixture(mediaName('red'), 'red');
  await click('Add selected media');
  await waitState('clips 2');
  const seed = await saveProject(`${name}-seed`);
  const envelope = JSON.parse(readDeviceFile(seed.path));
  const { data } = envelope;
  const placed = color => {
    const asset = data.assets.find(value => value.name === mediaName(color));
    assert(asset);
    const clip = clipsOf(data).find(value => value.asset_id === asset.id);
    assert(clip, `Expected ${color} source on the timeline`);
    return clip;
  };
  const background = placed('blue');
  const foreground = placed('red');
  Object.assign(data, { width: 320, height: 180 });
  Object.assign(background, { timeline_start: 0, duration: 9 });
  Object.assign(foreground, {
    timeline_start: 3, duration: 3, transform: { ...foreground.transform, x: 0, y: 0, scale: 0.5 },
  });
  data.tracks[0].clips = [background];
  data.tracks.unshift({ ...data.tracks[0], id: 'export-overlay', name: 'Overlay', clips: [
    foreground, { ...foreground, id: 'export-cut', timeline_start: 12, duration: 6,
      transform: { ...foreground.transform, scale: 1 } },
  ] });
  if (offline) {
    data.tracks[0].clips.shift();
    data.assets.find(asset => asset.id === foreground.asset_id).path = `${name}-absent.mp4`;
  }
  const file = `${name}.oqvideo.json`;
  const local = join(output, file);
  writeFileSync(local, JSON.stringify(envelope));
  const path = stage(local, file);
  await launch(path);
  await waitState(offline ? 'clips 2' : 'clips 3');
  return path;
}

async function beginMp4(path) {
  await click('Delivery');
  await fileAction('Export MP4', path, 'Export MP4');
}

async function queueMp4(path, start, end) {
  await click('Delivery');
  await click('Export MP4');
  if (start !== undefined) await field('Export start frame', String(start));
  if (end !== undefined) await field('Export end frame (exclusive)', String(end));
  await field('File path', path);
  await click('Add to queue');
}

async function openQueue() {
  await click('Delivery');
  await click('Render queue');
}

const proxyDirectory = () => iosDevice?.proxyDirectory ?? join(directory, platform === 'android' ? 'Proxies' : 'proxies');
const proxyFiles = () => deviceFiles(proxyDirectory()).filter(name => /^[a-f0-9]{64}\.mp4$/.test(name));

async function proxyAction(action, status) {
  if (!(await client.byLabel('Media actions', { role: 'Button' })).length) await click('Media');
  await click('Media actions');
  await click(action);
  if (status) await client.waitFor(async () => {
    const current = await state();
    if (current.includes('Proxy unavailable')) throw Error(current);
    return current.includes(status);
  }, { timeoutMs: 120_000, description: status });
}

async function prepareProxyFixture(name, size = '320x180', seconds = 3) {
  await launch();
  await importVideo(name, 'blue', seconds, size);
  await click('Add selected media');
  await waitState('clips 1');
  await proxyAction('Prepare proxy', 'Proxy ready');
  await click('Close media');
  return saveProject(`${name}-project`);
}

async function importProxyBatch(paths) {
  if (!(await client.byLabel('Media actions', { role: 'Button' })).length) await click('Media');
  await click('Media actions');
  await click('Import files');
  await field('Import file paths', paths.join('\n'));
  await click('Import selected files');
}

async function cancelProxyBatch(prefix, seconds = 12) {
  const blue = `${prefix}-blue.mp4`, red = `${prefix}-red.mp4`;
  const inputs = [
    stage(videoFixture(blue, 'blue', seconds, '1920x1080'), blue),
    stage(videoFixture(red, 'red', seconds, '1920x1080'), red),
  ];
  const previous = proxyFiles();
  await importProxyBatch(inputs);
  await waitState('Imported 2');
  await proxyAction('Prepare all proxies', 'Preparing proxy');
  await proxyAction('Cancel proxy', 'Proxy batch cancelled');
  assert(previous.every(name => proxyFiles().includes(name)));
  assert(!deviceFiles(proxyDirectory()).some(name => name.startsWith('.building')));
  await selectMediaCard(blue);
  await waitForDecodedFirstFrame();
  await expectColor('blue');
  await click('Close media');
}

const queueJob = async path => (await client.byLabel(/^Delivery /, { role: 'Groupbox' }))
  .filter(row => row.accessibleLabel.endsWith(`/${basename(path)}`));
const queuePhase = (path, phase) => client.waitFor(async () => (await queueJob(path))[0]?.accessibleDescription.startsWith(phase),
  { description: `${basename(path)} is ${phase}` });

async function waitForMp4() {
  await client.waitFor(async () => {
    const current = await state();
    if (current.includes('Export failed')) throw Error(current);
    return current.includes('Export complete');
  }, { timeoutMs: 90_000, description: 'MP4 export completion' });
}

async function saveFixture(name, envelope) {
  const file = `${name}.oqvideo.json`;
  const local = join(output, file);
  writeFileSync(local, JSON.stringify(envelope));
  const path = stage(local, file);
  await launch(path);
  return path;
}

async function openPicture(name, duration) {
  await launch();
  await click('Sequence settings');
  await field('Sequence width', '320');
  await field('Sequence height', '180');
  await click('Apply settings');
  await importVideo(`${name}.mp4`, 'blue');
  await click('Add selected media');
  await waitState('clips 1');
  await client.click(await timelineClip(`${name}.mp4`));
  await click('Properties');
  await enter('Timeline end', duration);
  await click('Close inspector');
}

async function exportRgb(path, total, width = 320, height = 180) {
  await beginMp4(path);
  await waitForMp4();
  return decodeRgb(path, total, width, height);
}

function decodeRgb(path, total, width = 320, height = 180) {
  const file = downloadDeviceFile(path, basename(path));
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const stride = width * height * 3;
  const pixels = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-map', '0:v:0', '-vsync', '0',
    '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-'], { maxBuffer: stride * (total + 4) });
  assert.equal(pixels.length, stride * total, 'decoded MP4 frame count');
  return Array.from({ length: total }, (_, frame) => pixels.subarray(frame * stride, (frame + 1) * stride));
}

function whitePixels(pixels, x0 = 0, y0 = 0, x1 = 320, y1 = 180, threshold = 220) {
  let white = 0;
  for (let y = y0; y < y1; y++) {
    for (let x = x0; x < x1; x++) {
      const i = (y * 320 + x) * 3;
      if (pixels[i] > threshold && pixels[i + 1] > threshold && pixels[i + 2] > threshold) white++;
    }
  }
  return white;
}

async function expectTitlePixels() {
  await client.waitFor(async () => {
    const preview = await control('Video preview', 'Image');
    const viewport = await client.properties(client.rootHandle);
    const image = decodePng(await screenshot());
    const sx = image.width / viewport.size.width, sy = image.height / viewport.size.height;
    const x = preview.absolutePosition.x ?? 0, y = preview.absolutePosition.y ?? 0;
    let white = 0;
    for (let row = Math.floor((y + preview.size.height * 0.25) * sy); row < (y + preview.size.height * 0.75) * sy; row += 2) {
      for (let col = Math.floor((x + preview.size.width * 0.20) * sx); col < (x + preview.size.width * 0.80) * sx; col += 2) {
        const i = (row * image.width + col) * image.channels;
        if (image.pixels[i] > 220 && image.pixels[i + 1] > 220 && image.pixels[i + 2] > 220) white++;
      }
    }
    return white > 35;
  }, { description: 'title glyphs inside the native picture monitor' });
}

async function launchMissingOriginal(name) {
  await launch();
  const original = `${name}-original.mp4`;
  await importVideo(original, 'red');
  await click('Add selected media');
  await waitState('clips 1');
  const saved = await saveProject(`${name}-online`);
  const envelope = JSON.parse(readDeviceFile(saved.path));
  const missing = `${name}-offline.oqvideo.json`;
  const local = join(output, missing);
  envelope.data.assets[0].path = `${name}-not-present.mp4`;
  writeFileSync(local, JSON.stringify(envelope));
  await launch(stage(local, missing));
  await waitState('assets 1; clips 1');
  await click('Media');
  const asset = await client.waitFor(async () => (await client.byLabel(original, { role: 'Button' }))
    .find(item => item.accessibleDescription?.includes('; offline')), { description: 'offline asset tile' });
  await client.click(asset);
  await waitState('Media offline');
  await click('Close media');
  return `${directory}/${original}`;
}

const clipsOf = data => data.tracks.flatMap(track => track.clips);

async function timelineClip(name) {
  return client.waitFor(async () => (await client.byLabel(name, { role: 'Button' }))
    .find(item => item.accessibleDescription?.startsWith('Timeline start')), { description: `timeline clip ${name}` });
}

async function fitTimeline() {
  if (!(await client.byLabel('Fit timeline', { role: 'Button' })).length) await click('Timeline');
  await click('Fit timeline');
}

async function openStackedStills(name, spare = 0) {
  await launch();
  await seedStill('blue');
  await seedStill('red', 2);
  const seed = await saveProject(`${name}-seed`);
  const envelope = JSON.parse(readDeviceFile(seed.path));
  const data = envelope.data;
  Object.assign(data, { width: 320, height: 180 });
  const base = data.tracks[0];
  const clips = Object.fromEntries(base.clips.map(clip =>
    [data.assets.find(asset => asset.id === clip.asset_id).name, clip]));
  const red = clips['red-still.png'];
  const blue = clips['blue-still.png'];
  assert(red && blue);
  base.clips = [blue];
  base.name = 'Background';
  Object.assign(red, { timeline_start: 0, transform: { ...red.transform, scale: 0.5, x: 0, y: 0 } });
  data.tracks.unshift(
    { ...base, id: 'mobile-overlay', name: 'Overlay', clips: [red] },
    ...Array.from({ length: spare }, (_, index) => ({
      ...base, id: `mobile-spare-${index}`, name: `Spare ${index + 1}`, clips: [],
    })),
  );
  const file = `${name}.oqvideo.json`;
  const local = join(output, file);
  writeFileSync(local, JSON.stringify(envelope));
  await launch(stage(local, file));
  await waitState('clips 2');
  await fitTimeline();
  return { red, blue };
}

async function expectPreviewPoint(relativeX, relativeY, color) {
  const rgb = { red: [255, 0, 0], blue: [0, 0, 255], cyan: [0, 255, 255], black: [0, 0, 0] };
  await expectPreviewRgb(relativeX, relativeY, rgb[color]);
}

function matchesRgb(pixel, color, tolerance = 28) {
  return color.every((value, channel) => Math.abs(pixel[channel] - value) <= tolerance);
}

function framePixel(pixels, x = 160, y = 90, width = 320) {
  const at = (y * width + x) * 3;
  return pixels.subarray(at, at + 3);
}

async function expectPreviewRgb(relativeX, relativeY, color, capture = screenshot) {
  await client.waitFor(async () => {
    const [pixel] = await readPreviewPixels([[relativeX, relativeY]], 320, 180, capture);
    return matchesRgb(pixel, color, 44);
  },
    { description: `RGB ${color} at monitor position ${relativeX},${relativeY}` });
}

async function readPreviewPixels(points, width = 320, height = 180, capture = screenshot) {
  const preview = await control('Video preview', 'Image');
  const viewport = await client.properties(client.rootHandle);
  const image = decodePng(await capture());
  const fit = Math.min(preview.size.width / width, preview.size.height / height);
  return points.map(([relativeX, relativeY]) => {
    const x = (preview.absolutePosition.x ?? 0) + (preview.size.width - width * fit) / 2 + width * fit * relativeX;
    const y = (preview.absolutePosition.y ?? 0) + (preview.size.height - height * fit) / 2 + height * fit * relativeY;
    const col = Math.floor(x * image.width / viewport.size.width);
    const row = Math.floor(y * image.height / viewport.size.height);
    const offset = (row * image.width + col) * image.channels;
    return image.pixels.subarray(offset, offset + 3);
  });
}

const readPreviewPixel = async (x, y) => (await readPreviewPixels([[x, y]]))[0];

async function readPreviewSignal(x, y) {
  return (await readPreviewPixels([[x, y]], 320, 180, signalScreenshot))[0];
}

async function expectNeutral(minimum, maximum) {
  await client.waitFor(async () => {
    const current = await state();
    if (/No hardware MediaCodec|no video image|hardware codec image format|VideoToolbox.*return/.test(current)) throw Error(current);
    const [r, g, b] = await readPreviewSignal(0.5, 0.5);
    const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    // The tablet's P010 surface returns neutral Cb/Cr as 514 instead of 512.
    const chromaTolerance = platform === 'android' ? 7 : 2;
    return luma >= minimum && luma <= maximum && Math.max(r, g, b) - Math.min(r, g, b) <= chromaTolerance;
  }, { description: `neutral program monitor value between ${minimum} and ${maximum}` });
}

async function openDissolveFixture(name) {
  const path = await openExportFixture(name);
  const envelope = JSON.parse(readDeviceFile(path));
  const [overlay, base] = envelope.data.tracks;
  const [outgoing] = overlay.clips;
  const [incoming] = base.clips;
  const asset = envelope.data.assets.find(item => item.id === incoming.asset_id);
  const ticks = asset.time_base.denominator / asset.time_base.numerator;
  Object.assign(outgoing, { timeline_start: 0, duration: 6, transform: { ...outgoing.transform, scale: 1 } });
  Object.assign(incoming, { timeline_start: 6, duration: 6, source_in_pts: asset.start_pts + ticks / 5 });
  envelope.data.tracks = [{ ...base, clips: [outgoing, incoming] }];
  await saveFixture(`${name}-fixture`, envelope);
  await waitState('clips 2');
  await fitTimeline();
  return { envelope, outgoing, incoming, asset, red: `${name}-red.mp4`, blue: `${name}-blue.mp4` };
}

async function changeDissolve(name, frames) {
  await client.click(await timelineClip(name));
  await click('Properties');
  await click('Expand');
  await setClipProperty('Dissolve (frames)', frames);
  await click('Close inspector');
}

async function openTransform() {
  await click('Properties');
  await click('Expand');
  await click('Transform');
}

async function openMaskInspector() {
  await click('Properties');
  await click('Expand');
  await click('Mask');
}

async function chooseCombo(getControl, steps, expected) {
  await client.click(await getControl());
  for (let i = 0; i < Math.abs(steps); i++) await client.key(steps > 0 ? '\uf701' : '\uf700');
  await client.key('\n');
  await client.waitFor(async () => (await getControl()).accessibleValue === expected,
    { description: `combobox selects ${expected}` });
}

const maskShape = () => revealProperty('clip_properties', 'Mask shape', 'Combobox');
const trackBlend = () => control('Track blend mode', 'Combobox');

async function openFlatOverlay(name) {
  const path = await openExportFixture(name);
  const envelope = JSON.parse(readDeviceFile(path));
  envelope.data.tracks[0].clips[0].transform.scale = 1;
  await saveFixture(`${name}-flat`, envelope);
  await waitState('clips 3');
  await seek(3);
  await client.click(await timelineClip(`${name}-red.mp4`));
}

async function openOpacityFixture(name) {
  const seed = await openExportFixture(name);
  const envelope = JSON.parse(readDeviceFile(seed));
  for (const track of envelope.data.tracks) {
    track.clips = track.clips.slice(0, 1);
    const [clip] = track.clips;
    Object.assign(clip, { timeline_start: 0, duration: 3,
      transform: { ...clip.transform, x: 0, y: 0, scale: 1, exposure: 0 } });
  }
  await saveFixture(`${name}-opacity`, envelope);
  await waitState('clips 2');
  await fitTimeline();
  const foreground = `${name}-red.mp4`;
  await client.click(await timelineClip(foreground));
  return foreground;
}

async function openSpatialFixture(name, frames, prepare = () => {}) {
  const seed = await openExportFixture(name);
  const envelope = JSON.parse(readDeviceFile(seed));
  for (const track of envelope.data.tracks) {
    track.clips = track.clips.slice(0, 1);
    const [clip] = track.clips;
    Object.assign(clip, { timeline_start: 0, duration: frames,
      transform: { ...clip.transform, x: 0, y: 0, scale: 1, exposure: 0 } });
  }
  prepare(envelope, envelope.data.tracks[0].clips[0]);
  await saveFixture(`${name}-motion`, envelope);
  await waitState(`clips ${envelope.data.tracks.length}`);
  await fitTimeline();
  const foreground = `${name}-red.mp4`;
  await client.click(await timelineClip(foreground));
  return foreground;
}

const cropValue = left => ({ left, top: 0, right: 0, bottom: 0 });
const motionKey = frame => control(`Keyframe ${frame}`);
const hasMotionKey = async frame => (await client.byLabel(`Keyframe ${frame}`, { role: 'Button' })).length > 0;

async function openCropKeys() {
  await click('Toggle keyframes');
  await chooseCombo(() => control('Animation property', 'Combobox'), 2, 'Crop');
}

async function editTransformFields(fields) {
  await openTransform();
  for (const [label, value] of fields) await setClipProperty(label, value);
  await click('Close inspector');
}

async function transformValue(label) {
  await openTransform();
  const value = Number((await revealProperty('clip_properties', label)).accessibleValue);
  await click('Close inspector');
  return value;
}

function dominantColor(pixels, x = 160, y = 90) {
  const [red, green, blue] = framePixel(pixels, x, y);
  assert(green < 35 && Math.max(red, blue) > 210, `decoded RGB at ${x},${y}: ${red},${green},${blue}`);
  return red > blue ? 'red' : 'blue';
}

async function editOpacity(value) {
  await openTransform();
  await setClipProperty('Opacity (%)', value);
  await click('Close inspector');
}

async function opacityAction(label) {
  await openTransform();
  await client.activate(await revealProperty('clip_properties', label, 'Button'));
  await click('Close inspector');
}

async function authorOpacity(name) {
  const foreground = await openOpacityFixture(name);
  await editOpacity(0);
  await expectPreviewPoint(0.5, 0.5, 'blue');
  await opacityAction('Add opacity keyframe');
  await seek(2);
  await editOpacity(100);
  await expectPreviewPoint(0.5, 0.5, 'red');
  return foreground;
}

async function openSpeedFixture(name) {
  await launch();
  await click('Sequence settings');
  await field('Sequence width', '320');
  await field('Sequence height', '180');
  await click('Apply settings');
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const source = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'color=c=red:s=320x180:r=30:d=1',
    '-f', 'lavfi', '-i', 'color=c=blue:s=320x180:r=30:d=1',
    '-f', 'lavfi', '-i', 'sine=frequency=440:sample_rate=48000:duration=2',
    '-filter_complex', '[0:v][1:v]concat=n=2:v=1:a=0,scale=in_color_matrix=bt601:out_color_matrix=bt709[v]',
    '-map', '[v]', '-map', '2:a:0', '-c:v', 'libx264', '-threads', '2', '-pix_fmt', 'yuv420p',
    '-color_primaries', 'bt709', '-color_trc', 'bt709', '-colorspace', 'bt709', '-c:a', 'aac', '-y', source]);
  await importVideoFile(source, name);
  await click('Add selected media');
  await waitState('audio clips 1');
  await fitTimeline();
  await client.click(await timelineClip(name));
}

async function setupSourceMarks(name, locked, playhead = 0) {
  await seedMixedAudio();
  const { path } = await saveProject(`${name}-source`);
  const envelope = JSON.parse(readDeviceFile(path));
  const [video] = envelope.data.tracks;
  envelope.data.tracks.unshift({ ...video, id: 'source-target-v2', name: 'Source Video', clips: [] });
  Object.assign(envelope.data.audio_tracks[1], { locked, clips: [] });
  await saveFixture(name, envelope);
  await waitState('clips 1');
  if (playhead) await seek(playhead);
  await click('Track Source Video');
  await click('Close Video track');
  await click('Media');
  await selectMediaCard('linked-tone.mp4');
  await waitForDecodedFirstFrame();
  await click('Close media');
}

async function sourceFrame(frame) {
  await enter('Source monitor frame', frame);
  await waitSourceFrame(frame);
}

function waitSourceFrame(frame) {
  return client.waitFor(async () => {
    const pts = Number(/source PTS (\d+) ns/.exec(await state())?.[1]);
    return Math.abs(pts - frame * 1e9 / 30) <= 2000;
  }, { description: `source monitor displays timestamp for frame ${frame}` });
}

async function chooseSourceAudio(label) {
  await click('Source audio destination');
  await click(label);
  await control(`Audio · ${label}`, 'Text');
}

async function changeSpeed(value) {
  await click('Properties');
  await click('Expand');
  await setClipProperty('Speed (%)', value);
  await click('Close inspector');
}

const timelineRows = async name => (await client.byLabel(name, { role: 'Button' }))
  .filter(row => /^Timeline start/.test(row.accessibleDescription));

async function clipPositions(name) {
  return (await timelineRows(name)).map(row => {
    const [, start, duration] = /Timeline start (\d+) frames; duration (\d+) frames/.exec(row.accessibleDescription);
    return [Number(start), Number(duration)];
  }).sort(([a], [b]) => a - b);
}

async function expectClipPositions(name, expected) {
  let positions;
  try {
    await client.waitFor(async () => {
      positions = await clipPositions(name);
      return JSON.stringify(positions) === JSON.stringify(expected);
    }, { description: `${name} reaches the edited timeline positions` });
  } catch (error) {
    if (positions === undefined) throw error;
    assert.deepEqual(positions, expected);
    throw error;
  }
}

async function timelineCommand(group, label) {
  await click(group);
  await chooseMobileCommand(label);
}

async function openRippleFixture(name, withSyncTracks = false) {
  await seedMixedAudio();
  const { path } = await saveProject(`${name}-audio`);
  const envelope = JSON.parse(readDeviceFile(path));
  const { data } = envelope;
  const [primary] = data.tracks;
  const [original] = primary.clips;
  if (withSyncTracks) {
    for (const [color, id, title] of [
      ['blue', 'sync-picture', 'Sync Picture'],
      ['green', 'standalone-picture', 'Standalone Picture'],
    ]) {
      const media = `${name}-${color}.mp4`;
      await importVideo(media, color);
      await click('Close media');
      const snapshot = await saveProject(`${name}-${color}-asset`);
      const asset = snapshot.data.assets.find(item => item.name === media);
      data.assets.push(asset);
      data.tracks.push({ ...primary, id, name: title,
        clips: [{ ...original, id: `${id}-clip`, asset_id: asset.id, source_in_pts: asset.start_pts }],
      });
    }
    data.audio_tracks[1].clips[0].placement = { kind: 'independent', start: 0, duration: 48000, source: 0 };
    await saveFixture(name, envelope);
    await waitState('clips 3');
  } else {
    await importVideo(`${name}-blue.mp4`, 'blue', 0.5);
    await click('Close media');
  }
  await fitTimeline();
  return 'linked-tone.mp4';
}

function savedPlacements(data, name) {
  const { id } = data.assets.find(asset => asset.name === name);
  return clipsOf(data).filter(clip => clip.asset_id === id)
    .map(clip => [clip.timeline_start, clip.duration]).sort(([a], [b]) => a - b);
}

async function rollSelectedCut(frame) {
  await click('Properties');
  await click('Expand');
  await setClipProperty('Roll cut (frame)', frame);
  await click('Close inspector');
}

async function makeThreeWayCut(name) {
  const incoming = await openRippleFixture(name);
  const outgoing = `${name}-blue.mp4`;
  await seek(1);
  await chooseSourceVideo(outgoing);
  return { incoming, outgoing };
}

async function chooseSourceVideo(name) {
  await click('Media');
  await selectMediaCard(name);
  await control('Source monitor frame', 'TextInput');
  await click('Close media');
}

async function dragTimeline(item, frames, pixelsPerFrame) {
  await client.drag(item, {
    x: item.absolutePosition.x + item.size.width / 2 + frames * pixelsPerFrame,
    y: item.absolutePosition.y + item.size.height / 2,
  });
}

async function openTimelineFixture(name, snap = false) {
  const seed = await openExportFixture(name, { still: hostedAndroid });
  const envelope = JSON.parse(readDeviceFile(seed));
  const [upper, lower] = envelope.data.tracks;
  const ranges = snap === 'edges' ? [[12, 44], [120, 16], [8, 20]]
    : snap ? [[12, 20], [90, 16], [8, 20]]
    : [[7, 6], [16, 6], [4, 6]];
  for (const [index, clip] of [...upper.clips, ...lower.clips].entries()) {
    const [start, length] = ranges[index];
    Object.assign(clip, { timeline_start: start, duration: length });
  }
  if (snap) envelope.data.markers = [
    { id: 'snap-move', frame: 60, name: 'Movement reference' },
    { id: 'snap-trim', frame: 72, name: 'Trim reference' },
  ];
  await saveFixture(`${name}-timeline`, envelope);
  await waitState('clips 3');
  await fitTimeline();
  const red = visualFixtureName(`${name}-red`), blue = visualFixtureName(`${name}-blue`);
  if (snap) {
    while ((await timelineClip(red)).size.width / ranges[0][1] > 5) {
      await timelineCommand('Timeline view', 'Zoom out');
    }
  }
  return { red, blue, pixels: (await timelineClip(red)).size.width / ranges[0][1] };
}

async function selectTimelinePair(red, blue) {
  await client.click(await (timelineClip(red)));
  await click('Toggle multi-select');
  await client.click(await timelineClip(blue));
  await waitState('2 selected');
}

async function nameCurrentMarker() {
  await click('Add marker');
  await timelineCommand('Marker options', 'Rename current marker');
  await enter('Marker name', 'Cutaway');
  await control('Go to Cutaway');
}

async function clipFrames(name, frames) {
  await client.waitFor(async () => (await timelineRows(name)).some(row => row.accessibleDescription.includes(`duration ${frames} frames`)),
    { description: `${name} spans ${frames} timeline frames` });
}

const dissolveRows = () => client.byLabel('Dissolve', { role: 'Groupbox' });
const waitDissolve = (start, end) => client.waitFor(async () => (await dissolveRows())
  .some(row => row.accessibleDescription.includes(`${start}–${end}`)), { description: `dissolve covers frames ${start}–${end}` });

const graphNodes = () => client.byLabel(/^Select node /, { role: 'Button', visible: false });
const graphNodeId = node => /Node id: ([^;]+)/.exec(node.accessibleDescription)?.[1];
const graphNode = id => client.waitFor(async () => (await graphNodes()).find(node => graphNodeId(node) === id),
  { description: `graph node ${id}` });

async function selectGraphNode(id) {
  if (!(await graphNodes()).some(node => graphNodeId(node) === id)) await click('Fit graph in view');
  await activate(() => graphNode(id));
}

async function addGraphNode(label, timeoutMs = 12000) {
  await click('Fit graph in view');
  const before = new Set((await graphNodes()).map(graphNodeId));
  await click('Add node');
  await field('Search nodes', label);
  await client.click(await control(`Add ${label} node`));
  await click('Close node catalog');
  await click('Fit graph in view');
  const node = await client.waitFor(async () => {
    const created = (await graphNodes()).find(item => {
      const id = graphNodeId(item);
      return id !== 'video' && id !== 'output' && !before.has(id);
    });
    if (!created && label === 'Person Matte' && (await client.byLabel('Pipeline error', { role: 'Text' })).length)
      throw Error(await state());
    return created;
  }, { timeoutMs, description: `new ${label} graph node` });
  return graphNodeId(node);
}

const addInvert = () => addGraphNode('Invert');

async function revealNodeProperty(label, role = 'TextInput') {
  const panel = await client.waitFor(async () => (await client.byId('Inspector::properties-scroll'))[0],
    { description: 'the node inspector is open' });
  const top = panel.absolutePosition.y ?? 0;
  const bottom = top + panel.size.height;
  for (let step = 0; step < 8; step++) {
    const [item] = await client.byLabel(label, { role, root: panel, visible: false });
    const center = item && (item.absolutePosition.y ?? 0) + item.size.height / 2;
    if (item && center > top + 4 && center < bottom - 4) return item;
    const delta = item ? (top + bottom) / 2 - center
      : step === 0 ? 3000 : -panel.size.height * 0.65;
    await scrollElement(panel, 0, delta);
    await delay(160);
  }
  throw Error(`Node inspector does not expose ${label}`);
}

async function tapNodeProperty(label, role = 'Button') {
  await waitForPipeline();
  const enabledItem = () => client.waitFor(async () => {
    const current = await revealNodeProperty(label, role);
    return current.accessibleEnabled !== false && current;
  }, { description: `enabled ${label}` });
  // On iOS, Slint's simulated mouse position can miss scroll-view buttons.
  // The Simulator's native touch path is exercised separately from this action.
  if (platform === 'ios' || role === 'Switch') await activate(enabledItem);
  else await client.click(await enabledItem());
}

async function selectNodeOption(label, selected) {
  // Tapping an already-selected option is idempotent. Reacquire the item
  // after a pipeline update instead of reusing its briefly disabled handle.
  await client.waitFor(async () => {
    if (await selected()) return true;
    await tapNodeProperty(label);
    return false;
  }, { description: `${label} takes effect`, intervalMs: 250 });
}

async function setNodeSwitch(label, checked) {
  await client.waitFor(async () => {
    const item = await revealNodeProperty(label, 'Switch');
    if (Boolean(item.accessibleChecked) === checked) return true;
    if (item.accessibleEnabled) await tapNodeProperty(label, 'Switch');
    return false;
  }, { description: `${label} is ${checked ? 'on' : 'off'}`, intervalMs: 250 });
}

async function gradeVersions() {
  await click('More');
  await chooseMobileCommand('Grade versions');
}

const hostedAndroid = hosted && platform === 'android';
const visualFixtureName = stem => `${stem}.${hostedAndroid ? 'png' : 'mp4'}`;
const nodeBlue = visualFixtureName('nodes-blue');

async function importVisualFixture(name, color) {
  if (!hostedAndroid) return importVideo(name, color);
  const file = join(output, name);
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `color=c=${color}:s=320x180`,
    '-frames:v', '1', '-c:v', 'png', '-threads', '1', '-y', file]);
  await importStillFile(file);
}

async function openNodeClip(name, total = 1) {
  await launch();
  await importVisualFixture(name, 'red');
  await click('Add selected media');
  await waitState('clips 1');
  if (total === 2) {
    await importVisualFixture(nodeBlue, 'blue');
    await expectColor('blue');
    await click('Add selected media');
    await waitState('clips 2');
  }
  await click('Nodes');
  await click(`Pipeline for ${name}`);
  await click('Fit graph in view');
  await expectColor('red');
}

async function monitorAction(action) {
  await click('Monitor');
  await activate(() => revealProperty('mobile_monitor_scroll', action, 'Button'));
  await click('Close Monitor');
}

async function openCorrector(name, total = 1) {
  await openNodeClip(name, total);
  await selectGraphNode('video');
  const invert = await addInvert();
  await selectGraphNode(invert);
  const corrector = await addGraphNode('Color Corrector');
  await selectGraphNode(corrector);
  return corrector;
}

const exposureLabel = 'Corrector Exposure (stops)';
const exposureInput = () => revealNodeProperty(exposureLabel);
const nodeProperty = (label, role = 'Button') => revealNodeProperty(label, role);

async function editNodeProperty(label, value) {
  await waitForPipeline();
  const input = await revealNodeProperty(label);
  await client.click(input);
  await client.setValue(input, value);
  await client.key('\n');
  await waitForPipeline();
}

async function toggleNodeCheckbox(label) {
  const checkbox = async () => nodeProperty(label, 'Checkbox');
  const current = await client.waitFor(async () => {
    const item = await checkbox();
    return item.accessibleEnabled && item;
  }, { description: `${label} can be changed` });
  const checked = !current.accessibleChecked;
  await client.activate(current);
  await waitForPipeline();
  await client.waitFor(async () => {
    const [item] = await client.byLabel(label, { role: 'Checkbox', visible: false });
    return item?.accessibleEnabled && Boolean(item.accessibleChecked) === checked;
  }, { description: `${label} commits to ${checked}` });
  await waitForPipeline();
}

async function applyCorrectorDraft() {
  let submitted = false;
  await client.waitFor(async () => {
    const drafts = await client.byLabel('Discard changes', { role: 'Button', visible: false });
    if (!drafts.length) return true;
    if (submitted) return false;
    const [apply] = await client.byLabel('Apply Color Corrector', { role: 'Button', enabled: true });
    if (!apply) return false;
    try {
      await client.activate(apply);
      submitted = true;
    } catch (error) {
      if (!/destroyed|stale/i.test(error.message)) throw error;
    }
    return false;
  }, { description: 'Color Corrector changes applied' });
  await waitForPipeline();
}

async function editExposure(value) {
  await click('Parameters');
  await editNodeProperty(exposureLabel, value);
  await applyCorrectorDraft();
  await click('Close inspector');
}

const shaderGreen = '@group(0) @binding(0) var image: texture_2d<f32>; @group(0) @binding(1) var imageSampler: sampler; @fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f { let source = textureSample(image, imageSampler, uv); return vec4f(0.0, 1.0, 0.0, 1.0); }';
const shaderGain = '@group(0) @binding(0) var image: texture_2d<f32>; @group(0) @binding(1) var imageSampler: sampler; @group(0) @binding(2) var<uniform> gain: f32; // Green level. Default 1\n@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f { let source = textureSample(image, imageSampler, uv); return vec4f(0.0, gain, 0.0, 1.0); }';
const shaderBad = '@fragment fn main( invalid WGSL';
const shaderInput = () => nodeProperty('Shader source', 'TextInput');
const greenPreview = () => expectPreviewRgb(0.5, 0.5, [0, 255, 0]);
const dimGreenPreview = () => expectRgbWhere((red, green, blue) => red < 30 && green > 35 && green < 180 && blue < 30,
  'the custom shader evaluates the authored gain in the native GPU monitor');

function clipForMedia(data, name) {
  const asset = data.assets.find(asset => asset.name === name);
  assert(asset, `Saved media ${name} exists`);
  const clips = clipsOf(data).filter(clip => clip.asset_id === asset.id);
  assert.equal(clips.length, 1, `One saved clip for ${name}`);
  return clips[0];
}

async function changeShader(code) {
  const collapsed = await client.byLabel('Expand SHADER EDITOR', { role: 'Button', visible: false });
  if (collapsed.length) await client.activate(collapsed[0]);
  const source = await shaderInput();
  assert.equal(Boolean(source.accessibleReadOnly), false);
  await client.setValue(source, code);
  await client.waitFor(async () => (await shaderInput()).accessibleValue === code,
    { description: 'editable native shader draft' });
  await click('Apply shader');
}

async function addCustomShader(name, total = 1) {
  await openNodeClip(name, total);
  const original = total === 2 ? (await saveProject(`${name}-before-shader`)).data : undefined;
  await selectGraphNode('video');
  const invert = await addInvert();
  await selectGraphNode(invert);
  const custom = await addGraphNode('Custom Shader');
  await selectGraphNode(custom);
  await click('Parameters');
  return { custom, invert, original };
}

async function applyShaderGain() {
  await changeShader(shaderGain);
  await client.waitFor(async () => (await client.byLabel(/^Input .* gain$/, { role: 'Button', visible: false }))[0],
    { description: 'compiled WGSL exposes the gain port' });
  await click('Collapse SHADER EDITOR');
  const outputSize = await client.byLabel('Collapse OUTPUT SIZE', { role: 'Button', visible: false });
  if (outputSize.length) await client.activate(outputSize[0]);
  const applyGain = async (value, expectPreview) => {
    for (let attempt = 0; ; attempt++) {
      const enabled = async () => {
        const input = await nodeProperty('Uniform gain', 'TextInput');
        return input.accessibleEnabled !== false && input;
      };
      await client.waitFor(enabled, { description: 'the gain value can be edited' });
      await editNodeProperty('Uniform gain', value);
      const [pending] = await client.byLabel('Apply uniforms', { role: 'Button', enabled: true, visible: false });
      if (pending) {
        // Return can commit the edit and remove the draft button while the
        // inspector updates. The resulting monitor still has to match below.
        try {
          await client.activate(pending);
        } catch (error) {
          if (!/destroyed|stale/i.test(error.message)) throw error;
        }
      }
      await click('Close inspector');
      try {
        await expectPreview();
        await click('Parameters');
        return;
      } catch (error) {
        if (attempt === 2 || !/Timed out waiting/.test(error.message)) throw error;
        await click('Parameters');
      }
    }
  };
  await applyGain('1', greenPreview);
  await applyGain('0.25', dimGreenPreview);
}

async function renameShader(name) {
  await client.setValue(await control('Node label', 'TextInput'), name);
  await click('Apply node label');
}

async function graphPort(label) {
  return client.waitFor(async () => (await client.byLabel(label, { role: 'Button', visible: false }))[0],
    { description: `graph port ${label}` });
}

async function portForNode(id, direction, port) {
  const name = (await graphNode(id)).accessibleLabel.slice('Select node '.length);
  return graphPort(`${direction} ${name} ${port}`);
}

async function expectRgbWhere(predicate, description) {
  await client.waitFor(async () => predicate(...await readPreviewPixel(0.5, 0.5)), { description });
}

const dimCyan = () => expectRgbWhere((r, g, b) => r < 25 && g >= 50 && g <= 160 && b >= 50 && b <= 160,
  'native color corrector dims cyan in the program monitor');

async function seedStill(color = 'red', expectedClips = 1) {
  const name = `${color}-still.png`;
  const image = join(output, name);
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `color=c=${color}:s=320x180`, '-frames:v', '1',
    '-c:v', 'png', '-threads', '1', '-y', image]);
  const still = stage(image, name);
  await click('Media');
  await click('Media actions');
  await fileAction('Import media', still, 'Import media');
  await waitState(`assets ${expectedClips}`);
  await click('Add selected media');
  await waitState(`clips ${expectedClips}`);
}

function transparentOverlay(name = 'overlay.png') {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const rgba = Buffer.alloc(160 * 90 * 4);
  for (let y = 29; y < 61; y++) {
    for (let x = 45; x < 145; x++) {
      if (x >= 115 && x < 120) continue;
      const offset = (y * 160 + x) * 4;
      rgba[offset] = 255;
      rgba[offset + 3] = x < 115 ? 255 : 128;
    }
  }
  const file = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'rawvideo', '-pix_fmt', 'rgba', '-s', '160x90', '-i', '-',
    '-frames:v', '1', '-c:v', 'png', '-threads', '1', '-y', file], { input: rgba });
  return file;
}

async function importStillFile(file, name = basename(file)) {
  const path = stage(file, name);
  await click('Media');
  await click('Media actions');
  await fileAction('Import media', path, 'Import media');
  return selectMediaCard(name);
}

async function expectColor(color) {
  await client.waitFor(async () => {
    const image = decodePng(await (color === 'black' ? signalScreenshot() : screenshot()));
    // Sample the central top half of the phone view. The monitor occupies this
    // region in both orientations, above clip thumbnails and the node catalog.
    let hits = 0;
    let samples = 0;
    for (let y = Math.round(image.height * 0.12); y < image.height * 0.45; y += 4) {
      for (let x = Math.round(image.width * 0.4); x < image.width * 0.6; x += 4) {
        const offset = (y * image.width + x) * image.channels;
        const [r, g, b] = image.pixels.subarray(offset, offset + 3);
        if (color === 'red' ? r > 210 && g < 30 && b < 30
          : color === 'blue' ? r < 30 && g < 30 && b > 210
          : color === 'black' ? r < 5 && g < 5 && b < 5 : r < 30 && g > 210 && b > 210) hits++;
        samples++;
      }
    }
    return hits > samples * 0.3;
  }, { description: `visible ${color} preview pixels` });
}

async function expectSubtitlePixels() {
  await client.waitFor(async () => {
    const preview = await control('Video preview', 'Image');
    const viewport = await client.properties(client.rootHandle);
    const image = decodePng(await screenshot());
    const scaleX = image.width / viewport.size.width;
    const scaleY = image.height / viewport.size.height;
    const x = preview.absolutePosition.x ?? 0;
    const y = preview.absolutePosition.y ?? 0;
    const left = Math.max(0, Math.round((x + preview.size.width * 0.2) * scaleX));
    const right = Math.min(image.width, Math.round((x + preview.size.width * 0.8) * scaleX));
    const top = Math.max(0, Math.round((y + preview.size.height * 0.5) * scaleY));
    const bottom = Math.min(image.height, Math.round((y + preview.size.height * 0.98) * scaleY));
    let white = 0;
    for (let y = top; y < bottom; y++) {
      for (let x = left; x < right; x++) {
        const offset = (y * image.width + x) * image.channels;
        const [r, g, b] = image.pixels.subarray(offset, offset + 3);
        if (r > 220 && g > 220 && b > 220) white++;
      }
    }
    return white > 35;
  }, { description: 'rendered subtitle glyphs on the program monitor' });
}

function cameraFixture(variable) {
  const path = process.env[variable];
  assert(path, `Provide the original camera sample with ${variable}`);
  return resolve(path);
}

function cameraPair(dji) {
  const original = cameraFixture(dji ? 'OPEN_QUARTZ_DJI_OSV_FIXTURE' : 'OPEN_QUARTZ_X4_MOTION_FIXTURE');
  const proxy = cameraFixture(dji ? 'OPEN_QUARTZ_DJI_LRF_FIXTURE' : 'OPEN_QUARTZ_X4_PROXY_FIXTURE');
  return { original, proxy, name: basename(original) };
}

async function importCameraPath(path) {
  if (!(await client.byLabel('Media actions', { role: 'Button' })).length) await click('Media');
  await click('Media actions');
  await fileAction('Import media', path, 'Import media');
}

async function cameraImport(path, name) {
  await importCameraPath(path);
  await client.waitFor(async () => {
    const current = await state();
    if (/Cannot import|No hardware MediaCodec/.test(current)) throw Error(current);
    return current.includes(`Imported ${name}`);
  }, { description: `Imported ${name}`, timeoutMs: 90_000 });
  await selectMediaCard(name, { video: true });
  await waitForDecodedFirstFrame();
}

async function unsupportedX4Original(path, name) {
  await importCameraPath(path);
  const result = await client.waitFor(async () => {
    const current = await state();
    if (platform === 'android' && current.includes('cannot hardware-decode the 3840 × 3840 X4 lens tracks'))
      return 'unsupported';
    if (current.includes('Cannot import')) throw Error(current);
    return current.includes(`Imported ${name}`) ? 'imported' : false;
  }, { description: `native X4 import or verified codec limitation for ${name}`, timeoutMs: 90_000 });
  if (result === 'unsupported') {
    await waitState('assets 0; clips 0');
    return true;
  }
  await selectMediaCard(name, { video: true });
  await waitForDecodedFirstFrame();
  return false;
}

const cameraPts = async () => Number(/source PTS (\d+) ns/.exec(await state())?.[1]);

async function seekCameraSource(frame, expectedPts) {
  const before = await cameraPts();
  await enter('Source monitor frame', frame);
  return client.waitFor(async () => {
    const pts = await cameraPts();
    if (expectedPts !== undefined) return Math.abs(pts - expectedPts) <= 2000 ? pts : false;
    return Number.isFinite(pts) && before !== pts && pts > 0 ? pts : false;
  }, { description: `camera source frame ${frame}`, timeoutMs: 30_000 });
}

async function addCameraClip() {
  await click('Add selected media');
  await waitState('assets 1; clips 1');
}

async function playCameraClip() {
  await click('Play');
  await client.waitFor(async () => {
    const current = await state();
    if (videoDecodeError.test(current) || current.includes('Current pipeline failed')) throw Error(current);
    const image = /source PTS ([1-9]\d*) ns · CPU image bytes (\d+)/.exec(current);
    return image && (!gpuOnlyVideo(current) || Number(image[2]) === 0);
  }, { description: 'camera timeline advances decoded lens pictures', timeoutMs: 30_000 });
}

async function verifyCameraDelivery(name) {
  const movie = `${directory}/${name}.mp4`;
  await beginMp4Range(movie, 0, 6);
  await waitForMp4();
  assert(statSync(downloadDeviceFile(movie, `${name}.mp4`)).size > 1000);
}

async function verifyOfflineCameraProxy(name, { audio = false } = {}) {
  const { path } = await saveProject('camera-original');
  const envelope = JSON.parse(readDeviceFile(path));
  const asset = envelope.data.assets.find(asset => asset.name === name);
  assert(asset?.panorama.camera_proxy);
  asset.path = 'missing-camera-original';
  const offline = join(output, 'camera-offline.oqvideo.json');
  writeFileSync(offline, JSON.stringify(envelope));
  await launch(stage(offline, basename(offline)));
  await waitForDecodedFirstFrame();
  await playCameraClip();
  if (audio) await client.waitFor(async () => /Audio output [1-9][0-9]*%/.test(await state()),
    { description: 'camera proxy plays the linked audio with the original offline' });
  const [pause] = await client.byLabel('Pause', { role: 'Button' });
  if (pause) await client.activate(pause);
  if (envelope.data.audio_tracks.some(track => track.clips.length)) {
    await click('Audio mixer');
    await click('Mute Audio 1');
    await click('Close Audio mixer');
  }
  await beginMp4(`${directory}/camera-offline.mp4`);
  await client.waitFor(async () => {
    const current = await state();
    return current.includes('Export failed') && current.includes(`Media offline: ${name}`)
      && !current.includes(`Audio media offline: ${name}`);
  }, { description: 'delivery requires the original camera video even without audio' });
}

const cameraSamplePoints = [0.3, 0.4, 0.5, 0.6, 0.7]
  .flatMap(y => [0.3, 0.4, 0.5, 0.6, 0.7].map(x => [x, y]));

async function cameraOrientationMatches(original, maxError) {
  const proxy = await readPreviewPixels(cameraSamplePoints, 2, 1);
  const error = original.reduce((total, pixel, i) =>
    total + pixel.slice(0, 3).reduce((sum, value, channel) => sum + Math.abs(value - proxy[i][channel]), 0), 0);
  assert(error / (original.length * 3) < maxError, `proxy framing and orientation differ by ${error / (original.length * 3)} RGB levels`);
}

function twoLensFixture(name, packed = false) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const path = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'color=red:s=64x64:r=30:d=1',
    '-f', 'lavfi', '-i', 'color=blue:s=64x64:r=30:d=1',
    ...(packed ? ['-filter_complex', '[0:v][1:v]hstack'] : ['-map', '0:v', '-map', '1:v']),
    '-c:v', 'libx264', '-threads', '2', '-f', 'mp4', '-y', path]);
  return stage(path, name);
}

const cases = [
  ['Panoramic original cannot become a one-lens media card', async () => {
    await launch();
    await importCameraPath(twoLensFixture('ordinary-two-tracks.INSV'));
    await waitState('multiple lens tracks');
    await waitState('assets 0; clips 0');
  }],
  ['Standalone proxy cannot become a packed dual-fisheye clip', async () => {
    await launch();
    await importCameraPath(twoLensFixture('standalone.LRV', true));
    await waitState('An LRV is a camera proxy');
    const orphan = join(output, 'missing-original.LRF');
    writeFileSync(orphan, Buffer.alloc(0));
    await importCameraPath(stage(orphan, basename(orphan)));
    await waitState('matching DJI OSV');
    await waitState('assets 0; clips 0');
  }],
  ['Malformed camera media leaves the normal import and timeline intact', async () => {
    await launch();
    const malformed = join(output, 'malformed.insv');
    writeFileSync(malformed, Buffer.from([0, 0, 0, 16, 0x6d, 0x6f, 0x6f, 0x76]));
    await importCameraPath(stage(malformed, basename(malformed)));
    await waitState('Cannot read camera video tracks');
    await seedStill();
    await expectPreviewRgb(0.5, 0.5, [255, 0, 0]);
    const { path } = await saveProject('after-malformed-camera-media');
    await launch(path);
    await waitState('assets 1; clips 1');
    await waitState('Frame 0 · source PTS');
    await expectPreviewRgb(0.5, 0.5, [255, 0, 0]);
  }],
  ['DJI OSV plays on its own without an LRF', async () => {
    await launch();
    const original = cameraFixture('OPEN_QUARTZ_DJI_UNPAIRED_OSV_FIXTURE');
    const name = basename(original);
    await cameraImport(stage(original, name), name);
    await addCameraClip();
    const { data } = await saveProject('unpaired-osv');
    const asset = data.assets[0];
    assert.deepEqual(asset.panorama.original_tracks, [1, 2]);
    assert.equal(asset.panorama.camera_proxy, undefined);
    await playCameraClip();
  }],
  ['DJI OSV stitches both lens tracks and switches to its camera proxy', async () => {
    await launch();
    const { original, proxy, name } = cameraPair(true);
    await cameraImport(stage(original, name), name);
    await seekCameraSource(3);
    const native = await readPreviewPixels(cameraSamplePoints, 2, 1);
    await importCameraPath(stage(proxy, basename(proxy)));
    await waitState('Camera proxy preview enabled');
    await waitState('assets 1; clips 0');
    await seekCameraSource(15);
    const pts = await seekCameraSource(3);
    await cameraOrientationMatches(native, 26);
    await addCameraClip();
    const { data } = await saveProject('matched-dji');
    const asset = data.assets[0];
    assert.deepEqual(asset.panorama.original_tracks, [1, 2]);
    const packed = asset.panorama.camera_proxy;
    assert.equal(basename(packed.path), basename(proxy));
    assert.equal(packed.left_is_first, true);
    assert(Number.isSafeInteger(packed.audio_offset_samples));
    const { fps, last_frame, source_offset_ns } = packed.timing;
    const index = Math.min(last_frame, Math.floor((Math.max(0, 100_000_000 + source_offset_ns) + 1)
      * fps.numerator / (1_000_000_000 * fps.denominator)));
    assert(Math.abs(pts - Math.round(index * 1_000_000_000 * fps.denominator / fps.numerator)) < 2000);
    await playCameraClip();
    await verifyCameraDelivery('dji-from-original');
  }],
  ['DJI LRF can be imported first and remains playable with its saved OSV offline', async () => {
    await launch();
    const { original, proxy, name } = cameraPair(true);
    stage(original, name);
    await cameraImport(stage(proxy, basename(proxy)), name);
    await waitState('Camera proxy preview enabled');
    await addCameraClip();
    await verifyOfflineCameraProxy(name, { audio: true });
  }],
  ['X4 first frame uses the two native tracks and no transcoded working file', async () => {
    await launch();
    const original = cameraFixture('OPEN_QUARTZ_X4_MOTION_FIXTURE');
    const name = basename(original);
    if (await unsupportedX4Original(stage(original, name), name)) {
      return { requiresDevice: 'HEVC hardware decode of both native 3840 × 3840 lenses',
        verified: 'unsupported original is rejected without a transcoded working file or one-lens asset' };
    }
    const imagesBeforePlacing = deviceFiles();
    await addCameraClip();
    const { path, data } = await saveProject('native-x4');
    const asset = data.assets[0];
    assert.equal(basename(asset.path), name);
    assert.equal(asset.size_bytes, statSync(original).size);
    assert.deepEqual(asset.panorama.original_tracks, [1, 2]);
    assert.deepEqual(clipsOf(data)[0].pipeline, asset.panorama.pipeline);
    assert(asset.panorama.pipeline.graph.nodes.some(node => node.data.x4PreviewAttitude));
    assert(!imagesBeforePlacing.includes('panorama-media'));
    const fps = asset.fps.numerator / asset.fps.denominator;
    const sequenceFps = data.fps.numerator / data.fps.denominator;
    if (!(await client.byLabel('Media actions', { role: 'Button' })).length) await click('Media');
    await selectMediaCard(name, { video: true });
    await seekCameraSource(4, Math.round(Math.floor(4 * fps / sequenceFps) * 1e9 / fps));
    await launch(path);
    await waitForDecodedFirstFrame();
    await playCameraClip();
  }],
  ['X4 LRV stays paired to the original, preserves orientation, and exports from the original', async () => {
    await launch();
    const { original, proxy, name } = cameraPair(false);
    const nativePath = stage(original, name);
    if (await unsupportedX4Original(nativePath, name)) {
      await cameraImport(stage(proxy, basename(proxy)), name);
      await waitState('Camera proxy preview enabled');
      await proxyAction('Toggle original / proxy preview', 'This device still requires the camera proxy for some X4 clips');
      await seekCameraSource(4);
      await addCameraClip();
      const { data } = await saveProject('x4-proxy-on-limited-hardware');
      assert.equal(basename(data.assets[0].path), name);
      assert.equal(basename(data.assets[0].panorama.camera_proxy.path), basename(proxy));
      const movie = `${directory}/x4-unsupported-original-export.mp4`;
      await beginMp4Range(movie, 0, 6);
      await client.waitFor(async () => {
        const current = await state();
        return current.includes('Export failed') && current.includes('No hardware MediaCodec accepted this video');
      }, { description: 'export attempts to decode the online original and rejects unsupported hardware' });
      assert(!deviceFileExists(movie));
      await verifyOfflineCameraProxy(name);
      return { requiresDevice: 'native X4 lens playback and successful original export require 3840 × 3840 hardware decode',
        verified: 'matching LRV imports on hardware, stays paired and plays offline; delivery rejects an unsupported or missing original' };
    }
    await seekCameraSource(3);
    const native = await readPreviewPixels(cameraSamplePoints, 2, 1);
    await importCameraPath(stage(proxy, basename(proxy)));
    await waitState('Camera proxy preview enabled');
    await seekCameraSource(6);
    await seekCameraSource(3);
    await cameraOrientationMatches(native, 32);
    await proxyAction('Toggle original / proxy preview', 'Original preview enabled');
    await proxyAction('Toggle original / proxy preview', 'Proxy preview enabled');
    await addCameraClip();
    await verifyCameraDelivery('x4-from-original');
    await launch();
    await cameraImport(`${directory}/${basename(proxy)}`, name);
    await waitState('Camera proxy preview enabled');
    await addCameraClip();
    await verifyOfflineCameraProxy(name);
  }],
  ['X4 projection controls and monitor drag save typed values', async () => {
    let name;
    const parameterProject = process.env.VIDEO_EDITOR_X4_PARAMETER_PROJECT;
    if (parameterProject) {
      const envelope = JSON.parse(readFileSync(resolve(parameterProject), 'utf8'));
      const clip = clipsOf(envelope.data)[0];
      const asset = envelope.data.assets.find(asset => asset.id === clip.asset_id);
      assert(asset?.panorama.camera_proxy, 'The supplied X4 parameter project should have a paired LRV');
      const proxy = cameraFixture(process.env.VIDEO_EDITOR_X4_PARAMETER_PROXY
        ? 'VIDEO_EDITOR_X4_PARAMETER_PROXY' : 'OPEN_QUARTZ_X4_PROXY_FIXTURE');
      asset.panorama.camera_proxy.path = basename(stage(proxy, basename(proxy)));
      asset.panorama.camera_proxy.fingerprint = createHash('sha256').update(readFileSync(proxy)).digest('hex');
      asset.path = 'missing-camera-original.insv';
      name = asset.name;
      const portable = join(output, 'x4-parameter-proxy-project.oqvideo.json');
      writeFileSync(portable, JSON.stringify(envelope));
      await launch(stage(portable, basename(portable)), { portrait: true });
      await waitForDecodedFirstFrame();
    } else {
      await launch(undefined, { portrait: true });
      const original = cameraFixture('OPEN_QUARTZ_X4_MOTION_FIXTURE');
      name = basename(original);
      if (platform === 'android' && process.env.OPEN_QUARTZ_X4_PROXY_FIXTURE) {
        const proxy = cameraFixture('OPEN_QUARTZ_X4_PROXY_FIXTURE');
        stage(proxy, basename(proxy));
      }
      await cameraImport(stage(original, name), name);
      await addCameraClip();
    }
    const readNode = data => clipsOf(data)[0].pipeline.graph.nodes.find(node => node.data.shaderCode?.startsWith('// OpenQuartz X4 calibrated preview'));
    const baseline = readNode((await saveProject('x4-parameters-before')).data);
    assert(baseline?.data.x4PreviewAttitude);
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await selectGraphNode(baseline.id);
    await click('Parameters');
    await selectNodeOption('Projection Perspective', async () =>
      (await client.byLabel('Horizontal field of view', { role: 'TextInput', visible: false })).length > 0);
    await waitForPipeline();
    await editNodeProperty('Horizontal field of view', 75);
    await setNodeSwitch('Heading lock', true);
    await setNodeSwitch('Horizon lock', true);
    await waitForPipeline();
    await click('Close inspector');
    const orbit = await control('Drag panorama to reframe', 'Button');
    await client.drag(orbit, { x: orbit.absolutePosition.x + orbit.size.width * .36,
      y: orbit.absolutePosition.y + orbit.size.height * .6 });
    await waitForPipeline();
    const { path, data } = await saveProject('x4-parameters-after');
    const uniforms = readNode(data).data.uniforms;
    assert.equal(uniforms.Perspective, 1);
    assert.equal(uniforms.Horizontal_FOV, 75);
    assert.equal(uniforms.Heading_Lock, true);
    assert.equal(uniforms.Horizon_Lock, true);
    assert.notEqual(uniforms.Yaw, baseline.data.uniforms.Yaw);
    assert.notEqual(uniforms.Pitch, baseline.data.uniforms.Pitch);
    await launch(path);
    await waitForDecodedFirstFrame();
    assert.deepEqual(readNode((await saveProject('x4-parameters-reopened')).data).data.uniforms, uniforms);
  }],
  ['Empty native window', async () => {
    await launch();
    await waitState('assets 0; clips 0');
    await click('Delivery');
    await click('Export MP4');
    await waitState('Add media to the timeline before exporting');
    if (platform === 'android') {
      const originalRotation = adb('shell', 'cmd', 'window', 'user-rotation').split(/\s+/);
      assert(['free', 'lock'].includes(originalRotation[0]), 'Android rotation mode is observable');
      try {
        adb('shell', 'cmd', 'window', 'user-rotation', 'lock', '1');
        await launch(undefined, { automaticWorkspace: true });
        await waitState('assets 0; clips 0');
        const divider = await control('Resize timeline');
        const before = divider.absolutePosition.y;
        await client.drag(divider, {
          x: divider.absolutePosition.x + divider.size.width / 2,
          y: before + divider.size.height / 2 - 48,
        });
        await client.waitFor(async () => (await control('Resize timeline')).absolutePosition.y < before - 3,
          { description: 'landscape timeline grows when its divider is dragged up' });
        assert((await control('Video preview', 'Image')).size.height >= 70,
          'the compact landscape monitor still has space for the preview and scope');
        const panel = await control('Toggle media panel');
        await client.click(panel);
        const mediaShown = (await client.byLabel('Search media', { role: 'TextInput' })).length;
        await click('Toggle media panel');
        await client.waitFor(async () => (await client.byLabel('Search media', { role: 'TextInput' })).length !== mediaShown,
          { description: 'the landscape media panel can be toggled without leaving Edit' });
        await click('EXPORT');
        await click('Export MP4');
        await waitState('Add media to the timeline before exporting');
        if (!(await client.byLabel('Search media', { role: 'TextInput' })).length) {
          await click('Toggle media panel');
        }
        const name = 'wide-workspace.mp4';
        await fileAction('IMPORT', stage(videoFixture(name, 'red'), name), 'Import media');
        await selectMediaCard(name, { video: true });
        await click('ADD CLIP');
        await waitState('clips 1');
        await click('FIT TIMELINE');
        await client.click(await timelineClip(name));
        if (!(await client.byLabel('Time', { role: 'Button' })).length) {
          await click('Toggle inspector panel');
        }
        await revealProperty('clip_properties', 'Timeline start');
        await activate(() => control(/^Options for /));
        await control('Lock track');
        await click('Close Video track');
        await client.waitFor(async () => (await state()).includes('Frame 0 · source PTS'), {
          description: 'the wide workspace keeps the selected picture while opening track controls',
        });
        await click('Toggle multi-select');
        await click('Toggle multi-select');
        await timelineCommand('Trim tools', 'Slip');
        assert.equal((await control('Trim tools')).accessibleDescription, 'Slip');
        await click('Color scopes');
        await click('RGB histogram');
        const scope = await control('Color scope plot', 'Image');
        assert(scope.size.height >= 32, 'short landscape keeps a readable plot beside its controls');
        await click('NEXT');
        await waitState('playhead 1 frames');
        adb('shell', 'cmd', 'window', 'user-rotation', 'lock', '0');
        await client.waitFor(async () => {
          const { size } = await client.windowProperties();
          return size.height > size.width;
        }, { description: 'Android resizes this running editor to portrait' });
        await control('Edit');
        await waitState('playhead 1 frames');
        assert.equal((await control('Trim tools')).accessibleDescription, 'Slip');
        await control('Color scope plot', 'Image');
        await click('Close scopes');
        await control('Timeline start', 'TextInput');
        await click('Close inspector');
        await timelineCommand('Trim tools', 'Move clips');
        if (!(await client.byLabel('Search media', { role: 'TextInput' })).length) await click('Media');
        await control('Search media', 'TextInput');
        await expectColor('red');
        await click('Close media');
        await click('Properties');
        await control('Timeline start', 'TextInput');
        adb('shell', 'cmd', 'window', 'user-rotation', 'lock', '1');
        await client.waitFor(async () => {
          const { size } = await client.windowProperties();
          return size.width > size.height;
        }, { description: 'Android resizes the same editor back to landscape' });
        await activate(() => control('Resize timeline'));
        await waitState('playhead 1 frames');
        await revealProperty('clip_properties', 'Timeline start');
        await client.waitFor(async () => {
          const [r, g, b] = await readPreviewSignal(0.5, 0.5);
          return r > 210 && g < 30 && b < 30;
        }, { description: 'the fitted landscape monitor still presents the red frame' });
      } catch (error) {
        await client.tree({ path: join(output, 'rotation-failure.json') }).catch(() => {});
        await client.screenshot(join(output, 'rotation-failure.png')).catch(() => {});
        throw error;
      } finally {
        adb('shell', 'cmd', 'window', 'user-rotation', ...originalRotation);
      }
    }
  }],
  ['Mobile workspace edits and exports through the native editor', async () => {
    await launch(undefined, { portrait: true });
    const window = () => client.windowProperties();
    await client.waitFor(async () => {
      const { size } = await window();
      return size.height > size.width;
    }, { description: 'portrait native editor window' });
    const portrait = (await client.properties(client.rootHandle)).size;
    const tabs = await client.byLabel(/^(Media|Edit|Nodes|Audio|Settings)$/, { role: 'Button' });
    assert.deepEqual(tabs.map(tab => tab.accessibleLabel), ['Media', 'Edit', 'Nodes']);
    await click('Media');
    await control('Media actions');
    const clipToolLabels = /^(Add|Split|Properties|Delete clip|Delete options)$/;
    assert.deepEqual(await client.byLabel(clipToolLabels, { role: 'Button' }), []);
    await click('Edit');
    const [scope, fit, track, clipTools] = await Promise.all([
      control('Color scopes'), control('Fit timeline'), control('Add video track'),
      client.byLabel(clipToolLabels, { role: 'Button' }),
    ]);
    assert.deepEqual(clipTools.map(tool => tool.accessibleLabel),
      ['Add', 'Split', 'Properties', 'Delete clip', 'Delete options']);
    assert(scope.absolutePosition.y < fit.absolutePosition.y);
    assert(fit.absolutePosition.y < track.absolutePosition.y);
    assert(track.absolutePosition.y < clipTools[0].absolutePosition.y);
    await click('Timeline view');
    const [zoomIn, zoomOut, overview, priority] = await Promise.all(
      ['Zoom in', 'Zoom out', 'Toggle sequence overview', 'Toggle timeline priority'].map(label => control(label)));
    assert(zoomIn.absolutePosition.x < zoomOut.absolutePosition.x &&
      zoomOut.absolutePosition.x < overview.absolutePosition.x);
    assert.equal(zoomIn.absolutePosition.y, overview.absolutePosition.y);
    assert(priority.absolutePosition.y > overview.absolutePosition.y);
    await click('Close Timeline view');
    await timelineCommand('Trim tools', 'Slip');
    assert.equal((await control('Trim tools')).accessibleDescription, 'Slip');
    await timelineCommand('Trim tools', 'Move clips');
    assert.equal((await control('Trim tools')).accessibleDescription, 'Move clips');
    await click('Project menu');
    await chooseMobileCommand('Session status');
    await click('Close Session status');
    const video = await control('Video preview', 'Image');
    assert(Math.abs(video.size.height - Math.min(video.size.width * 9 / 16, portrait.height / 2)) < 3);
    const name = 'mobile-workspace-red.mp4';
    await importVideo(name, 'red');
    await click('Add selected media');
    await waitState('clips 1');
    await click('Edit');
    await fitTimeline();
    await expectColor('red');
    await client.click(await timelineClip(name));
    await click('Properties');
    await control('Timeline start', 'TextInput');
    await click('Transform');
    await control('Scale', 'TextInput');
    await click('Color scopes');
    await click('RGB histogram');
    await control('Scale', 'TextInput');
    await click('Close scopes');
    await click('Toggle transform handles');
    await control('Resize bottom right');
    await control('Scale', 'TextInput');
    await click('Toggle transform handles');
    await click('Close inspector');
    await click('Next frame');
    await waitState('playhead 1 frames');
    await click('Split');
    await waitState('clips 2');
    await click('Undo');
    await waitState('clips 1');
    await click('Nodes');
    await control('Parameters');
    await click('Edit');
    await click('Fullscreen preview');
    const fullscreen = await control('Fullscreen video preview', 'Image');
    assert(fullscreen.size.height > video.size.height);
    await client.waitFor(async () => {
      const { size } = await window();
      return size.width > size.height;
    }, { timeoutMs: 30_000, description: 'landscape fullscreen review' });
    await click('Next frame in fullscreen');
    await click('Exit fullscreen');
    await waitState('playhead 2 frames');
    await client.waitFor(async () => {
      const { size } = await window();
      return size.height > size.width;
    }, { description: 'portrait navigation restores after fullscreen review' });
    await click('Sequence settings');
    await field('Sequence width', '180');
    await field('Sequence height', '320');
    await click('Apply settings');
    await client.waitFor(async () => {
      const frame = await control('Video preview', 'Image');
      return frame.size.height > video.size.height && frame.size.height <= portrait.height / 2 + 2;
    }, { description: 'the vertical program grows within its half-height cap' });
    await click('Add video track');
    await seedWav('mobile-workspace-audio.wav', { seconds: 1, hz: 440 });
    await click('Edit');
    await click('Audio mixer');
    await control(/^Mute Audio /);
    await click('Close Audio mixer');
    const destination = `${directory}/mobile-workspace-portrait.mp4`;
    await beginMp4Range(destination, 0, 3);
    await waitForMp4();
    const frames = decodeRgb(destination, 3, 180, 320);
    assert(frames.every(frame => matchesRgb(framePixel(frame, 90, 160, 180), [255, 0, 0])));
    const { data } = await saveProject('native-mobile-workspace');
    assert.equal(data.tracks.length, 2);
    assert.equal(data.audio_tracks.flatMap(track => track.clips).length, 1);
  }],
  ['Frameless window controls follow configuration and maximize/restore', async () => {
    await launch();
    await importVideo('mobile-fullscreen-red.mp4', 'red');
    await click('Add selected media');
    await waitState('clips 1');
    await seek(17);
    const before = await control('Video preview', 'Image');
    for (const label of ['Close window', 'Minimize window', 'Maximize window']) {
      assert.equal((await client.byLabel(label, { role: 'Button' })).length, 0);
    }
    await click('Fullscreen preview');
    const fullscreen = await control('Fullscreen video preview', 'Image');
    assert(fullscreen.size.height > before.size.height);
    await waitState('playhead 17 frames');
    await client.click(await control('Toggle playback controls'));
    assert.equal((await client.byLabel('Exit fullscreen', { role: 'Button' })).length, 0);
    await client.click(await control('Toggle playback controls'));
    await click('Exit fullscreen');
    await client.waitFor(async () => Math.abs((await control('Video preview', 'Image')).size.height - before.size.height) < 2,
      { description: 'fullscreen exit restores the editor geometry' });
    await waitState('playhead 17 frames');
    await expectColor('red');
  }],
  ['Recover an unsaved edit after killing the native editor', async () => {
    await launch();
    await waitState('clips 0');
    await click('Add');
    await click('Add title');
    await waitState('clips 1');
    await waitState('Recovery snapshot saved');
    if (iosDevice) {
      // The next launch force-terminates the process without a graceful shutdown.
    } else if (platform === 'ios') simctl('terminate', device, id);
    else adb('shell', 'am', 'force-stop', id);
    await launch();
    await waitState('clips 0');
    await click('Project menu');
    await click('Recover autosave');
    await waitState('Recovered an editable copy');
    await waitState('clips 1');
    const saved = `${directory}/recovered.oqvideo.json`;
    await click('Project menu');
    await fileAction('Save project as', saved, 'Save project');
    await waitState('Project saved');
    const clips = projectData(saved).tracks.flatMap(track => track.clips);
    assert.deepEqual(clips.map(clip => [clip.timeline_start, clip.duration]), [[0, 90]]);
    await launch(saved);
    await waitState('clips 1');
    await click('Project menu');
    assert.equal(Boolean((await control('Recover autosave')).accessibleEnabled), false);
  }],
  ['Open the previous saved version as a copy and discard a separate autosave', async () => {
    await launch();
    await click('Add');
    await click('Add title');
    await waitState('clips 1');
    const { path } = await saveProject('recover-history');
    await click('Add');
    await click('Add title');
    await waitState('clips 2');
    await click('Project menu');
    await click('Save project');
    await waitState('Project saved');
    await click('Project menu');
    await click('Previous version');
    await waitState('Recovered an editable copy');
    await waitState('clips 1');
    assert.equal(clipsOf(projectData(path)).length, 2);
    await waitState('Recovery snapshot saved');
    if (platform === 'android') adb('shell', 'am', 'force-stop', id);
    else if (!iosDevice) simctl('terminate', device, id);
    await launch(path);
    await waitState('clips 2');
    await click('Project menu');
    await click('Discard autosave');
    await waitState('Recovery snapshot discarded');
    await click('Project menu');
    for (const label of ['Recover autosave', 'Discard autosave']) {
      assert.equal(Boolean((await control(label)).accessibleEnabled), false);
    }
    assert.equal(clipsOf(projectData(path)).length, 2);
    await waitState('clips 2');
  }],
  ['Sequence settings', async () => {
    await launch();
    await click('Sequence settings');
    for (const [label, value] of [['Sequence width', '640'], ['Sequence height', '360'], ['FPS numerator', '30'], ['FPS denominator', '1']]) {
      await field(label, value);
    }
    await click('Apply settings');
    await click('Sequence settings');
    for (const [label, value] of [['Sequence width', '640'], ['Sequence height', '360'], ['FPS numerator', '30'], ['FPS denominator', '1']]) {
      assert.equal((await control(label, 'TextInput')).accessibleValue, value);
    }
  }],
  ['Track a translating clip mask and verify the monitor', () => verifyTrackedMask(false)],
  ['Track a translating clip mask and retain the animated result in export', () => verifyTrackedMask(true)],
  ['Import, play and reopen an independent PCM clip', async () => {
    await launch();
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const name = 'standalone-tone.wav';
    const local = join(output, name);
    execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'sine=frequency=880:sample_rate=44100:duration=5',
      '-c:a', 'pcm_s16le', '-y', local]);
    const path = stage(local, name);
    await click('Media');
    await click('Media actions');
    await fileAction('Import media', path, 'Import media');
    await waitState('assets 1');
    await click('Add selected media');
    await waitState('audio clips 1');
    const timeline = await client.find({ id: 'EditorWindow::timeline_scroll' });
    await client.value('dispatch_pointer_scroll', {
      windowHandle: client.windowId, deltaX: 0, deltaY: -170,
      position: { x: timeline.absolutePosition.x + 100, y: timeline.absolutePosition.y + 50 },
    });
    await control(`Waveform ${name}`, 'Image');
    await click('Play');
    await client.waitFor(async () => {
      const current = await state();
      return /Audio output [1-9]\d*%/.test(current) && /playhead [1-9]\d* frames/.test(current);
    }, { description: 'Device audio is audible and drives the playhead' });
    await click('Pause');
    await client.waitFor(async () => !(await state()).includes('Audio output'),
      { description: 'Pause stops the device audio output' });
    const saved = await saveProject('standalone-audio');
    assert.equal(saved.data.assets[0].audio.rate, 44100);
    assert.equal(saved.data.audio_tracks[0].clips[0].placement.duration, 240000);
    await launch(saved.path);
    await waitState('audio clips 1');
  }],
  ['Play and pause hardware video with linked AAC audio', async () => {
    await launch();
    const name = 'linked-preview.mp4';
    await seedLinkedVideo(name);
    const clip = await client.waitFor(async () => (await client.byLabel(`Audio clip ${name}`,
      { role: 'Button', visible: false })).find(row => row.accessibleDescription?.includes('linked video')),
    { description: 'AAC clip linked to the hardware decoded video' });
    assert(clip);
    await click('Play');
    await client.waitFor(async () => {
      const current = await state();
      return /Audio output [1-9]\d*%/.test(current) && /playhead [1-9]\d* frames/.test(current);
    }, { description: 'Linked audio and video advance together' });
    await click('Pause');
    await client.waitFor(async () => !(await state()).includes('Audio output'), { description: 'Pause stops linked audio' });
    await expectColor('red');
    const saved = await saveProject('linked-preview');
    assert.equal(saved.data.assets[0].audio.codec, 'aac');
    assert.equal(saved.data.audio_tracks[0].clips[0].placement.kind, 'linked');
  }],
  ['Import PQ and HLG and inspect the hardware tone-mapped monitor', async () => {
    await launch();
    const pq = 'pq-neutral.mp4', hlg = 'hlg-neutral.mp4';
    await importVideoFile(hdrFixture(pq, 'smpte2084'), pq);
    assert.match((await selectMediaCard(pq)).accessibleDescription, /BT.2020 PQ · 10-bit/);
    await expectNeutral(140, 157);
    await click('Add selected media');
    await waitState('clips 1');
    await expectNeutral(140, 157);
    await importVideoFile(hdrFixture(hlg, 'arib-std-b67'), hlg);
    assert.match((await selectMediaCard(hlg)).accessibleDescription, /BT.2020 HLG · 10-bit/);
    await expectNeutral(114, 132);
    const { path, data } = await saveProject('native-hdr-interpretation');
    assert.deepEqual(data.assets.map(asset => asset.hdr_transfer), ['pq', 'hlg']);
    await launch(path);
    await waitState('clips 1');
    await expectNeutral(140, 157);
  }],
  ['Export PQ highlights as independently decoded HDR10 Main10 with mastering metadata', async () => {
    await prepareHdrPicture('pq-highlights', 'smpte2084');
    await client.waitFor(async () => {
      const dark = await readPreviewPixel(100 / 320, 0.5);
      const light = await readPreviewPixel(220 / 320, 0.5);
      return dark[0] + 35 < light[0];
    }, { description: 'the hardware decoder preserves the spatial split between PQ highlight levels' });
    const path = `${directory}/main10-pq.mp4`;
    await beginProfileExport(path, 5, 1);
    await waitForMp4();
    const { file, pixels } = decodeHdr(path, 5, 'smpte2084');
    assertHdrLuma(pixels, 5, code => code);
    const container = readFileSync(file);
    const mdcv = container.indexOf(Buffer.from('mdcv'));
    assert(mdcv > 4 && container.readUInt32BE(mdcv - 4) === 32, 'explicit HDR mastering display box');
    assert.equal(container.readUInt32BE(mdcv + 20), 10_000_000);
  }],
  ['Composite two overlapping video tracks into a linear-light HDR10 export', async () => {
    await prepareHdrPicture('pq-overlap', 'smpte2084');
    const { path: seed } = await saveProject('pq-overlap-seed');
    const fixture = JSON.parse(readDeviceFile(seed));
    const [base] = fixture.data.tracks;
    const top = structuredClone(base);
    top.id += '-top';
    top.name = 'Upper grade';
    top.clips[0].id += '-top';
    top.clips[0].transform.opacity = 0.5;
    base.clips[0].transform.exposure = -1;
    fixture.data.tracks.unshift(top);
    await saveFixture('pq-overlap-stacked', fixture);
    await waitState('clips 2');
    const path = `${directory}/main10-linear-composite.mp4`;
    await beginProfileExport(path, 3, 1);
    await waitForMp4();
    const { pixels } = decodeHdr(path, 3, 'smpte2084');
    assertHdrLuma(pixels, 3, code => {
      const m1 = 2610 / 16384, m2 = 2523 / 32;
      const c1 = 3424 / 4096, c2 = 2413 / 128, c3 = 2392 / 128;
      const signal = ((code - 64) / 876) ** (1 / m2);
      const power = (((Math.max(signal - c1, 0) / (c2 - c3 * signal)) ** (1 / m1)) * 0.75) ** m1;
      return 64 + 876 * ((c1 + c2 * power) / (1 + c3 * power)) ** m2;
    });
  }],
  ['Deliver BT.2020 HLG Main10 with independently verified signal levels', async () => {
    await prepareHdrPicture('hlg-highlights', 'arib-std-b67');
    const path = `${directory}/main10-hlg.mp4`;
    await beginProfileExport(path, 4, 2);
    await waitForMp4();
    const { pixels } = decodeHdr(path, 4, 'arib-std-b67');
    assertHdrLuma(pixels, 4, code => code);
  }],
  ['Deliver SDR, HDR10 and HLG MP4 with linked AAC audio', async () => {
    await launch();
    await click('Sequence settings');
    await field('Sequence width', '320');
    await field('Sequence height', '180');
    await click('Apply settings');
    await seedLinkedVideo('delivery-all-profiles.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    for (const [name, index, transfer, frames] of [
      ['sdr', 0, 'bt709', 40], ['hdr10', 1, 'smpte2084', 6], ['hlg', 2, 'arib-std-b67', 6],
    ]) {
      const path = `${directory}/linked-${name}.mp4`;
      await beginProfileExport(path, frames, index);
      await waitForMp4();
      let file;
      if (index === 0) {
        decodeRgb(path, frames);
        file = join(output, basename(path));
      } else {
        ({ file } = decodeHdr(path, frames, transfer));
      }
      const probe = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-t', '0', '-f', 'null', '-'], { encoding: 'utf8' });
      assert.equal(probe.status, 0, probe.stderr);
      assert.match(probe.stderr, /Audio: aac/);
      if (index === 0) assert.match(probe.stderr, /Video: h264.*bt709/);
      if (index === 1) assert(readFileSync(file).includes(Buffer.from('mdcv')));
      assert(toneAmplitude(decodeStereo(file), 0.04, 440, 2400) > 0.04);
    }
    const destination = `${directory}/cancelled-profiles.mp4`;
    await beginProfileExport(destination, 90, 2);
    await waitState('Exporting MP4');
    await click('Delivery');
    await click('Cancel export');
    await waitState('Export cancelled');
    assert(!deviceFileExists(destination));
    assert(!deviceFiles().some(name => name.startsWith('.oq-export-')));
  }],
  ['Switch a sequence to managed color and apply exposure before the SDR view', async () => {
    await prepareHdrPicture('managed-exposure-pq', 'smpte2084');
    await client.click(await timelineClip('managed-exposure-pq.mp4'));
    const check = (minimum, maximum) => client.waitFor(async () => {
      const [r, g, b] = await readPreviewSignal(0.43, 0.5);
      const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
      return luma >= minimum && luma <= maximum && luma;
    }, { description: `managed exposure produces display level ${minimum.toFixed(1)}–${maximum.toFixed(1)}` });
    // The emulator's 8-bit AVC PQ decoder differs between ARM and x86.
    // Anchor exposure to the decoded chart and measure the two color paths.
    const reference = hostedAndroid ? await check(110, 165) : undefined;
    await openTransform();
    await setClipProperty('Exposure (EV)', -1);
    await click('Close inspector');
    const unmanaged = hostedAndroid
      ? await check(reference / 2 - 4, reference / 2 + 4)
      : await check(68, 81);
    await click('Sequence settings');
    await client.click(await control('Managed color · ACEScg', 'Checkbox'));
    await click('Cancel');
    const managed = hostedAndroid ? await check(unmanaged * 1.25, reference) : await check(115, 133);
    const checkUnmanaged = () => hostedAndroid ? check(unmanaged - 3, unmanaged + 3) : check(68, 81);
    const checkManaged = () => hostedAndroid ? check(managed - 3, managed + 3) : check(115, 133);
    await click('Undo');
    await checkUnmanaged();
    await click('Redo');
    await checkManaged();
    const { path, data } = await saveProject('managed-hdr-view');
    assert.equal(data.managed_color, true);
    assert.equal(clipsOf(data)[0].transform.exposure, -1);
    await launch(path);
    await waitState('clips 1');
    await checkManaged();
  }],
  ['Generate a proxy for reordered VFR footage with a nonzero origin', async () => {
    await launch();
    const source = join(root, 'tests/fixtures/source-time.mp4');
    await importVideoFile(source, 'source-time.mp4');
    await proxyAction('Prepare proxy', 'Proxy ready');
    const [proxy] = proxyFiles();
    assert(proxy);
    const file = downloadDeviceFile(join(proxyDirectory(), proxy), 'vfr-proxy.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const timestamps = path => {
      const decode = spawnSync(ffmpeg, ['-hide_banner', '-copyts', '-i', path, '-vf', 'showinfo',
        '-vsync', '0', '-f', 'null', '-'], { encoding: 'utf8' });
      assert.equal(decode.status, 0, decode.stderr);
      return Array.from(decode.stderr.matchAll(/\bn:\s*\d+\s+pts:\s*\d+\s+pts_time:([\d.]+)/g),
        match => Math.round(Number(match[1]) * 1_000_000));
    };
    const original = timestamps(source);
    assert.equal(original.length, 34);
    assert.equal(original[0], 2_000_000);
    assert(original.some((time, index) => time - original[index - 1] === 200_000));
    assert.deepEqual(timestamps(file), original.map(time => time - original[0]));
    await proxyAction('Toggle original / proxy preview', 'Proxy preview enabled');
    await click('Add selected media');
    await waitState('clips 1');
    await seek(3);
    await waitState('source PTS 100000000 ns');
    await proxyAction('Toggle original / proxy preview', 'Original preview enabled');
    await click('Close media');
    await saveProject('native-vfr-proxy');
  }],
  ['Reuse the verified proxy after reopening and cancel a proxy batch', async () => {
    const name = 'cached-source-time.mp4';
    const source = join(root, 'tests/fixtures/source-time.mp4');
    await launch();
    await importVideoFile(source, name);
    await proxyAction('Prepare proxy', 'Proxy ready');
    const original = proxyFiles();
    assert(original.length > 0);
    await click('Add selected media');
    await waitState('clips 1');
    const { path } = await saveProject('cached-vfr-proxy');
    await launch(path);
    await waitState('clips 1');
    await click('Media');
    await selectMediaCard(name);
    await proxyAction('Prepare proxy', 'Proxy ready');
    assert.deepEqual(proxyFiles(), original);
    await cancelProxyBatch('reopened-proxy-batch', 12);
    await saveProject('reopened-proxy-batch');
  }],
  ['Batch import deduplicates files and prepares one verified proxy per asset', async () => {
    await launch();
    const blue = stage(videoFixture('batch-blue.mp4', 'blue', 2), 'batch-blue.mp4');
    const red = stage(videoFixture('batch-red.mp4', 'red', 2), 'batch-red.mp4');
    const invalid = join(output, 'batch-invalid.mp4');
    writeFileSync(invalid, 'Invalid media fixture');
    await importProxyBatch([blue, red, blue, stage(invalid, basename(invalid))]);
    await client.waitFor(async () => {
      const current = await state();
      if (current.includes('Imported 2 · 1 duplicates · 1 failed')) return true;
      if (/Imported \d+ · \d+ duplicates · \d+ failed/.test(current)) throw Error(current);
      return false;
    }, { description: 'the batch imports two videos and reports the duplicate and unreadable file' });
    await waitState('assets 2');
    await click('Close media');
    await click('Undo');
    await waitState('assets 0');
    await click('Redo');
    await waitState('assets 2');
    await proxyAction('Prepare all proxies', 'Proxy batch complete · 2 of 2 ready');
    assert(proxyFiles().length >= 2);
    await click('Close media');
    const { data } = await saveProject('batch-proxy-assets');
    assert.equal(data.assets.length, 2);
  }],
  ['Cancel a proxy batch while preserving the usable originals and cached work', async () => {
    await prepareProxyFixture('batch-cancel-cached.mp4');
    await cancelProxyBatch('batch-cancel-new', 15);
    await saveProject('batch-cancel-preserved');
  }],
  ['Preview from a verified 360p proxy while export requires the original media', async () => {
    const name = 'proxy-high-resolution.mp4';
    const { data } = await prepareProxyFixture(name, '1280x720', 2);
    const asset = data.assets.find(item => item.name === name);
    assert.equal(asset.width, 1280);
    await click('Media');
    await selectMediaCard(name);
    await proxyAction('Toggle original / proxy preview', 'Proxy preview enabled');
    const key = createHash('sha256').update(`oq-mobile-preview-360p-v1:${asset.fingerprint}`).digest('hex');
    const file = downloadDeviceFile(join(proxyDirectory(), `${key}.mp4`), 'verified-360p.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const probe = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-t', '0', '-f', 'null', '-'], { encoding: 'utf8' });
    assert.equal(probe.status, 0, probe.stderr);
    assert.match(probe.stderr, /Video: h264[^\n]*640x360/);
    await click('Close media');
    const corrupt = join(output, 'original-proxy-decoy.mp4');
    writeFileSync(corrupt, 'Original is unavailable to the decoder');
    stage(corrupt, name);
    try {
      await seek(27);
      await waitState('Frame 27 · source PTS 900000000 ns');
      await expectColor('blue');
      await click('Play');
      await waitState('Frame 59 ');
      await expectColor('blue');
      const failed = `${directory}/proxy-missing-original.mp4`;
      await beginMp4Range(failed, 1, 4);
      await waitState('Export failed');
      assert(!deviceFileExists(failed));
    } finally {
      stage(join(output, name), name);
    }
    const good = `${directory}/original-with-proxy-mode.mp4`;
    await beginMp4Range(good, 1, 4);
    await waitForMp4();
    assert(deviceFileExists(good));
    await proxyAction('Toggle original / proxy preview', 'Original preview enabled');
    await expectColor('blue');
  }],
  ['Reuse a cached proxy after reopening and cancel an unrelated preparation', async () => {
    const name = 'proxy-reopened.mp4';
    const { path } = await prepareProxyFixture(name);
    const previous = proxyFiles();
    await launch(path);
    await waitState('clips 1');
    await click('Media');
    await selectMediaCard(name);
    await proxyAction('Prepare proxy', 'Proxy ready');
    assert.deepEqual(proxyFiles(), previous);
    await importVideo('proxy-single-long.mp4', 'red', 14, '1920x1080');
    await proxyAction('Prepare proxy');
    await proxyAction('Cancel proxy', 'Proxy cancelled');
    assert.deepEqual(proxyFiles(), previous);
    assert(!deviceFiles(proxyDirectory()).some(name => name.startsWith('.building')));
    await click('Close media');
    await saveProject('cancel-single-proxy');
  }],
  ['Seek and play through the last cut of an eight-minute proxy project', async () => {
    const name = 'proxy-many-cuts-blue.mp4';
    const { path } = await prepareProxyFixture(name);
    const model = JSON.parse(readDeviceFile(path));
    const [track] = model.data.tracks;
    const [clip] = track.clips;
    track.clips = Array.from({ length: 160 }, (_, index) => ({
      ...clip, id: `proxy-stress-${index}`, timeline_start: index * 90, duration: 90,
    }));
    model.data.markers = [{ id: 'proxy-last', frame: 14397, name: 'Last proxy frames' }];
    const seed = 'proxy-many-cuts.oqvideo.json';
    const file = join(output, seed);
    writeFileSync(file, JSON.stringify(model));
    await launch(stage(file, seed));
    await waitState('clips 160');
    await click('Media');
    await selectMediaCard(name);
    await proxyAction('Prepare proxy', 'Proxy ready');
    await proxyAction('Toggle original / proxy preview', 'Proxy preview enabled');
    await click('Close media');
    await fitTimeline();
    await click('Go to Last proxy frames');
    await waitState('Frame 14397 ');
    const startPts = Number(/Frame 14397 · source PTS (\d+) ns/.exec(await state())?.[1]);
    assert(Math.abs(startPts - 2900000000) <= 20000);
    await click('Play');
    await waitState('Frame 14399 ');
    const actual = Number(/Frame 14399 · source PTS (\d+) ns/.exec(await state())?.[1]);
    assert(Math.abs(actual - 2966666667) <= 20000);
    await expectColor('blue');
  }],
  ['Linked audio and a resampled WAV play together and export as stereo AAC', async () => {
    await seedMixedAudio();
    await click('Play');
    await client.waitFor(async () => /Audio output [1-9]\d*%/.test(await state()) && /playhead [1-9]\d* frames/.test(await state()),
      { description: 'The device advances the mixed audio and video together' });
    await click('Pause');
    await client.waitFor(async () => !(await state()).includes('Audio output'), { description: 'Pause stops mixed output' });
    const original = (await saveProject('mixed-audio')).data;
    assert.equal(original.audio_tracks.flatMap(track => track.clips).length, 2);
    const destination = `${directory}/mixed-audio.mp4`;
    await beginMp4(destination);
    await waitForMp4();
    const file = downloadDeviceFile(destination, 'mixed-audio.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const info = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-map', '0:v:0', '-t', '0', '-f', 'null', '-'],
      { encoding: 'utf8' });
    assert.equal(info.status, 0, info.stderr);
    assert.match(info.stderr, /Audio: aac[^\n]*48000 Hz, stereo/);
    const samples = decodeStereo(file);
    assert(samples.length / 2 >= 144000 && samples.length / 2 <= 145024,
      `AAC track should match 90 video frames, got ${samples.length / 2} samples`);
    assert(toneAmplitude(samples, 0.04, 880) > 0.04, 'WAV is present before linked sound');
    assert(toneAmplitude(samples, 0.04, 440) < 0.006, 'Linked AAC honors the original delay');
    assert(toneAmplitude(samples, 0.45, 880) > 0.04, 'Resampled WAV remains audible during overlap');
    assert(toneAmplitude(samples, 0.45, 440) > 0.04, 'Linked AAC is audible during overlap');
  }],
  ['Edit the waveform on the audio timeline and export the same fades', async () => {
    const name = 'independent-tone.wav';
    await openAudioEditFixture('audio-gesture', data => {
      data.audio_tracks[0].muted = true;
      data.audio_tracks[1].clips[0].placement.duration = 48000;
    });
    await control(`Waveform ${name}`, 'Image');
    const px = (await audioClip(name)).size.width / 30;
    const drag = async (item, distance) => client.drag(item, {
      x: item.absolutePosition.x + item.size.width / 2 + distance * px,
      y: item.absolutePosition.y + item.size.height / 2,
    });
    await drag(await audioClip(name), 3);
    await audioRange(name, '4800 samples to 52800');
    await drag(await control(`Trim audio start of ${name}`), 3);
    await audioRange(name, '9600 samples to 52800');
    await drag(await control(`Trim audio end of ${name}`), -3);
    await audioRange(name, '9600 samples to 48000');
    await drag(await control(`Audio fade in ${name}`), 6);
    await drag(await control(`Audio fade out ${name}`), -6);
    const fadeOut = async expected => {
      await openAudioProperties();
      assert.equal((await revealAudioProperty('Audio fade out (samples)')).accessibleValue, expected);
      await click('Close inspector');
    };
    await fadeOut('9600');
    await click('Undo');
    await fadeOut('0');
    await click('Redo');
    await fadeOut('9600');
    const { data } = await saveProject('audio-waveform-gestures');
    const [clip] = data.audio_tracks[1].clips;
    assert.deepEqual(clip.placement, { kind: 'independent', start: 9600, duration: 38400, source: 4800 });
    assert.deepEqual([clip.fade_in, clip.fade_out], [9600, 9600]);
    const file = `${directory}/audio-waveform-gestures.mp4`;
    await beginMp4(file);
    await waitForMp4();
    const samples = decodeStereo(downloadDeviceFile(file, basename(file)));
    const full = toneAmplitude(samples, 0.5, 880);
    assert(full > 0.07);
    assert(toneAmplitude(samples, 0.06, 880) < 0.002);
    assert(toneAmplitude(samples, 0.2, 880) < full * 0.45);
    assert(toneAmplitude(samples, 0.894, 880) < full * 0.45);
    assert(toneAmplitude(samples, 1.04, 880) < 0.002);
  }],
  ['Split an independent audio clip and protect linked and locked clips from gestures', async () => {
    const name = 'independent-tone.wav';
    const linked = 'linked-tone.mp4';
    await openAudioEditFixture('audio-split', data => {
      Object.assign(data.audio_tracks[1].clips[0].placement, { start: 9600, duration: 38400, source: 4800 });
      data.audio_tracks[1].clips[0].fade_in = 9600;
    });
    await client.click(await audioClip(name));
    await openAudioProperties();
    await setAudioProperty('Audio fade in (samples)', 8000);
    assert.equal((await revealAudioProperty('Audio fade in (samples)')).accessibleValue, '8000');
    await click('Close inspector');
    await click('Undo');
    await openAudioProperties();
    assert.equal((await revealAudioProperty('Audio fade in (samples)')).accessibleValue, '9600');
    await click('Close inspector');
    await seek(15);
    await click('Split');
    await waitState('audio clips 3');
    assert.deepEqual((await client.byLabel(`Audio clip ${name}`, { role: 'Button' }))
      .map(row => row.accessibleDescription), ['9600 samples to 24000', '24000 samples to 48000']);
    await click('Undo');
    await audioRange(name, '9600 samples to 48000');
    await click('Audio mixer');
    await click('Lock Audio 2');
    await click('Close Audio mixer');
    const tryDrag = async asset => {
      const item = await audioClip(asset);
      await client.drag(item, { x: item.absolutePosition.x + item.size.width * 0.65,
        y: item.absolutePosition.y + item.size.height / 2 });
      assert.equal((await client.byLabel(`Trim audio start of ${asset}`, { role: 'Button' })).length, 0);
    };
    await tryDrag(name);
    await audioRange(name, '9600 samples to 48000');
    await click('Audio mixer');
    await click('Unlock Audio 2');
    await click('Close Audio mixer');
    await tryDrag(linked);
    await audioRange(linked, '0 samples to 144000 · linked video');
  }],
  ['Unlink and edit source, position, trim and gain at sample precision', async () => {
    const name = 'linked-tone.mp4';
    await seedMixedAudio();
    await fitTimeline();
    await showAudioLanes();
    await client.click(await audioClip(name));
    await openAudioProperties();
    assert.equal(Boolean((await revealAudioProperty('Audio start')).accessibleEnabled), false);
    await client.activate(await revealAudioProperty('Unlink audio', 'Button'));
    await setAudioProperty('Audio start', 123);
    await setAudioProperty('Audio end', 48123);
    await setAudioProperty('Audio source in', 24000);
    await setAudioProperty('Audio clip gain (%)', 50);
    await click('Close inspector');
    await audioRange(name, '123 samples to 48123');
    await openAudioProperties();
    await client.activate(await revealAudioProperty('Delete audio clip', 'Button'));
    await waitState('audio clips 1');
    await click('Close inspector');
    await click('Undo');
    await audioRange(name, '123 samples to 48123');
    const { data } = await saveProject('unlinked-audio');
    const [clip] = data.audio_tracks[0].clips;
    assert.deepEqual(clip.placement, { kind: 'independent', start: 123, duration: 48000, source: 24000 });
    assert.equal(clip.gain, 0.5);
    assert.equal(clipsOf(data)[0].duration, 90);
  }],
  ['Audio gain, mute and linked trim persist and affect the rendered mix', async () => {
    const name = 'linked-tone.mp4';
    await seedMixedAudio();
    await fitTimeline();
    const lock = async label => {
      await click('Audio mixer');
      await click(label);
      await click('Close Audio mixer');
    };
    const trim = async end => {
      await click('Properties');
      await setClipProperty('Timeline end', end);
      await click('Close inspector');
    };
    await lock('Lock Audio 1');
    await client.click(await timelineClip(name));
    await trim(45);
    await waitState('Audio 1 is locked');
    assert((await timelineClip(name)).accessibleDescription.includes('duration 90'));
    await lock('Unlock Audio 1');
    await trim(60);
    await showAudioLanes();
    await audioRange(name, '0 samples to 96000 · linked video');
    await click('Undo');
    await audioRange(name, '0 samples to 144000 · linked video');
    await seek(1);
    await click('Split');
    await waitState('audio clips 3');
    assert.deepEqual((await client.byLabel(`Audio clip ${name}`, { role: 'Button' }))
      .map(row => row.accessibleDescription).sort(),
    ['0 samples to 1600 · linked video', '1600 samples to 144000 · linked video']);
    await click('Undo');
    await waitState('audio clips 2');
    await click('Audio mixer');
    await field('Audio 1 gain (%)', '25');
    await click('Apply Audio 1 gain (%)');
    await client.waitFor(async () => (await client.byLabel('Apply Audio 1 gain (%)', { role: 'Button' }))
      .some(button => !button.accessibleEnabled), { description: 'mixer commits the new gain' });
    await click('Close Audio mixer');
    const render = async filename => {
      const path = `${directory}/${filename}`;
      await beginMp4Range(path, 0, 30);
      await waitForMp4();
      return decodeStereo(downloadDeviceFile(path, filename));
    };
    const quiet = await render('linked-gain.mp4');
    assert(toneAmplitude(quiet, 0.45, 440) > 0.015 && toneAmplitude(quiet, 0.45, 440) < 0.044);
    assert(toneAmplitude(quiet, 0.45, 880) > 0.08);
    await lock('Mute Audio 1');
    const silent = await render('linked-muted.mp4');
    assert(toneAmplitude(silent, 0.45, 440) < 0.006);
    assert(toneAmplitude(silent, 0.45, 880) > 0.08);
    await lock('Unmute Audio 1');
    const { path, data } = await saveProject('linked-audio-gain');
    assert.equal(data.audio_tracks[0].gain, 0.25);
    await launch(path);
    await waitState('audio clips 2');
    await click('Audio mixer');
    assert.equal((await control('Audio 1 gain (%)', 'TextInput')).accessibleValue, '25');
    await click('Close Audio mixer');
    await showAudioLanes();
    await audioRange(name, '0 samples to 144000 · linked video');
    await click('Play');
    await client.waitFor(async () => /Audio output [1-9]/.test(await state()), { description: 'reopened mix plays on the device' });
    await client.waitFor(async () => {
      const status = await state();
      return status.includes('playhead 89 frames') && !status.includes('Audio output');
    }, { description: 'audio device drains and playback stops on the final frame' });
  }],
  ['Mark a source range, insert it to selected audio and video tracks, then overwrite video only', async () => {
    await setupSourceMarks('source-range', false, 1);
    await control('Source audio waveform', 'Image');
    await sourceFrame(5);
    await click('Mark In');
    await click('Next source frame');
    await waitSourceFrame(6);
    await click('Previous source frame');
    await waitSourceFrame(5);
    await sourceFrame(14);
    await click('Mark Out');
    assert.equal((await control('Source monitor frame', 'TextInput')).accessibleValue, '14');
    await click('Source options');
    await chooseSourceAudio('Audio 2');
    await click('Insert');
    await waitState('clips 2');
    const { data } = await saveProject('inserted-source-range');
    const asset = data.assets.find(item => item.name === 'linked-tone.mp4');
    const [clip] = data.tracks.find(track => track.id === 'source-target-v2').clips;
    assert.deepEqual([clip.timeline_start, clip.duration], [1, 10]);
    assert(Math.abs(clip.source_in_pts - (asset.start_pts + asset.time_base.denominator / 6)) <= 1);
    assert.deepEqual(data.audio_tracks[1].clips.map(audio => audio.placement.video_id), [clip.id]);
    await seek(1);
    await click('Media');
    await selectMediaCard('linked-tone.mp4');
    await waitSourceFrame(14);
    await click('Close media');
    await click('Source options');
    await chooseSourceAudio('Video only');
    await click('Overwrite');
    await waitState('audio clips 1');
    const replaced = (await saveProject('video-only-overwrite')).data;
    assert.equal(replaced.tracks.find(track => track.id === 'source-target-v2').clips[0].duration, 10);
    assert.equal(replaced.audio_tracks[1].clips.length, 0);
    await seek(1);
    await click('Media');
    await selectMediaCard('linked-tone.mp4');
    await click('Close media');
    const scrub = await control('Scrub source', 'Slider');
    await client.drag(scrub, { x: scrub.absolutePosition.x + scrub.size.width * 0.75, y: scrub.absolutePosition.y + scrub.size.height / 2 });
    await client.waitFor(async () => (await control('Source monitor frame', 'TextInput')).accessibleValue !== '14',
      { description: 'scrubbing changes the displayed source frame' });
    await sourceFrame(14);
    await click('Insert and continue in source');
    await waitState('playhead 11 frames');
    await control('Source monitor frame', 'TextInput');
    await click('Overwrite and continue in source');
    await waitState('playhead 21 frames');
    await click('Insert and continue in source');
    await waitState('playhead 31 frames');
    assert.equal((await control('Source monitor frame', 'TextInput')).accessibleValue, '14');
    const continued = (await saveProject('continued-source-inserts')).data;
    const placements = continued.tracks.find(track => track.id === 'source-target-v2').clips;
    assert.deepEqual(placements.map(clip => [clip.timeline_start, clip.duration]), [[1, 10], [11, 10], [21, 10]]);
    assert(placements.every(placed => placed.source_in_pts === clip.source_in_pts));
  }],
  ['Reject reversed source marks and an insertion into a locked audio target', async () => {
    await setupSourceMarks('source-locked', true);
    await sourceFrame(8);
    await click('Mark In');
    await sourceFrame(2);
    await click('Mark Out');
    await waitState('Source In must precede the exclusive Out');
    await click('Source options');
    await click('Clear marks');
    await chooseSourceAudio('Audio 2');
    await click('Insert');
    await waitState('Cannot place audio on Audio 2');
    const { data } = await saveProject('locked-source-unchanged');
    assert.equal(clipsOf(data).length, 1);
    assert.equal(data.audio_tracks[1].clips.length, 0);
  }],
  ['Ripple insert and delete split the opted-in picture and independent audio together', async () => {
    const base = await openRippleFixture('mobile-ripple', true);
    await click('Track Sync Picture');
    await click('Ripple sync');
    await click('Close Video track');
    await click('Track Video 1');
    await click('Close Video track');
    await click('Audio mixer');
    await click('Ripple sync Audio 2');
    await click('Close Audio mixer');
    await seek(10);
    await click('Media');
    await selectMediaCard(base);
    await click('Close media');
    await sourceFrame(2);
    await click('Mark Out');
    await click('Source options');
    await chooseSourceAudio('Video only');
    await click('Insert');
    await waitState('clips 6');
    const check = (data, positions, secondStart) => {
      assert.deepEqual(savedPlacements(data, 'mobile-ripple-blue.mp4'), positions);
      assert.deepEqual(savedPlacements(data, 'mobile-ripple-green.mp4'), [[0, 90]]);
      assert.deepEqual(data.audio_tracks[1].clips.map(clip => clip.placement), [
        { kind: 'independent', start: 0, duration: 16000, source: 0 },
        { kind: 'independent', start: secondStart, duration: 32000, source: 16000 },
      ]);
    };
    const initial = await saveProject('mobile-ripple-inserted');
    assert.deepEqual(savedPlacements(initial.data, base), [[0, 10], [10, 3], [13, 80]]);
    check(initial.data, [[0, 10], [13, 80]], 20800);
    await timelineCommand('Delete options', 'Ripple delete');
    await waitState('clips 5');
    check((await saveProject('mobile-ripple-deleted')).data, [[0, 10], [10, 80]], 16000);
    await click('Undo');
    await waitState('clips 6');
    const undone = await saveProject('mobile-ripple-undone');
    check(undone.data, [[0, 10], [13, 80]], 20800);
    await launch(undone.path);
    await waitState('clips 6');
    const { data } = await saveProject('mobile-ripple-reopened');
    assert(data.tracks.find(track => track.name === 'Sync Picture').sync_ripple);
    assert(data.audio_tracks[1].sync_ripple);
    check(data, [[0, 10], [13, 80]], 20800);
  }],
  ['A locked participating track rejects ripple deletion as one edit', async () => {
    const base = await openRippleFixture('mobile-ripple-locked', true);
    await click('Track Sync Picture');
    await click('Ripple sync');
    await click('Lock track');
    await click('Close Video track');
    await client.click(await timelineClip(base));
    await timelineCommand('Delete options', 'Ripple delete');
    await waitState('Sync Picture is locked');
    const { data } = await saveProject('mobile-ripple-locked-unchanged');
    assert.deepEqual(savedPlacements(data, base), [[0, 90]]);
    assert.deepEqual(savedPlacements(data, 'mobile-ripple-locked-blue.mp4'), [[0, 90]]);
    assert.deepEqual(savedPlacements(data, 'mobile-ripple-locked-green.mp4'), [[0, 90]]);
  }],
  ['Insert, ripple delete, overwrite and roll the cut on the native timeline', async () => {
    const { incoming, outgoing } = await makeThreeWayCut('mobile-roll');
    const check = async (suffix, left, right) => {
      const { data } = await saveProject(`mobile-roll-${suffix}`);
      assert.deepEqual(savedPlacements(data, outgoing), left);
      assert.deepEqual(savedPlacements(data, incoming), right);
      return data;
    };
    await click('Source options');
    await click('Insert');
    await waitState('clips 3');
    await waitState('audio clips 3');
    await expectColor('blue');
    await check('inserted', [[1, 15]], [[0, 1], [16, 89]]);
    await timelineCommand('Delete options', 'Ripple delete');
    await waitState('clips 2');
    await expectColor('red');
    await check('deleted', [], [[0, 1], [1, 89]]);
    await click('Undo');
    await click('Undo');
    await waitState('clips 1');
    await check('undo', [], [[0, 90]]);
    await chooseSourceVideo(outgoing);
    await click('Source options');
    await click('Overwrite');
    await waitState('clips 3');
    await check('overwritten', [[1, 15]], [[0, 1], [16, 74]]);
    await client.click(await timelineClip(outgoing));
    await rollSelectedCut(15);
    const data = await check('rolled', [[1, 14]], [[0, 1], [15, 75]]);
    const asset = data.assets.find(item => item.name === incoming);
    const [head, , tail] = data.tracks[0].clips;
    assert.equal(tail.source_in_pts, asset.start_pts + asset.time_base.denominator / asset.time_base.numerator / 2);
    assert.deepEqual(data.audio_tracks[0].clips.map(clip => clip.placement.video_id).sort(), [head.id, tail.id].sort());
    assert.deepEqual(data.audio_tracks[1].clips[0].placement,
      { kind: 'independent', start: 0, duration: 144000, source: 0 });
  }],
  ['Roll rejects locked linked audio and insufficient source handles atomically', async () => {
    const { incoming, outgoing } = await makeThreeWayCut('mobile-roll-rejected');
    await click('Source options');
    await click('Overwrite');
    await waitState('clips 3');
    await client.click(await timelineClip(outgoing));
    await rollSelectedCut(15);
    await click('Audio mixer');
    await click('Lock Audio 1');
    await click('Close Audio mixer');
    await rollSelectedCut(16);
    await waitState('Audio 1 is locked');
    await click('Audio mixer');
    await click('Unlock Audio 1');
    await click('Close Audio mixer');
    await rollSelectedCut(17);
    await waitState('Clip source range extends outside media presentation duration');
    const { data } = await saveProject('mobile-roll-rejected-unchanged');
    assert.deepEqual(savedPlacements(data, outgoing), [[1, 14]]);
    assert.deepEqual(savedPlacements(data, incoming), [[0, 1], [15, 75]]);
  }],
  ['Select, drag, copy, paste and delete a group of timeline keyframes', async () => {
    await openSpatialFixture('select-motion-keys', 12, (envelope, clip) => {
      envelope.data.tracks = envelope.data.tracks.slice(0, 1);
      clip.crop_keys = [{ time: 0, value: cropValue(0) }, { time: 3, value: cropValue(0.8) }];
    });
    await openCropKeys();
    await click('Select multiple keyframes');
    await client.click(await motionKey(0));
    await client.click(await motionKey(3));
    assert.equal((await motionKey(0)).accessibleDescription, 'Selected');
    assert.equal((await motionKey(3)).accessibleDescription, 'Selected');
    await click('Copy keyframes');
    const rail = await control('Clip keyframe track', 'Groupbox');
    await dragTimeline(await motionKey(0), 2, (rail.size.width - 24) / 11);
    assert(await hasMotionKey(2));
    assert(await hasMotionKey(5));
    await click('Undo');
    assert(await hasMotionKey(0));
    assert(await hasMotionKey(3));
    await seek(6);
    await click('Paste keyframes');
    assert(await hasMotionKey(6));
    assert(await hasMotionKey(9));
    await click('Select multiple keyframes');
    await client.click(await motionKey(6));
    await click('Select multiple keyframes');
    await client.click(await motionKey(9));
    assert.equal((await motionKey(6)).accessibleDescription, 'Selected');
    assert.equal((await motionKey(9)).accessibleDescription, 'Selected');
    await click('Delete keyframes');
    assert(!(await hasMotionKey(6)));
    assert(!(await hasMotionKey(9)));
    await click('Undo');
    assert(await hasMotionKey(6));
    assert(await hasMotionKey(9));
    await click('Hide keyframes');
    assert.equal((await client.byLabel('Clip keyframe track')).length, 0);
    const { data } = await saveProject('motion-key-clipboard');
    assert.deepEqual(data.tracks[0].clips[0].crop_keys.map(key => key.time), [0, 3, 6, 9]);
  }],
  ['Set Hold and Bezier and drag both tangent handles with matching export pixels', async () => {
    await openSpatialFixture('bezier-motion', 5, (_, clip) => {
      clip.crop_keys = [{ time: 0, value: cropValue(0) }, { time: 4, value: cropValue(0.95) }];
    });
    await openCropKeys();
    await client.click(await motionKey(0));
    const interpolation = () => control('Keyframe interpolation', 'Combobox');
    await chooseCombo(interpolation, -1, 'Hold');
    await seek(3);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await seek(4);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await chooseCombo(interpolation, 1, 'Linear');
    await seek(3);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(2);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await chooseCombo(interpolation, 2, 'Bezier');
    const plot = await control('Bezier curve', 'Groupbox');
    for (const [label, x, y] of [['First Bezier handle', 0.10, 0.90], ['Second Bezier handle', 0.35, 0.95]]) {
      await client.drag(await control(label), {
        x: plot.absolutePosition.x + x * plot.size.width,
        y: plot.absolutePosition.y + (1 - y) * plot.size.height,
      });
    }
    await seek(1);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Hide keyframes');
    const frames = await exportRgb(`${directory}/bezier-crop.mp4`, 5);
    assert.equal(dominantColor(frames[1]), 'blue');
    const { data } = await saveProject('bezier-authored-curve');
    const { bezier } = data.tracks[0].clips[0].crop_keys[0].curve;
    for (const [key, value] of Object.entries({ x1: 0.10, y1: 0.90, x2: 0.35, y2: 0.95 }))
      assert(Math.abs(bezier[key] - value) < 0.04, key);
  }],
  ['Migrate legacy animations and keyframe crop in the monitor and export', async () => {
    const name = await openSpatialFixture('legacy-mobile-crop', 5, (envelope, clip) => {
      envelope.schema_version = envelope.data.schema_version = 15;
      const pose = { x: 0, y: 0, scale: 1, rotation: 0 };
      clip.spatial_keys = [{ offset: 0, pose, ease: true }, { offset: 4, pose }];
      clip.opacity_keys = [{ source_ns: 0, opacity: 1 }];
    });
    await expectPreviewPoint(0.5, 0.5, 'red');
    await opacityAction('Add crop keyframe');
    await seek(4);
    await editTransformFields([['Crop left (%)', 90]]);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(3);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(2);
    await expectPreviewPoint(0.5, 0.5, 'red');
    assert.equal(await transformValue('Crop left (%)'), 45);
    const frames = await exportRgb(`${directory}/legacy-crop.mp4`, 5);
    assert.deepEqual(frames.map(pixels => dominantColor(pixels)), ['red', 'red', 'red', 'blue', 'blue']);
    const saved = await saveProject('legacy-crop-upgraded');
    assert.equal(JSON.parse(readDeviceFile(saved.path)).schema_version, 27);
    const [layer] = saved.data.tracks[0].clips;
    assert.deepEqual(layer.opacity_keys, [{ time: 0, value: 1 }]);
    assert.equal(layer.spatial_keys[0].curve, 'smooth');
    assert.deepEqual(layer.crop_keys.map(key => key.time), [0, 4]);
    await launch(saved.path);
    await client.click(await timelineClip(name));
    await seek(4);
    await opacityAction('Remove crop keyframe');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'blue');
  }],
  ['Crop the layer and match eased transform keyframes in preview and exported pixels', async () => {
    await openSpatialFixture('eased-mobile-crop', 12, (_, clip) => { clip.transform.scale = 0.5; });
    await editTransformFields([['Crop left (%)', 50], ['Crop top (%)', 20], ['Crop right (%)', 10], ['Crop bottom (%)', 20]]);
    await opacityAction('Add transform keyframe');
    await opacityAction('Ease to next transform key');
    await seek(8);
    await editTransformFields([['Position X (px)', 128]]);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(2);
    assert.equal(await transformValue('Position X (px)'), 20);
    const { data } = await saveProject('eased-mobile-authored');
    const [clip] = data.tracks[0].clips;
    assert.deepEqual(clip.crop, { left: 0.5, top: 0.2, right: 0.1, bottom: 0.2 });
    assert.deepEqual(clip.spatial_keys.map(key => [key.time, key.value.x, key.curve === 'smooth']),
      [[0, 0, true], [8, 0.4, false]]);
    const frames = await exportRgb(`${directory}/eased-crop.mp4`, 12);
    for (const [frame, x, y, color] of [
      [0, 130, 90, 'blue'], [0, 200, 90, 'red'], [0, 231, 90, 'blue'],
      [0, 200, 55, 'blue'], [0, 200, 124, 'blue'], [2, 186, 90, 'red'],
      [4, 220, 90, 'blue'], [4, 234, 90, 'red'], [8, 291, 90, 'red'], [11, 291, 90, 'red'],
    ]) assert.equal(dominantColor(frames[frame], x, y), color);
  }],
  ['Reopen and split an animated clip, then remove and undo a keyframe', async () => {
    const name = await openSpatialFixture('split-mobile-motion', 12, (_, clip) => {
      clip.spatial_keys = [
        { time: 0, value: { x: 0, y: 0, scale: 0.5, rotation: 0 }, curve: 'smooth' },
        { time: 8, value: { x: 0.4, y: 0, scale: 0.5, rotation: 0 } },
      ];
    });
    const saved = await saveProject('split-motion-source');
    await launch(saved.path);
    await client.click(await timelineClip(name));
    await seek(4);
    assert.equal(await transformValue('Position X (px)'), 64);
    await click('Split');
    await waitState('clips 3');
    assert.equal(await transformValue('Position X (px)'), 64);
    await click('Undo');
    await waitState('clips 2');
    await client.click(await timelineClip(name));
    await seek(8);
    await opacityAction('Remove transform keyframe');
    assert.equal(await transformValue('Position X (px)'), 0);
    await click('Undo');
    assert.equal(await transformValue('Position X (px)'), 128);
    await seek(0);
    await opacityAction('Use linear transform interpolation');
    await seek(2);
    assert.equal(await transformValue('Position X (px)'), 32);
    await click('Undo');
    assert.equal(await transformValue('Position X (px)'), 20);
  }],
  ['Use a rotated JPEG for overwrite and dissolve between two stills', async () => {
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const jpeg = join(output, 'rotated.jpg');
    const encoded = execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'color=blue:s=160x90',
      '-frames:v', '1', '-c:v', 'mjpeg', '-threads', '1', '-f', 'mjpeg', '-']);
    const exif = Buffer.from('ffe1002245786966000049492a0008000000010012010300010000000600000000000000', 'hex');
    writeFileSync(jpeg, Buffer.concat([encoded.subarray(0, 2), exif, encoded.subarray(2)]));
    await launch();
    const card = await importStillFile(jpeg);
    assert(card.accessibleDescription.includes('90 × 160 · Still image'));
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Close media');
    await click('Add');
    await chooseMobileCommand('Insert');
    await waitState('clips 1');
    await click('Properties');
    await click('Expand');
    await setClipProperty('Timeline end', 8);
    await click('Close inspector');
    await seek(4);
    await importStillFile(transparentOverlay('dissolve-overlay.png'));
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Close media');
    await click('Add');
    await chooseMobileCommand('Overwrite');
    await waitState('clips 2');
    await expectClipPositions('rotated.jpg', [[0, 4]]);
    await expectClipPositions('dissolve-overlay.png', [[4, 90]]);
    await click('Properties');
    await click('Expand');
    await setClipProperty('Timeline end', 8);
    await click('Close inspector');
    await changeDissolve('rotated.jpg', 4);
    await waitDissolve(2, 5);
    await seek(4);
    await expectRgbWhere((r, g, b) => r > 75 && b > 75, 'both still images are present in the rendered dissolve');
    const saved = await saveProject('mobile-still-dissolve');
    await launch(saved.path);
    await waitDissolve(2, 5);
  }],
  ['Nest a live sequence at the playhead and export its internal cuts and audio', async () => {
    await seedMixedAudio();
    const sound = (await saveProject('nested-mobile-audio')).data;
    const independent = sound.audio_tracks.find(track => track.clips.some(clip => clip.placement.kind === 'independent'));
    const [tone] = independent.clips;
    const source = await openExportFixture('nested-mobile');
    const envelope = JSON.parse(readDeviceFile(source));
    const { data: child } = envelope;
    child.assets.push(sound.assets.find(asset => asset.id === tone.asset_id));
    child.audio_tracks = [{ ...independent, clips: [{
      ...tone, placement: { ...tone.placement, start: 0, duration: 28800 },
    }] }];
    child.tracks[0].clips[0].spatial_keys = [
      { time: 0, value: { x: 0, y: 0, scale: 0.5, rotation: 0 } },
      { time: 1, value: { x: 0.45, y: 0, scale: 0.2, rotation: 0 } },
    ];
    child.sequence_name = 'Picture and sound';
    await saveFixture('nested-mobile-seed', envelope);
    await waitState('assets 3; clips 3');
    await click('Sequence settings');
    await click('New sequence');
    await waitState('clips 0');
    await click('Nest at playhead');
    await waitState('clips 1');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(3);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await seek(4);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Play');
    await waitState('playhead 17 frames');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const path = `${directory}/nested-mobile-cut.mp4`;
    const frames = await exportRgb(path, 18);
    for (const [frame, rgb] of [[0, [0, 0, 255]], [3, [255, 0, 0]], [4, [0, 0, 255]],
      [7, [0, 0, 255]], [10, [0, 0, 0]], [12, [255, 0, 0]]])
      assert(matchesRgb(framePixel(frames[frame]), rgb), `child sequence frame ${frame}`);
    assert(toneAmplitude(decodeStereo(join(output, basename(path))), 0.1, 880) > 0.02);
    const saved = await saveProject('nested-mobile-saved');
    await launch(saved.path);
    await waitState('clips 1');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await client.click(await timelineClip('Picture and sound'));
    await click('Toggle transform handles');
    const before = (await control('Resize top left')).absolutePosition.y;
    const sequences = () => control('Active sequence', 'Combobox');
    await click('Sequence settings');
    await chooseCombo(sequences, -1, 'Picture and sound');
    await waitState('clips 3');
    await click('Nest at playhead');
    await waitState('cannot contain itself');
    await field('Sequence width', 640);
    await click('Apply settings');
    await client.click(await timelineClip('nested-mobile-blue.mp4'));
    await click('Delete clip');
    await waitState('clips 2');
    await click('Sequence settings');
    await chooseCombo(sequences, 1, 'Sequence 1');
    await click('Cancel');
    await waitState('clips 1');
    await expectPreviewRgb(0.5, 0.5, [0, 0, 0]);
    await client.click(await timelineClip('Picture and sound'));
    await seek(1);
    await waitState('Frame 1 ');
    await seek(0);
    await waitState('Frame 0 ');
    if (!(await state()).includes('Transform handles on'))
      await click('Toggle transform handles');
    assert((await control('Resize top left')).absolutePosition.y > before + 20);
  }],
  ['Transcribe real speech locally, seek by text and export the rough cut captions', async () => {
    const speech = process.env.OPEN_QUARTZ_TEST_TRANSCRIPT_AUDIO;
    const model = process.env.OPEN_QUARTZ_WHISPER_MODEL;
    assert(speech && model, 'The speech round trip needs the local Whisper model and JFK speech fixture');
    const source = join(output, 'recorded-speech.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const breaks = '[1:a]asplit[first][second];[first]atrim=end=7.55,asetpts=PTS-STARTPTS,apad=pad_dur=4[a];' +
      '[second]atrim=start=7.55,asetpts=PTS-STARTPTS[b];[a][b]concat=n=2:v=0:a=1[speech]';
    execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'color=blue:s=320x180:r=30',
      '-i', speech, '-filter_complex', breaks, '-map', '0:v', '-map', '[speech]', '-shortest',
      '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-threads', '2', '-c:a', 'aac',
      '-y', source]);
    await launch();
    await importVideoFile(source, 'recorded-speech.mp4');
    await click('Transcribe selected media');
    await field('File path', stage(model, 'whisper-model.bin'));
    await click('Use model');
    const spoken = () => client.byLabel(/country/i, { role: 'Button' });
    await client.waitFor(async () => (await spoken()).length > 0,
      { timeoutMs: 180_000, description: 'on-device Whisper recognizes the original speech' });
    const search = await control('Search transcript', 'TextInput');
    await client.click(search);
    await client.key('for your country');
    const phrase = await client.waitFor(async () => {
      const rows = await spoken();
      return rows.length === 1 && /for your country/i.test(rows[0].accessibleLabel) && rows[0];
    }, { description: 'transcript search isolates the recognized phrase' });
    const [segment] = await client.byLabel(/^Keep segment \d+$/, { role: 'Checkbox' });
    assert(segment, 'The recognized search result is selectable for the rough cut');
    await client.activate(phrase);
    await click('Close media');
    await client.waitFor(async () => Number(/source PTS (\d+) ns/.exec(await state())?.[1]) > 1_000_000_000,
      { description: 'transcript click seeks the actual source video' });
    await click('Media');
    await click('Transcribe selected media');
    await client.click(await control(segment.accessibleLabel, 'Checkbox'));
    await click('Create rough cut with subtitles');
    if ((await client.byLabel('Close media', { role: 'Button' })).length) await click('Close media');
    await waitState('clips 2');
    await click('Undo');
    await waitState('clips 0');
    await click('Redo');
    await waitState('clips 2');
    const { path, data } = await saveProject('rough-cut-mobile');
    assert.equal(data.other_sequences.length, 1);
    assert(data.tracks.find(track => !track.subtitles).clips[0].source_in_pts > 0);
    assert.match(data.tracks.find(track => track.subtitles).clips[0].title.text, /for your country/i);
    await launch(path);
    await waitState('clips 2');
    const srt = `${directory}/rough-cut-mobile.srt`;
    await click('Delivery');
    await fileAction('Export SRT', srt, 'Save SRT');
    await waitState('Subtitle file exported');
    assert.match(readDeviceFile(srt), /for your country/i);
  }],
  ['Override Sony Log input, reset to Auto, and reopen the saved interpretation', async () => {
    const name = 'sony-log-reference.mp4';
    const local = join(output, name);
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    if (hostedAndroid) hostedColorFixture(name, 'bt709', 'bt709', 'if(lt(X,160),105,145)');
    else execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i',
      "nullsrc=s=320x180:r=30,format=yuv420p10le,geq=lum='if(lt(X,160),420,580)':cb=512:cr=512",
      '-frames:v', '12', '-c:v', 'libx265', '-x265-params', 'pools=1:frame-threads=1:log-level=error',
      '-pix_fmt', 'yuv420p10le', '-tag:v', 'hvc1', '-color_range', 'tv',
      '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-y', local]);
    const auto = 'Auto (metadata)';
    const cine = 'Sony S-Log3 / S-Gamut3.Cine';
    const setInputColor = async label => {
      await click('Source options');
      await click('Input color');
      await click(label);
      await control(`Input color · ${label}`, 'Text');
      await click('Close Source options');
    };
    const grey = (x, y, expected, tolerance = 10) => client.waitFor(async () =>
      matchesRgb(await readPreviewSignal(x, y), [expected, expected, expected], tolerance),
    { description: `Sony chart reference at ${x},${y} reads ${expected} ±${tolerance}` });
    await launch();
    await importVideoFile(local, name);
    await click('Close media');
    await click('Source options');
    await control(`Input color · ${auto}`, 'Text');
    await click('Close Source options');
    const metadata = await readPreviewSignal(0.25, 0.5);
    const autoHighlight = await readPreviewSignal(0.75, 0.5);
    await setInputColor(cine);
    await grey(0.25, 0.5, 109);
    await grey(0.75, 0.5, 178, 13);
    await setInputColor('Sony S-Log3 / S-Gamut3');
    await grey(0.25, 0.5, 109);
    await setInputColor('Sony S-Log2 / S-Gamut');
    await grey(0.25, 0.5, 134);
    await setInputColor(auto);
    await grey(0.25, 0.5, metadata[0], 5);
    await grey(0.75, 0.5, autoHighlight[0], 5);
    await setInputColor(cine);
    const { path, data } = await saveProject('sony-log-mobile');
    assert.equal(data.assets.find(asset => asset.name === name).camera_log, 'sony-s-log3-cine');
    await launch(path);
    await chooseSourceVideo(name);
    await grey(0.25, 0.5, 109);
    await click('Source options');
    await control(`Input color · ${cine}`, 'Text');
  }],
  ['Animate a shader scalar through keyframes in playback and export', async () => {
    const name = await openSpatialFixture('animated-mobile-shader', 5, (envelope, clip) => {
      envelope.data.tracks = envelope.data.tracks.slice(0, 1);
      const { graph } = clip.pipeline;
      const [direct] = graph.edges;
      graph.nodes.push({ id: 'tint', type: 'shader', position: { x: 220, y: 80 }, data: {
        type: 'shader', label: 'Animated tint', shaderCode: `
          @group(0) @binding(0) var image: texture_2d<f32>;
          @group(0) @binding(1) var imageSampler: sampler;
          @group(0) @binding(2) var<uniform> strength: f32;
          @fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
            let source = textureSample(image, imageSampler, uv);
            return vec4f(mix(vec3f(0.0, 0.0, 1.0), source.rgb, strength), source.a);
          }`,
        inputs: [
          { id: 'image', label: 'image', dataType: 'sampler2D', direction: 'input' },
          { id: 'strength', label: 'strength', dataType: 'float', direction: 'input' },
        ],
        outputs: [{ id: 'fragColor', label: 'fragColor', dataType: 'vec4', direction: 'output' }],
        uniforms: { strength: 1 },
      } });
      graph.edges = [
        { ...direct, id: 'tint-source', target: 'tint', targetHandle: 'image' },
        { ...direct, id: 'tint-output', source: 'tint', sourceHandle: 'fragColor' },
      ];
    });
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Toggle keyframes');
    const channel = () => control('Animation property', 'Combobox');
    await client.click(await channel());
    for (let index = 0; index < 3; index++) await client.key('\uf701');
    await client.key('\n');
    assert.match((await channel()).accessibleValue, /strength/i);
    await click('Add effect keyframe');
    await seek(4);
    await enter('Effect keyframe value', 0);
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(0);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Play');
    await waitState('playhead 4 frames');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    const frames = await exportRgb(`${directory}/animated-shader-mobile.mp4`, 5);
    assert.equal(dominantColor(frames[0]), 'red');
    assert.equal(dominantColor(frames[4]), 'blue');
    const [red, green, blue] = framePixel(frames[2]);
    assert(Math.abs(red - blue) < 24 && red > 90 && green < 25);
    const { data } = await saveProject('shader-animated-keys');
    assert.deepEqual(clipForMedia(data, name).effect_keys, [{ node: 'tint', parameter: 'strength',
      keys: [{ time: 0, value: 1 }, { time: 4, value: 0 }] }]);
    await click('Remove effect keyframe');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'blue');
  }],
  ['Composite a resident Person Matte across cuts, reopen and decode the export', async () => {
    const model = process.env.OPEN_QUARTZ_TEST_PERSON_MATTE_MODEL;
    if (model) {
      const digest = createHash('sha256').update(readFileSync(model)).digest('hex');
      assert.equal(digest, '309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8');
      const models = mkdtempSync(join(tmpdir(), 'oq-mobile-model-'));
      try {
        copyFileSync(model, join(models, 'u2netp.onnx'));
        stageDirectory(models, 'Models');
      } finally {
        rmSync(models, { recursive: true, force: true });
      }
    }
    const source = await openExportFixture('mobile-person');
    await importVideoFile(join(root, 'tests/fixtures/inference/video.mp4'), 'person-video.mp4');
    await click('Close media');
    const imported = await saveProject('mobile-person-assets');
    const envelope = JSON.parse(readDeviceFile(source));
    const modelAsset = imported.data.assets.find(asset => asset.name === 'person-video.mp4');
    envelope.data.assets.push(modelAsset);
    const [upper, lower] = envelope.data.tracks;
    upper.clips = upper.clips.slice(0, 1);
    Object.assign(upper.clips[0], { asset_id: modelAsset.id, source_in_pts: modelAsset.start_pts,
      timeline_start: 0, duration: 78, transform: { ...upper.clips[0].transform, scale: 1 } });
    lower.clips[0].duration = 78;
    await saveFixture('mobile-person-composite', envelope);
    await waitState('clips 2');
    const positions = [[0.16, 0.5], [0.49, 0.24]];
    const uncovered = ([red, green, blue]) => red < 50 && green < 50 && blue > 200;
    const matte = step => client.waitFor(async () => {
      try {
        const [outside, inside] = await readPreviewPixels(positions);
        return uncovered(outside) && inside[0] > 55;
      } catch (error) {
        if (error.name === 'TimeoutError' || error.cause?.name === 'TimeoutError') return false;
        throw error;
      }
    }, { timeoutMs: 120_000, description: `resident matte reveals the background ${step}` });
    await click('Nodes');
    await click('Pipeline for person-video.mp4');
    await selectGraphNode('video');
    await addGraphNode('Person Matte', 120_000);
    await matte('after adding the node');
    await click('Edit');
    await fitTimeline();
    await client.click(await timelineClip('person-video.mp4'));
    await seek(4);
    await matte('after seeking');
    await click('Split');
    await waitState('clips 3');
    await matte('after the cut');
    const { path, data } = await saveProject('mobile-person-matte');
    assert.equal(data.tracks[0].clips.length, 2);
    assert(data.tracks[0].clips.every(clip =>
      clip.pipeline.graph.nodes.some(node => node.data.inferenceModelId === 'u2netp')));
    await launch(path);
    await waitState('clips 3');
    await matte('after reopening');
    const destination = `${directory}/mobile-person-matte.mp4`;
    await beginMp4(destination);
    let rendered = 0;
    let lastProgress = Date.now();
    await client.waitFor(async () => {
      const status = await state();
      if (status.includes('Export failed')) throw Error(status);
      const frame = Number(/Exporting MP4 · (\d+) \/ 78 frames/.exec(status)?.[1]);
      if (frame > rendered || status.includes('Finalizing MP4') || status.includes('Export complete')) {
        rendered = Math.max(rendered, frame || 0);
        lastProgress = Date.now();
      }
      assert(Date.now() - lastProgress < 120_000, `Person Matte export stopped at frame ${rendered}: ${status}`);
      return status.includes('Export complete');
    }, { timeoutMs: 2_700_000, intervalMs: 1_000, description: 'device-resident matte export finishing' });
    const frames = decodeRgb(destination, 78);
    for (const frame of [0, 22, 75]) {
      const [outside, inside] = positions.map(([x, y]) => framePixel(frames[frame], Math.floor(x * 320), Math.floor(y * 180)));
      assert(uncovered(outside) && inside[0] > 55, `decoded matte at frame ${frame}: ${outside} / ${inside}`);
    }
  }],
  ['Present the managed sequence on a native window while keeping the SDR editor view', async () => {
    await openPicture('managed-native-window', 60);
    await click('Sequence settings');
    await client.click(await control(/^Managed color/, 'Checkbox'));
    await click('Apply settings');
    await seek(1);
    await expectRgbWhere((red, green, blue) => blue > 135 && red < 45 && green < 45, 'managed editor shows the blue reference');
    const reference = [...await readPreviewPixel(0.5, 0.5)];
    const toggle = async () => {
      await click('Sequence settings');
      await click('Toggle HDR monitor');
    };
    await toggle();
    const mode = await client.waitFor(async () => {
      const status = await state();
      if (/HDR monitor (?:surface )?unavailable/.test(status)) throw Error(status);
      return /HDR monitor · (native HDR|SDR fallback)/.exec(status)?.[1];
    }, { description: 'independent native surface presents the managed program' });
    if (process.env.OPEN_QUARTZ_EXPECT_HDR_MONITOR) assert.equal(mode, process.env.OPEN_QUARTZ_EXPECT_HDR_MONITOR);
    report.hdrMonitorMode = mode;
    if (platform === 'android') {
      const png = await screenshot(join(output, 'android-native-program-monitor.png'));
      const view = decodePng(png);
      let pixels = 0;
      for (let y = Math.round(view.height * 0.08); y < view.height * 0.25; y += 4) {
        for (let x = Math.round(view.width * 0.73); x < view.width * 0.97; x += 4) {
          const [r, g, b] = view.pixels.subarray((y * view.width + x) * view.channels);
          if (b > 145 && r < 55 && g < 55) pixels++;
        }
      }
      assert(pixels > 20, 'Android composites the blue program frame in the separate monitor window');
    }
    await seek(2);
    await client.waitFor(async () => matchesRgb(await readPreviewPixel(0.5, 0.5), reference, 3),
      { description: 'the editor keeps its established SDR display transform' });
    await click('Play');
    await client.waitFor(async () => Number(/playhead (\d+) frames/.exec(await state())?.[1]) > 8,
      { description: 'playback advances while the native monitor presents frames' });
    if ((await client.byLabel('Pause', { role: 'Button' })).length) await click('Pause');
    await waitState(mode);
    await toggle();
    await waitState('HDR monitor closed');
    await seek(3);
    assert(matchesRgb(await readPreviewPixel(0.5, 0.5), reference, 3));
    await saveProject('managed-native-monitor');
  }],
  ['Exchange OTIO cuts and linked audio, relink originals, and render a ProRes master', async () => {
    await launch();
    await click('Sequence settings');
    await field('Sequence width', 320);
    await field('Sequence height', 180);
    await click('Apply settings');
    const name = 'interchange-original.mp4';
    await seedLinkedVideo(name, { color: 'blue', seconds: 1, hz: 880 });
    await seek(4);
    await click('Split');
    await waitState('clips 2');
    await click('Add marker');
    const { data: before } = await saveProject('interchange-native-original');
    const otio = `${directory}/interchange-native.otio`;
    await click('Delivery');
    await fileAction('Export OTIO', otio, 'Save OTIO timeline');
    await waitState('OTIO timeline exported');
    const timeline = JSON.parse(readDeviceFile(otio));
    assert.equal(timeline.OTIO_SCHEMA, 'Timeline.1');
    assert.deepEqual(timeline.tracks.children.map(track => track.kind), ['Video', 'Audio']);

    // Stage the same exported timeline at an unavailable URL and supply an
    // independently staged copy of the original to the native relink tool.
    const original = join(output, name);
    const relocated = join(output, 'interchange-relinked');
    mkdirSync(relocated, { recursive: true });
    copyFileSync(original, join(relocated, name));
    const relink = stageDirectory(relocated);
    const unavailable = join(output, 'interchange-offline.otio');
    const json = JSON.stringify(timeline, (key, value) => key === 'target_url' && typeof value === 'string'
      ? value.replace(name, `missing/${name}`) : value);
    writeFileSync(unavailable, json);
    await launch();
    await click('Sequence settings');
    await fileAction('Import OTIO', stage(unavailable, basename(unavailable)), 'Open OTIO timeline');
    await waitState('audio clips 2');
    await click('Media');
    const card = async () => (await client.byLabel(name, { role: 'Button' }))
      .find(item => item.typeNamesAndIds?.some(type => type.typeName === 'AssetCard'));
    assert.match((await card()).accessibleDescription, /offline/);
    await click('Media actions');
    await chooseMobileCommand('Relink folder');
    await field('File path', relink);
    await click('Search folder');
    await waitState('Relinked 1 originals');
    assert.match((await card()).accessibleDescription, /online/);
    await click('Close media');
    const { data: after } = await saveProject('interchange-native-relinked');
    const video = data => clipsOf(data).map(clip => [clip.timeline_start, clip.duration,
      clip.source_in_pts + (clip.source_subtick_numerator || 0) / (clip.source_subtick_denominator || 1)]);
    const audio = data => data.audio_tracks.flatMap(track => track.clips.map(clip => {
      const picture = clipsOf(data).find(item => item.id === clip.placement.video_id);
      assert(picture, 'PCM source remains linked to the corresponding cut');
      return [picture.timeline_start, clip.gain];
    }));
    const exportedCuts = video(before), importedCuts = video(after);
    assert.deepEqual(importedCuts.map(cut => cut.slice(0, 2)), exportedCuts.map(cut => cut.slice(0, 2)));
    for (const [index, cut] of importedCuts.entries()) {
      assert(Math.abs(cut[2] - exportedCuts[index][2]) < 0.000001, `retained sub-frame source time on cut ${index}`);
    }
    assert.deepEqual(audio(after), audio(before));
    assert.deepEqual(after.markers.map(({ frame, name }) => [frame, name]), before.markers.map(({ frame, name }) => [frame, name]));
    const destination = `${directory}/interchange-master.mov`;
    await click('Delivery');
    await chooseMobileCommand('ProRes master');
    await field('File path', destination);
    await field('Export start frame', 2);
    await field('Export end frame (exclusive)', 8);
    await click('Save ProRes master');
    let requiresDevice;
    try {
      await waitForMp4();
    } catch (error) {
      if (!simulatorVideo || !/Export failed · Cannot Encode(?=;|$)/.test(error.message)) throw error;
      assert(!deviceFileExists(destination), 'An unavailable native encoder cannot publish a movie');
      requiresDevice = 'native ProRes 422 HQ encode and PCM master verification';
    }
    if (!requiresDevice) {
      const movie = downloadDeviceFile(destination, basename(destination));
      const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
      const streams = spawnSync(ffmpeg, ['-hide_banner', '-i', movie], { encoding: 'utf8' }).stderr;
      assert.match(streams, /Video: prores \(HQ\).*yuv422p10le/);
      assert.match(streams, /Audio: pcm_s24le.*48000 Hz, stereo/);
      assert(decodeRgb(destination, 6).every(frame => dominantColor(frame) === 'blue'));
      const pcm = execFileSync(ffmpeg, ['-v', 'error', '-i', movie, '-vn', '-c:a', 'pcm_s24le', '-f', 's24le', '-']);
      assert.equal(pcm.length, 9600 * 2 * 3);
      assert(pcm.some(sample => sample !== 0));
      const originalBytes = readFileSync(movie);
      await click('Delivery');
      await chooseMobileCommand('ProRes master');
      await field('File path', destination);
      await click('Save ProRes master');
      await waitState('already exists');
      assert.deepEqual(readFileSync(downloadDeviceFile(destination, 'interchange-master-preserved.mov')), originalBytes);
    }
    timeline.tracks.children[0].children[0].OTIO_SCHEMA = 'Transition.1';
    const invalid = join(output, 'unsupported-native.otio');
    writeFileSync(invalid, JSON.stringify(timeline));
    await click('Sequence settings');
    await fileAction('Import OTIO', stage(invalid, basename(invalid)), 'Open OTIO timeline');
    await waitState('OTIO contains an unsupported item');
    await waitState('audio clips 2');
    if (requiresDevice) return { requiresDevice, verified: 'OTIO round trip, source relink and invalid transition rejection' };
  }],
  ['Crossfade adjacent audio clips and hear both source tones in the export', async () => {
    const name = 'independent-tone.wav';
    let outgoing, incoming;
    await openAudioEditFixture('audio-crossfade', data => {
      const [linked, independent] = data.audio_tracks;
      const [left] = independent.clips;
      const [right] = linked.clips;
      outgoing = left.id;
      incoming = right.id;
      left.placement = { kind: 'independent', start: 0, duration: 48000, source: 0 };
      right.placement = { kind: 'independent', start: 48000, duration: 48000, source: 46400 };
      independent.clips = [left, right];
      data.audio_tracks = [independent];
    });
    await client.click(await audioClip(name));
    await openAudioProperties();
    await setAudioProperty('Audio crossfade (samples)', 96000);
    await waitState('Crossfade needs more source audio before the incoming clip');
    await setAudioProperty('Audio crossfade (samples)', 9600);
    await click('Close inspector');
    const { data } = await saveProject('authored-audio-crossfade');
    assert.deepEqual(data.audio_tracks[0].crossfades, [{ outgoing, incoming, samples: 9600 }]);
    const file = `${directory}/crossfade-tones.mp4`;
    await beginMp4(file);
    await waitForMp4();
    const samples = decodeStereo(downloadDeviceFile(file, basename(file)));
    assert(toneAmplitude(samples, 0.68, 880) > 0.04);
    assert(toneAmplitude(samples, 0.68, 440) < 0.006);
    assert(toneAmplitude(samples, 0.93, 880, 1920) > 0.035);
    assert(toneAmplitude(samples, 0.93, 440, 1920) > 0.035);
    assert(toneAmplitude(samples, 1.2, 440) > 0.04);
    assert(toneAmplitude(samples, 1.2, 880) < 0.006);
    await client.click(await audioClip(name));
    await openAudioProperties();
    await setAudioProperty('Audio crossfade (samples)', 0);
    await click('Close inspector');
    assert.equal((await saveProject('removed-audio-crossfade')).data.audio_tracks[0].crossfades, undefined);
  }],
  ['Export a nonzero frame range with matching AAC and a zero-based output clock', async () => {
    await openAudioRangeFixture('range-audio');
    const destination = `${directory}/range-audio.mp4`;
    await beginMp4Range(destination, 12, 26);
    await waitForMp4();
    assert((await state()).includes('playhead 0 frames'), 'Export did not change the sequence playhead');
    const file = downloadDeviceFile(destination, 'range-audio.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const stride = 320 * 180 * 3;
    const pixels = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-map', '0:v:0', '-vsync', '0',
      '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-'], { maxBuffer: stride * 18 });
    assert.equal(pixels.length, stride * 14);
    for (let frame = 0; frame < 14; frame++) {
      const index = frame * stride + (90 * 320 + 160) * 3;
      const [r, g, b] = pixels.subarray(index, index + 3);
      const blue = frame >= 6 && frame < 10;
      assert(blue ? b > 225 && g < 32 && r < 25 : r > 225 && g < 32 && b < 25,
        `Output frame ${frame} samples sequence frame ${12 + frame}`);
    }
    const timestamps = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-an', '-vf', 'showinfo', '-f', 'null', '-'],
      { encoding: 'utf8' });
    assert.equal(timestamps.status, 0, timestamps.stderr);
    assert.match(timestamps.stderr, /n:\s*0\s+pts:\s*0\s+pts_time:0(?:\s|$)/);
    const samples = decodeStereo(file);
    assert(samples.length / 2 >= 22400 && samples.length / 2 < 23424);
    assert(toneAmplitude(samples, 0.03, 440) > 0.04);
    assert(toneAmplitude(samples, 0.03, 880) < 0.006);
    assert(toneAmplitude(samples, 0.34, 880) > 0.04);
  }],
  ['Ignore audio sources wholly outside the export range', async () => {
    await openAudioRangeFixture('range-offline-audio', true);
    const before = `${directory}/range-before-offline.mp4`;
    await beginMp4Range(before, 12, 20);
    await waitForMp4();
    const samples = decodeStereo(downloadDeviceFile(before, 'range-before-offline.mp4'));
    assert(toneAmplitude(samples, 0.03, 440) > 0.04);
    assert(toneAmplitude(samples, 0.03, 880) < 0.006);
    const missing = `${directory}/range-with-offline.mp4`;
    await beginMp4Range(missing, 12, 21);
    await waitState('Export failed · Audio media offline');
    assert(!deviceFileExists(missing));
  }],
  ['Solo a track, observe separated meters, and export only that track', async () => {
    await seedMixedAudio(5);
    await showAudioLanes();
    await click('Audio track Audio 2');
    await control('Solo Audio 2');
    assert.equal((await client.byLabel('Solo Audio 1', { role: 'Button' })).length, 0);
    await click('Close Audio mixer');
    await click('Audio mixer');
    await control('Solo Audio 1');
    const solo = () => control('Solo Audio 2');
    assert.equal((await solo()).accessibleDescription, 'Solo disabled');
    await client.click(await solo());
    assert.equal((await solo()).accessibleDescription, 'Solo enabled');
    await click('Play', true);
    const level = name => client.find({ label: `${name} level`, visible: false });
    await client.waitFor(async () => Number.parseInt((await level('Audio 2')).accessibleDescription, 10) > 0,
      { description: 'Soloed lane shows an active audio meter' });
    assert.equal((await level('Audio 1')).accessibleDescription, '0%');
    await click('Pause', true);
    await click('Close Audio mixer');
    const destination = `${directory}/audio-solo.mp4`;
    await beginMp4Range(destination, 0, 60);
    await waitForMp4();
    const samples = decodeStereo(downloadDeviceFile(destination, 'audio-solo.mp4'));
    assert(toneAmplitude(samples, 0.45, 440) < 0.006);
    assert(toneAmplitude(samples, 0.45, 880) > 0.04);
    await click('Undo');
    await click('Audio mixer');
    assert.equal((await solo()).accessibleDescription, 'Solo disabled');
  }],
  ['Report clipping from the mixed signal before it is clamped', async () => {
    await launch();
    await seedWav('clipping.wav', {
      source: 'aevalsrc=0.56*sin(2*PI*440*t)|0.56*sin(2*PI*440*t):s=48000:d=5:c=stereo',
    });
    await click('Audio mixer');
    await enter('Audio 1 gain (%)', '200');
    await click('Play', true);
    await waitState('Audio output 100% · clipping');
    await click('Pause', true);
    await click('Close Audio mixer');
    const { data } = await saveProject('clipping');
    assert.equal(data.audio_tracks[0].gain, 2);
  }],
  ['Measure and deliver normalized 24-bit audio and a time-aligned track stem', async () => {
    await launch();
    await seedWav('delivery-tone.wav', { seconds: 2, hz: 660 });
    const deliver = async (name, target, ceiling, stems) => {
      const folder = `${directory}/${name}.audio`;
      await click('Delivery');
      await click('Audio delivery');
      for (const [label, value] of [
        ['File path', folder], ['Target LUFS', target], ['True peak ceiling', ceiling],
        ['Export start frame', '15'], ['Export end frame (exclusive)', '45'],
      ]) {
        await field(label, value);
      }
      const checkbox = await control('Export stems', 'Checkbox');
      if (Boolean(checkbox.accessibleChecked) !== stems) await client.click(checkbox);
      await click('Save audio delivery');
      await client.waitFor(async () => {
        const current = await state();
        if (current.includes('Audio delivery failed')) throw Error(current);
        return current.includes('Audio delivery complete');
      }, { timeoutMs: 45_000, description: 'Normalized audio delivered' });
      return { folder, report: JSON.parse(readDeviceFile(`${folder}/loudness.json`)) };
    };
    const { folder, report } = await deliver('delivery', '-20', '-2', true);
    assert.equal(report.samples, 48000);
    assert.equal(report.target_lufs, -20);
    assert.equal(report.ceiling_dbtp, -2);
    assert(Math.abs(report.output.integrated_lufs + 20) < 0.2);
    assert(report.output.true_peak_dbtp <= -2);
    assert.deepEqual(report.stems.map(stem => stem.file), ['track-01.wav']);
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    for (const file of ['mix.wav', 'track-01.wav']) {
      const local = downloadDeviceFile(`${folder}/${file}`, file);
      const pcm = execFileSync(ffmpeg, ['-v', 'error', '-i', local, '-c:a', 'pcm_s24le', '-f', 's24le', '-']);
      assert.equal(pcm.length, 48000 * 2 * 3);
      assert(pcm.some(value => value));
    }
    const limited = await deliver('peak-limited', '-10', '-12', false);
    assert(limited.report.peak_limited);
    assert(limited.report.output.true_peak_dbtp <= -12);
    assert.deepEqual(limited.report.stems, []);
    await click('Delivery');
    await fileAction('Audio delivery', folder, 'Save audio delivery');
    await waitState('Audio delivery folder already exists');
    assert.equal(JSON.parse(readDeviceFile(`${folder}/loudness.json`)).target_lufs, -20);
  }],
  ['Import red on hardware and place clip', async () => {
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    if (platform === 'android') await launch();
    const failed = [];
    report.hardwareVideo = [];
    for (const [codec, encoder] of [['h264', 'libx264'], ['hevc', 'libx265']]) {
      const result = { codec };
      report.hardwareVideo.push(result);
      try {
        if (platform === 'ios' || failed.length > 0) {
          await launch();
        } else if (codec === 'hevc') {
          await click('Project menu');
          await click('New project');
          await click('Discard changes');
          await waitState('assets 0; clips 0');
        }
        const name = `hardware-${codec}.mp4`;
        const fixture = join(output, name);
        execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', 'color=c=red:s=640x360:r=30:d=1',
          '-vf', "drawbox=color=blue:t=fill:enable='gte(t,0.5)',scale=in_color_matrix=bt601:out_color_matrix=bt709",
          '-an', '-pix_fmt', 'yuv420p', '-color_primaries', 'bt709', '-colorspace', 'bt709', '-color_trc', 'bt709',
          '-c:v', encoder, '-threads', '2', '-tag:v', codec === 'hevc' ? 'hvc1' : 'avc1', '-y', fixture]);
        const video = stage(fixture, name);
        await click('Media');
        await click('Media actions');
        await fileAction('Import media', video, 'Import media');
        await waitForDecodedFirstFrame();
        await click('Add selected media');
        await waitState('clips 1');
        await expectColor('red');
        const seekHardware = async frame => {
          await seek(frame);
          await client.waitFor(async () => new RegExp(`Frame ${frame} · source PTS (?:Video 1 )?\\d+ ns`).test(await state()),
            { description: `${codec} hardware timestamp at frame ${frame}` });
        };
        await seekHardware(20);
        await expectColor('blue');
        await seekHardware(0);
        await expectColor('red');
        await screenshot(join(output, `hardware-${codec}.png`));
        await click('Play');
        await waitState('playhead 29 frames');
        await expectColor('blue');
        console.log(`[${platform}] ${codec} hardware import, seek and playback verified`);
        result.status = 'passed';
      } catch (error) {
        result.status = 'failed';
        result.error = error.message;
        failed.push(`${codec}: ${error.message}`);
      }
    }
    if (failed.length) throw Error(failed.join('\n'));
  }],
  ['Import blue and verify exact adjacent placement via media plus', async () => {
    await launch();
    await importVideo('adjacent-red.mp4', 'red');
    await click('Add selected media');
    await waitState('clips 1');
    await importVideo('adjacent-blue.mp4', 'blue');
    await waitState('assets 2');
    await expectColor('blue');
    await click('Add selected media');
    await waitState('clips 2');
    const { data } = await saveProject('adjacent');
    assert.deepEqual(clipsOf(data).map(clip => [clip.timeline_start, clip.duration]), [[0, 90], [90, 90]]);
  }],
  ['Split at frame45, lift and undo', async () => {
    await launch();
    await seedStill();
    await seek(45);
    await click('Split');
    await waitState('clips 2');
    await click('Delete clip');
    await waitState('clips 1');
    await click('Undo');
    await waitState('clips 2');
    const { data } = await saveProject('split-undo');
    assert.deepEqual(clipsOf(data).map(clip => [clip.timeline_start, clip.duration]), [[0, 45], [45, 45]]);
  }],
  ['Move with one undo/redo; black gap', async () => {
    await launch();
    await seedStill('red');
    await seedStill('blue', 2);
    await fitTimeline();
    const name = 'blue-still.png';
    const clip = await timelineClip(name);
    const zoom = clip.size.width / 90;
    await client.drag(clip, {
      x: clip.absolutePosition.x + clip.size.width / 2 + 10 * zoom,
      y: clip.absolutePosition.y + clip.size.height / 2,
    });
    const at = start => client.waitFor(async () => (await timelineClip(name)).accessibleDescription.includes(`start ${start} frames`),
      { description: `moved clip start ${start}` });
    await at(100);
    await click('Undo');
    await at(90);
    await click('Redo');
    await at(100);
    await seek(95);
    await waitState('source PTS gap ns');
    await expectColor('black');
  }],
  ['Trim both edges with actual gestures', async () => {
    await launch();
    await seedStill();
    await fitTimeline();
    const name = 'red-still.png';
    await client.click(await timelineClip(name));
    const zoom = (await timelineClip(name)).size.width / 90;
    for (const [edge, delta, expected] of [['start', 10, 'start 10 frames; duration 80'], ['end', -10, 'start 10 frames; duration 70']]) {
      const handle = await control(`Trim ${edge} of ${name}`);
      await client.drag(handle, {
        x: handle.absolutePosition.x + handle.size.width / 2 + delta * zoom,
        y: handle.absolutePosition.y + handle.size.height / 2,
      });
      await client.waitFor(async () => (await timelineClip(name)).accessibleDescription.includes(expected),
        { description: `actual ${edge} trim of the timeline clip` });
    }
  }],
  ['Inspector overlap rejection leaves clip unchanged', async () => {
    await launch();
    await seedStill('red');
    await seedStill('blue', 2);
    await fitTimeline();
    const name = 'blue-still.png';
    await client.click(await timelineClip(name));
    await click('Properties');
    const input = await control('Timeline start', 'TextInput');
    assert.equal(input.accessibleValue, '90');
    await enter('Timeline start', 20);
    await waitState('overlaps');
    await click('Close inspector');
    assert((await timelineClip(name)).accessibleDescription.includes('start 90 frames'));
  }],
  ['Cancel active drag with Escape', async () => {
    await launch();
    await seedStill('red');
    await seedStill('blue', 2);
    await fitTimeline();
    const item = await timelineClip('blue-still.png');
    const moving = client.drag(item, { x: item.absolutePosition.x + item.size.width / 2 + 65,
      y: item.absolutePosition.y + item.size.height / 2 });
    await delay(120);
    await client.key('\u001b');
    await moving;
    assert((await timelineClip('blue-still.png')).accessibleDescription.includes('start 90 frames'));
    const { data } = await saveProject('cancelled-pointer-drag');
    assert.deepEqual(clipsOf(data).map(clip => clip.timeline_start), [0, 90]);
  }],
  ['Drag media to the upper video track and render both layers', async () => {
    await launch();
    await importVideo('upper-drop-blue.mp4', 'blue');
    await click('Add selected media');
    await waitState('clips 1');
    await click('Add video track');
    await fitTimeline();
    const base = await timelineClip('upper-drop-blue.mp4');
    await importVideo('upper-drop-red.mp4', 'red');
    const asset = await selectMediaCard('upper-drop-red.mp4');
    const track = await control('Reorder Video 2');
    await client.drag(asset, { x: base.absolutePosition.x + 1,
      y: track.absolutePosition.y + track.size.height / 2 });
    await waitState('clips 2');
    await click('Close media');
    await seek(0);
    await waitState('source PTS Video 2 0, Video 1 0');
    assert((await timelineClip('upper-drop-red.mp4')).absolutePosition.y < base.absolutePosition.y);
    await expectColor('red');
    const { data } = await saveProject('dropped-upper-media-layer');
    assert.deepEqual(data.tracks.map(entry => entry.clips[0].timeline_start), [0, 0]);
  }],
  ['Drag a track header to reorder, hide and undo without moving clip timing', async () => {
    await openStackedStills('track-drag');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await expectPreviewPoint(0.1, 0.1, 'blue');
    const overlay = await control('Reorder Overlay');
    const base = await control('Reorder Background');
    await client.drag(overlay, {
      x: (overlay.absolutePosition.x ?? 0) + overlay.size.width / 2,
      y: base.absolutePosition.y + base.size.height * 0.85,
    });
    await client.waitFor(async () => (await control('Reorder Background')).absolutePosition.y <
      (await control('Reorder Overlay')).absolutePosition.y, { description: 'Dragged track is now below the background' });
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Track Background');
    await click('Hide track');
    await click('Close Video track');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const { data } = await saveProject('track-drag-undo');
    assert.deepEqual(data.tracks.map(track => track.name), ['Overlay', 'Background']);
    assert.deepEqual(clipsOf(data).map(clip => [clip.timeline_start, clip.duration]), [[0, 90], [0, 90]]);
  }],
  ['Viewer grips resize and drag the overlay with one undo per gesture', async () => {
    await openStackedStills('viewer-grips');
    await client.click(await timelineClip('red-still.png'));
    const toggle = async () => {
      await click('Toggle transform handles');
    };
    const center = element => ({ x: (element.absolutePosition.x ?? 0) + element.size.width / 2,
      y: (element.absolutePosition.y ?? 0) + element.size.height / 2 });
    await toggle();
    const resize = await control('Resize bottom right');
    const original = center(resize);
    await client.drag(resize, { x: original.x - 70, y: original.y - 40 });
    const smaller = await client.waitFor(async () => {
      const position = center(await control('Resize bottom right'));
      return position.x < original.x - 30 && position;
    }, { description: 'resize grip follows the smaller overlay' });
    const monitor = await control('Video preview', 'Image');
    const middle = center(monitor);
    await client.drag(monitor, { x: middle.x + 25, y: middle.y + 12 });
    const moved = async () => center(await control('Resize bottom right')).x >= smaller.x + 18;
    await client.waitFor(moved, { description: 'touch drag moves the selected overlay' });
    await click('Undo');
    await client.waitFor(async () => Math.abs(center(await control('Resize bottom right')).x - smaller.x) < 2,
      { description: 'one undo restores the position and keeps the resize' });
    await click('Redo');
    await client.waitFor(moved);
    await toggle();
    const { data } = await saveProject('viewer-resize-and-drag');
    const [{ transform }] = data.tracks[0].clips;
    assert(transform.scale < 0.5 && Math.hypot(transform.x, transform.y) > 0.02, JSON.stringify(transform));
  }],
  ['Monitor picking, rotation, transform properties, and reset reach actual output', async () => {
    await openStackedStills('viewer-picking');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await client.click(await control('Video preview', 'Image'));
    await click('Properties');
    assert.equal((await control('Timeline start', 'TextInput')).accessibleValue, '0');
    await click('Close inspector');
    await click('Toggle transform handles');
    const rotation = await control('Rotate clip');
    await client.drag(rotation, { x: rotation.absolutePosition.x + rotation.size.width / 2 + 60,
      y: rotation.absolutePosition.y + rotation.size.height / 2 + 9 });
    await openTransform();
    assert(Math.abs(Number((await revealProperty('clip_properties', 'Rotation (°)')).accessibleValue)) > 5);
    await client.activate(await revealProperty('clip_properties', 'Reset', 'Button'));
    assert.equal(Number((await revealProperty('clip_properties', 'Rotation (°)')).accessibleValue), 0);
    assert.equal(Number((await revealProperty('clip_properties', 'Scale')).accessibleValue), 1);
    await setClipProperty('Opacity (%)', 50);
    await click('Close inspector');
    await expectPreviewRgb(0.5, 0.5, [188, 0, 188]);
    await openTransform();
    for (const [label, value] of [['Position X (px)', 30], ['Position Y (px)', -20],
      ['Scale', 0.9], ['Rotation (°)', 12], ['Exposure (EV)', -0.5]]) {
      await setClipProperty(label, value);
      assert(Math.abs(Number((await revealProperty('clip_properties', label)).accessibleValue) - value) < 0.01,
        `native Inspector commits ${label}`);
    }
    await click('Close inspector');
    const { data } = await saveProject('viewer-authored-transform');
    const [{ transform }] = data.tracks[0].clips;
    for (const [field, expected] of Object.entries({ x: 30 / 320, y: -20 / 180, scale: 0.9,
      rotation: 12, opacity: 0.5, exposure: -0.5 })) assert(Math.abs(transform[field] - expected) < 1e-6, field);
    await click('Track Overlay');
    await click('Lock track');
    await click('Close Video track');
    await openTransform();
    assert.equal(Boolean((await revealProperty('clip_properties', 'Opacity (%)')).accessibleEnabled), false);
    await click('Close inspector');
    assert.equal((await client.byLabel('Rotate clip', { role: 'Button' })).length, 0);
    await click('Track Overlay');
    await click('Unlock track');
    await click('Close Video track');
    await openTransform();
    assert.equal(Boolean((await revealProperty('clip_properties', 'Opacity (%)')).accessibleEnabled), true);
  }],
  ['Cross-track drag keeps clip identity and a locked target rejects drops', async () => {
    const { red } = await openStackedStills('cross-track-drag', 1);
    const name = 'red-still.png';
    const source = await timelineClip(name);
    const target = await control('Reorder Spare 1');
    const destination = {
      x: source.absolutePosition.x + source.size.width / 2,
      y: target.absolutePosition.y + target.size.height / 2,
    };
    await click('Track Spare 1');
    await click('Lock track');
    await click('Close Video track');
    await client.drag(await timelineClip(name), destination);
    await waitState('Spare 1 is locked');
    assert.equal((await timelineClip(name)).absolutePosition.y, source.absolutePosition.y);
    await click('Track Spare 1');
    await click('Unlock track');
    await click('Close Video track');
    await client.drag(await timelineClip(name), destination);
    await client.waitFor(async () => (await timelineClip(name)).absolutePosition.y > source.absolutePosition.y,
      { description: 'clip moved into the destination lane' });
    const { path, data } = await saveProject('cross-track-drag-moved');
    assert.deepEqual(data.tracks.map(track => [track.name, track.clips.length]),
      [['Overlay', 0], ['Spare 1', 1], ['Background', 1]]);
    const [moved] = data.tracks[1].clips;
    assert.equal(moved.id, red.id);
    assert.equal(moved.timeline_start, red.timeline_start);
    assert.deepEqual(moved.transform, red.transform);
    await launch(path);
    await waitState('clips 2');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Play');
    await client.waitFor(async () => /playhead [1-9]\d* frames/.test(await state()),
      { description: 'reopened cross-track composite plays' });
    await click('Pause');
    await expectPreviewPoint(0.5, 0.5, 'red');
  }],
  ['Snap a timeline move and both trim edges, and toggle snapping off', async () => {
    const { red, pixels } = await openTimelineFixture('snap-edges', 'edges');
    const first = () => timelineClip(red);
    await dragTimeline(await first(), 47, pixels);
    await expectClipPositions(red, [[60, 44], [120, 16]]);
    assert.equal((await client.byLabel('Snap guide')).length, 0);
    await click('Undo');
    await click('Toggle snapping');
    await dragTimeline(await first(), 47, pixels);
    await expectClipPositions(red, [[59, 44], [120, 16]]);
    await click('Undo');
    await click('Toggle snapping');
    await dragTimeline(await first(), 47, pixels);
    await client.click(await first());
    const edge = async side => (await client.byLabel(`Trim ${side} of ${red}`, { role: 'Button' }))
      .sort((a, b) => a.absolutePosition.x - b.absolutePosition.x)[0];
    await dragTimeline(await edge('start'), 11, pixels);
    await expectClipPositions(red, [[72, 32], [120, 16]]);
    await dragTimeline(await edge('end'), 15, pixels);
    await expectClipPositions(red, [[72, 48], [120, 16]]);
    await click('Undo');
    await click('Undo');
    await click('Undo');
    await expectClipPositions(red, [[12, 44], [120, 16]]);
  }],
  ['A selected clip on another track can anchor a snapped group move', async () => {
    const { red, blue, pixels } = await openTimelineFixture('snap-group', true);
    await selectTimelinePair(red, blue);
    await dragTimeline(await timelineClip(red), 51, pixels);
    await expectClipPositions(red, [[64, 20], [90, 16]]);
    await expectClipPositions(blue, [[60, 20]]);
    await click('Undo');
    await expectClipPositions(red, [[12, 20], [90, 16]]);
    await expectClipPositions(blue, [[8, 20]]);
  }],
  ['Move and delete a multi-track selection in one undo step, and navigate a named marker', async () => {
    const { red, blue, pixels } = await openTimelineFixture('selected-group');
    await selectTimelinePair(red, blue);
    await dragTimeline(await timelineClip(red), 2, pixels);
    await expectClipPositions(red, [[9, 6], [16, 6]]);
    await expectClipPositions(blue, [[6, 6]]);
    await click('Undo');
    await expectClipPositions(red, [[7, 6], [16, 6]]);
    await expectClipPositions(blue, [[4, 6]]);
    await click('Delete clip');
    await waitState('clips 1');
    await expectClipPositions(red, [[16, 6]]);
    await expectClipPositions(blue, []);
    await click('Undo');
    await waitState('clips 3');
    await seek(7);
    await nameCurrentMarker();
    await click('Previous frame');
    await waitState('playhead 6 frames');
    await click('Go to Cutaway');
    await waitState('playhead 7 frames');
    const { data } = await saveProject('selected-group-marker');
    assert(data.markers.some(marker => marker.frame === 7 && marker.name === 'Cutaway'));
  }],
  ['Reject a conflicting group move and reopen and remove a saved timeline marker', async () => {
    const { red, blue, pixels } = await openTimelineFixture('conflicting-group');
    await seek(7);
    await nameCurrentMarker();
    const { path } = await saveProject('conflicting-group-marker');
    await launch(path);
    await waitState('clips 3');
    await fitTimeline();
    await click('Go to Cutaway');
    await waitState('playhead 7 frames');
    await timelineCommand('Marker options', 'Rename current marker');
    assert.equal((await control('Marker name', 'TextInput')).accessibleValue, 'Cutaway');
    await click('Close Name marker');
    await timelineCommand('Marker options', 'Remove marker');
    assert.equal((await client.byLabel('Go to Cutaway', { role: 'Button' })).length, 0);
    await click('Undo');
    await control('Go to Cutaway');
    await selectTimelinePair(red, blue);
    await dragTimeline(await timelineClip(red), 6, pixels);
    await waitState('Video track clips cannot overlap');
    await expectClipPositions(red, [[7, 6], [16, 6]]);
    await expectClipPositions(blue, [[4, 6]]);
  }],
  ['Slip changes source samples and Slide shifts both neighboring cuts', async () => {
    const name = 'slip-slide';
    const seed = await openExportFixture(name);
    const envelope = JSON.parse(readDeviceFile(seed));
    const track = envelope.data.tracks.at(-1);
    const [reference] = track.clips;
    const asset = envelope.data.assets.find(item => item.id === reference.asset_id);
    const second = asset.time_base.denominator / asset.time_base.numerator;
    const blue = `${name}-blue.mp4`;
    track.clips = [0, 1, 2].map(index => ({ ...reference, id: `slip-${index}`, timeline_start: index * 10,
      duration: 10, source_in_pts: asset.start_pts + index * second }));
    envelope.data.tracks = [track];
    await saveFixture('slip-slide-source', envelope);
    await waitState('clips 3');
    await fitTimeline();
    const middle = async () => (await timelineRows(blue))[1];
    await client.click(await middle());
    const zoom = (await middle()).size.width / 10;
    await timelineCommand('Trim tools', 'Slip');
    await dragTimeline(await middle(), 2, zoom);
    const sourceIn = async () => {
      await click('Properties');
      await click('Expand');
      const value = Number((await revealProperty('clip_properties', 'Source in')).accessibleValue);
      await click('Close inspector');
      return value;
    };
    const slipped = asset.start_pts + second + second * 2 / 30;
    await expectClipPositions(blue, [[0, 10], [10, 10], [20, 10]]);
    assert(Math.abs(await sourceIn() - slipped) <= 1);
    await timelineCommand('Trim tools', 'Slide');
    await dragTimeline(await middle(), 2, zoom);
    await expectClipPositions(blue, [[0, 12], [12, 10], [22, 8]]);
    assert(Math.abs(await sourceIn() - slipped) <= 1);
    await click('Undo');
    await expectClipPositions(blue, [[0, 10], [10, 10], [20, 10]]);
    await click('Undo');
    assert.equal(await sourceIn(), asset.start_pts + second);
  }],
  ['Track names, button reordering, deletion and explicit show update the editor', async () => {
    await openStackedStills('track-buttons', 1);
    await click('Track Spare 1');
    await enter('Track name', 'Spare');
    await click('Move track up');
    await click('Close Video track');
    const below = async (name, other) => (await control(`Reorder ${name}`)).absolutePosition.y >
      (await control(`Reorder ${other}`)).absolutePosition.y;
    assert(await below('Overlay', 'Spare'));
    await click('Track Spare');
    await click('Move track down');
    await click('Close Video track');
    assert(await below('Spare', 'Overlay'));
    await click('Track Overlay');
    await click('Delete empty track');
    await waitState('remove clips before deleting');
    await click('Track Spare');
    await click('Delete empty track');
    assert.equal((await client.byLabel('Reorder Spare', { role: 'Button' })).length, 0);
    await click('Track Overlay');
    await click('Hide track');
    await click('Close Video track');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Track Overlay');
    await click('Show track');
    await click('Close Video track');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const { data } = await saveProject('track-buttons-saved');
    assert.deepEqual(data.tracks.map(track => track.name), ['Overlay', 'Background']);
    assert(data.tracks[0].visible);
  }],
  ['Project rename, library search, ruler seek and Inspector timing are observable', async () => {
    await launch();
    await importVideo('search-background.mp4', 'blue', 5);
    await click('Add selected media');
    await waitState('clips 1');
    await importVideo('search-foreground.mp4', 'red', 5);
    await click('Add selected media');
    await waitState('clips 2');
    await click('Project menu');
    await click('Rename project');
    await enter('Project name', 'Mobile interaction coverage');
    await waitState('Project Mobile interaction coverage');
    await click('Media');
    await field('Search media', 'foreground');
    const card = async name => (await client.byLabel(name, { role: 'Button' }))
      .filter(item => item.typeNamesAndIds?.some(type => type.typeName === 'AssetCard'));
    await client.waitFor(async () => (await card('search-background.mp4')).length === 0 &&
      (await card('search-foreground.mp4')).length === 1, { description: 'mobile asset search filters by filename' });
    await field('Search media', '');
    await client.waitFor(async () => (await card('search-background.mp4')).length === 1,
      { description: 'clearing the asset search restores the background' });
    await click('Close media');
    await fitTimeline();
    await client.click(await control('Seek timeline ruler'));
    const position = await client.waitFor(async () => Number(/playhead (\d+) frames/.exec(await state())?.[1]),
      { description: 'tapping the ruler seeks the sequence' });
    await click('Previous frame');
    await waitState(`playhead ${position - 1} frames`);
    await client.click(await timelineClip('search-foreground.mp4'));
    await click('Properties');
    await click('Expand');
    await enter('Timeline end', 250);
    await enter('Timeline start', 155);
    await click('Close inspector');
    await client.waitFor(async () => (await timelineClip('search-foreground.mp4')).accessibleDescription.includes('start 155 frames; duration 100'),
      { description: 'Inspector commits the revised timeline start and end' });
    const before = await saveProject('mobile-interaction-before-source');
    const asset = before.data.assets.find(item => item.name === 'search-foreground.mp4');
    const scale = asset.time_base.denominator / asset.time_base.numerator;
    await client.click(await timelineClip(asset.name));
    await click('Properties');
    await click('Expand');
    await setClipProperty('Source in', asset.start_pts + scale / 2);
    await setClipProperty('Source out', asset.start_pts + scale * 2);
    await click('Close inspector');
    await client.waitFor(async () => (await timelineClip(asset.name)).accessibleDescription.includes('start 155 frames; duration 45'),
      { description: 'Source out trims the clip to 45 sequence frames' });
    const { data } = await saveProject('mobile-interaction');
    const clip = clipsOf(data).find(item => item.asset_id === asset.id);
    assert.equal(data.name, 'Mobile interaction coverage');
    assert.equal(clip.timeline_start, 155);
    assert.equal(clip.source_in_pts, asset.start_pts + scale / 2);
    assert.equal(clip.duration, 45);
  }],
  ['Scroll and edit a late clip in an 1,800-cut timeline without mounting every clip', async () => {
    const name = visualFixtureName('long-timeline-blue');
    await launch();
    await importVisualFixture(name, 'blue');
    await click('Add selected media');
    await waitState('clips 1');
    const original = await saveProject('long-timeline-source');
    const envelope = JSON.parse(readDeviceFile(original.path));
    const [track] = envelope.data.tracks;
    const source = track.clips[0];
    track.clips = Array.from({ length: 1800 }, (_, index) => ({
      ...source, id: `long-cut-${index}`, timeline_start: 10 * index, duration: 4,
    }));
    const file = 'long-timeline.oqvideo.json';
    const local = join(output, file);
    writeFileSync(local, JSON.stringify(envelope));
    await launch(stage(local, file));
    await waitState('clips 1800');
    const instances = await client.waitFor(async () => Number(/timeline window (\d+) video/.exec(await state())?.[1]),
      { description: 'mounted timeline window' });
    assert(instances < 100, `mounted ${instances} of 1800 clips`);
    await expectColor('blue');
    const mounted = async () => (await client.byLabel(name, { role: 'Button' }))
      .filter(item => item.accessibleDescription?.startsWith('Timeline start'));
    const jumpFromOverview = async fraction => {
      const slider = await client.find({ label: 'Sequence overview', role: 'Slider' });
      await client.drag(slider, { x: slider.absolutePosition.x + slider.size.width * fraction,
        y: slider.absolutePosition.y + slider.size.height / 2 });
    };
    await timelineCommand('Timeline view', 'Toggle sequence overview');
    await jumpFromOverview(0.75);
    await client.waitFor(async () => (await mounted()).some(item =>
      Number(/^Timeline start (\d+)/.exec(item.accessibleDescription)?.[1]) > 12000),
    { description: 'sequence overview jumps the timeline viewport to a distant edit' });
    await jumpFromOverview(0.01);
    await client.waitFor(async () => (await mounted()).some(item =>
      Number(/^Timeline start (\d+)/.exec(item.accessibleDescription)?.[1]) < 500),
    { description: 'sequence overview returns to early clips without changing zoom' });
    await timelineCommand('Timeline view', 'Toggle sequence overview');
    await scrollArea('timeline_scroll', -64000, 0);
    const later = await client.waitFor(async () => {
      const view = await client.find({ id: 'EditorWindow::timeline_scroll' });
      return (await mounted()).find(item => {
        const middle = item.absolutePosition.x + item.size.width / 2;
        return Number(/^Timeline start (\d+)/.exec(item.accessibleDescription)?.[1]) > 2500 &&
          middle >= view.absolutePosition.x + 20 && middle <= view.absolutePosition.x + view.size.width - 32;
      });
    }, { description: 'a distant clip appears inside the scroll viewport' });
    const start = Number(/^Timeline start (\d+)/.exec(later.accessibleDescription)[1]);
    await client.click(later);
    await waitState(`playhead ${start} frames`);
    await expectColor('blue');
    await click('Toggle snapping');
    const current = async () => (await mounted()).find(item => item.accessibleDescription.startsWith(`Timeline start ${start} frames`));
    const item = await current();
    await client.drag(item, { x: item.absolutePosition.x + item.size.width / 2 + 12,
      y: item.absolutePosition.y + item.size.height / 2 });
    await client.waitFor(async () => !await current(), { description: 'late clip moves away from the initial position' });
    await click('Undo');
    await client.waitFor(current, { description: 'undo restores the edited late clip' });
  }],
  ['Play and pause real GPU video', async () => {
    await launch();
    const seconds = 12;
    await importVideo('pause-blue.mp4', 'blue', seconds);
    await click('Add selected media');
    await waitState('clips 1');
    if (platform === 'android') {
      await client.waitFor(async () => {
        const current = await state();
        const bytes = /CPU image bytes (\d+)/.exec(current);
        // On older Android versions one input upload is possible. Neither
        // input mode should read the composed monitor back to the CPU.
        return bytes && (gpuOnlyVideo(current) ? Number(bytes[1]) === 0
          : [0, 320 * 180 * 4].includes(Number(bytes[1])));
      }, { description: 'Android monitor adds no CPU pixel readback' });
    }
    await click('Play');
    await client.waitFor(async () => /playhead [1-9]\d* frames/.test(await state()), { description: 'playhead advanced' });
    await click('Pause');
    await control('Play');
    await expectColor('blue');
    const current = (await state()).match(/playhead (\d+) frames/)?.[1];
    assert(current && Number(current) < seconds * 30 - 1, 'Paused before reaching the last frame');
    await new Promise(resolve => setTimeout(resolve, 250));
    assert.equal((await state()).match(/playhead (\d+) frames/)?.[1], current);
    const fixture = process.env.OPEN_QUARTZ_TEST_ANDROID_4K30_FIXTURE;
    if (platform === 'android' && fixture) await verifyAndroid4KPlayback(fixture);
  }],
  ['Close the native window immediately after a backward seek', async () => {
    await launch();
    const name = 'backward-seek-close.mp4';
    await importVideo(name, 'blue', 2);
    await click('Add selected media');
    await waitState('clips 1');
    const { path } = await saveProject('backward-seek-close');
    await launch(path);
    await waitState('Frame 0 ');
    await click('Play');
    await waitState('Frame 59 ');
    await fitTimeline();
    await client.click(await control('Seek timeline ruler'));
    await client.waitFor(async () => {
      const status = await state();
      const frame = Number(/; Frame (\d+) /.exec(status)?.[1]);
      const playhead = Number(/playhead (\d+) frames/.exec(status)?.[1]);
      return frame === playhead && frame > 0 && frame < 59;
    }, { description: 'the native monitor shows the exact earlier frame' });
    if (iosDevice) iosDevice.terminate();
    else if (platform === 'ios') simctl('terminate', device, id);
    else {
      adb('shell', 'input', 'keyevent', 'KEYCODE_BACK');
      await client.waitFor(async () => !adb('shell', 'dumpsys', 'activity', 'activities')
        .split('\n').some(line => /mResumedActivity|topResumedActivity/.test(line) && line.includes(id)),
      { description: 'the test activity closed after the seek' });
    }
    await launch(path);
    await waitState('Frame 0 ');
    await expectColor('blue');
  }],
  ['Save project through UI and verify source timestamps', async () => {
    await launch();
    await importVideo('save-timestamps.mp4', 'red');
    await click('Add selected media');
    await waitState('clips 1');
    await seek(45);
    await click('Split');
    await waitState('clips 2');
    const { path, data } = await saveProject('timestamps');
    const asset = data.assets[0];
    const ticksPerSecond = asset.time_base.denominator / asset.time_base.numerator;
    assert.deepEqual(clipsOf(data).map(clip => clip.source_in_pts), [asset.start_pts, asset.start_pts + ticksPerSecond * 1.5]);
    assert(!asset.path.startsWith('/'));
    await launch(path);
    await waitState('clips 2');
  }],
  ['Reopen, detect missing media and reject wrong relink', async () => {
    const name = 'reject-relink';
    await launchMissingOriginal(name);
    const wrong = join(output, `${name}-wrong.mp4`);
    writeFileSync(wrong, 'A different file');
    const path = stage(wrong, `${name}-wrong.mp4`);
    await click('Project menu');
    await fileAction('Relink media', path, 'Relink media');
    await waitState('does not match');
    await click('Media');
    assert((await client.byLabel(`${name}-original.mp4`, { role: 'Button' }))
      .some(item => item.accessibleDescription?.includes('; offline')));
  }],
  ['Relink matching original and restore hardware image', async () => {
    const name = 'correct-relink';
    const path = await launchMissingOriginal(name);
    await click('Project menu');
    await fileAction('Relink media', path, 'Relink media');
    await click('Media');
    const asset = await client.waitFor(async () => (await client.byLabel(`${name}-original.mp4`, { role: 'Button' }))
      .find(item => item.accessibleDescription?.includes('; online')), { description: 'relinked original asset' });
    await client.click(asset);
    await waitForDecodedFirstFrame();
    await expectColor('red');
    await click('Close media');
    const saved = await saveProject('correct-relink-restored');
    assert.equal(saved.data.assets.length, 1);
    assert.equal(clipsOf(saved.data).length, 1);
  }],
  ['Long media plus preserves full duration beyond GPU texture limits', async () => {
    await launch();
    const name = 'long-mobile.mp4';
    await importVideo(name, 'red', 30);
    await click('Add selected media');
    await waitState('clips 1');
    const clip = () => timelineClip(name);
    const original = 'Timeline start 0 frames; duration 900 frames';
    assert.equal((await clip()).accessibleDescription, original);
    assert.equal((await clip()).size.width, 900 * 16);
    for (let i = 0; i < 7 && (await clip()).size.width < 900 * 48; i++) {
      await timelineCommand('Timeline view', 'Zoom in');
    }
    assert.equal((await clip()).size.width, 900 * 48);
    await expectColor('red');
    await click('Undo');
    await waitState('clips 0');
    await click('Redo');
    await waitState('clips 1');
    await expectColor('red');
    await fitTimeline();
    const fitted = await clip();
    const window = await client.windowProperties();
    assert(fitted.absolutePosition.x + fitted.size.width <= window.size.width / window.scaleFactor);
    for (let i = 0; i < 6 && (await clip()).size.width >= 900; i++) {
      await timelineCommand('Timeline view', 'Zoom out');
    }
    const pixelsPerFrame = (await clip()).size.width / 900;
    assert(pixelsPerFrame < 1);
    await client.click(await clip());
    const trim = await client.waitFor(async () => (await client.byLabel(`Trim start of ${name}`, {
      role: 'Button', enabled: true,
    }))[0], { description: 'active trim handle of the selected long clip' });
    const delta = Math.round(20 / pixelsPerFrame);
    await client.drag(trim, {
      x: trim.absolutePosition.x + trim.size.width / 2 + 20,
      y: trim.absolutePosition.y + trim.size.height / 2,
    });
    await client.waitFor(async () => (await clip()).accessibleDescription ===
      `Timeline start ${delta} frames; duration ${900 - delta} frames`, { description: 'fractional zoom trim' });
    await click('Undo');
    assert.equal((await clip()).accessibleDescription, original);
  }],
  ['Export a rebased SRT sidecar and protect the existing destination', async () => {
    await launch();
    const subtitles = join(output, 'sidecar-input.srt');
    writeFileSync(subtitles, '1\n00:00:00,100 --> 00:00:00,200\nFirst cue\n第二行\n\n2\n00:00:00,200 --> 00:00:00,300\nSecond cue\n');
    const input = stage(subtitles, 'sidecar-input.srt');
    await click('Add');
    await fileAction('Import SRT', input, 'Import subtitles');
    await waitState('clips 2');
    const path = `${directory}/sidecar-result.srt`;
    const exportCues = async () => {
      await click('Delivery');
      await click('Export SRT');
      await field('Export start frame', '4');
      await field('Export end frame (exclusive)', '8');
      await field('File path', path);
      await click('Save SRT');
    };
    await exportCues();
    await waitState('Subtitle file exported');
    const expected = '1\n00:00:00,000 --> 00:00:00,066\nFirst cue\n第二行\n\n2\n00:00:00,066 --> 00:00:00,133\nSecond cue';
    assert.equal(readDeviceFile(path).trimEnd(), expected);
    await exportCues();
    await waitState('SRT export failed');
    assert.equal(readDeviceFile(path).trimEnd(), expected);
  }],
  ['Add and edit a title over video, reopen it and verify exact MP4 frames', async () => {
    await openPicture('title-blue', 6);
    await seek(2);
    await expectColor('blue');
    await click('Add');
    await click('Add title');
    await waitState('clips 2');
    const title = 'Quartz 标题';
    await click('Properties');
    await click('Expand');
    await setClipProperty('Title size (%)', 22);
    await setClipProperty('Title text', title);
    await setClipProperty('Timeline end', 4);
    await click('Close inspector');
    await expectTitlePixels();
    const { path, data } = await saveProject('title-overlay');
    const [track] = data.tracks;
    const [clip] = track.clips;
    assert.equal(track.name, 'Titles');
    assert.deepEqual(clip.title, { text: title, size_percent: 22 });
    assert.deepEqual([clip.timeline_start, clip.duration, clip.asset_id], [2, 2, undefined]);
    await launch(path);
    await waitState('clips 2');
    await seek(2);
    await expectTitlePixels();
    await client.click(await timelineClip(title));
    await click('Properties');
    await click('Expand');
    assert.equal((await control('Title text', 'TextInput')).accessibleValue, title);
    assert.equal((await control('Title size (%)', 'TextInput')).accessibleValue, '22');
    await click('Close inspector');
    await seek(4);
    await expectColor('blue');
    const frames = await exportRgb(`${directory}/title-overlay.mp4`, 6);
    frames.forEach((pixels, frame) => {
      const white = whitePixels(pixels);
      assert(frame >= 2 && frame < 4 ? white > 320 : white === 0, `title coverage on frame ${frame}: ${white}`);
      const [r, g, b] = pixels.subarray((20 * 320 + 20) * 3);
      assert(r < 25 && g < 25 && b > 220);
    });
  }],
  ['Titles work without media and title validation preserves undoable edits', async () => {
    await launch();
    await click('Sequence settings');
    await field('Sequence width', '320');
    await field('Sequence height', '180');
    await click('Apply settings');
    await click('Add');
    await click('Add title');
    await waitState('assets 0; clips 1');
    await expectTitlePixels();
    const selectedRange = () => timelineClip('Title');
    assert((await selectedRange()).accessibleDescription.includes('start 0 frames; duration 90'));
    await click('Properties');
    await click('Expand');
    await enter('Title size (%)', 31);
    await waitState('Title size must be a percentage from 1 to 30');
    await enter('Title text', '   ');
    await waitState('Title text must contain 1 to 256 characters');
    await click('Transform');
    await setClipProperty('Scale', 0.75);
    await click('Close inspector');
    await click('Toggle transform handles');
    const grip = await control('Resize bottom right');
    const before = { x: grip.absolutePosition.x + grip.size.width / 2, y: grip.absolutePosition.y + grip.size.height / 2 };
    await client.drag(grip, { x: before.x - 60, y: before.y - 35 });
    await client.waitFor(async () => (await control('Resize bottom right')).absolutePosition.x < before.x - 25,
      { description: 'the native viewer scales the generated title' });
    await click('Toggle transform handles');
    await click('Undo');
    await click('Undo');
    await waitState('assets 0; clips 1');
    await openTransform();
    assert.equal((await revealProperty('clip_properties', 'Scale')).accessibleValue, '1.000');
    await click('Close inspector');
    await seek(1);
    await click('Split');
    await waitState('clips 2');
    const rows = (await client.byLabel('Title', { role: 'Button' })).filter(row => row.accessibleDescription?.startsWith('Timeline start'));
    assert.deepEqual(rows.map(row => row.accessibleDescription).sort(),
      ['Timeline start 0 frames; duration 1 frames', 'Timeline start 1 frames; duration 89 frames']);
    await click('Undo');
    await waitState('clips 1');
    await click('Undo');
    await waitState('assets 0; clips 0');
    assert.equal((await client.byLabel('Reorder Titles', { role: 'Button' })).length, 0);
    await click('Redo');
    await waitState('assets 0; clips 1');
    await fitTimeline();
    await client.click(await selectedRange());
    await client.waitFor(async () => {
      if ((await client.byLabel('Close inspector', { role: 'Button' })).length) return true;
      const [properties] = await client.byLabel('Properties', { role: 'Button', enabled: true });
      if (properties) await client.click(properties);
      return false;
    }, { description: 'properties of the restored title' });
    if ((await client.byLabel('Expand', { role: 'Button' })).length) await click('Expand');
    await setClipProperty('Timeline end', 3);
    await click('Close inspector');
    const { data } = await saveProject('title-only');
    assert.equal(data.assets.length, 0);
    const [frame] = await exportRgb(`${directory}/title-only.mp4`, 3);
    assert(whitePixels(frame) > 40);
    assert(frame.subarray(0, 3).every(value => value < 5));
  }],
  ['Author and import multiline subtitles and burn in only their scheduled MP4 frames', async () => {
    await openPicture('subtitle-blue', 10);
    await seek(2);
    await click('Add');
    await click('Add subtitle');
    await waitState('clips 2');
    const manual = 'Handwritten cue\n第二行';
    await click('Properties');
    await click('Expand');
    await field('Subtitle text', manual);
    await click('Apply subtitle text');
    await enter('Timeline end', 4);
    await click('Close inspector');
    await expectSubtitlePixels();
    await click('Show safe areas');
    const actionSafe = await control('Action safe area', 'Image');
    const titleSafe = await control('Title safe area', 'Image');
    assert(Math.abs(titleSafe.size.width / actionSafe.size.width - 8 / 9) < 0.025);
    await click('Hide safe areas');
    assert.equal((await client.byLabel('Title safe area', { role: 'Image' })).length, 0);
    assert((await timelineClip('Handwritten cue')).accessibleDescription.includes('start 2 frames; duration 2'));
    const srt = join(output, 'burned-subtitles.srt');
    const imported = 'First SRT cue\n另一个段落';
    writeFileSync(srt, '\uFEFF' + [
      '1', '00:00:00,155 --> 00:00:00,221', ...imported.split('\n'), '',
      '2', '00:00:00,221 --> 00:00:00,276', 'Second SRT cue', '',
    ].join('\r\n'));
    await click('Add');
    await fileAction('Import SRT', stage(srt, basename(srt)), 'Import subtitles');
    await waitState('Imported 2 subtitle cues');
    await click('Undo');
    await waitState('clips 2');
    await click('Redo');
    await waitState('clips 4');
    const { path, data } = await saveProject('burned-subtitles');
    const track = data.tracks.find(track => track.subtitles);
    assert.deepEqual(track.clips.map(clip => [clip.timeline_start, clip.duration, clip.title.text]),
      [[2, 2, manual], [5, 2, imported], [7, 2, 'Second SRT cue']]);
    await launch(path);
    await waitState('clips 4');
    await seek(5);
    await expectSubtitlePixels();
    await client.click(await timelineClip('First SRT cue'));
    await click('Properties');
    await click('Expand');
    assert.equal((await control('Subtitle text', 'TextInput')).accessibleValue, imported);
    await click('Close inspector');
    const frames = await exportRgb(`${directory}/burned-subtitles.mp4`, 10);
    frames.forEach((pixels, frame) => {
      const active = [2, 3, 5, 6, 7, 8].includes(frame);
      const white = whitePixels(pixels, 70, 135, 250, 172, 185);
      let dark = 0;
      for (let y = 135; y < 172; y++) {
        for (let x = 70; x < 250; x++) {
          const [r, g, b] = pixels.subarray((y * 320 + x) * 3);
          if (r < 25 && g < 25 && b > 85 && b < 175) dark++;
        }
      }
      assert(active ? white > 60 && dark > 250 : white === 0 && dark === 0,
        `subtitle glyphs and backing on frame ${frame}, white=${white}, dark=${dark}`);
    });
  }],
  ['Import and trim a transparent PNG over video, reopen it and decode the exact output', async () => {
    await openPicture('still-overlay-background', 10);
    const overlay = transparentOverlay('transparent-overlay.png');
    const name = basename(overlay);
    const card = await importStillFile(overlay);
    assert.match(card.accessibleDescription, /160 × 90 · Still image/);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Close media');
    await click('Add video track');
    await click('Add');
    await chooseMobileCommand('Choose media');
    await click('Add selected media');
    await waitState('clips 2');
    await client.click(await timelineClip(name));
    await click('Properties');
    await click('Expand');
    await setClipProperty('Timeline start', 2);
    await setClipProperty('Timeline end', 6);
    assert.equal((await client.byLabel('Speed (%)', { role: 'TextInput' })).length, 0);
    await click('Close inspector');
    await seek(2);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Properties');
    await click('Transform');
    await click('Expand');
    await setClipProperty('Opacity (%)', 0);
    await click('Close inspector');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const { path, data } = await saveProject('transparent-still');
    const asset = data.assets.find(item => item.name === name);
    assert.equal(asset.still, true);
    assert.equal(asset.duration_pts, null);
    assert.equal(asset.path, name);
    assert.equal(data.audio_tracks, undefined);
    await launch(path);
    await waitState('clips 2');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(2);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await seek(1);
    await click('Play');
    await waitState('Frame 9 ');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    const frames = await exportRgb(`${directory}/alpha-still.mp4`, 10);
    frames.forEach((pixels, frame) => {
      const visible = frame >= 2 && frame < 6;
      assert(matchesRgb(framePixel(pixels), visible ? [255, 0, 0] : [0, 0, 255], 23), `opaque region at frame ${frame}`);
      assert(matchesRgb(framePixel(pixels, 264, 90), visible ? [188, 0, 187] : [0, 0, 255], 23),
        `translucent region at frame ${frame}`);
      assert(matchesRgb(framePixel(pixels, 22, 22), [0, 0, 255], 23), `clear region at frame ${frame}`);
    });
  }],
  ['Reject a corrupt still and relink an image by its original content', async () => {
    await launch();
    const file = transparentOverlay('relink-still-original.png');
    const name = basename(file);
    await importStillFile(file);
    await click('Add selected media');
    await waitState('clips 1');
    const source = await saveProject('relink-still-source');
    const envelope = JSON.parse(readDeviceFile(source.path));
    envelope.data.assets[0].path = 'missing-still.png';
    await saveFixture('relink-still-offline', envelope);
    await waitState('clips 1');
    await click('Media');
    assert.match((await selectMediaCard(name)).accessibleDescription, /; offline$/);
    await waitState('Media offline');
    const renamed = stage(file, 'renamed-image.asset');
    await click('Project menu');
    await fileAction('Relink media', renamed, 'Relink media');
    await click('Media');
    await client.waitFor(async () => (await client.byLabel(name, { role: 'Button' }))
      .some(item => item.accessibleDescription?.endsWith('; online')), { description: 'the renamed still is online' });
    await selectMediaCard(name);
    await expectPreviewPoint(0.5, 0.5, 'red');
    const corrupt = join(output, 'corrupt-still.png');
    writeFileSync(corrupt, 'Invalid PNG fixture');
    await click('Media actions');
    await fileAction('Import media', stage(corrupt, basename(corrupt)), 'Import media');
    await waitState('Cannot decode still image');
    assert.equal((await client.byLabel(basename(corrupt), { role: 'Button' })).length, 0);
    const { data } = await saveProject('relinked-original-still');
    assert.equal(data.assets[0].path, 'renamed-image.asset');
    assert.equal(data.assets[0].fingerprint, source.data.assets[0].fingerprint);
  }],
  ['Batch relink finds renamed originals only by content, with one undo step', async () => {
    const seed = await openExportFixture('batch-relink');
    const model = JSON.parse(readDeviceFile(seed));
    const bundle = join(output, 'relinked-media');
    const nested = join(bundle, 'camera-a');
    mkdirSync(nested, { recursive: true });
    model.data.assets.forEach((asset, index) => {
      const bytes = readFileSync(join(output, asset.name));
      writeFileSync(join(nested, `take-${index}.mp4`), bytes);
      writeFileSync(join(bundle, asset.name), Buffer.alloc(bytes.length, 17));
      asset.path = `absent/${asset.name}`;
    });
    const folder = stageDirectory(bundle);
    await saveFixture('batch-offline', model);
    await waitState('assets 2');
    const name = model.data.assets[0].name;
    await click('Media');
    assert.match((await selectMediaCard(name)).accessibleDescription, /; offline$/);
    await click('Media actions');
    await fileAction('Relink folder', folder, 'Search folder');
    await waitState('Relinked 2 originals · 0 still offline');
    assert.match((await selectMediaCard(name)).accessibleDescription, /; online$/);
    await click('Close media');
    await click('Undo');
    await click('Media');
    assert.match((await selectMediaCard(name)).accessibleDescription, /; offline$/);
    await click('Close media');
    await click('Redo');
    const { data } = await saveProject('batch-relinked');
    assert.deepEqual(data.assets.map(asset => asset.path),
      ['relinked-media/camera-a/take-0.mp4', 'relinked-media/camera-a/take-1.mp4']);
  }],
  ['Reject invalid or conflicting subtitles without changing the edit', async () => {
    await launch();
    const cue = '原始字幕';
    const importSrt = async (name, contents) => {
      const local = join(output, name);
      writeFileSync(local, contents);
      const path = stage(local, name);
      await click('Add');
      await fileAction('Import SRT', path, 'Import subtitles');
    };
    await importSrt('existing-cue.srt', `1\n00:00:00,000 --> 00:00:01,000\n${cue}\n`);
    await waitState('clips 1');
    await expectSubtitlePixels();
    await importSrt('conflicting-cues.srt', [
      '1\n00:00:00,500 --> 00:00:01,500\nConflict',
      '2\n00:00:02,000 --> 00:00:03,000\nWould otherwise fit',
    ].join('\n\n'));
    await waitState('Imported subtitles overlap');
    await importSrt('invalid-cue.srt', '1\n00:60:00,000 --> 00:60:03,000\nMalformed\n');
    await waitState('Invalid timestamp or index in SRT cue 1');
    await fitTimeline();
    await client.click(await timelineClip(cue));
    await click('Add');
    await click('Add subtitle');
    await waitState('A subtitle already covers the playhead');
    await click('Properties');
    await click('Expand');
    await field('Subtitle text', '   ');
    await click('Apply subtitle text');
    await waitState('Subtitle text must contain 1 to 256 characters');
    await click('Close inspector');
    await click('Track Subtitles');
    await click('Lock track');
    await click('Close Video track');
    await click('Add');
    await click('Add subtitle');
    await waitState('Subtitles is locked');
    await click('Undo');
    const { data } = await saveProject('subtitle-validation');
    const clips = clipsOf(data);
    assert.deepEqual(clips.map(clip => [clip.timeline_start, clip.duration, clip.title.text]), [[0, 30, cue]]);
  }],
  ['Export validates paths and preserves existing destinations', async () => {
    await launch();
    await seedStill();
    await click('Delivery');
    await fileAction('Export MP4', 'relative.mov', 'Export MP4');
    await waitState('Enter an absolute output path ending in .mp4');
    await click('Cancel');
    assert.equal((await client.byLabel('Export MP4', { role: 'Button' })).length, 0);
    const existing = join(output, 'export-existing.mp4');
    const contents = 'Existing destination must not be overwritten';
    writeFileSync(existing, contents);
    const path = stage(existing, 'export-existing.mp4');
    await click('Delivery');
    await fileAction('Export MP4', path, 'Export MP4');
    await waitState('Export target already exists');
    assert.equal(readDeviceFile(path), contents);
  }],
  ['Export the sequence and decode every frame across gaps, cuts and track overlaps', async () => {
    await openExportFixture('export-colors');
    const destination = `${directory}/export-colors.mp4`;
    await beginMp4(destination);
    await waitForMp4();
    const file = downloadDeviceFile(destination, 'export-colors.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const metadata = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-map', '0:v:0', '-t', '0', '-f', 'null', '-'],
      { encoding: 'utf8' });
    assert.equal(metadata.status, 0, metadata.stderr);
    assert.match(metadata.stderr, /Video: h264[^\n]*320x180[^\n]*30 fps/);
    const width = 320, height = 180, stride = width * height * 3;
    const pixels = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-map', '0:v:0',
      '-vsync', '0', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-'], { maxBuffer: stride * 24 });
    assert.equal(pixels.length, stride * 18, 'Every sequence frame encoded at canvas size');
    const colors = { red: [255, 0, 0], blue: [0, 0, 255], black: [0, 0, 0] };
    function check(frame, x, y, color) {
      const offset = frame * stride + (y * width + x) * 3;
      const actual = [...pixels.subarray(offset, offset + 3)];
      assert(actual.every((channel, index) => Math.abs(channel - colors[color][index]) < 36),
        `Frame ${frame} at ${x},${y} expected ${color}, got ${actual}`);
    }
    for (let frame = 0; frame < 18; frame++) {
      check(frame, 160, 90, frame >= 12 || (frame >= 3 && frame < 6) ? 'red' : frame >= 9 ? 'black' : 'blue');
      check(frame, 24, 24, frame >= 12 ? 'red' : frame >= 9 ? 'black' : 'blue');
    }
  }],
  ['Export rejects offline media in a later region and leaves no output', async () => {
    await openExportFixture('export-offline', { offline: true });
    const destination = `${directory}/export-offline.mp4`;
    await beginMp4(destination);
    await client.waitFor(async () => {
      const current = await state();
      return /Export failed.*Media offline.*export-offline-red\.mp4/.test(current);
    }, { description: 'Offline source rejected by native export' });
    assert.equal(deviceFileExists(destination), false);
  }],
  ['Cancel an active export and wait for its output cleanup', async () => {
    await launch();
    await seedStill();
    const seed = await saveProject('cancel-seed');
    const envelope = JSON.parse(readDeviceFile(seed.path));
    Object.assign(envelope.data, { width: 1280, height: 720 });
    envelope.data.tracks[0].clips[0].duration = 900;
    const local = join(output, 'cancel-long.oqvideo.json');
    writeFileSync(local, JSON.stringify(envelope));
    await launch(stage(local, 'cancel-long.oqvideo.json'));
    await waitState('clips 1');
    const destination = `${directory}/cancelled.mp4`;
    await beginMp4(destination);
    await client.waitFor(async () => /Exporting MP4 · [1-9]\d* \/ 900 frames/.test(await state()),
      { description: 'Native encoder accepted its first frame' });
    await click('Delivery');
    await click('Cancel export');
    await waitState('Export cancelled');
    assert(!deviceFileExists(destination), 'Cancelled export must not publish an MP4');
    assert(!deviceFiles().some(name => name.startsWith('.oq-export-')), 'Cancelled export removed its staged output');
  }],
  ['Dissolve real adjacent media in scrub, playback and independently decoded MP4', async () => {
    const capture = screenshot;
    const color = rgb => expectPreviewRgb(0.5, 0.5, rgb, capture);
    const { outgoing, incoming, red } = await openDissolveFixture('authored-dissolve');
    await click(`Edit cut after ${red}`);
    await waitState('playhead 6 frames');
    await click('Close inspector');
    await seek(4);
    await click('Edit outgoing cut');
    await waitState('playhead 6 frames');
    await color([0, 0, 255]);
    await click('Compare sides');
    await client.waitFor(async () => {
      const [left, right] = await readPreviewPixels([[0.25, 0.55], [0.75, 0.55]], 320, 180, capture);
      return matchesRgb(left, [255, 0, 0], 40) && matchesRgb(right, [0, 0, 255], 40);
    }, { description: 'outgoing and incoming source pictures are visible together' });
    writeFileSync(join(output, 'cut-comparison.png'), await capture());
    await click('Close comparison');
    await click('Loop cut');
    await control('Stop cut loop');
    const ticket = async () => Number(/"ticket":(\d+)/.exec(await state())?.[1]);
    if (platform === 'android') {
      const first = await ticket();
      assert(Number.isInteger(first), 'native playback counters are available');
      await client.waitFor(async () => await ticket() >= first + 2, { description: 'cut playback repeats at least twice' });
    } else {
      let previous = -1;
      let wraps = 0;
      await client.waitFor(async () => {
        const frame = Number(/; Frame (\d+) · source PTS /.exec(await state())?.[1]);
        if (!Number.isInteger(frame)) return false;
        if (previous >= 8 && frame <= 4) wraps++;
        previous = frame;
        return wraps >= 2;
      }, { intervalMs: 32, description: 'the iOS monitor visibly presents two new loop passes' });
    }
    await click('Stop cut loop');
    await control('Loop cut');
    await revealProperty('clip_properties', 'Dissolve (frames)');
    await field('Dissolve (frames)', '4');
    await revealProperty('clip_properties', 'Preview dissolve', 'Button');
    await click('Preview dissolve');
    await waitState('Preview only');
    await color([188, 0, 188]);
    assert.equal((await dissolveRows()).length, 0);
    writeFileSync(join(output, 'dissolve-before-apply.png'), await capture());
    await revealProperty('clip_properties', 'Show saved cut', 'Button');
    await click('Show saved cut');
    await color([0, 0, 255]);
    await setClipProperty('Dissolve (frames)', 4);
    await waitState('Dissolve updated');
    await click('Close inspector');
    await waitDissolve(4, 7);
    await click('Undo');
    await client.waitFor(async () => !(await dissolveRows()).length, { description: 'one undo removes the applied dissolve' });
    await click('Redo');
    await waitDissolve(4, 7);
    await seek(5);
    await color([225, 0, 137]);
    await seek(6);
    await color([188, 0, 188]);
    await seek(0);
    await click('Play');
    await waitState('Frame 11 ');
    await color([0, 0, 255]);
    const { data } = await saveProject('authored-dissolve');
    assert.deepEqual(data.tracks[0].dissolves, [{ outgoing: outgoing.id, incoming: incoming.id, frames: 4 }]);
    assert.deepEqual(clipsOf(data).map(clip => [clip.timeline_start, clip.duration]), [[0, 6], [6, 6]]);
    const frames = await exportRgb(`${directory}/dissolve-frames.mp4`, 12);
    const expected = [[255, 0, 0], [225, 0, 137], [188, 0, 188], [137, 0, 225], [0, 0, 255]];
    frames.forEach((pixels, frame) => {
      assert(matchesRgb(framePixel(pixels), expected[Math.min(4, Math.max(0, frame - 4))], 22),
        `unexpected dissolve RGB on frame ${frame}: ${[...framePixel(pixels)]}`);
    });
  }],
  ['Choose track blend modes and match composite preview to decoded MP4', async () => {
    await openFlatOverlay('mobile-track-blend');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const blend = async (steps, mode) => {
      await client.click(await control('Track Overlay'));
      await chooseCombo(trackBlend, steps, mode);
      await click('Close Video track');
    };
    await blend(1, 'Multiply');
    await expectPreviewPoint(0.5, 0.5, 'black');
    await blend(1, 'Screen');
    await expectPreviewRgb(0.5, 0.5, [255, 0, 255]);
    const frames = await exportRgb(`${directory}/blend-screen.mp4`, 18);
    assert(matchesRgb(framePixel(frames[3]), [255, 0, 255], 25));
    await blend(1, 'Overlay');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await click('Undo');
    await expectPreviewRgb(0.5, 0.5, [255, 0, 255]);
    const { path } = await saveProject('track-blend-screen');
    await launch(path);
    await waitState('clips 3');
    await client.click(await control('Track Overlay'));
    assert.equal((await trackBlend()).accessibleValue, 'Screen');
    await click('Lock track');
    assert.equal(Boolean((await trackBlend()).accessibleEnabled), false);
    await click('Close Video track');
    await click('Undo');
  }],
  ['Shape and feather a clip mask and export the same alpha composite', async () => {
    const name = 'mobile-feathered-mask';
    await openFlatOverlay(name);
    await openMaskInspector();
    await chooseCombo(maskShape, 1, 'Rectangle');
    for (const [label, value] of [['center X', 45], ['center Y', 45], ['width', 60], ['height', 60], ['feather', 25]]) {
      await setClipProperty(`Mask ${label} (%)`, value);
    }
    await setClipProperty('Mask width (%)', 0);
    await waitState('width and height must be 1–100%');
    await chooseCombo(maskShape, 1, 'Ellipse');
    await click('Close inspector');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await expectPreviewPoint(215 / 320, 119 / 180, 'blue');
    const frames = await exportRgb(`${directory}/ellipse-feather.mp4`, 18);
    const image = frames[3];
    assert(matchesRgb(framePixel(image), [255, 0, 0], 23));
    assert(matchesRgb(framePixel(image, 215, 119), [0, 0, 255], 23));
    const [r, g, b] = framePixel(image, 227, 81);
    assert(r > 90 && g < 30 && b > 90, 'feather mixes both layers in the exported image');
    const { path, data } = await saveProject('ellipse-feathered-mask');
    const [{ mask }] = data.tracks[0].clips;
    for (const [field, expected] of Object.entries({ x: 0.45, y: 0.45, width: 0.6, height: 0.6, feather: 0.25 })) {
      assert(Math.abs(mask[field] - expected) < 0.0001);
    }
    await launch(path);
    await waitState('clips 3');
    await client.click(await timelineClip(`${name}-red.mp4`));
    await openMaskInspector();
    assert.equal((await maskShape()).accessibleValue, 'Ellipse');
    await chooseCombo(maskShape, -1, 'Rectangle');
    await chooseCombo(maskShape, -1, 'None');
    await click('Close inspector');
    const removed = await saveProject('removed-feathered-mask');
    assert.equal(removed.data.tracks[0].clips[0].mask, undefined);
    for (const [history, shape] of [['Undo', 'Rectangle'], ['Undo', 'Ellipse'], ['Redo', 'Rectangle'], ['Redo', 'None']]) {
      await click(history);
      await openMaskInspector();
      assert.equal((await maskShape()).accessibleValue, shape);
      await click('Close inspector');
    }
  }],
  ['Export a custom polygon mask with a transparent exterior', async () => {
    const name = 'polygon-source.mp4';
    await launch();
    await click('Sequence settings');
    await field('Sequence width', '320');
    await field('Sequence height', '180');
    await click('Apply settings');
    await importVideo(name, 'red', 1);
    await click('Add selected media');
    await waitState('clips 1');
    await client.click(await timelineClip(name));
    await openMaskInspector();
    await chooseCombo(maskShape, 3, 'Polygon');
    await setClipProperty('Polygon vertices (x,y %)', '50,0 95,95 5,95');
    await click('Close inspector');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await expectPreviewPoint(0.15625, 0.2778, 'black');
    const { data } = await saveProject('custom-polygon-mask');
    assert.deepEqual(clipsOf(data)[0].mask.polygon.vertices.slice(0, 3), [[0.5, 0], [0.95, 0.95], [0.05, 0.95]]);
    const frames = await exportRgb(`${directory}/custom-polygon-mask.mp4`, 30);
    assert(matchesRgb(framePixel(frames[0]), [255, 0, 0], 25));
    assert(matchesRgb(framePixel(frames[0], 50, 50), [0, 0, 0], 25));
  }],
  ['Grade a picture track and the full timeline, then verify the delivered pixels', async () => {
    const name = 'shared-grade-gray.mp4';
    await launch();
    await click('Sequence settings');
    await field('Sequence width', '320');
    await field('Sequence height', '180');
    await click('Apply settings');
    await importVideo(name, '0x606060', 1);
    await click('Add selected media');
    await waitState('clips 1');
    await client.click(await timelineClip(name));
    const before = (await readPreviewPixel(0.5, 0.5))[0];
    await click('Sequence settings');
    await enter('Track exposure (EV)', 1);
    await enter('Timeline exposure (EV)', 1);
    await click('Apply settings');
    const { path, data } = await saveProject('mobile-track-and-timeline-grade');
    assert.equal(data.sequence_grade.exposure, 1);
    assert.equal(data.tracks[0].grade.exposure, 1);
    await launch(path);
    await waitState('clips 1');
    await expectRgbWhere(r => r > before + 40, 'the native monitor applies both exposure stages');
    const frames = await exportRgb(`${directory}/shared-grade.mp4`, 30);
    assert(framePixel(frames[0])[0] > before + 40);
  }],
  ['Synchronize camera angles, cut and replace without changing sound', async () => {
    const red = 'camera-a.mp4', blue = 'camera-b.mp4';
    await launch();
    await seedLinkedVideo(red, { seconds: 1, hz: 880 });
    const sourceSync = async (name, frame) => {
      await click('Media');
      await selectMediaCard(name);
      await click('Close media');
      if (frame) await sourceFrame(frame);
      await click('Source options');
      await click('Set camera sync point');
      await waitState('Camera sync point saved');
      await click('Close Source options');
    };
    await sourceSync(red, 0);
    await importVideo(blue, 'blue', 2);
    await click('Close media');
    await sourceSync(blue, 2);
    await client.click(await timelineClip(red));
    await seek(5);
    await click('Camera angles');
    await expectPreviewPoint(0.25, 0.25, 'red');
    await expectPreviewPoint(0.75, 0.25, 'blue');
    await click(`Cut to ${blue}`);
    await waitState('clips 2');
    await click(`Replace with ${red}`);
    await waitState('Camera angle selected');
    assert.equal((await timelineRows(red)).length, 2);
    await click('Close Camera angles');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    const { path, data } = await saveProject('synchronized-cameras');
    assert.equal(data.multicam.length, 2);
    const [left, right] = data.tracks[0].clips;
    assert.deepEqual([left.duration, right.timeline_start, right.duration], [5, 5, 25]);
    const asset = data.assets.find(item => item.id === right.asset_id);
    assert(Math.abs(right.source_in_pts * asset.time_base.numerator / asset.time_base.denominator - 7 / 30) < 0.0001);
    assert.deepEqual(data.audio_tracks[0].clips[0].placement, { kind: 'independent', start: 0, duration: 48000, source: 0 });
    await launch(path);
    await waitState('clips 2');
    await click('Sequence settings');
    await click('Clear camera sync');
    await click('Cancel');
    const cleared = await saveProject('cleared-camera-sync');
    assert.equal(cleared.data.multicam, undefined);
  }],
  ['Resize and remove a saved dissolve and reject missing incoming footage', async () => {
    const { red, blue, asset } = await openDissolveFixture('resize-dissolve');
    await changeDissolve(red, 4);
    await waitDissolve(4, 7);
    const { path } = await saveProject('dissolve-to-reopen');
    await launch(path);
    await waitState('clips 2');
    await fitTimeline();
    await waitDissolve(4, 7);
    await changeDissolve(red, 2);
    await waitDissolve(5, 6);
    await click('Undo');
    await waitDissolve(4, 7);
    await changeDissolve(red, 0);
    assert.equal((await dissolveRows()).length, 0);
    await client.click(await timelineClip(blue));
    await click('Properties');
    await click('Expand');
    await setClipProperty('Source in', asset.start_pts);
    await click('Close inspector');
    await changeDissolve(red, 4);
    await waitState('Not enough source before the incoming clip');
    assert.equal((await dissolveRows()).length, 0);
    assert((await timelineClip(red)).accessibleDescription.includes('start 0 frames; duration 6'));
    assert((await timelineClip(blue)).accessibleDescription.includes('start 6 frames; duration 6'));
  }],
  ['Only require visual inputs used by the range, including the incoming side of a dissolve', async () => {
    const { envelope, incoming, red } = await openDissolveFixture('range-dissolve');
    await changeDissolve(red, 4);
    await waitDissolve(4, 7);
    const outputPath = `${directory}/range-dissolve-blended.mp4`;
    await beginMp4Range(outputPath, 5, 7);
    await waitForMp4();
    const [left, middle] = decodeRgb(outputPath, 2);
    assert(matchesRgb(framePixel(left), [225, 0, 137], 22));
    assert(matchesRgb(framePixel(middle), [188, 0, 188], 22));
    const { path } = await saveProject('range-dissolve-authored');
    envelope.data = JSON.parse(readDeviceFile(path)).data;
    envelope.data.assets.find(asset => asset.id === incoming.asset_id).path = 'missing-dissolve-incoming.mp4';
    await saveFixture('range-offline-dissolve', envelope);
    await waitState('clips 2');
    const before = `${directory}/range-before-dissolve.mp4`;
    await beginMp4Range(before, 1, 4);
    await waitForMp4();
    assert(decodeRgb(before, 3).every(pixels => matchesRgb(framePixel(pixels), [255, 0, 0])));
    const files = deviceFiles();
    await beginMp4Range(`${directory}/range-in-dissolve.mp4`, 4, 5);
    await waitState('Media offline');
    assert.deepEqual(deviceFiles(), files);
  }],
  ['Animate opacity with the same interpolation in scrubbing, playback and MP4', async () => {
    await authorOpacity('fade-opacity');
    await seek(1);
    await expectPreviewRgb(0.5, 0.5, [188, 0, 188]);
    await openTransform();
    assert.equal(Number((await revealProperty('clip_properties', 'Opacity (%)')).accessibleValue), 50);
    await click('Close inspector');
    await seek(0);
    await click('Play');
    await waitState('Frame 2 ');
    await expectPreviewPoint(0.5, 0.5, 'red');
    const { data } = await saveProject('animated-opacity');
    assert.deepEqual(data.tracks[0].clips[0].opacity_keys, [{ time: 0, value: 0 }, { time: 66666666, value: 1 }]);
    const frames = await exportRgb(`${directory}/animated-opacity.mp4`, 3);
    const expected = [[0, 0, 255], [188, 0, 188], [255, 0, 0]];
    assert(frames.every((pixels, frame) => matchesRgb(framePixel(pixels), expected[frame], 22)));
  }],
  ['Remove an opacity keyframe, undo and preserve the curve across a split', async () => {
    const foreground = await authorOpacity('remove-opacity');
    const { path } = await saveProject('remove-opacity-key-source');
    await launch(path);
    await waitState('clips 2');
    await fitTimeline();
    await client.click(await timelineClip(foreground));
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await opacityAction('Remove opacity keyframe');
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Undo');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await seek(1);
    await click('Split');
    await waitState('clips 3');
    await expectPreviewRgb(0.5, 0.5, [188, 0, 188]);
    const { data } = await saveProject('split-opacity-curve');
    assert.deepEqual(data.tracks[0].clips.map(clip => [clip.timeline_start, clip.duration]), [[0, 1], [1, 2]]);
  }],
  ['Opacity keyframes continue to follow the source after changing clip speed', async () => {
    const foreground = await authorOpacity('retimed-opacity');
    await seek(1);
    await click('Split');
    await waitState('clips 3');
    const tail = (await timelineRows(foreground)).find(row => row.accessibleDescription.includes('start 1 frames'));
    assert(tail);
    await client.click(tail);
    await changeSpeed(50);
    await clipFrames(foreground, 4);
    await seek(1);
    await expectPreviewRgb(0.5, 0.5, [188, 0, 188]);
    await seek(3);
    await expectPreviewPoint(0.5, 0.5, 'red');
    const { data } = await saveProject('retimed-source-opacity');
    assert.equal(data.tracks[0].clips[1].speed_percent, 50);
    assert.equal(data.tracks[0].clips[1].opacity_keys.length, 2);
  }],
  ['Change clip speed and keep retimed video and linked audio synchronized in MP4', async () => {
    const name = 'retimed-picture-sound.mp4';
    await openSpeedFixture(name);
    await changeSpeed(200);
    await clipFrames(name, 30);
    await showAudioLanes();
    await audioRange(name, '0 samples to 48000');
    await click('Undo');
    await clipFrames(name, 60);
    await click('Redo');
    await clipFrames(name, 30);
    await expectPreviewPoint(0.5, 0.5, 'red');
    await click('Play');
    await client.waitFor(async () => /Audio output [1-9]/.test(await state()), { description: 'the 2x audio tracks playback' });
    await waitState('playhead 29 frames');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await client.waitFor(async () => !(await state()).includes('Audio output'), { description: 'retimed audio drains at the last frame' });
    const { data } = await saveProject('twice-speed-video');
    assert.equal(clipsOf(data)[0].speed_percent, 200);
    const path = `${directory}/twice-speed.mp4`;
    const frames = await exportRgb(path, 30);
    frames.forEach((frame, i) => assert(matchesRgb(framePixel(frame), i < 15 ? [255, 0, 0] : [0, 0, 255]),
      `24000-sample cut aligns at frame 15, decoded frame ${i}`));
    const samples = decodeStereo(join(output, basename(path)));
    assert(samples.length / 2 >= 48000 && samples.length / 2 < 49024);
    assert(toneAmplitude(samples, 0.1, 880) > 0.04);
    assert(toneAmplitude(samples, 0.1, 440) < 0.008);
  }],
  ['Retime rejects overlap and a locked audio link, and unlink preserves slowed audio', async () => {
    const name = 'retimed-lock-unlink.mp4';
    await openSpeedFixture(name);
    await changeSpeed(200);
    await clipFrames(name, 30);
    await click('Add');
    await chooseMobileCommand('Choose media');
    await click('Add selected media');
    await waitState('clips 2');
    await fitTimeline();
    const at = frame => client.waitFor(async () =>
      (await timelineRows(name)).find(item => item.accessibleDescription.includes(`start ${frame} frames`)),
    { description: `visible retime clip at frame ${frame}` });
    await activate(() => at(0));
    await changeSpeed(50);
    await waitState('Video track clips cannot overlap');
    assert.equal((await timelineRows(name)).length, 2);
    await click('Audio mixer');
    await click('Lock Audio 1');
    await click('Close Audio mixer');
    await changeSpeed(400);
    await waitState('Audio 1 is locked');
    assert((await at(0)).accessibleDescription.includes('duration 30 frames'));
    await click('Audio mixer');
    await click('Unlock Audio 1');
    await control('Lock Audio 1');
    await click('Close Audio mixer');
    await fitTimeline();
    await activate(() => at(30));
    await click('Properties');
    await client.waitFor(async () => {
      const selectedTiming = await revealProperty('clip_properties', 'Timeline start');
      return Number(selectedTiming.accessibleValue) === 30;
    }, { description: 'the clip inspector shows the selected clip at frame 30' });
    await click('Close inspector');
    await click('Delete clip');
    await waitState('clips 1');
    await fitTimeline();
    await activate(() => at(0));
    await changeSpeed(400);
    await clipFrames(name, 15);
    await click('Play');
    await waitState('playhead 14 frames');
    await expectPreviewPoint(0.5, 0.5, 'blue');
    await client.waitFor(async () => !(await state()).includes('Audio output'));
    await changeSpeed(50);
    await clipFrames(name, 120);
    await showAudioLanes();
    await audioRange(name, '0 samples to 192000');
    await activate(() => audioClip(name));
    await openAudioProperties();
    await client.activate(await revealAudioProperty('Unlink audio', 'Button'));
    await click('Close inspector');
    await scrollArea('timeline_scroll', 0, 1000);
    await activate(() => at(0));
    await changeSpeed(100);
    await clipFrames(name, 60);
    await showAudioLanes();
    await audioRange(name, '0 samples to 192000 · 50% speed');
    const path = `${directory}/unlinked-slowed.mp4`;
    await beginMp4(path);
    await waitForMp4();
    const samples = decodeStereo(downloadDeviceFile(path, basename(path)));
    assert(samples.length / 2 >= 192000 && samples.length / 2 < 193024);
    assert(toneAmplitude(samples, 2.5, 220) > 0.04);
    assert(toneAmplitude(samples, 2.5, 440) < 0.008);
    const { data } = await saveProject('unlinked-slowness');
    assert.equal(clipsOf(data)[0].speed_percent ?? 100, 100);
    assert.equal(data.audio_tracks[0].clips[0].placement.kind, 'independent');
  }],
  ['Queue range exports, preserve snapshots, cancel and retry individual jobs', async () => {
    const source = await openExportFixture('queue-source');
    const envelope = JSON.parse(readDeviceFile(source));
    const last = clipsOf(envelope.data).find(clip => clip.id === 'export-cut');
    const original = envelope.data.assets.find(asset => asset.id === last.asset_id);
    const missing = 'queue-original-restored.mp4';
    envelope.data.assets.push({ ...original, id: 'queue-offline-original', path: `${directory}/${missing}` });
    last.asset_id = 'queue-offline-original';
    const seedFile = join(output, 'queue-retry.oqvideo.json');
    writeFileSync(seedFile, JSON.stringify(envelope));
    const seed = stage(seedFile, basename(seedFile));
    await launch(seed);
    await waitState('clips 3');
    const occupied = `${directory}/queue-occupied.mp4`;
    const snapshot = `${directory}/queue-snapshot.mp4`;
    const cancelled = `${directory}/queue-cancelled.mp4`;
    const retry = `${directory}/queue-retry.mp4`;
    const marker = 'Preserve this existing delivery';
    const local = join(output, 'queue-marker.txt');
    writeFileSync(local, marker);
    stage(local, basename(occupied));
    await queueMp4(occupied, 0, 2);
    await waitState('Delivery added to render queue');
    await queueMp4(snapshot, 3, 6);
    await queueMp4(snapshot, 0, 3);
    await waitState('already uses that output path');
    assert.equal((await control('File path', 'TextInput')).accessibleValue, snapshot);
    await click('Cancel');
    await queueMp4(retry, 12, 14);
    await queueMp4(cancelled, 0, 2);
    await openQueue();
    await queuePhase(cancelled, 'Pending');
    await click('Cancel job', true);
    await queuePhase(cancelled, 'Cancelled');
    await click('Close queue');
    await launch(seed);
    await waitState('clips 3');
    await openQueue();
    await queuePhase(occupied, 'Pending');
    await queuePhase(snapshot, 'Pending');
    await queuePhase(retry, 'Pending');
    assert.equal((await queueJob(cancelled)).length, 0);
    assert(!deviceFileExists(snapshot));
    await click('Close queue');
    await click('Sequence settings');
    await click('New sequence');
    await waitState('clips 0');
    await click('Cancel');
    await openQueue();
    await click('Start render queue');
    await queuePhase(occupied, 'Failed');
    await queuePhase(snapshot, 'Complete');
    await queuePhase(retry, 'Failed');
    assert.equal(readDeviceFile(occupied), marker);
    assert(!deviceFileExists(cancelled));
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const file = downloadDeviceFile(snapshot, 'queue-snapshot.mp4');
    const size = 320 * 180 * 3;
    const frames = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-an', '-pix_fmt', 'rgb24',
      '-f', 'rawvideo', '-'], { maxBuffer: size * 4 });
    assert.equal(frames.length, size * 3);
    for (let frame = 0; frame < 3; frame++) {
      const [r, g, b] = frames.subarray(frame * size + (90 * 320 + 160) * 3);
      assert(r > 225 && g < 25 && b < 25, 'snapshot retains the red overlay after changing sequences');
    }
    stage(join(output, 'queue-source-red.mp4'), missing);
    await click('Retry job', true);
    await queuePhase(retry, 'Pending');
    await click('Start render queue');
    await queuePhase(retry, 'Complete');
    assert(readFileSync(downloadDeviceFile(retry, 'queue-retry.mp4')).length > 512);
  }],
  ['Cancel a running queued delivery and keep its partial output unpublished', async () => {
    const seed = await openExportFixture('queue-cancel-source');
    const envelope = JSON.parse(readDeviceFile(seed));
    const base = envelope.data.tracks.at(-1);
    base.clips = Array.from({ length: 20 }, (_, index) => ({
      ...base.clips[0], id: `queue-long-${index}`, timeline_start: index * 80, duration: 80,
    }));
    envelope.data.tracks = [base];
    const name = 'queue-cancel-project.oqvideo.json';
    const local = join(output, name);
    writeFileSync(local, JSON.stringify(envelope));
    await launch(stage(local, name));
    await waitState('clips 20');
    const destination = `${directory}/queue-active.mp4`;
    const before = deviceFiles();
    await queueMp4(destination);
    await waitState('Delivery added to render queue');
    await openQueue();
    await click('Start render queue');
    await queuePhase(destination, 'Rendering');
    await click('Cancel job');
    await queuePhase(destination, 'Cancelled');
    assert(!deviceFileExists(destination));
    assert.deepEqual(deviceFiles().filter(name => name.startsWith('.oq-export-')),
      before.filter(name => name.startsWith('.oq-export-')));
  }],
  ['Export with a scaled resolution, a different cadence and a bitrate preset', async () => {
    await openExportFixture('export-scaled');
    await click('Delivery');
    await click('Export MP4');
    await field('Export start frame', '1');
    await field('Export end frame (exclusive)', '11');
    assert.equal((await control('Export preset', 'Combobox')).accessibleValue, 'Match sequence');
    await client.click(await control('Export preset', 'Combobox'));
    await client.key('\uf701');
    await client.key('\uf701');
    await client.key('\n');
    assert.equal((await control('Export preset', 'Combobox')).accessibleValue, 'High quality 1080p');
    assert.equal((await control('Export resolution', 'Combobox')).accessibleValue, 'Fit 1080p');
    assert.equal((await control('Export bitrate', 'Combobox')).accessibleValue, 'High');
    await client.click(await control('Export preset', 'Combobox'));
    await client.key('\uf700');
    await client.key('\n');
    assert.equal((await control('Export preset', 'Combobox')).accessibleValue, 'Compact share');
    assert.equal((await control('Export resolution', 'Combobox')).accessibleValue, 'Fit 720p');
    assert.equal((await control('Export bitrate', 'Combobox')).accessibleValue, 'Compact');
    for (const [label, count, value] of [
      ['Export frame rate', 1, '24 fps'], ['Export bitrate', 1, 'High'],
    ]) {
      await client.click(await control(label, 'Combobox'));
      for (let i = 0; i < count; i++) await client.key('\uf701');
      await client.key('\n');
      assert.equal((await control(label, 'Combobox')).accessibleValue, value);
    }
    assert.equal((await control('Export preset', 'Combobox')).accessibleValue, 'Custom');
    const summary = await control('Export summary', 'Text');
    assert.match(summary.accessibleDescription, /1280 × 720 · 24\.00 fps · H\.264\s+8 frames · ~0\.31 MB video/);
    await click('Review export frames');
    await client.waitFor(async () => {
      const [panel] = await client.byId('EditorWindow::export_review_panel');
      if (!panel) return false;
      const tree = await client.tree({ root: panel.handle });
      const review = tree.elements.filter(item => /^Export sample [123]$/.test(item.accessibleLabel));
      if (review.length !== 3) return false;
      assert.deepEqual(review.map(frame => frame.accessibleDescription),
        ['Sequence frame 1', 'Sequence frame 6', 'Sequence frame 9']);
      const display = decodePng(await screenshot());
      const viewport = await client.properties(client.rootHandle);
      const samples = review.map(item => {
        const x = Math.floor((item.absolutePosition.x + item.size.width / 2) * display.width / viewport.size.width);
        const y = Math.floor((item.absolutePosition.y + item.size.height / 2) * display.height / viewport.size.height);
        const offset = (y * display.width + x) * display.channels;
        return display.pixels.subarray(offset, offset + 3);
      });
      return samples.slice(0, 2).every(pixel => matchesRgb(pixel, [0, 0, 255], 40))
        && matchesRgb(samples[2], [0, 0, 0], 15);
    }, { description: 'export review shows the two blue frames and black gap sampled by the selected cadence' });
    await click('Close export frame review');
    assert((await state()).includes('playhead 0 frames'));
    const destination = `${directory}/export-scaled.mp4`;
    await field('File path', destination);
    await click('Export MP4');
    await waitForMp4();
    const file = downloadDeviceFile(destination, 'export-scaled.mp4');
    const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
    const metadata = spawnSync(ffmpeg, ['-hide_banner', '-i', file, '-map', '0:v:0', '-t', '0', '-f', 'null', '-'],
      { encoding: 'utf8' });
    assert.equal(metadata.status, 0, metadata.stderr);
    assert.match(metadata.stderr, /Video: h264[^\n]*1280x720[^\n]*24 fps/);
    const pixels = execFileSync(ffmpeg, ['-v', 'error', '-i', file, '-map', '0:v:0',
      '-vsync', '0', '-vf', 'scale=32:18', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-']);
    const stride = 32 * 18 * 3;
    const expected = ['blue', 'blue', 'red', 'red', 'blue', 'blue', 'blue', 'black'];
    assert.equal(pixels.length, expected.length * stride);
    for (const [frame, color] of expected.entries()) {
      const offset = frame * stride + (9 * 32 + 16) * 3;
      const [red, , blue] = pixels.subarray(offset, offset + 3);
      assert.equal(red > 220 ? 'red' : blue > 220 ? 'blue' : 'black', color, `Scaled source sample ${frame}`);
    }
  }],
  ['Reject invalid export frames and preserve drafts until cancellation', async () => {
    await launch();
    await seedStill();
    await click('Delivery');
    await click('Export MP4');
    const start = 'Export start frame';
    const end = 'Export end frame (exclusive)';
    assert.equal((await control(start, 'TextInput')).accessibleValue, '0');
    assert.equal((await control(end, 'TextInput')).accessibleValue, '90');
    const path = `${directory}/export-invalid-range.mp4`;
    await field('File path', path);
    await field(start, 'bad');
    await click('Export MP4');
    await waitState('Export frame values must be non-negative integers');
    assert.equal((await control(start, 'TextInput')).accessibleValue, 'bad');
    await field(start, '22');
    for (const frame of ['22', '91']) {
      await field(end, frame);
      await click('Export MP4');
      await waitState('Export range must satisfy');
      assert.equal((await control(end, 'TextInput')).accessibleValue, frame);
    }
    assert.equal(deviceFileExists(path), false, 'Invalid export cannot create a destination');
    await click('Cancel');
    await click('Delivery');
    await click('Export MP4');
    assert.equal((await control(start, 'TextInput')).accessibleValue, '0');
    assert.equal((await control(end, 'TextInput')).accessibleValue, '90');
    await click('Cancel');
  }],
  ['Read live histogram, waveform, RGB parade and vectorscope from the program monitor', async () => {
    await launch();
    await seedStill('blue');
    await seedStill('red', 2);
    await seek(0);
    const choose = async name => {
      const [current] = await client.byLabel('Change color scope', { role: 'Button' });
      if (current) await client.click(current);
      else await click('Color scopes');
      await client.click(await control(name));
      await client.waitFor(async () => !(await client.byLabel('Close Color scopes', { role: 'Button' })).length,
        { description: 'choosing a scope returns to the video monitor' });
    };
    const plot = async (pattern, check) => client.waitFor(async () => {
      const result = pattern.exec((await control('Color scope plot', 'Image')).accessibleDescription);
      return result && check(result.slice(1).map(Number));
    }, { description: String(pattern) });
    const peaks = /RGB peak levels · R (\d+) · G (\d+) · B (\d+)/;
    await choose('RGB histogram');
    await plot(peaks, ([r, g, b]) => b > 220 && r < 25 && g < 25);
    await seek(90);
    await plot(peaks, ([r, g, b]) => r > 220 && g < 25 && b < 25);
    await choose('Luma waveform');
    await plot(/Luma levels · (\d+)–(\d+)/, ([low, high]) => low >= 45 && high <= 65);
    await choose('RGB parade');
    await plot(/RGB parade levels · R (\d+)–(\d+) · G (\d+)–(\d+) · B (\d+)–(\d+)/,
      ([, r, , g, , b]) => r > 220 && g < 25 && b < 25);
    await choose('Vectorscope');
    await plot(/Vectorscope · Cb (-?\d+)–(-?\d+) · Cr (-?\d+)–(-?\d+)/,
      ([cb, , , cr]) => cb < -20 && cr > 100);
    await click('Nodes');
    await control('Color scopes');
    await control('Color scope plot', 'Image');
    await click('Close scopes');
    assert.equal((await client.byLabel('Color scope plot', { role: 'Image' })).length, 0);
    await choose('RGB histogram');
    await click('Edit');
    await control('Color scope plot', 'Image');
    await click('Close scopes');
  }],
  ['Create, rename, duplicate and reopen independent sequences sharing one media library', async () => {
    await launch();
    await seedStill();
    const select = async (key, count, name) => {
      await client.click(await control('Active sequence', 'Combobox'));
      for (let i = 0; i < count; i++) await client.key(key);
      await client.key('\n');
      await client.waitFor(async () => (await control('Active sequence', 'Combobox')).accessibleValue === name,
        { description: `active sequence ${name}` });
    };
    await click('Sequence settings');
    await click('New sequence');
    await waitState('assets 1; clips 0');
    await enter('Sequence name', 'Delivery');
    await field('Sequence width', '640');
    await field('Sequence height', '360');
    await click('Apply settings');
    await click('Sequence settings');
    await select('\uf700', 1, 'Sequence 1');
    await waitState('assets 1; clips 1');
    await click('Duplicate sequence');
    assert.equal((await control('Sequence name', 'TextInput')).accessibleValue, 'Sequence 1 copy');
    await click('Cancel');
    await fitTimeline();
    await client.click(await timelineClip('red-still.png'));
    await seek(45);
    await click('Split');
    await waitState('clips 2');
    await click('Sequence settings');
    await select('\uf700', 2, 'Sequence 1');
    await waitState('assets 1; clips 1');
    await click('Cancel');
    const { path, data } = await saveProject('multiple-sequences');
    assert.equal(data.sequence_name, 'Sequence 1');
    assert.equal(data.other_sequences.find(slot => slot.name === 'Delivery').width, 640);
    assert.equal(clipsOf(data.other_sequences.find(slot => slot.name === 'Sequence 1 copy')).length, 2);
    await launch(path);
    await waitState('assets 1; clips 1');
    await click('Sequence settings');
    await select('\uf701', 1, 'Delivery');
    await waitState('assets 1; clips 0');
    assert.equal((await control('Sequence width', 'TextInput')).accessibleValue, '640');
    await click('Cancel');
    await click('Undo');
    await waitState('assets 1; clips 1');
  }],
  ['The real catalog Invert transforms red GPU video to cyan', async () => {
    await launch();
    await importVideo('invert-red.mp4', 'red');
    await click('Add selected media');
    await waitState('clips 1');
    await click('Nodes');
    await click('Add node');
    await click('Try effects on clip');
    const audition = async (effect, color) => {
      await field('Search nodes', effect);
      await client.click(await control(`Preview ${effect} node`));
      await control(`Previewing ${effect}`, 'Text');
      await expectPreviewRgb(0.5, 0.5, color, screenshot);
    };
    await audition('Grayscale', [76, 76, 76]);
    await audition('Threshold', [255, 255, 255]);
    await audition('Invert', [0, 255, 255]);
    await click('Close node catalog');
    const draftGraph = clipsOf((await saveProject('invert-audition')).data)[0].pipeline.graph;
    assert.deepEqual(draftGraph.nodes.map(node => node.id).sort(), ['output', 'video']);
    await click('Cancel effect preview');
    await expectColor('red');
    await click('Add node');
    await audition('Invert', [0, 255, 255]);
    await click('Close node catalog');
    await click('Apply previewed effect');
    await expectColor('cyan');
    await click('Undo'); await expectColor('red');
    await click('Redo'); await expectColor('cyan');
    assert.equal((await client.byLabel('Shader source', { role: 'TextInput', visible: false })).length, 0);
    assert.equal((await client.byLabel('Apply shader', { role: 'Button', visible: false })).length, 0);
    const graph = clipsOf((await saveProject('invert-hardware')).data)[0].pipeline.graph;
    const invert = graph.nodes.find(node => graph.edges.some(edge => edge.source === 'video' && edge.target === node.id));
    assert(invert && invert.id !== 'output');
    assert(graph.edges.some(edge => edge.source === invert.id && edge.target === 'output'));
  }],
  ['Create two real hardware-decoded clips through the native UI', async () => {
    await openNodeClip('nodes-red.mp4', 2);
    assert.deepEqual((await graphNodes()).map(graphNodeId).sort(), ['output', 'video']);
    const { data } = await saveProject('nodes-two-hardware-clips');
    assert.deepEqual(clipsOf(data).map(clip => [clip.timeline_start, clip.duration]), [[0, 90], [90, 90]]);
  }],
  ['Clip switching isolates graphs and uses the same final video viewer', async () => {
    await openNodeClip(visualFixtureName('nodes-red'), 2);
    await selectGraphNode('video');
    const invert = await addInvert();
    await expectColor('cyan');
    await click(`Pipeline for ${nodeBlue}`);
    await client.waitFor(async () => (await graphNodes()).length === 2, { description: 'unedited blue graph' });
    await expectColor('blue');
    await click(`Pipeline for ${visualFixtureName('nodes-red')}`);
    await client.waitFor(async () => (await graphNodes()).some(item => graphNodeId(item) === invert),
      { description: 'original edited red graph' });
    await expectColor('cyan');
  }],
  ['Shared custom shader editor applies real constant green output', async () => {
    const name = visualFixtureName('constant-shader-red');
    const { custom } = await addCustomShader(name);
    await changeShader(shaderGreen);
    await click('Close inspector');
    await greenPreview();
    const { data } = await saveProject('constant-green-shader');
    assert.equal(clipForMedia(data, name).pipeline.graph.nodes.find(node => node.id === custom).data.shaderCode, shaderGreen);
  }],
  ['Downstream effect order, real port reconnection and serial removal change GPU pixels', async () => {
    const name = visualFixtureName('shader-order-red');
    const { custom } = await addCustomShader(name);
    await changeShader(shaderGreen);
    await click('Close inspector');
    await greenPreview();
    await selectGraphNode(custom);
    const downstream = await addInvert();
    const magenta = () => expectPreviewRgb(0.5, 0.5, [255, 0, 255]);
    await magenta();
    await activate(() => portForNode(custom, 'Output', 'fragColor'));
    await activate(() => portForNode('output', 'Input', 'image'));
    await greenPreview();
    const graph = (await saveProject('mobile-shader-reconnected')).data;
    assert(clipForMedia(graph, name).pipeline.graph.edges.some(edge => edge.source === custom && edge.target === 'output'));
    await click('Undo');
    await magenta();
    await selectGraphNode(downstream);
    await click('Parameters');
    await click('Delete node');
    await click('Close inspector');
    await greenPreview();
    await click('Undo');
    await magenta();
    await click('Redo');
    await greenPreview();
    const removed = clipForMedia((await saveProject('mobile-shader-removed')).data, name).pipeline.graph;
    assert(!removed.nodes.some(node => node.id === downstream));
    assert(removed.edges.some(edge => edge.source === custom && edge.target === 'output'));
  }],
  ['Bad shader syntax preserves the last valid frame and saved document', async () => {
    const { custom } = await addCustomShader(visualFixtureName('rejected-shader-red'));
    await changeShader(shaderGreen);
    await click('Close inspector');
    await greenPreview();
    const before = (await saveProject('valid-shader-baseline')).data;
    await selectGraphNode(custom);
    await click('Parameters');
    await changeShader(shaderBad);
    await control('Pipeline error', 'Text');
    assert.equal((await shaderInput()).accessibleValue, shaderBad);
    await click('Close inspector');
    await greenPreview();
    await click('Parameters');
    await click('Discard changes');
    await client.waitFor(async () => (await shaderInput()).accessibleValue === shaderGreen,
      { description: 'discard brings back the most recent valid shader' });
    await click('Close inspector');
    const after = (await saveProject('rejected-shader-result')).data;
    assert.deepEqual(after, before);
  }],
  ['Uniform edits and label edits use real Inspector commits and one-step history', async () => {
    const { custom } = await addCustomShader(visualFixtureName('shader-label-red'));
    const originalLabel = (await graphNode(custom)).accessibleLabel;
    await applyShaderGain();
    await click('Close inspector');
    await click('Undo');
    await greenPreview();
    await click('Redo');
    await dimGreenPreview();
    await click('Parameters');
    await renameShader('Green grade');
    await click('Close inspector');
    await click('Undo');
    assert.equal((await graphNode(custom)).accessibleLabel, originalLabel);
    await click('Redo');
    assert.equal((await graphNode(custom)).accessibleLabel, 'Select node Green grade');
    await dimGreenPreview();
  }],
  ['Save preserves graph, uniforms, layout, clip isolation and source timestamps', async () => {
    const name = visualFixtureName('shader-persistence-red');
    const { custom, original } = await addCustomShader(name, 2);
    await applyShaderGain();
    await renameShader('Green grade');
    await click('Close inspector');
    await click('Fit graph in view');
    const world = async () => /World x: ([^;]+); World y: ([^;]+)/.exec((await graphNode(custom)).accessibleDescription).slice(1, 3).map(Number);
    const before = await world();
    const item = await graphNode(custom);
    await client.drag(item, { x: item.absolutePosition.x + item.size.width / 2 + 24,
      y: item.absolutePosition.y + item.size.height / 2 + 12 });
    const position = await client.waitFor(async () => {
      const current = await world();
      return current.some((axis, index) => Math.abs(axis - before[index]) > 1) && current;
    }, { description: 'authored graph layout' });
    const { data } = await saveProject('custom-graph-persistence');
    const saved = clipForMedia(data, name).pipeline.graph.nodes.find(node => node.id === custom);
    assert.equal(saved.data.label, 'Green grade');
    assert.equal(saved.data.shaderCode, shaderGain);
    assert.equal(saved.data.uniforms.gain, 0.25);
    for (const [index, axis] of ['x', 'y'].entries()) assert(Math.abs(saved.position[axis] - position[index]) < 0.0001);
    assert.deepEqual(clipForMedia(data, nodeBlue).pipeline, clipForMedia(original, nodeBlue).pipeline);
    for (const media of [name, nodeBlue]) {
      const snapshot = clipForMedia(original, media), edited = clipForMedia(data, media);
      for (const key of ['timeline_start', 'duration', 'source_in_pts', 'source_subtick_numerator', 'source_subtick_denominator'])
        assert.equal(edited[key], snapshot[key], `${media} stable ${key}`);
    }
  }],
  ['Reopen real native window restores editable graph and actual per-clip GPU output', async () => {
    const name = visualFixtureName('reopen-shader-red');
    const { custom } = await addCustomShader(name, 2);
    await applyShaderGain();
    await renameShader('Green grade');
    await click('Close inspector');
    const saved = await saveProject('native-reopen-shader');
    await launch(saved.path);
    await waitState('clips 2');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await dimGreenPreview();
    await selectGraphNode(custom);
    assert.equal((await graphNode(custom)).accessibleLabel, 'Select node Green grade');
    await click('Parameters');
    assert.equal(Number((await nodeProperty('Uniform gain', 'TextInput')).accessibleValue), 0.25);
    await click('Close inspector');
    await click(`Pipeline for ${nodeBlue}`);
    await client.waitFor(async () => (await graphNodes()).length === 2, { description: 'untouched blue graph remains isolated' });
    await expectColor('blue');
    await click(`Pipeline for ${name}`);
    await dimGreenPreview();
    assert.deepEqual((await saveProject('native-reopened-shader')).data, saved.data);
  }],
  ['Node drag commits layout, and undo/redo restore exact world coordinates', async () => {
    await openNodeClip(visualFixtureName('graph-drag-red'));
    await selectGraphNode('video');
    const invert = await addInvert();
    await expectColor('cyan');
    const position = async () => {
      const description = (await graphNode(invert)).accessibleDescription;
      const x = Number(/World x: ([^;]+)/.exec(description)?.[1]);
      const y = Number(/World y: ([^;]+)/.exec(description)?.[1]);
      assert(Number.isFinite(x) && Number.isFinite(y));
      return [x, y];
    };
    const item = await graphNode(invert);
    const before = await position();
    await client.drag(item, {
      x: item.absolutePosition.x + item.size.width / 2 + 24,
      y: item.absolutePosition.y + item.size.height / 2 + 12,
    });
    const after = await client.waitFor(async () => {
      const actual = await position();
      return actual.some((value, axis) => Math.abs(value - before[axis]) > 1) && actual;
    }, { description: 'node drag changes persisted world position' });
    await click('Undo');
    assert.deepEqual(await position(), before);
    await click('Redo');
    assert.deepEqual(await position(), after);
    await expectColor('cyan');
    const { data } = await saveProject('graph-drag-history');
    const node = clipsOf(data)[0].pipeline.graph.nodes.find(node => node.id === invert);
    assert([node.position.x, node.position.y].every((value, axis) => Math.abs(value - after[axis]) < 0.0001));
  }],
  ['Duplicate, switch and remove independent grade versions on a clip', async () => {
    const name = visualFixtureName('versioned-grade-red');
    await openNodeClip(name);
    await gradeVersions();
    await click('Duplicate grade');
    await enter('Grade version name', 'Night');
    assert.equal((await control('Grade version', 'Combobox')).accessibleValue, 'Night');
    await click('Close versions');
    await selectGraphNode('video');
    await addInvert();
    await expectColor('cyan');
    const choose = async (key, label) => {
      await gradeVersions();
      await client.click(await control('Grade version', 'Combobox'));
      await client.key(key);
      await client.key('\n');
      await client.waitFor(async () => (await control('Grade version', 'Combobox')).accessibleValue === label,
        { description: `active grade ${label}` });
      await click('Close versions');
    };
    await choose('\uf700', 'Original');
    await expectColor('red');
    await choose('\uf701', 'Night');
    await expectColor('cyan');
    const { path, data } = await saveProject('night-grade');
    const versions = clipsOf(data)[0].grade_versions;
    assert.equal(versions.active.name, 'Night');
    assert.equal(versions.alternatives[0].label.name, 'Original');
    assert.equal(versions.alternatives[0].pipeline.graph.nodes.length, 2);
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await expectColor('cyan');
    await gradeVersions();
    assert.equal((await control('Grade version', 'Combobox')).accessibleValue, 'Night');
    await click('Remove grade');
    assert.equal((await control('Grade version', 'Combobox')).accessibleValue, 'Original');
    await click('Close versions');
    await expectColor('red');
    await click('Undo');
    await expectColor('cyan');
    assert(!(await state()).includes('Unsaved changes'));
  }],
  ['Native bypass, stage reset, cancellation and wheel drag retain one-gesture history', async () => {
    const name = visualFixtureName('corrector-wheel-red');
    const corrector = await openCorrector(name, 2);
    await editExposure(-2);
    await dimCyan();
    const toggle = toggleNodeCheckbox;
    await click('Parameters');
    await toggle('Corrector enabled');
    await click('Close inspector');
    await expectColor('cyan');
    const bypassed = (await saveProject('wheel-native-bypassed')).data;
    const correctorIn = data => clipForMedia(data, name).pipeline.graph.nodes
      .find(node => node.id === corrector).data.colorCorrector;
    assert.equal(correctorIn(bypassed).enabled, false);
    await click('Parameters');
    await toggle('Corrector enabled');
    await toggle('Primaries enabled');
    await click('Close inspector');
    await expectColor('cyan');
    await click('Parameters');
    await toggle('Primaries enabled');
    await client.activate(await nodeProperty('Reset Primaries'));
    await click('Close inspector');
    await expectColor('cyan');
    await click('Undo');
    await dimCyan();
    const before = (await saveProject('wheel-native-before')).data;
    await click('Parameters');
    const draft = await exposureInput();
    await client.click(draft);
    await client.setValue(draft, '-1');
    await click('Discard changes');
    await client.waitFor(async () => Number((await exposureInput()).accessibleValue) === -2,
      { description: 'cancel restores the last committed exposure' });
    await click('Close inspector');
    await dimCyan();
    assert.deepEqual((await saveProject('wheel-native-cancel')).data, before);
    await click('Parameters');
    await client.setValue(await exposureInput(), '-1');
    await click('Close inspector');
    await click(`Pipeline for ${nodeBlue}`);
    await expectColor('blue');
    await click(`Pipeline for ${name}`);
    await selectGraphNode(corrector);
    await dimCyan();
    await click('Parameters');
    assert.equal(Number((await exposureInput()).accessibleValue), -2);
    await client.activate(await nodeProperty('Corrector primaries Offset'));
    const wheel = await nodeProperty('Offset color wheel; arrow keys adjust, Escape cancels');
    await client.drag(wheel, { x: wheel.absolutePosition.x + wheel.size.width / 2 + 20,
      y: wheel.absolutePosition.y + wheel.size.height / 2 + 8 });
    await client.waitFor(async () => Math.abs(Number((await nodeProperty('Corrector Offset R', 'TextInput')).accessibleValue)) > 0.001,
      { description: 'the released native wheel committed offset' });
    await click('Close inspector');
    const after = (await saveProject('wheel-native-committed')).data;
    assert.notDeepEqual(correctorIn(after), correctorIn(before));
    await click('Undo');
    await dimCyan();
    assert.deepEqual((await saveProject('wheel-native-undo')).data, before);
    await click('Redo');
    assert.deepEqual((await saveProject('wheel-native-redo')).data, after);
  }],
  ['Native Corrector clipboard and split clones own independent typed configurations', async () => {
    const name = visualFixtureName('corrector-clones');
    const original = await openCorrector(name, 2);
    await editExposure(-2);
    await dimCyan();
    await click('More');
    await chooseMobileCommand('Copy nodes');
    await selectGraphNode('output');
    const before = new Set((await graphNodes()).map(graphNodeId));
    await click('More');
    await chooseMobileCommand('Paste nodes');
    const pasted = await client.waitFor(async () => (await graphNodes()).map(graphNodeId).find(id => !before.has(id)),
      { description: 'independent pasted Corrector node' });
    await selectGraphNode(pasted);
    await editExposure(-1);
    const value = (clip, id) => clip.pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector.primaries.exposure;
    let data = (await saveProject('corrector-copy')).data;
    assert.equal(value(clipsOf(data)[0], original), -2);
    assert.equal(value(clipsOf(data)[0], pasted), -1);
    await click('More');
    await chooseMobileCommand('Delete selected nodes');
    await dimCyan();
    await click('Undo');
    data = (await saveProject('corrector-copy-undo')).data;
    assert.equal(value(clipsOf(data)[0], pasted), -1);
    await click('Redo');
    await dimCyan();
    const baseline = (await saveProject('corrector-before-split')).data;
    await click('Edit');
    await seek(1);
    await click('Split');
    await waitState('clips 3');
    await click('Nodes');
    await selectGraphNode(original);
    await editExposure(-1);
    data = (await saveProject('split-corrector-copy')).data;
    const asset = data.assets.find(item => item.name === name);
    const halves = clipsOf(data).filter(clip => clip.asset_id === asset.id).sort((a, b) => a.timeline_start - b.timeline_start);
    assert.deepEqual(halves.map(clip => value(clip, original)), [-2, -1]);
    await click('Undo');
    await click('Undo');
    await waitState('clips 2');
    data = (await saveProject('undo-corrector-split')).data;
    assert.deepEqual(data.tracks, baseline.tracks);
    await click(`Pipeline for ${nodeBlue}`);
    await expectColor('blue');
    await click(`Pipeline for ${name}`);
    await dimCyan();
  }],
  ['Save and reopen restore the actual native Corrector and managed GPU result', async () => {
    const name = visualFixtureName('restore-corrector');
    const corrector = await openCorrector(name, 2);
    await editExposure(-2);
    await dimCyan();
    const { path, data } = await saveProject('managed-native-corrector');
    await launch(path);
    await waitState('clips 2');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await click('Fit graph in view');
    await selectGraphNode(corrector);
    await dimCyan();
    await click('Parameters');
    assert.equal(Number((await exposureInput()).accessibleValue), -2);
    assert.equal((await client.byLabel('Shader source', { role: 'TextInput' })).length, 0);
    await click('Close inspector');
    await click('Play');
    await client.waitFor(async () => (await client.byLabel('Pause', { role: 'Button' })).length > 0,
      { description: 'native transport is playing' });
    await click('Parameters');
    const exposure = await exposureInput();
    await client.click(exposure);
    await client.setValue(exposure, '-1');
    await click('Discard changes');
    await client.waitFor(async () => Number((await exposureInput()).accessibleValue) === -2,
      { description: 'discard restores the reopened exposure' });
    await click('Close inspector');
    assert.equal((await client.byLabel('Pause', { role: 'Button' })).length, 0);
    const reopened = (await saveProject('managed-native-corrector-reopened')).data;
    assert.deepEqual(reopened, data);
  }],
  ['Mix ACEScg channels in the native grade, bypass and reset the matrix', async () => {
    const name = visualFixtureName('native-mixer-red');
    await openNodeClip(name);
    await selectGraphNode('video');
    const corrector = await addGraphNode('Color Corrector');
    await selectGraphNode(corrector);
    await click('Parameters');
    await client.activate(await nodeProperty('Corrector palette RGB Mixer'));
    await editNodeProperty('Corrector Red output from red', 0);
    await click('Close inspector');
    const mixed = () => expectRgbWhere((r, g) => r < 120 && g > 35, 'ACEScg channel mixing changes the red picture');
    await mixed();
    const { path, data } = await saveProject('rgb-mixer-authored');
    const [clip] = clipsOf(data);
    assert.deepEqual(clip.pipeline.graph.nodes.find(node => node.id === corrector).data.colorCorrector.rgbMixer.red, [0, 0, 0]);
    const toggle = async () => {
      await click('Parameters');
      await client.click(await nodeProperty('RGB Mixer enabled', 'Checkbox'));
      await click('Close inspector');
    };
    await toggle();
    await expectColor('red');
    await toggle();
    await mixed();
    await click('Parameters');
    await client.activate(await nodeProperty('Reset RGB Mixer'));
    await click('Close inspector');
    await expectColor('red');
    await click('Undo');
    await mixed();
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await mixed();
  }],
  ['Shape master and per-channel curves from the native grade inspector', async () => {
    const name = 'curves-neutral.mp4';
    // The simulator's display screenshot applies its managed SDR display
    // conversion to the identity grey. The authored curve values stay exact.
    const identityGrey = simulator ? [123, 140] : [123, 132];
    await launch();
    await importVideo(name, '0x808080');
    await click('Add selected media');
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await selectGraphNode('video');
    const corrector = await addGraphNode('Color Corrector');
    await selectGraphNode(corrector);
    await expectNeutral(...identityGrey);
    await click('Parameters');
    await client.activate(await nodeProperty('Corrector palette Curves'));
    await editNodeProperty('Corrector Mid grey (+0 EV)', -2);
    await applyCorrectorDraft();
    for (const channel of ['Red', 'Green', 'Blue', 'Master']) {
      await client.activate(await nodeProperty(`Corrector curve ${channel}`));
      assert.equal(Number((await revealNodeProperty('Corrector Mid grey (+0 EV)')).accessibleValue), channel === 'Master' ? -2 : 0);
    }
    await click('Close inspector');
    await expectNeutral(59, 77);
    const { path, data } = await saveProject('native-graded-curves');
    assert.deepEqual(clipsOf(data)[0].pipeline.graph.nodes.find(node => node.id === corrector)
      .data.colorCorrector.curves.master, [0, 0, -2, 0]);
    const clickCurveToggle = async () => {
      await click('Parameters');
      await client.click(await nodeProperty('Curves enabled', 'Checkbox'));
      await click('Close inspector');
    };
    await clickCurveToggle();
    await expectNeutral(...identityGrey);
    await clickCurveToggle();
    await expectNeutral(59, 77);
    await click('Parameters');
    await client.activate(await nodeProperty('Reset Curves'));
    await click('Close inspector');
    await expectNeutral(...identityGrey);
    await click('Undo');
    await expectNeutral(59, 77);
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await expectNeutral(59, 77);
  }],
  ['Qualify a grade by hue and inspect the output matte', async () => {
    const name = visualFixtureName('hue-qualifier-red');
    const id = await openCorrector(name);
    await editExposure(-2);
    await dimCyan();
    await click('Parameters');
    await client.activate(await nodeProperty('Corrector palette Qualifier'));
    const qualifier = project => clipForMedia(project, name).pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector.qualifier;
    const setField = async (label, value) => {
      const input = await nodeProperty(label, 'TextInput');
      await client.click(input);
      await client.setValue(input, value);
      await client.waitFor(async () => Number((await nodeProperty(label, 'TextInput')).accessibleValue) === value,
        { description: `${label} shows the requested value` });
      await applyCorrectorDraft();
    };
    await setField('Corrector Hue half-width', 36);
    await click('Close inspector');
    const draft = await saveProject('native-hue-qualifier-width');
    assert.equal(qualifier(draft.data).width, 0.1);
    await click('Parameters');
    await toggleNodeCheckbox('Qualifier enabled');
    await click('Close inspector');
    await expectColor('cyan');
    const committed = (label, value) => client.waitFor(async () => {
      const input = await nodeProperty(label, 'TextInput');
      return input.accessibleEnabled && Number(input.accessibleValue) === value;
    }, { description: `${label} committed and editable again` });
    const change = async (label, value) => {
      await click('Parameters');
      await setField(label, value);
      await committed(label, value);
      await click('Close inspector');
    };
    const setOutput = async choice => {
      await click('Parameters');
      await activate(() => nodeProperty(`Corrector Output ${choice}`, 'Button'));
      await waitForPipeline();
      await click('Close inspector');
    };
    await setOutput('Matte');
    await expectRgbWhere((r, g, b) => Math.max(r, g, b) < 12, 'nonqualifying hue produces an empty matte');
    await change('Corrector Hue center', 180);
    await expectRgbWhere((r, g, b) => Math.min(r, g, b) > 240, 'matching cyan hue produces an opaque matte');
    await setOutput('Image');
    await dimCyan();
    const { path, data } = await saveProject('native-hue-qualifier');
    assert.equal(clipsOf(data)[0].pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector.qualifier.hue, 0.5);
    await click('Parameters');
    await client.activate(await nodeProperty('Reset Qualifier'));
    await committed('Corrector Hue half-width', 180);
    await click('Close inspector');
    const readQualifier = project => clipsOf(project)[0].pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector.qualifier;
    const reset = readQualifier((await saveProject('native-qualifier-reset')).data);
    assert.equal(reset.width, 0.5);
    assert.equal(reset.hue, 0);
    await setOutput('Matte');
    await expectRgbWhere((r, g, b) => Math.min(r, g, b) > 240, 'reset qualifier includes all hues');
    const white = readQualifier((await saveProject('native-qualifier-white-matte')).data);
    assert.equal(white.matteOutput, 1);
    await click('Undo');
    await dimCyan();
    await click('Undo');
    const undone = (await saveProject('native-hue-qualifier-restored')).data;
    assert.deepEqual(undone, data);
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await dimCyan();
  }],
  ['Blend two image branches and composite a luminance matte', async () => {
    const name = visualFixtureName('branch-composite-red');
    await openNodeClip(name);
    await selectGraphNode('video');
    const invert = await addInvert();
    await selectGraphNode(invert);
    const blend = await addGraphNode('Blend');
    await expectRgbWhere((r, g, b) => r > 100 && r < 165 && Math.abs(r-g) < 10 && Math.abs(r-b) < 10,
      'the two node branches blend to neutral gray');
    await selectGraphNode(blend);
    await click('Parameters');
    await client.setValue(await revealNodeProperty('Uniform amount'), '1');
    await activate(() => nodeProperty('Apply uniforms'));
    await waitForPipeline();
    await click('Close inspector');
    await expectColor('red');
    const output = await portForNode(invert, 'Output', 'fragColor');
    await client.activate(output);
    await client.waitFor(async () => (await graphNodes()).length === 4,
      { description: 'graph ports are visible during reconnection' });
    await client.activate(await portForNode(blend, 'Input', 'overlay'));
    await expectColor('cyan');
    await selectGraphNode(blend);
    const mask = await addGraphNode('Luma Mask');
    const masked = () => expectRgbWhere((r, g, b) => r < 20 && g > 75 && g < 165 && b > 75 && b < 165,
      'luminance node changes alpha for the composited cyan branch');
    await masked();
    const { path, data } = await saveProject('branch-luminance-mask');
    const graph = clipsOf(data)[0].pipeline.graph;
    assert.equal(graph.edges.filter(edge => edge.target === blend && edge.source === invert).length, 2);
    assert.equal(graph.edges.filter(edge => edge.target === mask).length, 2);
    await selectGraphNode(mask);
    await click('More');
    await chooseMobileCommand('Delete selected nodes');
    await expectColor('cyan');
    await click('Undo');
    await masked();
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await masked();
  }],
  ['Import an embedded CUBE LUT and retain its grade after removing the file', async () => {
    const name = visualFixtureName('lut-source-red');
    await openNodeClip(name);
    await selectGraphNode('video');
    const failed = join(output, 'invalid.cube');
    const good = join(output, 'embedded-green.cube');
    writeFileSync(failed, 'LUT_3D_SIZE 2\n0 0 0\n');
    const rows = [];
    const size = 33;
    for (let b = 0; b < size; b++) for (let g = 0; g < size; g++) for (let r = 0; r < size; r++) {
      const gain = 0.45 + 0.92 * r / (size - 1);
      rows.push([0.339517308, 0.916365764, 0.109567717].map(value => (gain * value).toFixed(8)).join(' '));
    }
    writeFileSync(good, `LUT_3D_SIZE ${size}\n${rows.join('\n')}\n`);
    const importLut = async file => {
      await click('More');
      await chooseMobileCommand('Import CUBE LUT');
      await field('File path', stage(file, basename(file)));
      await click('Load CUBE LUT');
    };
    await importLut(failed);
    await waitState('CUBE sample count');
    await expectColor('red');
    const rejected = (await saveProject('rejected-cube-lut')).data;
    assert.deepEqual(clipForMedia(rejected, name).pipeline.graph.nodes.map(node => node.id).sort(), ['output', 'video']);
    await importLut(good);
    const green = () => expectRgbWhere((r, g, b) => r < 30 && g > 220 && b < 30, 'embedded LUT grades the red source green');
    await green();
    const { path, data } = await saveProject('embedded-green-look');
    const nodes = clipForMedia(data, name).pipeline.graph.nodes;
    assert.equal(nodes.length, 3);
    assert(nodes.some(node => node.data.shaderTemplateId === 'oq-clip-cube-v2'));
    await click('Undo');
    await expectColor('red');
    await click('Redo');
    await green();
    stage(failed, basename(good));
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await green();
    const destination = `${directory}/embedded-lut-delivery.mp4`;
    await beginMp4Range(destination, 0, 3);
    await waitForMp4();
    const { width, height } = projectData(path);
    const frames = decodeRgb(destination, 3, width, height);
    for (const frame of frames) {
      const [r, g, b] = framePixel(frame, width / 2, height / 2, width);
      assert(r < 40 && g > 205 && b < 40, `Reopened LUT must grade the encoded pixels, got ${r},${g},${b}`);
    }
    const legacy = JSON.parse(readDeviceFile(path));
    const legacyNode = clipsOf(legacy.data)[0].pipeline.graph.nodes.find(node => node.data.shaderTemplateId === 'oq-clip-cube-v2');
    const entries = rows.map(row => `vec3f(${row.split(' ').join(', ')}),`).join('\n');
    const lookup = `const cube: array<vec3f, ${rows.length}> = array(\n${entries}\n);\n` +
      `fn lookup(p: vec3u) -> vec3f { return cube[p.x + ${size}u * (p.y + ${size}u * p.z)]; }\n`;
    legacyNode.data.shaderCode = legacyNode.data.shaderCode.replace(/@group\(0\) @binding\(2\) var cubeData[\s\S]*?(?=@fragment)/, lookup);
    legacyNode.data.shaderTemplateId = 'oq-clip-cube-v1';
    legacyNode.data.inputs = legacyNode.data.inputs.filter(port => port.label !== 'cubeData');
    delete legacyNode.data.clipCubeSamples;
    await saveFixture('legacy-embedded-green-look', legacy);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await green();
    const legacySaved = (await saveProject('reopened-legacy-embedded-green-look')).data;
    assert(clipsOf(legacySaved)[0].pipeline.graph.nodes.some(node => node.data.shaderTemplateId === 'oq-clip-cube-v1'));
  }],
  ['Capture, compare, remove and reopen embedded reference stills', async () => {
    const name = visualFixtureName('reference-stills-source');
    await openNodeClip(name);
    await monitorAction('Grab still');
    await waitState('Reference still captured');
    await selectGraphNode('video');
    await addInvert();
    await expectColor('cyan');
    await monitorAction('Grab still');
    await waitState('Reference still captured');
    await monitorAction('Show still');
    await expectColor('cyan');
    await click('Monitor');
    const still = () => revealProperty('mobile_monitor_scroll', 'Reference still', 'Combobox');
    const selectFirst = async () => {
      await client.click(await still());
      await client.key('\uf700');
      await client.key('\n');
    };
    await selectFirst();
    await click('Close Monitor');
    await expectColor('red');
    await monitorAction('Show live');
    await expectColor('cyan');
    const { path, data } = await saveProject('embedded-reference-gallery');
    assert.equal(data.reference_stills.length, 2);
    assert.equal(Buffer.from(data.reference_stills[0].png, 'base64').readUInt32BE(), 0x89504e47);
    await monitorAction('Remove still');
    await click('Monitor');
    assert((await still()).accessibleValue.startsWith('Still 2'));
    await click('Close Monitor');
    await click('Undo');
    await click('Monitor');
    await selectFirst();
    await click('Close Monitor');
    await monitorAction('Show still');
    await expectColor('red');
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${name}`);
    await monitorAction('Show still');
    await expectColor('red');
    await monitorAction('Show live');
    await expectColor('cyan');
  }],
  ['Match tone and color to a gallery still and reuse the active grade on another shot', async () => {
    const reference = 'reference-gray.mp4', source = 'dark-reference-shot.mp4';
    await launch();
    await importVideo(reference, '0x707070', 1);
    await click('Add selected media');
    await waitState('clips 1');
    await importVideo(source, '0x554038', 1);
    await click('Add selected media');
    await waitState('clips 2');
    await click('Nodes');
    await click(`Pipeline for ${reference}`);
    await seek(1);
    await waitState('Frame 1 ');
    await seek(0);
    await waitState('Frame 0 ');
    await monitorAction('Grab still');
    await waitState('Reference still captured');
    await click(`Pipeline for ${source}`);
    await waitState('Frame 30 ');
    await monitorAction('Match shot');
    await waitState('Shot grade matched');
    await gradeVersions();
    await click('Copy grade');
    await waitState('Grade copied');
    await click('Close versions');
    await click(`Pipeline for ${reference}`);
    await waitState('Frame 0 ');
    await gradeVersions();
    await click('Paste grade');
    await click('Close versions');
    const { data } = await saveProject('mobile-reference-shot-match');
    const [first, second] = data.tracks[0].clips;
    assert.deepEqual(first.pipeline, second.pipeline);
    const corrector = second.pipeline.graph.nodes.find(node => node.type === 'colorcorrector').data.colorCorrector.primaries;
    assert(corrector.exposure > 0 && Math.abs(corrector.gain[0] - corrector.gain[2]) > 0.1);
    assert.deepEqual([first.timeline_start, second.timeline_start], [0, 30]);
  }],
  ['Native Color Corrector creates a typed serial node and previews without saving transient values', async () => {
    await openNodeClip(visualFixtureName('typed-grade-red'), 2);
    await selectGraphNode('video');
    const invert = await addInvert();
    await selectGraphNode(invert);
    const corrector = await addGraphNode('Color Corrector');
    await selectGraphNode(corrector);
    await expectColor('cyan');
    const { path, data: original } = await saveProject('corrector-baseline');
    const graph = clipsOf(original)[0].pipeline.graph;
    const node = graph.nodes.find(item => item.id === corrector);
    assert.equal(node.type, 'colorcorrector');
    assert.equal(node.data.type, 'colorcorrector');
    assert.equal(node.data.shaderCode, '');
    assert.equal(node.data.colorCorrector.primaries.exposure, 0);
    assert(graph.edges.some(edge => edge.source === invert && edge.target === corrector));
    assert(graph.edges.some(edge => edge.source === corrector && edge.target === 'output'));
    await click('Parameters');
    const exposure = await revealNodeProperty('Corrector Exposure (stops)');
    await client.click(exposure);
    await client.setValue(exposure, '-2');
    assert.deepEqual(projectData(path), original, 'a native preview draft does not alter the saved graph');
    await client.key('\n');
    await click('Close inspector');
    await client.waitFor(async () => {
      const [r, g, b] = await readPreviewPixel(0.5, 0.5);
      return r < 25 && g >= 50 && g <= 160 && b >= 50 && b <= 160;
    }, { description: 'native corrector applies exposure to cyan GPU pixels' });
    const { data } = await saveProject('corrector-authored-exposure');
    assert.equal(clipsOf(data)[0].pipeline.graph.nodes.find(node => node.id === corrector)
      .data.colorCorrector.primaries.exposure, -2);
    assert.deepEqual(clipsOf(data)[1].pipeline, clipsOf(original)[1].pipeline);
    await click('Undo');
    await expectColor('cyan');
    await click('Redo');
    await client.waitFor(async () => {
      const [r, g, b] = await readPreviewPixel(0.5, 0.5);
      return r < 25 && g >= 50 && g <= 160 && b >= 50 && b <= 160;
    }, { description: 'redo restores the native exposure effect' });
  }],
  ['Monitor the source and an intermediate node without changing the saved output', async () => {
    await openNodeClip(visualFixtureName('monitor-red'));
    await selectGraphNode('video');
    const first = await addInvert();
    await expectColor('cyan');
    await selectGraphNode(first);
    const second = await addInvert();
    await expectColor('red');
    await selectGraphNode(first);
    await monitorAction('View selected node');
    await expectColor('cyan');
    const graph = clipsOf((await saveProject('monitor-intermediate')).data)[0].pipeline.graph;
    assert.equal(graph.edges.find(edge => edge.target === 'output').source, second);
    await monitorAction('View final output');
    await expectColor('red');
    await selectGraphNode('video');
    await monitorAction('View selected node');
    await expectColor('red');
    await monitorAction('View final output');
    await expectColor('red');
  }],
  ['Bypass one image node without losing authored settings or connections', async () => {
    await openNodeClip(visualFixtureName('bypass-red'));
    await selectGraphNode('video');
    const invert = await addInvert();
    await expectColor('cyan');
    await selectGraphNode(invert);
    await monitorAction('Bypass node');
    await expectColor('red');
    const { path, data } = await saveProject('bypass-invert');
    const graph = clipsOf(data)[0].pipeline.graph;
    assert.equal(graph.nodes.length, 3);
    assert.equal(graph.nodes.find(node => node.id === invert).data.clipBypass, true);
    assert.equal(graph.edges.find(edge => edge.target === 'output').source, invert);
    await monitorAction('Enable node');
    await expectColor('cyan');
    await click('Undo');
    await expectColor('red');
    await launch(path);
    await waitState('clips 1');
    await click('Nodes');
    await click(`Pipeline for ${visualFixtureName('bypass-red')}`);
    await click('Fit graph in view');
    await expectColor('red');
    await selectGraphNode(invert);
    await monitorAction('Enable node');
    await expectColor('cyan');
  }],
  ['Compare the original and grade on the same frame with a monitor wipe', async () => {
    await openNodeClip(visualFixtureName('wipe-red'));
    await selectGraphNode('video');
    await addInvert();
    await expectColor('cyan');
    await monitorAction('Compare original');
    const sides = async (left, right) => {
      await expectPreviewPoint(0.25, 0.5, left);
      await expectPreviewPoint(0.75, 0.5, right);
    };
    const moveSplit = async value => {
      await click('Monitor');
      await client.setValue(await control('Original comparison split', 'Slider'), value);
      await click('Close Monitor');
    };
    await sides('red', 'cyan');
    await moveSplit('0.95');
    await sides('red', 'red');
    await moveSplit('0.05');
    await sides('cyan', 'cyan');
    assert.equal(clipsOf((await saveProject('monitor-wipe')).data)[0].pipeline.graph.nodes.length, 3);
    await click('Monitor');
    await click('Compare original');
    await client.waitFor(async () => (await client.byLabel('Original comparison split', { role: 'Slider' })).length === 0,
      { description: 'closing comparison removes its split control' });
    await click('Close Monitor');
    await sides('cyan', 'cyan');
  }],
  ['The same clip graph applies an effect to a still image and survives reopening', async () => {
    await launch();
    await seedStill();
    await expectColor('red');
    await click('Nodes');
    await click('Add node');
    await field('Search nodes', 'invert');
    await client.click(await control('Add Invert node'));
    await click('Close node catalog');
    await expectColor('cyan');
    await click('Project menu');
    const project = `${directory}/still-pipeline.oqvideo.json`;
    await fileAction('Save project as', project, 'Save project');
    await waitState('Project saved');
    await launch(project);
    await waitState('clips 1');
    await expectColor('cyan');
  }],
  ['Fuzzy node search filters tiles, shows empty results, and clears', async () => {
    await launch();
    await seedStill();
    await click('Nodes');
    await click('Add node');
    const tiles = () => client.byLabel(/^Add .* node$/, { role: 'Button', visible: false });
    await field('Search nodes', 'IVRT');
    await client.waitFor(async () => (await tiles()).map(tile => tile.accessibleLabel).join() === 'Add Invert node',
      { description: 'case-insensitive fuzzy match for Invert' });
    await field('Search nodes', 'zzzzzz');
    await client.waitFor(async () => (await tiles()).length === 0, { description: 'empty node search' });
    await field('Search nodes', '');
    await client.waitFor(async () => (await tiles()).length > 3, { description: 'restored node catalog' });
  }],
  ['Client presentation override and typed Corrector controls preserve render values', async () => {
    const presentation = join(output, 'parameter-presentation.json');
    writeFileSync(presentation, JSON.stringify({
      corrector: { temperature: { label: 'Warmth override', description: 'Client white balance' } },
    }));
    const options = { portrait: true, parameterPresentation: stage(presentation, basename(presentation)) };
    await launch(undefined, options);
    await seedStill();
    await click('Nodes');
    await selectGraphNode('video');
    const id = await addGraphNode('Color Corrector');
    await selectGraphNode(id);
    await click('Parameters');
    const label = 'Corrector Warmth override';
    const slider = async () => revealNodeProperty(`Drag ${label}`, 'Slider');
    const input = async () => revealNodeProperty(label, 'TextInput');
    const value = async () => Number((await input()).accessibleValue);
    const visibleSlider = await slider();
    assert(visibleSlider.size.height >= 44, 'mobile slider has a full touch target');
    const x = visibleSlider.absolutePosition.x, y = visibleSlider.absolutePosition.y;
    await client.drag(visibleSlider, { x: x + visibleSlider.size.width / 2, y: y - 25 });
    assert.equal(await value(), 0, 'a vertical swipe over the slider leaves the parameter alone');
    const horizontal = await slider();
    await client.drag(horizontal, { x: horizontal.absolutePosition.x + horizontal.size.width * .8,
      y: horizontal.absolutePosition.y + horizontal.size.height / 2 });
    await waitForPipeline();
    await client.waitFor(async () => (await value()) > 20, { description: 'horizontal drag commits the temperature' });
    const reset = await revealNodeProperty('Reset Warmth override', 'Button');
    assert(reset.size.width >= 44 && reset.size.height >= 44, 'reset meets the mobile touch target');
    await selectNodeOption('Reset Warmth override', async () => (await value()) === 0);
    await editNodeProperty(label, 25);
    await tapNodeProperty('Corrector palette Qualifier');
    await toggleNodeCheckbox('Qualifier enabled');
    await selectNodeOption('Corrector Output Matte', async () =>
      (await client.byLabel('Corrector Output Matte', { role: 'Button', visible: false }))
        .some(item => item.accessibleChecked));
    await waitForPipeline();
    await click('Close inspector');
    await expectRgbWhere((r, g, b) => Math.min(r, g, b) > 240, 'typed Qualifier shows a white matte');
    const { path, data } = await saveProject('typed-corrector');
    const config = clipsOf(data)[0].pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector;
    assert.deepEqual(config.primaries.whiteBalance, [0.25, 0]);
    assert.equal(config.qualifier.matteOutput, 1);
    await click('Undo');
    await expectColor('red');
    await click('Redo');
    const redone = await saveProject('typed-corrector-redone');
    assert.deepEqual(clipsOf(redone.data)[0].pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector, config);
    await launch(path, options);
    await click('Nodes');
    await click('Pipeline for red-still.png');
    await selectGraphNode(id);
    await click('Parameters');
    await tapNodeProperty('Corrector palette Primaries');
    assert.equal(await value(), 25);
    await tapNodeProperty('Corrector palette Qualifier');
    const range = await revealNodeProperty('Lightness range range', 'Slider');
    assert(range.size.height >= 44);
    await client.drag(range, { x: range.absolutePosition.x + range.size.width * 0.75,
      y: range.absolutePosition.y + range.size.height / 2 });
    await waitForPipeline();
    await click('Close inspector');
    const changed = await saveProject('typed-corrector-range');
    const qualifier = clipsOf(changed.data)[0].pipeline.graph.nodes.find(node => node.id === id).data.colorCorrector.qualifier;
    assert.equal(qualifier.lightnessMin, 0);
    assert(qualifier.lightnessMax > 0.65 && qualifier.lightnessMax < 0.85);
  }],
  ['Touch dropdown commits the shader enum code and restores it on reopen', async () => {
    const name = visualFixtureName('touch-enum');
    await openNodeClip(name);
    await selectGraphNode('video');
    const shader = await addGraphNode('Custom Shader');
    await selectGraphNode(shader);
    await click('Parameters');
    await changeShader(`
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> Mode: i32;
@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
    if Mode == 7 { return vec4f(0.0, 1.0, 0.0, 1.0); }
    return textureSample(image, imageSampler, uv);
}`);
    await waitForPipeline();
    await client.waitFor(async () => (await client.byLabel(/^Input .* Mode$/, { role: 'Button', visible: false }))[0],
      { description: 'compiled integer uniform port' });
    await click('Collapse SHADER EDITOR');
    await editNodeProperty('Uniform Mode', 0);
    await expectColor('red');
    await click('Close inspector');
    const { path } = await saveProject('dropdown-seed');
    const envelope = JSON.parse(readDeviceFile(path));
    const shaderNode = data => clipForMedia(data, name).pipeline.graph.nodes.find(node => node.id === shader);
    const node = shaderNode(envelope.data);
    assert(node.data.inputs.some(port => port.label === 'Mode'));
    node.data.parameterDefinitions = { Mode: { options: [[0, 'Original'], [7, 'Green']] } };
    const fixture = join(output, 'dropdown-with-options.oqvideo.json');
    writeFileSync(fixture, JSON.stringify(envelope));
    const openMode = async saved => {
      await launch(saved, { portrait: true });
      await click('Nodes');
      await click(`Pipeline for ${name}`);
      await selectGraphNode(shader);
      await click('Parameters');
      return revealNodeProperty('Mode', 'Button');
    };
    const menu = await openMode(stage(fixture, basename(fixture)));
    assert(menu.size.height >= 44);
    assert.equal(menu.accessibleValue, 'Original');
    await tapNodeProperty('Mode');
    const green = await revealNodeProperty('Mode Green', 'Button');
    assert(green.size.height >= 44);
    await tapNodeProperty('Mode Green');
    await waitForPipeline();
    await click('Close inspector');
    await greenPreview();
    const saved = await saveProject('dropdown-committed');
    assert.equal(shaderNode(saved.data).data.uniforms.Mode, 7);
    await click('Undo');
    await expectColor('red');
    await click('Redo');
    await greenPreview();
    assert.equal((await openMode(saved.path)).accessibleValue, 'Green');
  }],
  ['Source and output remain selectable, read-only and non-deletable', async () => {
    await launch();
    await seedStill();
    await click('Nodes');
    await click('Pipeline for red-still.png');
    for (const [id, label] of [['video', 'Clip Source'], ['output', 'Clip Output']]) {
      await client.waitFor(async () => {
        if ((await graphNodes()).some(node => graphNodeId(node) === id)) return true;
        await client.click(await control('Fit graph in view'));
        return false;
      }, { description: `bring ${label} into the graph viewport` });
      await selectGraphNode(id);
      await click('Parameters');
      const field = await control('Node label', 'TextInput');
      assert(!field.accessibleEnabled, `${label} label must be protected`);
      assert.equal((await client.byLabel('Delete node', { role: 'Button' })).length, 0);
      await click('Close inspector');
      await expectColor('red');
    }
    await click('Project menu');
    const saved = `${directory}/protected.oqvideo.json`;
    await fileAction('Save project as', saved, 'Save project');
    await waitState('Project saved');
    const graph = projectData(saved).tracks.flatMap(track => track.clips)[0].pipeline.graph;
    assert.deepEqual(graph.nodes.map(node => node.id).sort(), ['output', 'video']);
  }],
];

// These scenarios require camera originals or models that are not checked in.
const hostedMissingFixtures = new Set([
  'DJI OSV plays on its own without an LRF',
  'DJI OSV stitches both lens tracks and switches to its camera proxy',
  'DJI LRF can be imported first and remains playable with its saved OSV offline',
  'X4 first frame uses the two native tracks and no transcoded working file',
  'X4 LRV stays paired to the original, preserves orientation, and exports from the original',
  'X4 projection controls and monitor drag save typed values',
  'Transcribe real speech locally, seek by text and export the rough cut captions',
  'Composite a resident Person Matte across cuts, reopen and decode the export',
]);

const hostedRequiresDevice = new Set([
  ...iPhoneOnly.keys(),
  'Exchange OTIO cuts and linked audio, relink originals, and render a ProRes master',
]);

const hostedAndroidRequiresMain10 = new Set([
  'Export PQ highlights as independently decoded HDR10 Main10 with mastering metadata',
  'Composite two overlapping video tracks into a linear-light HDR10 export',
  'Deliver BT.2020 HLG Main10 with independently verified signal levels',
  'Deliver SDR, HDR10 and HLG MP4 with linked AAC audio',
]);

const desktopLayoutEquivalents = new Map([
  ['Mobile workspace edits and exports through the native editor', 'Covered by independent desktop controls and export cases'],
  ['Touch dropdown commits the shader enum code and restores it on reopen', 'Touch-only scenario'],
]);

function hostedExclusion(platform, title) {
  if (hostedMissingFixtures.has(title)) return 'Requires external test media or model';
  if (hostedRequiresDevice.has(title)) return 'Requires a physical device or platform codec';
  if (platform === 'android' && hostedAndroidRequiresMain10.has(title)) {
    return 'Requires 10-bit encoder support';
  }
  return undefined;
}

function hostedCases(platform, registered) {
  return [...registered].filter(title => !hostedExclusion(platform, title));
}

function cleanup() {
  if (iosDevice) {
    iosDevice.close();
  } else if (platform === 'ios') {
    if (installed) simctl('uninstall', device, id);
    if (temporary) rmSync(temporary, { force: true, recursive: true });
  } else {
    try {
      if (forwarded) adb('forward', '--remove', `tcp:${port}`);
    } finally {
      if (installed) adb('uninstall', id);
    }
  }
}

function writeReport() {
  const missing = [...desktopCases].map(title => ({ title, status: 'missing' }));
  const cases = report.cases.concat(missing);
  const valid = !report.setupError && !report.runError && !report.cleanupError && cases.length > 0 && !missing.length;
  const passed = valid && cases.every(result => result.status === 'passed');
  const profilePassed = valid && cases.every(result => {
    const verifiedAndroidLimit = platform === 'android' && result.status === 'requires-device' && Boolean(result.verified);
    if (selectedCases.size) return !selectedCases.has(result.title) || result.status === 'passed' || verifiedAndroidLimit;
    return result.status === 'passed' || ((simulatorVideo || verifiedAndroidLimit) && result.status === 'requires-device');
  });
  writeFileSync(join(output, 'result.json'), JSON.stringify({ ...report, cases, passed, profilePassed }, null, 2) + '\n');
  return { profilePassed, cases };
}

function androidTransportResponsive() {
  if (platform !== 'android') return true;
  const probe = spawnSync(join(sdk, 'platform-tools/adb'), ['-s', device, 'shell', 'echo', 'ok'],
    { encoding: 'utf8', timeout: 4_000 });
  return probe.status === 0 && probe.stdout.trim() === 'ok';
}

async function reconnectAndroidTransport() {
  const deadline = Date.now() + 15_000;
  do {
    if (androidTransportResponsive()) {
      try {
        adb('forward', `tcp:${port}`, 'tcp:49182');
        return true;
      } catch {
        // ADB can drop the old forwarding socket while reconnecting.
      }
    }
    await delay(500);
  } while (Date.now() < deadline);
  return false;
}

function prepareCase(index, attempt) {
  // Preserve files across deliberate restarts inside a case. The next case
  // starts without prior recovery snapshots, render jobs or cached proxies.
  if (iosDevice) {
    directory = iosDevice.beginCase(index + 1, attempt);
  } else if (platform === 'ios') {
    directory = join(iosDocuments, `case-${index + 1}`);
    mkdirSync(directory, { recursive: true });
  } else {
    assert.equal(adb('shell', 'pm', 'clear', id), 'Success', 'Reset the installed Studio test package');
    adb('shell', 'run-as', id, 'mkdir', '-p', directory);
  }
}

function mobileAutomationDisconnected(error) {
  return error.cause?.name === 'TimeoutError' || /fetch failed|socket closed|other side closed|ECONNRESET|EPIPE/i.test(
    `${error.message} ${error.cause?.message ?? ''} ${error.cause?.cause?.message ?? ''}`);
}

function registerCases() {
  const registered = new Set();
  for (const [title] of cases) {
    assert(!registered.has(title) && (desktopCases.delete(title) || mobileOnly.has(title)),
      `Unmatched or duplicate mobile case ID: ${title}`);
    registered.add(title);
  }
  for (const title of mobileOnly) assert(registered.has(title), `Unregistered mobile-only case: ${title}`);
  return registered;
}

if (auditOnly) {
  const registered = registerCases();
  console.log(JSON.stringify({ desktopCovered: registered.size - mobileOnly.size, mobileOnly: mobileOnly.size,
    hostedIos: hostedCases('ios', registered).length, hostedAndroid: hostedCases('android', registered).length,
    missing: [...desktopCases].sort() }, null, 2));
  if (desktopCases.size) process.exitCode = 1;
  process.exit();
}

if (auditDesktop) {
  const registered = registerCases();
  const reports = [device, artifact].map(path => JSON.parse(readFileSync(path, 'utf8')));
  const passed = new Set(reports.flatMap(report => report.steps
    .filter(step => step.passed).map(step => step.name)));
  const shared = hostedCases('ios', registered).filter(title => !desktopLayoutEquivalents.has(title));
  const missing = shared.filter(title => !passed.has(title));
  console.log(JSON.stringify({
    passed: passed.size,
    matchedIos: shared.length - missing.length,
    expectedSharedWithIos: shared.length,
    desktopLayoutEquivalents: Object.fromEntries(desktopLayoutEquivalents),
    missing,
  }, null, 2));
  if (desktopCases.size || missing.length || reports.some(report => !report.passed)) process.exitCode = 1;
  process.exit();
}

try {
  const registered = registerCases();
  if (hosted) {
    if (!selectedCases.size) {
      for (const title of hostedCases(platform, registered)) selectedCases.add(title);
    }
    report.profile = 'github-hosted';
    report.selectedCount = selectedCases.size;
    console.log(`[${platform}] Running ${selectedCases.size} of ${registered.size} registered E2E scenarios on the hosted runner`);
  }
  for (const title of registered) {
    const reason = hosted ? hostedExclusion(platform, title) : undefined;
    report.cases.push({ title, status: 'not-run', ...(reason ? { reason } : {}) });
  }
  for (const title of iPhoneOnly.keys()) {
    assert(cases.some(([registered]) => registered === title), `Unknown iPhone-only case: ${title}`);
  }
  for (const selected of selectedCases) {
    if (!cases.some(([title]) => title === selected)) {
      throw Error(`No mobile adaptation is registered for ${selected}`);
    }
  }
  if (target === 'ios-device') {
    iosDevice = openIosDevice(device, resolve(artifact));
  } else if (platform === 'ios') {
    const socket = createServer();
    await new Promise((ready, fail) => {
      socket.once('error', fail);
      socket.listen(0, '127.0.0.1', ready);
    });
    port = socket.address().port;
    await new Promise(done => socket.close(done));
    installIos();
  } else installAndroid();
  writeReport();
  for (const [index, [title, run]] of cases.entries()) {
    if (selectedCases.size && !selectedCases.has(title)) continue;
    const result = report.cases[index];
    if (simulatorVideo && iPhoneOnly.has(title)) {
      Object.assign(result, { status: 'requires-device', reason: iPhoneOnly.get(title) });
      console.log(`[requires-device] ${title}: ${result.reason}`);
      writeReport();
      continue;
    }
    uiTimeout = title.includes('resident Person Matte') || title.startsWith('X4 projection controls') ? 45_000 : 12_000;
    for (let attempt = 1; ; attempt++) {
      try {
        prepareCase(index, attempt);
        const outcome = await run();
        if (outcome?.requiresDevice) {
          Object.assign(result, { status: 'requires-device', reason: outcome.requiresDevice, verified: outcome.verified });
        } else {
          result.status = 'passed';
          try { await screenshot(join(output, `passed-${index + 1}.png`)); } catch {}
        }
        break;
      } catch (error) {
        if (iosDevice && /device was not, or could not be, unlocked|device disconnected immediately/i.test(error.message)) {
          report.runError = error.message;
          break;
        }
        const disconnected = !androidTransportResponsive();
        const reachable = !disconnected || await reconnectAndroidTransport();
        const diagnostic = { error: error.message, stack: error.stack };
        if (error.cause) diagnostic.cause = String(error.cause);
        // A lost reply can follow a committed UI action. Rebuild the fixture
        // and replay the scenario, so each action is performed only once on it.
        const retryTransport = (platform === 'android' && reachable &&
          (disconnected || mobileAutomationDisconnected(error))) ||
          (iosDevice && error.message === 'iOS AFC automation disconnected');
        if (attempt < 3 && retryTransport) {
          (result.retries ??= []).push({ attempt, ...diagnostic });
          console.log(`[retry] ${title}: ${error.message}`);
          writeReport();
          await delay(250);
          continue;
        }
        Object.assign(result, { status: 'failed', ...diagnostic });
        if (reachable) {
          try { await screenshot(join(output, `failure-${index + 1}.png`)); } catch {}
          try { await client.tree({ path: join(output, `failure-${index + 1}.json`) }); } catch {}
        } else {
          report.runError = 'Android transport stopped responding';
        }
        break;
      }
    }
    const diagnostic = result.error ?? result.reason;
    console.log(`[${result.status}] ${title}${diagnostic ? `: ${diagnostic}` : ''}`);
    writeReport();
    if (report.runError) break;
  }
} catch (error) {
  report.setupError = error.message;
} finally {
  try { cleanup(); } catch (error) { report.cleanupError = error.message; }
  const { profilePassed, cases } = writeReport();
  report.profilePassed = profilePassed;
  const passedCount = cases.filter(result => result.status === 'passed').length;
  const requestedCount = selectedCases.size || cases.length;
  console.log(`[${platform}] ${passedCount}/${requestedCount} selected scenarios passed (${cases.length} registered). Evidence: ${output}`);
}
if (!report.profilePassed) process.exitCode = 1;
