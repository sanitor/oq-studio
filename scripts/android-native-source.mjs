import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync } from 'node:fs';
import { join } from 'node:path';

export const runNativeBuild = (command, args) => execFileSync(command, args, { stdio: 'inherit' });

export function verifiedAndroidSource(cache, name, url, sha256, marker = 'CMakeLists.txt') {
  const source = join(cache, name);
  if (existsSync(join(source, marker))) return source;
  mkdirSync(cache, { recursive: true });
  const archive = join(cache, `${name}.tar.gz`);
  const verify = path => {
    if (createHash('sha256').update(readFileSync(path)).digest('hex') !== sha256)
      throw Error(`Unexpected SHA-256 for ${name}`);
  };
  if (!existsSync(archive)) {
    const pending = `${archive}.${process.pid}.tmp`;
    try {
      runNativeBuild('curl', ['--fail', '--silent', '--show-error', '--location', '--retry', '2', '--output', pending, url]);
      verify(pending);
      renameSync(pending, archive);
    } finally {
      rmSync(pending, { force: true });
    }
  }
  verify(archive);
  runNativeBuild('tar', ['-xzf', archive, '-C', cache]);
  return source;
}
