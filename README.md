# OpenQuartz Studio

[![CI](https://github.com/sanitor/oq-studio/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/sanitor/oq-studio/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

**A native video editor for Windows, macOS, iOS, iPadOS, and Android.** Cut on a multitrack timeline, grade and composite with per-clip GPU node graphs, and use local AI to turn dialogue into an editable rough cut or isolate a person in a shot.

[Desktop downloads](https://github.com/sanitor/oq-studio/releases) · [Mobile builds](#get-studio) · [中文使用说明书](docs/manual/README.md) · [Roadmap](apps/open_quartz_video_editor/TODO.md)

![OpenQuartz Studio for macOS editing Orbit Study, with the media library, program monitor, title and caption tracks, and timeline markers](docs/images/readme/desktop-edit.webp)

## Edit on a phone or tablet

The touch workspace puts the monitor above the timeline in portrait, with **Media**, **Edit**, and **Nodes** along the bottom. Clip actions stay beside the selection. Fit, snapping, markers, and trim tools sit at the timeline. Color scopes, safe areas, camera angles, and the audio output meter sit at the program monitor. Landscape uses the same entry points with docked panels and more direct controls where space permits. A widescreen sequence fits the width, and a vertical sequence gets a taller preview while leaving room for the tracks. Open a widescreen sequence in landscape full-screen review and return to the edit at the same playhead position.

<table>
  <tr>
    <td align="center"><img src="docs/images/readme/mobile-edit.webp" alt="iPhone simulator showing a widescreen sequence in the portrait multitrack editor" width="240"></td>
    <td align="center"><img src="docs/images/readme/mobile-portrait.webp" alt="iPhone simulator showing a vertical sequence above the edit controls" width="240"></td>
    <td align="center"><img src="docs/images/readme/android-edit.webp" alt="Android emulator in landscape showing docked Media and Properties with a multitrack timeline" width="314"></td>
  </tr>
  <tr><td>iPhone simulator · widescreen sequence</td><td>iPhone simulator · vertical sequence</td><td>Android emulator · landscape editing</td></tr>
</table>

![Landscape full-screen playback on the iPhone simulator with transport controls](docs/images/readme/mobile-landscape.webp)

[Mobile workspace and platform notes](apps/open_quartz_video_editor/MOBILE_UI_DESIGN.md)

## Organize footage and cut precisely

Import video, audio, and stills into a searchable media library shared across sequences. Preview the original, mark source In and Out points, and insert or overwrite on the timeline.

![Source monitor with source In and Out controls and the searchable media library](docs/images/readme/source.webp)

Relink moved originals by content fingerprint. Projects support autosave recovery and access to the previous saved version.

![Relink Media dialog with an offline original flagged in the library](docs/images/readme/relink.webp)

Trim, ripple, roll, slip, or slide on a frame-accurate multitrack timeline with linked audio. Navigate by markers, change clip speed, nest live sequences, and cut between synchronized camera angles while keeping the original sound.

![Synchronized camera angles above the Studio timeline](docs/images/readme/multicam.webp)

## Animate titles, effects, and composites

Add titles or editable captions on dedicated tracks, import or export SRT, and burn subtitles into the finished picture. Keyframe position, scale, rotation, crop, opacity, or effect parameters. Combine layers with blend modes, dissolves, and feathered masks, and track a mask through a shot.

![Studio transform controls around a masked inset, with position and scale keyframes on the timeline](docs/images/readme/motion.webp)

## Grade with GPU node graphs

Build a graph for each clip, branch and reconnect effects, and inspect an intermediate node or the final image. The searchable catalog includes color, filter, distortion, blend, and mask nodes. Custom WGSL authoring is available on desktop and iOS.

Grade in ACEScg with primaries, HDR zones, RGB mixing, channel curves, qualifiers, and embedded CUBE LUTs. Check the result with scopes or an original/grade comparison, store reference stills, match shots, and switch between grade versions.

![Clip-level nodes, Color Corrector controls, and a vectorscope over the monitor](docs/images/readme/grade.webp)

## Run AI locally

Use **Whisper** to find dialogue, jump to its source time, and turn selected segments into a rough cut with linked audio and editable subtitles. **Person Matte** runs on the GPU as a clip effect and lets you composite the subject against a different background. Both use local model files. Desktop transcription also requires `whisper-cli`. [Transcription setup](apps/open_quartz_video_editor/README.md#本地转录与文本粗剪)

<table>
  <tr>
    <td><img src="docs/images/readme/mobile-transcript.webp" alt="Whisper transcript search, timestamped dialogue, and the rough-cut action on the iPhone simulator" width="320"></td>
    <td><img src="docs/images/readme/mobile-matte.webp" alt="The Person Matte node compositing an astronaut over an aurora on the iPhone simulator" width="320"></td>
  </tr>
  <tr><td>Transcript and text-based rough cut</td><td>Person Matte composite</td></tr>
</table>

## Mix, export, and exchange

Edit linked or independent audio by waveform. Trim, fade, crossfade, adjust clip gain, and use mute, solo, and track meters. Tap an audio track header to adjust that track, or open the **Audio mixer** from the program monitor’s output meter to mix all tracks while playing. Deliver a 24-bit PCM mix or time-aligned WAV stems with LUFS and true-peak reporting.

![Studio audio tracks showing waveforms, track controls, and the selected clip's gain and fades](docs/images/readme/audio.webp)

![Audio delivery settings with a frame range, target loudness, true-peak ceiling, and stem export](docs/images/readme/audio-delivery.webp)

Queue selected ranges as SDR H.264 or HDR10/HLG HEVC Main 10 with AAC. Export a ProRes 422 HQ SDR master with 24-bit stereo PCM, or exchange supported cuts, tracks, and markers through OTIO. Queued jobs store their sequence and export settings so editing can continue while the queue waits. [HDR workflow](apps/open_quartz_video_editor/HDR_WORKFLOW.md) · [Timeline interchange guide](apps/open_quartz_video_editor/README.md#时间线交换与专业母版)

![Studio's export settings for an HDR10 MP4 with a selected frame range](docs/images/readme/export.webp)

![Studio render queue with multiple deliveries waiting to be rendered](docs/images/readme/queue.webp)

![Sequence settings with OTIO import and export and ProRes master actions](docs/images/readme/exchange.webp)

## Hardware playback and verified proxies

Studio uses Rust and Slint for its native interface and wgpu for rendering. The playback pipeline follows source presentation timestamps and uses a bounded frame window. Generate verified preview proxies in the background and switch between proxies and originals. Delivery uses original media. Codec, resolution, and HDR display capabilities depend on the device.

![Studio showing proxy status in the media library with proxy preview enabled](docs/images/readme/proxy.webp)

![OpenQuartz Studio previewing synthetic 7680 × 4320 footage on Windows](docs/images/gpu-8k-preview.png)

*The 8K capture uses synthetic footage on Windows. See the [playback measurements](apps/open_quartz_video_editor/DESIGN.md#eight-k-playback-evidence) for conditions and results.*

## Get Studio

| Platform | Get started | Native media path |
| --- | --- | --- |
| Windows x64 | Download the ZIP from [GitHub Releases](https://github.com/sanitor/oq-studio/releases), extract it, and run `open_quartz_video_editor.exe`. | Direct3D 12 and D3D12VA |
| macOS on Apple Silicon | Download the ZIP from [GitHub Releases](https://github.com/sanitor/oq-studio/releases), extract it, and open `OpenQuartz Studio.app`. | Metal and VideoToolbox |
| iOS and iPadOS 17 or later | Download the Apple Development-signed IPA from [GitHub Releases](https://github.com/sanitor/oq-studio/releases). Use your own Apple Development certificate and provisioning profile to re-sign for a device that the bundled profile does not cover. | Metal and VideoToolbox |
| Android 10 or later, ARM64 | Download and install the signed APK from [GitHub Releases](https://github.com/sanitor/oq-studio/releases). | Vulkan and MediaCodec |

Starting with 0.22.0 Beta 1, each Studio release includes all four platform packages. The mobile E2E suite maps to all 148 desktop scenarios and includes an additional touch-specific parameter scenario. [Mobile acceptance notes](apps/open_quartz_video_editor/MOBILE_UI_DESIGN.md#原生接入与验收)

### Build from source

Use Rust 1.92 or later and Node.js 22. On Windows, install the MSVC C++ build tools and LLVM. The scripts prepare the native desktop media runtime.

```sh
npm ci
npm run dev:video-editor
npm run test:video-editor:portable
npm run package:video-editor
```

Desktop packages are written to `dist-desktop/`. The mobile build and test commands are in the [mobile setup guide](apps/open_quartz_video_editor/MOBILE_UI_DESIGN.md#移动端测试).

## Project and credits

Studio is [MIT licensed](LICENSE) and builds on the [OpenQuartz graph runtime](https://github.com/sanitor/open_quartz), [Slint](https://slint.dev/), [wgpu](https://wgpu.rs/), and [FFmpeg](https://ffmpeg.org/). Distributed third-party components retain their own license notices.

The *Orbit Study* screenshots use NASA imagery, including [Matthew Dominick’s aurora photograph](https://www.nasa.gov/image-article/red-and-green-aurora-move-through-earths-atmosphere/), [Shane Kimbrough’s aurora photograph](https://www.nasa.gov/image-article/great-aurora/), and [Orion, Earth, and the Moon](https://www.nasa.gov/image-article/orion-earth-moon/). The Person Matte screenshot uses the [Eileen Collins regression fixture](tests/fixtures/inference/README.md). The transcript shows an excerpt from John F. Kennedy’s inaugural address.
