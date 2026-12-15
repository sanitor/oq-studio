import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { access, mkdir, mkdtemp, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

export async function prepareHostedProxyEncoder(root) {
  // Keep the hosted encoder on the same FFmpeg revision as the independent
  // Windows playback and verification runtime. This build is for CI only.
  const build = 'ffmpeg-N-128227-g4811625b5f-win64-gpl';
  const digest = '3a5cdb3b83dd1b62b29d946d3655a14d787e5e81d947ad68202a1a400095d2f8';
  const cache = join(root, 'node_modules', '.cache', 'open-quartz');
  const executable = join(cache, `${build}-${digest}.exe`);
  try {
    await access(executable);
    return executable;
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }

  await mkdir(cache, { recursive: true });
  const staging = await mkdtemp(join(cache, 'hosted-ffmpeg-'));
  try {
    const url = `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-10-31-12-59/${build}.zip`;
    const response = await fetch(url, { signal: AbortSignal.timeout(600_000) });
    if (!response.ok) throw Error(`Hosted FFmpeg download failed (${response.status})`);
    const archive = Buffer.from(await response.arrayBuffer());
    const actual = createHash('sha256').update(archive).digest('hex');
    if (actual !== digest) throw Error(`Hosted FFmpeg checksum mismatch: ${actual}`);
    const source = join(staging, 'ffmpeg.zip');
    await writeFile(source, archive);
    execFileSync('tar.exe', ['-xf', source, '-C', staging, `${build}/bin/ffmpeg.exe`]);
    await rename(join(staging, build, 'bin', 'ffmpeg.exe'), executable);
    return executable;
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
}
