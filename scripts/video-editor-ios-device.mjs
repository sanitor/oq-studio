import { execFile, execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';

const exec = promisify(execFile);
const id = 'org.openquartz.StudioHardwareAcceptance';

export function openIosDevice(device, app) {
  const actualId = execFileSync('plutil', ['-extract', 'CFBundleIdentifier', 'raw', join(app, 'Info.plist')], {
    encoding: 'utf8',
  }).trim();
  if (actualId !== id) throw Error(`Expected the signed Studio test app ${id}, got ${actualId}`);
  const command = (group, action, ...args) => ['devicectl', 'device', group, action, '--device', device, ...args];
  const dc = (...args) => execFileSync('xcrun', command(...args), { timeout: 65_000, encoding: 'utf8' });
  dc('install', 'app', app, '--timeout', '60');
  const list = JSON.parse(execFileSync('ios-deploy', ['--id', device, '-B', '-j', '-k',
    'CFBundleIdentifier,Container'], { timeout: 15_000, encoding: 'utf8' })).Apps;
  const container = list[id]?.Container;
  if (!container) throw Error('Could not locate the installed Studio test container');
  const run = randomUUID().replaceAll('-', '');
  const remote = `Documents/oq-ui-${run}`;
  const directory = join(container, remote);
  const local = mkdtempSync(join(tmpdir(), 'oq-ios-device-'));
  const domain = ['--domain-type', 'appDataContainer', '--domain-identifier', id];
  const copy = (direction, source, destination) => ['copy', direction, ...domain,
    '--source', source, '--destination', destination, '--timeout', '7'];
  let launched = false;

  async function fetchResponse(url, { method, headers, body, signal }) {
    const request = randomUUID();
    const file = join(local, request);
    const requestPath = `${file}.http`;
    const readyPath = `${file}.ready`;
    const responsePath = `${file}.response`;
    const target = new URL(url).pathname;
    const wireHeaders = new Headers(headers);
    wireHeaders.set('host', '127.0.0.1:49182');
    wireHeaders.set('connection', 'close');
    wireHeaders.set('content-length', String(Buffer.byteLength(body)));
    writeFileSync(requestPath, `${method} ${target} HTTP/1.1\r\n${[...wireHeaders].map(([key, value]) =>
      `${key}: ${value}`).join('\r\n')}\r\n\r\n${body}`);
    writeFileSync(readyPath, '');
    const transfer = (direction, source, dest) => exec('xcrun', command(...copy(direction, source, dest)), { signal });
    try {
      await transfer('to', requestPath, `${remote}/${basename(requestPath)}`);
      try {
        await transfer('to', readyPath, `${remote}/${basename(readyPath)}`);
      } catch (error) {
        // CoreDevice can lose the post-copy file lookup if the device has
        // already consumed the marker. The matching response is the receipt.
        if (!error.stderr?.includes('Failed to retrieve the file node')) throw error;
      }
      for (let attempt = 0; ; attempt++) {
        try {
          await transfer('from', `${remote}/${basename(responsePath)}`, responsePath);
          break;
        } catch (error) {
          if (attempt >= 6 || signal.aborted) throw error;
          await delay(80, undefined, { signal });
        }
      }
      const response = readFileSync(responsePath);
      const split = response.indexOf('\r\n\r\n');
      if (split < 0) throw Error('Missing HTTP response headers from the iPhone');
      const [statusLine, ...responseHeaders] = response.subarray(0, split).toString().split('\r\n');
      const status = Number(statusLine.split(' ')[1]);
      const parsed = Object.fromEntries(responseHeaders.map(line => {
        const index = line.indexOf(':');
        return [line.slice(0, index), line.slice(index + 1).trim()];
      }));
      const contents = response.subarray(split + 4);
      return new Response(contents.length ? contents : null, { status, headers: parsed });
    } finally {
      for (const path of [requestPath, readyPath, responsePath]) rmSync(path, { force: true });
    }
  }

  return {
    directory,
    fetchResponse,
    async launch(project) {
      const environment = {
        SLINT_MCP_PORT: '49182',
        OPEN_QUARTZ_UI_DEVICE_RUN: run,
        OPEN_QUARTZ_EDITOR_RECOVERY_DIR: join(directory, 'recovery'),
        OPEN_QUARTZ_RENDER_QUEUE_DIR: join(directory, 'queue'),
        OPEN_QUARTZ_PROXY_CACHE_DIR: join(directory, 'proxies'),
      };
      for (let attempt = 0; ; attempt++) {
        try {
          dc('process', 'launch', '--timeout', '12', '--terminate-existing', '--environment-variables',
            JSON.stringify(environment), id, ...(project ? ['--project', project] : []));
          break;
        } catch (error) {
          if (attempt >= 2 || !error.stderr?.includes('process identifier of the launched application could not be determined')) {
            throw error;
          }
          await delay(300);
        }
      }
      launched = true;
    },
    stage(source, name) {
      dc(...copy('to', source, `${remote}/${name}`));
    },
    read(path) {
      const name = basename(path);
      const destination = join(local, name);
      rmSync(destination, { force: true });
      dc(...copy('from', `${remote}/${name}`, destination));
      return readFileSync(destination, 'utf8');
    },
    exists(path) {
      const list = join(local, 'files.json');
      dc('info', 'files', ...domain, '--subdirectory', remote, '--no-recurse',
        '--json-output', list, '--timeout', '7');
      return JSON.parse(readFileSync(list, 'utf8')).result.files.some(file => file.name === basename(path));
    },
    close() {
      try {
        if (launched) {
          const end = join(local, 'end-run');
          writeFileSync(end, '');
          try {
            dc(...copy('to', end, `${remote}/end-run`));
          } catch (error) {
            if (!error.stderr?.includes('Failed to retrieve the file node')) throw error;
          }
        }
      } finally {
        rmSync(local, { recursive: true, force: true });
      }
    },
  };
}
