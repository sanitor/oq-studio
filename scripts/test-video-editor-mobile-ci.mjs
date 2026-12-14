#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const [platform, device, artifact, ...extra] = process.argv.slice(2);
if (!['ios', 'android'].includes(platform) || !device || !artifact || extra.length) {
  throw Error('Usage: test-video-editor-mobile-ci.mjs <ios|android> <simulator ID> <app binary or APK>');
}
// Use the corresponding native E2E cases without requiring physical video
// acceleration, external camera clips, or models downloaded at runtime.
const cases = [
  'Sequence settings',
  'Titles work without media and title validation preserves undoable edits',
];
const suite = fileURLToPath(new URL('./test-video-editor-mobile-ui.mjs', import.meta.url));
const result = spawnSync(process.execPath, [suite, platform, device, artifact,
  ...cases.flatMap(title => ['--case', title])], { stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
