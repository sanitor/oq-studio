#!/usr/bin/env node
import { execFileSync, spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve, join, delimiter } from 'node:path';
import { fileURLToPath } from 'node:url';
import { mediaSdk, prepareMediaSdk } from './prepare-media-sdk.mjs';
import { packageVideoEditor } from './package-video-editor.mjs';
import { findWindowsBuildTools } from './copy-windows-crt.mjs';
import { prepareHostedProxyEncoder } from './prepare-hosted-ffmpeg.mjs';

const root=resolve(fileURLToPath(new URL('..',import.meta.url)));
const [mode='dev',...args]=process.argv.slice(2);
if(!['dev','test','test-portable','test-ui','test-ui-ci','test-ui-stills','test-ui-audio','test-ui-preview','test-ui-delivery','test-ui-matte','test-ui-hdr-monitor','test-coverage','build','package'].includes(mode))throw Error('Usage: video-editor.mjs dev [--project FILE] | test | test-portable | test-ui [--smoke] | test-ui-ci | test-ui-stills | test-ui-audio | test-ui-preview | test-ui-delivery | test-ui-matte | test-ui-hdr-monitor | test-coverage | build | package');
if(mode==='test-ui' && (args.length>1 || args.some(arg=>arg!=='--smoke')))throw Error('Expected test-ui [--smoke]');
const windows = process.platform === 'win32' && process.arch === 'x64';
if (process.platform !== 'darwin' && !windows) throw Error('Video Editor supports macOS and Windows x64.');
async function run(command,arguments_,env=process.env){
  await new Promise((accept,reject)=>{
    const child=spawn(command,arguments_,{cwd:root,stdio:'inherit',env});
    const forward=signal=>child.kill(signal);const sigint=()=>forward('SIGINT');const sigterm=()=>forward('SIGTERM');
    process.on('SIGINT',sigint);process.on('SIGTERM',sigterm);
    child.once('error',reject);child.once('exit',(code,signal)=>{process.removeListener('SIGINT',sigint);process.removeListener('SIGTERM',sigterm);if(code===0)accept();else reject(Error(`${command} failed (${signal||code})`));});
  });
}
await prepareMediaSdk();
if(mode!=='package' || windows)await run(process.execPath,['scripts/copy-ffmpeg.mjs']);
const sdk=join(mediaSdk,'lib');
const env = {
  ...process.env,
  OPEN_QUARTZ_FFMPEG_PATH: join(root, 'apps/open_quartz_slint/runtime', windows ? 'ffmpeg.exe' : 'ffmpeg'),
};
if (!windows) env.PKG_CONFIG_PATH = join(sdk, 'pkgconfig');
if (!windows) env.DYLD_LIBRARY_PATH = [sdk, process.env.DYLD_LIBRARY_PATH].filter(Boolean).join(delimiter);
if (windows) {
  await run(process.execPath, ['scripts/desktop.mjs', 'prepare']);
  const inferenceRuntime = join(root, 'node_modules', '.cache', 'open-quartz', 'desktop-runtime-win32-x64');
  env.ORT_DYLIB_PATH ??= join(inferenceRuntime, 'onnxruntime.dll');
  env.FFMPEG_DIR = join(root, 'apps/open_quartz_slint/runtime/ffmpeg-shared');
  // Cargo can locate cl.exe on its own, but libclang also needs the MSVC and Windows SDK headers.
  if (!env.INCLUDE) {
    const visualStudio = findWindowsBuildTools();
    if (!visualStudio) throw Error('Visual C++ x64 build tools and a Windows SDK are required for the Video Editor.');
    const vcvars = join(visualStudio, 'VC', 'Auxiliary', 'Build', 'vcvars64.bat');
    const output = execFileSync('cmd.exe', ['/d', '/s', '/c', `""${vcvars}" >nul && set INCLUDE"`],
      { encoding: 'utf8', windowsVerbatimArguments: true });
    env.INCLUDE = /^INCLUDE=(.+)$/im.exec(output)?.[1];
    if (!env.INCLUDE) throw Error('Visual Studio did not configure the MSVC and Windows SDK header paths.');
  }
  const llvmBin = join(process.env.ProgramFiles || 'C:\\Program Files', 'LLVM', 'bin');
  if (!env.LIBCLANG_PATH && existsSync(join(llvmBin, 'libclang.dll'))) env.LIBCLANG_PATH = llvmBin;
  const clang = env.LIBCLANG_PATH && join(env.LIBCLANG_PATH, 'clang.exe');
  if (!env.CLANG_PATH && clang && existsSync(clang)) env.CLANG_PATH = clang;
  const pathKey = Object.keys(env).find(name => name.toLowerCase() === 'path') || 'PATH';
  env[pathKey] = [join(env.FFMPEG_DIR, 'bin'), inferenceRuntime, env[pathKey]].filter(Boolean).join(delimiter);
}
const manifest=join(root,'apps/open_quartz_video_editor/Cargo.toml');
if(mode==='dev')await run('cargo',['run','--locked','--manifest-path',manifest,'--',...args],env);
if (mode === 'test' || mode === 'test-portable') {
  if (windows) {
    const { default: installer } = await import('@ffmpeg-installer/ffmpeg');
    env.OPEN_QUARTZ_TEST_FFMPEG_PATH = installer.path;
  }
  const hardware = mode === 'test' ? ['--include-ignored'] : [];
  const preview = mode === 'test-portable' && args.includes('--still-preview') ? ['--features', 'test-still-preview'] : [];
  await run('cargo', ['test', '--locked', '--manifest-path', manifest, ...preview, '--', '--test-threads=1', ...hardware], env);

}
if(mode==='build')await run('cargo',['build','--locked','--release','--manifest-path',manifest],env);
if(mode==='package'){
  const target = join(root,'apps/open_quartz_video_editor/target');
  if (windows) {
    const localEnv = { ...env };
    delete localEnv.CARGO_BUILD_TARGET;
    await run('cargo', ['build', '--locked', '--release', '--manifest-path', manifest, '--target-dir', target], localEnv);
    await packageVideoEditor(root, join(target, 'release', 'open_quartz_video_editor.exe'));
  } else {
    const localEnv = {...env, MACOSX_DEPLOYMENT_TARGET:'13.0'};
    delete localEnv.CARGO_BUILD_TARGET;
    await run('cargo',['rustc','--locked','--release','--manifest-path',manifest,'--target-dir',target,
      '--bin','open_quartz_video_editor','--',
      '-C','link-arg=-Wl,-rpath,@executable_path/../Resources/runtime'],localEnv);
    await packageVideoEditor(root,join(target,'release','open_quartz_video_editor'));
  }
}

async function runEditorUi(binary, options, testEnv, hosted = false) {
  const failures = [];
  const parity = hosted && Boolean(testEnv.OPEN_QUARTZ_HOSTED_FFMPEG);
  const evidence = parity && join(root, 'test-results', 'desktop-e2e',
    new Date().toISOString().replaceAll(/[:.]/g, '-'));
  const suites = [
    ['test-video-editor-ui.mjs', hosted ? [parity ? '--hosted-parity' : '--ci-ui'] : options,
      'VIDEO_EDITOR_TEST_OUTPUT', 'timeline'],
    ['test-video-editor-nodes-ui.mjs', hosted ? [parity ? '--hosted-parity' : '--hosted'] : options,
      'VIDEO_EDITOR_NODES_TEST_OUTPUT', 'nodes'],
  ];
  for (const [script, flags, outputVariable, directory] of suites) {
    const env = parity ? { ...testEnv, [outputVariable]: join(evidence, directory) } : testEnv;
    try { await run(process.execPath, [`scripts/${script}`, binary, ...flags], env); }
    catch (error) { failures.push(error); }
  }
  if (failures.length) throw new AggregateError(failures, 'Video Editor UI failed');
  if (parity) {
    await run(process.execPath, ['scripts/test-video-editor-mobile-ui.mjs', '--audit-desktop',
      join(evidence, 'timeline', 'result.json'), join(evidence, 'nodes', 'result.json')], testEnv);
  }
}
const uiModes = ['test-ui', 'test-ui-ci', 'test-ui-stills', 'test-ui-audio', 'test-ui-preview', 'test-ui-delivery', 'test-ui-matte', 'test-ui-hdr-monitor'];
if (windows && [...uiModes, 'test-coverage'].includes(mode)) {
  // The packaged LGPL runtime remains the independent decoder for assertions.
  const { default: installer } = await import('@ffmpeg-installer/ffmpeg');
  env.OPEN_QUARTZ_TEST_FFMPEG_PATH = installer.path;
}
const editorExecutable = windows ? 'open_quartz_video_editor.exe' : 'open_quartz_video_editor';
if (uiModes.includes(mode)) {
  const hosted = mode === 'test-ui-ci' && process.env.OPEN_QUARTZ_CI_SOFTWARE_RENDERING === '1';
  if (hosted) {
    const { default: installer } = await import('@ffmpeg-installer/ffmpeg');
    env.OPEN_QUARTZ_HOSTED_FFMPEG = installer.path;
    env.OPEN_QUARTZ_TEST_FFMPEG_PATH = installer.path;
    if (windows) env.OPEN_QUARTZ_HOSTED_PROXY_FFMPEG = await prepareHostedProxyEncoder(root);
    env.RUST_BACKTRACE ??= '1';
    // Keep the default 1440×900 logical workspace visible on the hosted
    // macOS display, which can have only 645 pixels of usable height.
    if (!windows) env.SLINT_SCALE_FACTOR ??= '0.65';
  }
  await run('cargo',['build','--locked','--manifest-path',manifest,'--features',hosted ? 'hosted-e2e' : 'ui-automation'],env);
  const binary = join(root, 'apps/open_quartz_video_editor/target/debug', editorExecutable);
  if (mode === 'test-ui-ci') {
    await runEditorUi(binary, [], env, true);
  } else if (mode === 'test-ui-stills') {
    await run(process.execPath, ['scripts/test-video-editor-nodes-ui.mjs', binary, '--still-only'], env);
  } else if (mode === 'test-ui-audio') {
    await run(process.execPath, ['scripts/test-video-editor-ui.mjs', binary, '--audio-only'], env);
  } else if (mode === 'test-ui-matte') {
    await run(process.execPath, ['scripts/test-video-editor-ui.mjs', binary, '--matte-only'], env);
  } else if (mode === 'test-ui-hdr-monitor') {
    await run(process.execPath, ['scripts/test-video-editor-ui.mjs', binary, '--hdr-monitor-only'], env);
  } else if (mode === 'test-ui-preview' || mode === 'test-ui-delivery') {
    await run(process.execPath, ['scripts/test-video-editor-ui.mjs', binary, mode === 'test-ui-delivery' ? '--delivery-only' : '--preview-only'], env);
  } else {
    await runEditorUi(binary, args, env);
  }
}
if(mode==='test-coverage'){
  await run('cargo',['llvm-cov','--manifest-path',manifest,'--locked','--no-report','--','--test-threads=1','--include-ignored'],env);
  await run('cargo',['llvm-cov','run','--manifest-path',manifest,'--locked','--features','ui-automation','--no-report','--','--help'],env);
  const target=join(root,'apps/open_quartz_video_editor/target/llvm-cov-target');
  const uiEnv={...env,LLVM_PROFILE_FILE:join(target,'open_quartz_video_editor-%p-%m.profraw')};
  const binary=join(target,'debug',editorExecutable);
  await runEditorUi(binary, [], uiEnv);
  await run('cargo',['llvm-cov','report','--manifest-path',manifest,'--json','--output-path',join(root,'test-results/phase6/editor-coverage.json')],env);
}
