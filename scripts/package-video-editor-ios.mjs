import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { addIosAppIcon } from './video-editor-ios-icon.mjs';

const [binaryPath, outputPath, ...extra] = process.argv.slice(2);
const { STUDIO_IOS_PROFILE: profile, STUDIO_IOS_IDENTITY: identity, STUDIO_IOS_KEYCHAIN: keychain } = process.env;
if (!binaryPath || !outputPath || extra.length || !profile || !identity || !keychain) {
  throw Error('Expected an iOS ARM64 executable, IPA output path, provisioning profile, signing identity, and keychain');
}
const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
const match = /^(\d+\.\d+\.\d+)(?:-beta\.(\d+))?$/.exec(version);
if (!match) throw Error(`Invalid iOS version: ${version}`);
const [, marketingVersion, beta] = match;
const buildVersion = beta ?? '99';
const output = resolve(outputPath);
mkdirSync(dirname(output), { recursive: true });
const work = mkdtempSync(join(dirname(output), '.studio-ios-'));
const run = (command, args) => execFileSync(command, args);
const readPlist = (file, field) => run('plutil', ['-extract', field, 'raw', '-o', '-', file]).toString().trim();
try {
  const decoded = join(work, 'profile.plist');
  writeFileSync(decoded, run('security', ['cms', '-D', '-i', profile]));
  const applicationId = readPlist(decoded, 'Entitlements.application-identifier');
  const team = readPlist(decoded, 'Entitlements.com\\.apple\\.developer\\.team-identifier');
  const bundleId = 'org.openquartz.studio';
  if (applicationId !== `${team}.${bundleId}` ||
      readPlist(decoded, 'Entitlements.get-task-allow') !== 'true') {
    throw Error('An Apple Development profile for org.openquartz.studio is required');
  }
  const expiration = readPlist(decoded, 'ExpirationDate');
  if (!(Date.parse(expiration) > Date.now())) {
    throw Error(`Apple Development profile expired or invalid (${expiration}). Refresh STUDIO_IOS_PROFILE_BASE64 before releasing.`);
  }
  const certificates = run('plutil', ['-extract', 'DeveloperCertificates', 'xml1', '-o', '-', decoded]).toString();
  const permitted = [...certificates.matchAll(/<data>([\s\S]*?)<\/data>/g)]
    .map(([, der]) => createHash('sha1').update(Buffer.from(der, 'base64')).digest('hex'));
  if (!permitted.includes(identity.toLowerCase())) {
    throw Error('The provisioning profile does not cover this Apple Development identity');
  }
  const archiveRoot = join(work, 'archive');
  const app = join(archiveRoot, 'Payload', 'OpenQuartz Studio.app');
  mkdirSync(app, { recursive: true });
  const executable = 'open_quartz_video_editor';
  const plist = join(app, 'Info.plist');
  copyFileSync(resolve(binaryPath), join(app, executable));
  copyFileSync(new URL('../LICENSE', import.meta.url), join(app, 'LICENSE.txt'));
  writeFileSync(plist, `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${bundleId}</string>
<key>CFBundleName</key><string>OpenQuartz Studio</string>
<key>CFBundleDisplayName</key><string>OpenQuartz Studio</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>${executable}</string>
<key>CFBundleShortVersionString</key><string>${marketingVersion}</string>
<key>CFBundleVersion</key><string>${buildVersion}</string>
<key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
<key>MinimumOSVersion</key><string>17.0</string>
<key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIRequiresFullScreen</key><true/>
<key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
<key>UISupportedInterfaceOrientations~ipad</key><array><string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationPortraitUpsideDown</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
</dict></plist>
`);
  addIosAppIcon(app, 'iphoneos');
  const entitlements = join(work, 'entitlements.plist');
  writeFileSync(entitlements, run('plutil', ['-extract', 'Entitlements', 'xml1', '-o', '-', decoded]));
  copyFileSync(profile, join(app, 'embedded.mobileprovision'));
  run('codesign', ['--force', '--sign', identity, '--keychain', keychain, '--timestamp=none',
    '--generate-entitlement-der', '--entitlements', entitlements, app]);
  const ipa = join(work, 'studio.ipa');
  run('ditto', ['-c', '-k', '--keepParent', join(archiveRoot, 'Payload'), ipa]);
  const extracted = join(work, 'verification');
  run('ditto', ['-x', '-k', ipa, extracted]);
  const verified = join(extracted, 'Payload', basename(app));
  run('codesign', ['--verify', '--strict', verified]);
  const platform = run('xcrun', ['vtool', '-show-build', join(verified, executable)]).toString();
  if (!/^\s*platform\s+IOS\s*$/mi.test(platform) ||
      readPlist(join(verified, 'Info.plist'), 'CFBundleShortVersionString') !== marketingVersion) {
    throw Error('The signed IPA must contain an iOS device executable and the requested version');
  }
  renameSync(ipa, output);
  console.log(`Verified Apple Development IPA: ${output}`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
