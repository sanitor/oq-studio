#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const [platform, device, artifact, ...extra] = process.argv.slice(2);
if (!['ios', 'android'].includes(platform) || !device || !artifact || extra.length) {
  throw Error('Usage: test-video-editor-mobile-ci.mjs <ios|android> <simulator ID> <app binary or APK>');
}
// The Android emulator has no physical hardware AVC encoder. Exercise
// timeline edits and delivery validation with synthetic stills instead.
const cases = ['Sequence settings'];
if (platform === 'ios') {
  cases.push('Titles work without media and title validation preserves undoable edits');
} else {
  cases.push('Split at frame45, lift and undo',
    'Reject invalid export frames and preserve drafts until cancellation');
}
const { default: ffmpeg } = await import('@ffmpeg-installer/ffmpeg');
const env = { ...process.env, OPEN_QUARTZ_TEST_FFMPEG_PATH: process.env.OPEN_QUARTZ_TEST_FFMPEG_PATH || ffmpeg.path };
const suite = fileURLToPath(new URL('./test-video-editor-mobile-ui.mjs', import.meta.url));
const result = spawnSync(process.execPath, [suite, platform, device, artifact,
  ...cases.flatMap(title => ['--case', title])], { env, stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
