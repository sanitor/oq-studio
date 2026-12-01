#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { SlintUiClient } from './slint-ui-client.mjs';
import { decodePng } from './slint-ui-scenarios.mjs';
import { addIosAppIcon } from './video-editor-ios-icon.mjs';
import { openIosDevice } from './video-editor-ios-device.mjs';

const [target, device, artifact, ...caseArgs] = process.argv.slice(2);
if (!['ios', 'ios-device', 'android'].includes(target) || !device || !artifact ||
    caseArgs.length % 2 || caseArgs.some((arg, index) => index % 2 ? !arg : arg !== '--case')) {
  throw Error('Usage: test-video-editor-mobile-ui.mjs <ios|ios-device|android> <device> <artifact> [--case "exact case title"]...');
}
const selectedCases = new Set(caseArgs.filter((_, index) => index % 2));
const platform = target === 'ios-device' ? 'ios' : target;
const root = fileURLToPath(new URL('../', import.meta.url));
const output = resolve(process.env.VIDEO_EDITOR_TEST_OUTPUT || join(root, 'test-results/mobile-ui-native', target));
mkdirSync(output, { recursive: true });
const readSource = name => readFileSync(join(root, 'scripts', name), 'utf8');
const id = platform === 'ios' ? `org.openquartz.StudioMobileE2E.p${process.pid}` : 'org.openquartz.studio.mobiletest';
let port = 49183;
const report = { platform, target, device, cases: [] };
const simctl = (...args) => execFileSync('xcrun', ['simctl', ...args], { encoding: 'utf8', timeout: 60_000 }).trim();
const sdk = process.env.ANDROID_HOME || process.env.ANDROID_SDK_ROOT || join(homedir(), 'Library/Android/sdk');
const adb = (...args) => execFileSync(join(sdk, 'platform-tools/adb'), ['-s', device, ...args], { encoding: 'utf8', timeout: 60_000 }).trim();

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
      if (title.startsWith('Mobile workspace ')) continue;
      assert(!desktopCases.has(title), `Duplicate desktop case ID: ${title}`);
      desktopCases.add(title);
    }
  }
}

let installed = false, temporary, forwarded = false, directory, client, iosDevice;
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
<key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string></array>
<key>UILaunchScreen</key><dict/>
</dict></plist>
`);
  addIosAppIcon(app, 'iphonesimulator');
  simctl('install', device, app);
  installed = true;
  directory = join(simctl('get_app_container', device, id, 'data'), 'Documents');
  mkdirSync(directory, { recursive: true });
}

function installAndroid() {
  if (adb('shell', 'pm', 'list', 'packages', id).split('\n').includes(`package:${id}`)) {
    throw Error(`The Android test package ${id} is already installed on ${device}`);
  }
  adb('install', artifact);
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
    execFileSync(join(sdk, 'platform-tools/adb'), [
      '-s', device, 'shell', '-T', 'run-as', id, 'tee', `${directory}/${name}`,
    ], { input: readFileSync(local), stdio: ['pipe', 'ignore', 'pipe'] });
  }
  return `${directory}/${name}`;
}

function readDeviceFile(path) {
  return iosDevice ? iosDevice.read(path) : platform === 'ios'
    ? readFileSync(path, 'utf8') : adb('shell', '-T', 'run-as', id, 'cat', path);
}

const projectData = path => JSON.parse(readDeviceFile(path)).data;

function deviceFileExists(path) {
  if (iosDevice) return iosDevice.exists(path);
  if (platform === 'ios') return existsSync(path);
  return adb('shell', '-T', 'run-as', id, 'ls', '-a', dirname(path)).split('\n').includes(basename(path));
}

async function launch(project) {
  if (iosDevice) {
    await iosDevice.launch(project);
  } else if (platform === 'ios') {
    execFileSync('xcrun', ['simctl', 'launch', '--terminate-running-process', device, id,
      ...(project ? ['--project', project] : []),
    ], { env: { ...process.env, SIMCTL_CHILD_SLINT_MCP_PORT: String(port) } });
  } else {
    adb('shell', 'am', 'start', '-S', '-n', `${id}/android.app.NativeActivity`);
  }
  client = new SlintUiClient(`http://127.0.0.1:${port}/mcp`, {
    timeoutMs: 12000, fetchResponse: iosDevice?.fetchResponse, bulkTreeQueries: Boolean(iosDevice),
  });
  let startupError;
  try {
    await client.waitFor(async () => {
      try {
        await client.init();
        await client.useWindow();
        return true;
      } catch (error) {
        startupError = error;
        return false;
      }
    }, { timeoutMs: 20000, description: `${platform} Studio window` });
  } catch (error) {
    throw Error(`${error.message}${startupError ? ` (${startupError.message})` : ''}`);
  }
  if (platform === 'android' && project) {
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

async function control(label, role = 'Button', last = false) {
  return client.waitFor(async () => {
    const results = await client.byLabel(label, { role });
    return last ? results.at(-1) : results[0];
  }, { description: label });
}
const click = async (label, last = false) => client.activate(await control(label, 'Button', last));
const field = async (label, value) => client.setValue(await control(label, 'TextInput'), value);
const state = async () => (await client.properties(client.rootHandle)).accessibleDescription;
const waitState = text => client.waitFor(async () => (await state()).includes(text), { description: text });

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

async function waitForHardwareFrame() {
  await client.waitFor(async () => {
    const current = await state();
    if (/No hardware|Cannot start hardware|Hardware.*failed|Hardware.*requires|did not confirm hardware/.test(current)) {
      throw Error(current);
    }
    return /source PTS 0 ns · CPU image bytes \d+/.test(current);
  }, { description: 'hardware-decoded first frame' });
}

async function importVideo(name, color, seconds = 3) {
  const ffmpeg = process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || join(root, 'apps/open_quartz_slint/runtime/ffmpeg');
  const local = join(output, name);
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `color=c=${color}:s=320x180:r=30:d=${seconds}`,
    '-an', '-pix_fmt', 'yuv420p', '-color_primaries', 'bt709', '-colorspace', 'bt709', '-color_trc', 'bt709',
    '-c:v', 'libx264', '-threads', '2', '-y', local]);
  const path = stage(local, name);
  await click('Media');
  await click('Media actions');
  await fileAction('Import media', path, 'Import media');
  await waitForHardwareFrame();
}

async function saveProject(name) {
  const path = `${directory}/${name}.oqvideo.json`;
  await click('Project menu');
  await fileAction('Save project as', path, 'Save project');
  await waitState('Project saved');
  return { path, data: projectData(path) };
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
  await click('More');
  await click('Fit timeline');
}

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

async function expectColor(color) {
  await client.waitFor(async () => {
    const image = decodePng(await client.screenshot());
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
    const image = decodePng(await client.screenshot());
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

const cases = [
  ['Empty native window', async () => {
    await launch();
    await waitState('assets 0; clips 0');
    await click('Delivery');
    await click('Export MP4');
    await waitState('Add media to the timeline before exporting');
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
          '-vf', "drawbox=color=blue:t=fill:enable='gte(t,0.5)'",
          '-an', '-pix_fmt', 'yuv420p', '-color_primaries', 'bt709', '-colorspace', 'bt709', '-color_trc', 'bt709',
          '-c:v', encoder, '-threads', '2', '-tag:v', codec === 'hevc' ? 'hvc1' : 'avc1', '-y', fixture]);
        const video = stage(fixture, name);
        await click('Media');
        await click('Media actions');
        await fileAction('Import media', video, 'Import media');
        await waitForHardwareFrame();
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
        await client.screenshot(join(output, `hardware-${codec}.png`));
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
    await click('More');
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
  ['Play and pause real GPU video', async () => {
    await launch();
    const seconds = 12;
    await importVideo('pause-blue.mp4', 'blue', seconds);
    await click('Add selected media');
    await waitState('clips 1');
    await click('Play');
    await client.waitFor(async () => /playhead [1-9]\d* frames/.test(await state()), { description: 'playhead advanced' });
    await click('Pause');
    await control('Play');
    await expectColor('blue');
    const current = (await state()).match(/playhead (\d+) frames/)?.[1];
    assert(current && Number(current) < seconds * 30 - 1, 'Paused before reaching the last frame');
    await new Promise(resolve => setTimeout(resolve, 250));
    assert.equal((await state()).match(/playhead (\d+) frames/)?.[1], current);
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
    await waitForHardwareFrame();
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
      await click('More');
      await click('Zoom in');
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
      await click('More');
      await click('Zoom out');
    }
    const pixelsPerFrame = (await clip()).size.width / 900;
    assert(pixelsPerFrame < 1);
    await client.click(await clip());
    const trim = await control(`Trim start of ${name}`);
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
    const choose = async (key, count = 1) => {
      await click('More');
      const close = await control('Close Tools');
      await client.value('dispatch_pointer_scroll', {
        windowHandle: client.windowId,
        position: { x: close.absolutePosition.x, y: close.absolutePosition.y + 125 },
        deltaX: 0,
        deltaY: -1600,
      });
      await click('Color scopes');
      await client.click(await control('Color scope', 'Combobox'));
      for (let i = 0; i < count; i++) await client.key(key);
      await client.key('\n');
      await click('Close Monitor');
    };
    const plot = async (pattern, check) => client.waitFor(async () => {
      const result = pattern.exec((await control('Color scope plot', 'Image')).accessibleDescription);
      return result && check(result.slice(1).map(Number));
    }, { description: String(pattern) });
    const peaks = /RGB peak levels · R (\d+) · G (\d+) · B (\d+)/;
    await choose('\uf701');
    await plot(peaks, ([r, g, b]) => b > 220 && r < 25 && g < 25);
    await seek(90);
    await plot(peaks, ([r, g, b]) => r > 220 && g < 25 && b < 25);
    await choose('\uf701');
    await plot(/Luma levels · (\d+)–(\d+)/, ([low, high]) => low >= 45 && high <= 65);
    await choose('\uf701');
    await plot(/RGB parade levels · R (\d+)–(\d+) · G (\d+)–(\d+) · B (\d+)–(\d+)/,
      ([, r, , g, , b]) => r > 220 && g < 25 && b < 25);
    await choose('\uf701');
    await plot(/Vectorscope · Cb (-?\d+)–(-?\d+) · Cr (-?\d+)–(-?\d+)/,
      ([cb, , , cr]) => cb < -20 && cr > 100);
    await choose('\uf700', 4);
    assert.equal((await client.byLabel('Color scope plot', { role: 'Image' })).length, 0);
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
    await field('Search nodes', 'invert');
    await client.click(await control('Add Invert node'));
    await click('Close node catalog');
    await expectColor('cyan');
    assert.equal((await client.byLabel('Shader source', { role: 'TextInput', visible: false })).length, 0);
    assert.equal((await client.byLabel('Apply shader', { role: 'Button', visible: false })).length, 0);
    const graph = clipsOf((await saveProject('invert-hardware')).data)[0].pipeline.graph;
    const invert = graph.nodes.find(node => graph.edges.some(edge => edge.source === 'video' && edge.target === node.id));
    assert(invert && invert.id !== 'output');
    assert(graph.edges.some(edge => edge.source === invert.id && edge.target === 'output'));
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
  ['Source and output remain selectable, read-only and non-deletable', async () => {
    await launch();
    await seedStill();
    await click('Nodes');
    await click('Fit graph in view');
    for (const label of ['Clip Source', 'Clip Output']) {
      await click(`Select node ${label}`);
      await click('Parameters');
      const fields = await client.byLabel('Node label', { role: 'TextInput' });
      assert(fields.every(field => !field.accessibleEnabled), `${label} label must be protected`);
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

try {
  for (const [title] of cases) {
    assert(desktopCases.delete(title), `Unmatched or duplicate mobile case ID: ${title}`);
    report.cases.push({ title, status: 'not-run' });
  }
  for (const selected of selectedCases) {
    if (!cases.some(([title]) => title === selected)) {
      throw Error(`No mobile adaptation is registered for ${selected}`);
    }
  }
  if (target === 'ios-device') {
    iosDevice = openIosDevice(device, resolve(artifact));
    directory = iosDevice.directory;
  } else if (platform === 'ios') installIos();
  else installAndroid();
  for (const [index, [title, run]] of cases.entries()) {
    if (selectedCases.size && !selectedCases.has(title)) continue;
    const result = report.cases[index];
    try {
      await run();
      result.status = 'passed';
      try { await client.screenshot(join(output, `passed-${index + 1}.png`)); } catch {}
    } catch (error) {
      result.status = 'failed';
      result.error = error.message;
      try { await client.screenshot(join(output, `failure-${index + 1}.png`)); } catch {}
      try { await client.tree({ path: join(output, `failure-${index + 1}.json`) }); } catch {}
    }
    console.log(`[${result.status}] ${title}${result.error ? `: ${result.error}` : ''}`);
  }
} catch (error) {
  report.setupError = error.message;
} finally {
  try { cleanup(); } catch (error) { report.cleanupError = error.message; }
  report.cases.push(...[...desktopCases].map(title => ({ title, status: 'missing' })));
  report.passed = !report.setupError && !report.cleanupError && report.cases.every(result => result.status === 'passed');
  writeFileSync(join(output, 'result.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(`[${platform}] ${report.cases.filter(result => result.status === 'passed').length}/${report.cases.length} desktop cases passed. Evidence: ${output}`);
}
if (selectedCases.size ? report.setupError || report.cleanupError ||
    report.cases.some(result => selectedCases.has(result.title) && result.status !== 'passed') : !report.passed) {
  process.exitCode = 1;
}
