import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const catalog = fileURLToPath(new URL('../apps/open_quartz_video_editor/platform/ios/Assets.xcassets', import.meta.url));

export function addIosAppIcon(app, platform) {
  if (!app || !['iphoneos', 'iphonesimulator'].includes(platform)) {
    throw Error('Usage: node scripts/video-editor-ios-icon.mjs <app bundle> <iphoneos|iphonesimulator>');
  }
  const plist = join(app, 'Info.plist');
  execFileSync('plutil', ['-lint', plist]);
  const temp = mkdtempSync(join(tmpdir(), 'oq-ios-icon-'));
  try {
    const partial = join(temp, 'AppIcon.plist');
    execFileSync('xcrun', ['actool', '--platform', platform, '--minimum-deployment-target', '17.0',
      '--target-device', 'iphone', '--target-device', 'ipad', '--app-icon', 'AppIcon',
      '--output-partial-info-plist', partial, '--compile', app, catalog]);
    for (const key of ['CFBundleIcons', 'CFBundleIcons~ipad']) {
      const xml = execFileSync('plutil', ['-extract', key, 'xml1', '-o', '-', partial], { encoding: 'utf8' });
      execFileSync('plutil', ['-replace', key, '-xml', xml, plist]);
    }
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  addIosAppIcon(process.argv[2], process.argv[3]);
}
