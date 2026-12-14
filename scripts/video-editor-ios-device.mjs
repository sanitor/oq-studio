import { execFile, execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, isAbsolute, join, relative } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const exec = promisify(execFile);
const id = 'org.openquartz.StudioHardwareAcceptance';

function openAfcRelay(executable, udid, directory) {
  const child = spawn(executable, [udid, id, directory], { stdio: ['pipe', 'pipe', 'inherit'] });
  const output = createInterface({ input: child.stdout });
  let alive = true;
  const pending = new Map();
  let wake;
  const started = new Promise(resolve => { wake = resolve; });
  const stop = () => {
    alive = false;
    wake(false);
    for (const { reject } of pending.values()) reject(Error('iOS AFC automation transport disconnected'));
    pending.clear();
  };
  child.on('error', stop);
  child.on('exit', stop);
  child.stdin.on('error', stop);
  output.on('line', line => {
    if (line === 'ready') wake(true);
    else {
      const [request, status] = line.split(' ');
      const response = pending.get(request);
      if (!response) return;
      if (status === '0') response.resolve();
      else response.reject(Error(`iOS AFC automation request failed (${line})`));
      pending.delete(request);
    }
  });
  return {
    async available(signal) {
      if (!alive) return false;
      return Promise.race([started, delay(5_000, false, { signal, ref: false })]);
    },
    async exchange(request, source, destination, signal) {
      signal.throwIfAborted();
      if (!alive) throw Error('iOS AFC automation transport is unavailable');
      const result = new Promise((resolve, reject) => { pending.set(request, { resolve, reject }); });
      child.stdin.write(`${request}\t${source}\t${destination}\t10000\n`);
      const abort = () => {
        pending.get(request)?.reject(signal.reason);
        pending.delete(request);
        child.kill();
      };
      signal.addEventListener('abort', abort, { once: true });
      try { await result; } finally { signal.removeEventListener('abort', abort); }
    },
    close() {
      alive = false;
      output.close();
      child.kill();
    },
  };
}

export function openIosDevice(device, app) {
  const actualId = execFileSync('plutil', ['-extract', 'CFBundleIdentifier', 'raw', join(app, 'Info.plist')], {
    encoding: 'utf8',
  }).trim();
  if (actualId !== id) throw Error(`Expected the signed Studio test app ${id}, got ${actualId}`);
  const command = (group, action, ...args) => ['devicectl', 'device', group, action, '--device', device, ...args];
  const dc = (...args) => execFileSync('xcrun', command(...args), { timeout: 65_000, encoding: 'utf8' });
  const run = randomUUID().replaceAll('-', '');
  const remote = `Documents/oq-ui-${run}`;
  const local = mkdtempSync(join(tmpdir(), 'oq-ios-device-'));
  try {
    const lockState = join(local, 'lock-state.json');
    dc('info', 'lockState', '--timeout', '10', '--json-output', lockState);
    if (JSON.parse(readFileSync(lockState, 'utf8')).result.passcodeRequired) {
      throw Error('Unlock the iPhone before launching the Studio test app');
    }
    dc('install', 'app', app, '--timeout', '60');
  } catch (error) {
    rmSync(local, { recursive: true, force: true });
    throw error;
  }
  const domain = ['--domain-type', 'appDataContainer', '--domain-identifier', id];
  const afcProgram = process.env.VIDEO_EDITOR_IOS_AFC_RELAY;
  const afcUdid = process.env.VIDEO_EDITOR_IOS_AFC_UDID;
  const afc = afcProgram && afcUdid ? openAfcRelay(afcProgram, afcUdid, remote) : undefined;
  const copy = (direction, source, destination) => ['copy', direction, ...domain,
    '--source', source, '--destination', destination, '--timeout', '7'];
  let launched = false, caseRemote, directory;
  const proxyDirectory = () => join(directory, 'proxies');
  const launchResult = join(local, 'launch.json');
  const fixtureMarker = join(local, '.fixture-root');
  writeFileSync(fixtureMarker, '');
  const relativeEntry = path => {
    const entry = relative(directory, path);
    if (entry === '..' || entry.startsWith('../') || isAbsolute(entry)) {
      throw Error('iOS test output is outside the current run directory');
    }
    return entry;
  };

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
      if (afc && await afc.available(signal)) {
        try {
          await afc.exchange(request, requestPath, responsePath, signal);
        } catch (error) {
          afc.close();
          throw new Error('iOS AFC automation disconnected', { cause: error });
        }
      } else {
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
    fetchResponse,
    get proxyDirectory() { return proxyDirectory(); },
    beginCase(index, attempt) {
      const name = attempt === 1 ? `case-${index}` : `case-${index}-attempt-${attempt}`;
      caseRemote = join(remote, name);
      const copyResult = join(local, 'fixture.json');
      rmSync(copyResult, { force: true });
      dc(...copy('to', fixtureMarker, join(caseRemote, basename(fixtureMarker))), '--json-output', copyResult);
      // CoreDevice creates the parent folders when copying a file and returns
      // its absolute path in the installed app's data container.
      directory = dirname(fileURLToPath(JSON.parse(readFileSync(copyResult, 'utf8')).result.destination));
      return directory;
    },
    async launch(project, { parameterPresentation, compactWorkspace = false } = {}) {
      const environment = {
        SLINT_MCP_PORT: '49182',
        OPEN_QUARTZ_UI_DEVICE_RUN: run,
        OPEN_QUARTZ_EDITOR_RECOVERY_DIR: join(directory, 'recovery'),
        OPEN_QUARTZ_RENDER_QUEUE_DIR: join(directory, 'queue'),
        OPEN_QUARTZ_PROXY_CACHE_DIR: proxyDirectory(),
        OPEN_QUARTZ_STUDIO_MODEL_DIR: join(directory, 'Models'),
      };
      for (let attempt = 0; ; attempt++) {
        try {
          rmSync(launchResult, { force: true });
          dc('process', 'launch', '--timeout', '12', '--terminate-existing', '--environment-variables',
            JSON.stringify(environment), '--json-output', launchResult, id, ...(project ? ['--project', project] : []),
            ...(compactWorkspace ? ['--mobile-ui'] : []),
            ...(parameterPresentation ? ['--parameter-presentation', parameterPresentation] : []));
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
    terminate() {
      const result = JSON.parse(readFileSync(launchResult, 'utf8')).result;
      const pid = result.process?.processIdentifier ?? result.processIdentifier;
      if (!Number.isSafeInteger(pid) || pid <= 0) throw Error('Studio launch did not return an iOS process ID');
      dc('process', 'terminate', '--pid', String(pid), '--timeout', '7');
    },
    stage(source, name) {
      dc(...copy('to', source, join(caseRemote, name)));
    },
    download(path, destination) {
      rmSync(destination, { force: true });
      const entry = relativeEntry(path);
      if (!entry) throw Error('Expected an iOS test file path');
      dc(...copy('from', join(caseRemote, entry), destination));
    },
    read(path) {
      const destination = join(local, basename(path));
      this.download(path, destination);
      return readFileSync(destination, 'utf8');
    },
    files(path = directory) {
      const list = join(local, 'files.json');
      dc('info', 'files', ...domain, '--subdirectory', join(caseRemote, relativeEntry(path)), '--no-recurse',
        '--json-output', list, '--timeout', '7');
      return JSON.parse(readFileSync(list, 'utf8')).result.files.map(file => file.name);
    },
    close() {
      try {
        afc?.close();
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
