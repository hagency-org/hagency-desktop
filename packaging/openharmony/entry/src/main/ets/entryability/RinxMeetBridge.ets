import { abilityAccessCtrl, common, Permissions, wantAgent } from '@kit.AbilityKit';
import { display, window } from '@kit.ArkUI';
import { audio } from '@kit.AudioKit';
import { backgroundTaskManager } from '@kit.BackgroundTasksKit';
import { camera } from '@kit.CameraKit';
import { image } from '@kit.ImageKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import native from 'libmakepad.so';

const DOMAIN = 0xCA11;

interface MeetCommand {
  id: string;
  type: string;
  enabled?: boolean;
  permission?: string;
  route?: string;
  facing?: string;
}

const VOICE_STREAM: audio.AudioStreamInfo = {
  samplingRate: audio.AudioSamplingRate.SAMPLE_RATE_48000,
  channels: audio.AudioChannel.CHANNEL_1,
  sampleFormat: audio.AudioSampleFormat.SAMPLE_FORMAT_S16LE,
  encodingType: audio.AudioEncodingType.ENCODING_TYPE_RAW,
};

// One serialized command consumer per singleton EntryAbility. Native callbacks
// exchange typed buffers directly; permission IDs stay decimal strings.
export class RinxMeetBridge {
  private context: common.UIAbilityContext;
  private timer: number = -1;
  private busy: boolean = false;
  private closing: boolean = false;
  private pendingPermission: string = '';
  private mainWindow: window.Window | undefined = undefined;
  private backgroundActive: boolean = false;
  private recordingActive: boolean = false;
  private video: MeetCamera | undefined = undefined;
  private renderer: audio.AudioRenderer | undefined = undefined;
  private capturer: audio.AudioCapturer | undefined = undefined;
  private foldListener = (mode: display.FoldDisplayMode): void => this.reportDisplay(mode);
  private sizeListener = (_size: window.Size): void => this.reportDisplay();

  constructor(context: common.UIAbilityContext) {
    this.context = context;
  }

  start(): void {
    if (this.timer !== -1 || native.ohosMeetTakeCommandJson === undefined) {
      return;
    }
    try {
      display.on('foldDisplayModeChange', this.foldListener);
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Fold notifications unavailable');
    }
    this.closing = false;
    this.timer = setInterval(() => { this.poll(); }, 150);
    this.poll();
  }

  stop(): void {
    if (this.timer === -1) {
      return;
    }
    clearInterval(this.timer);
    this.timer = -1;
    this.setWindow(undefined);
    try {
      display.off('foldDisplayModeChange', this.foldListener);
    } catch (_) {
      // Some devices expose no fold notifications.
    }
    const waiting = this.pendingPermission !== '';
    if (waiting) {
      const id = this.pendingPermission;
      this.pendingPermission = '';
      native.ohosMeetReportPermissionResult?.(id, false);
    }
    // If a start is still in flight, its finally block owns shutdown.
    if (!this.busy || waiting) {
      this.shutdown();
    }
  }

  setForeground(foreground: boolean): void {
    native.ohosMeetOnLifecycle?.(foreground ? 0 : 2);
    if (foreground) {
      this.reportDisplay();
    }
  }

  setWindow(next: window.Window | undefined): void {
    if (this.timer === -1 && next !== undefined) {
      return;
    }
    try {
      this.mainWindow?.off('windowSizeChange', this.sizeListener);
    } catch (_) {
      // The window may already have been destroyed.
    }
    this.mainWindow = next;
    try {
      next?.on('windowSizeChange', this.sizeListener);
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Window size listener unavailable');
    }
    if (next !== undefined) {
      this.reportDisplay();
    }
  }

  private reportDisplay(mode?: display.FoldDisplayMode): void {
    if (this.timer === -1) {
      return;
    }
    try {
      const screen = display.getDefaultDisplaySync();
      const rect = this.mainWindow?.getWindowProperties().windowRect;
      const density = screen.densityPixels > 0 ? screen.densityPixels : 1;
      const width = Math.round((rect?.width ?? screen.width) / density);
      const height = Math.round((rect?.height ?? screen.height) / density);
      let posture = 0;
      if (display.isFoldable()) {
        const fold = mode ?? display.getFoldDisplayMode();
        if (fold === display.FoldDisplayMode.FOLD_DISPLAY_MODE_COORDINATION) {
          posture = 2;
        } else if (fold === display.FoldDisplayMode.FOLD_DISPLAY_MODE_MAIN ||
          fold === display.FoldDisplayMode.FOLD_DISPLAY_MODE_SUB) {
          posture = 1;
        }
      }
      native.ohosMeetOnFoldDisplayModeChanged?.(width, height, posture, screen.rotation * 90);
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Display geometry unavailable');
    }
  }

  private async poll(): Promise<void> {
    if (this.busy || this.timer === -1) {
      return;
    }
    this.busy = true;
    try {
      while (this.timer !== -1) {
        const raw: string = native.ohosMeetTakeCommandJson?.() ?? '';
        if (raw === '') {
          break;
        }
        const cmd = JSON.parse(raw) as MeetCommand;
        await this.handle(cmd);
      }
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Could not process media command');
    } finally {
      this.busy = false;
      if (this.timer === -1 && !this.closing) {
        await this.shutdown();
      }
    }
  }

  private async permission(cmd: MeetCommand): Promise<void> {
    this.pendingPermission = cmd.id;
    let granted = false;
    try {
      if (cmd.permission === 'screen') {
        // There is no runtime screen permission. OH_AVScreenCapture must
        // obtain system consent when the separate screen command starts.
        granted = true;
      } else if (cmd.permission === 'camera' || cmd.permission === 'microphone') {
        const permission: Permissions = cmd.permission === 'camera'
          ? 'ohos.permission.CAMERA' : 'ohos.permission.MICROPHONE';
        const result = await abilityAccessCtrl.createAtManager()
          .requestPermissionsFromUser(this.context, [permission]);
        granted = result.authResults.length === 1 && result.authResults[0] === 0;
      }
    } catch (_) {
      granted = false;
    } finally {
      if (this.pendingPermission === cmd.id) {
        this.pendingPermission = '';
        native.ohosMeetReportPermissionResult?.(cmd.id, granted);
      }
    }
  }

  private async handle(cmd: MeetCommand): Promise<void> {
    const enabled = cmd.enabled === true;
    if (cmd.type === 'permission') {
      await this.permission(cmd);
    } else if (cmd.type === 'background') {
      await this.background(enabled);
    } else if (cmd.type === 'audio') {
      await this.playback(enabled);
    } else if (cmd.type === 'microphone') {
      try {
        await this.microphone(enabled);
      } catch (_) {
        if (enabled) {
          native.ohosMeetReportCaptureStopped?.(cmd.id);
        }
        await this.microphone(false);
      }
      if (this.backgroundActive) {
        await this.background(true);
      }
    } else if (cmd.type === 'route') {
      await audio.getAudioManager().getRoutingManager()
        .setCommunicationDevice(audio.CommunicationDeviceType.SPEAKER, cmd.route === 'speaker');
    } else if (cmd.type === 'camera') {
      await this.video?.close();
      this.video = undefined;
      if (enabled && this.timer !== -1) {
        const video = new MeetCamera(cmd.id);
        this.video = video;
        await video.open(this.context, cmd.facing === 'front');
      }
    } else if (enabled && cmd.type === 'screen') {
      // The linked N-API currently exposes only a frame sink. Until the
      // native OH_AVScreenCapture producer is linked, report start failure.
      native.ohosMeetReportCaptureStopped?.(cmd.id);
    }
  }

  private async playback(enabled: boolean): Promise<void> {
    const old = this.renderer;
    this.renderer = undefined;
    await old?.release();
    if (!enabled || this.timer === -1 || native.ohosMeetPullSpeakerPcm16 === undefined) {
      return;
    }
    try {
      const renderer = await audio.createAudioRenderer({
        streamInfo: VOICE_STREAM,
        rendererInfo: { usage: audio.StreamUsage.STREAM_USAGE_VOICE_COMMUNICATION, rendererFlags: 0 },
      });
      this.renderer = renderer;
      renderer.on('writeData', (buffer: ArrayBuffer) => {
        const samples = new Int16Array(buffer);
        if (this.renderer !== renderer || native.ohosMeetPullSpeakerPcm16?.(samples) === undefined) {
          samples.fill(0);
        }
      });
      if (this.timer !== -1) {
        await renderer.start();
      }
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Audio playback unavailable');
      await this.playback(false);
    }
  }

  private async microphone(enabled: boolean): Promise<void> {
    const old = this.capturer;
    this.capturer = undefined;
    await old?.release();
    if (!enabled || this.timer === -1) {
      return;
    }
    if (native.ohosMeetPushMicPcm16 === undefined) {
      throw new Error('Missing microphone callback');
    }
    try {
      const mic = await audio.createAudioCapturer({
        streamInfo: VOICE_STREAM,
        capturerInfo: { source: audio.SourceType.SOURCE_TYPE_VOICE_COMMUNICATION, capturerFlags: 0 },
      });
      this.capturer = mic;
      mic.on('readData', (buffer: ArrayBuffer) => {
        if (this.timer !== -1 && this.capturer === mic) {
          native.ohosMeetPushMicPcm16?.(new Int16Array(buffer));
        }
      });
      if (this.timer !== -1) {
        await mic.start();
      }
    } catch (_) {
      throw new Error('Could not start microphone');
    }
  }

  private async background(enabled: boolean): Promise<void> {
    try {
      if (!enabled) {
        if (this.backgroundActive) {
          await backgroundTaskManager.stopBackgroundRunning(this.context);
          this.backgroundActive = false;
          this.recordingActive = false;
        }
        return;
      }
      const recording = this.capturer !== undefined;
      const modes: string[] = recording ? ['audioPlayback', 'audioRecording'] : ['audioPlayback'];
      if (this.backgroundActive) {
        if (this.recordingActive !== recording) {
          await backgroundTaskManager.updateBackgroundRunning(this.context, modes);
          this.recordingActive = recording;
        }
        return;
      }
      const info: wantAgent.WantAgentInfo = {
        wants: [{ bundleName: this.context.abilityInfo.bundleName, abilityName: this.context.abilityInfo.name }],
        actionType: wantAgent.OperationType.START_ABILITY,
        requestCode: 0,
        actionFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG],
      };
      const agent = await wantAgent.getWantAgent(info);
      if (this.timer !== -1) {
        await backgroundTaskManager.startBackgroundRunning(this.context, modes, agent);
        this.backgroundActive = true;
        this.recordingActive = recording;
      }
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Continuous audio task unavailable');
    }
  }

  private async shutdown(): Promise<void> {
    this.closing = true;
    const video = this.video;
    this.video = undefined;
    try {
      await Promise.all([this.microphone(false), this.playback(false), this.background(false), video?.close()]);
    } catch (_) {
      hilog.warn(DOMAIN, 'meet', 'Could not release all meeting resources');
    }
  }
}

// Own one preview generation. Closing or flipping the camera invalidates old callbacks.
class MeetCamera {
  private id: string;
  private input: camera.CameraInput | undefined = undefined;
  private preview: camera.PreviewOutput | undefined = undefined;
  private session: camera.VideoSession | undefined = undefined;
  private receiver: image.ImageReceiver | undefined = undefined;
  private reading: Promise<void> | undefined = undefined;
  private pixels: Uint8Array = new Uint8Array(0);

  constructor(id: string) {
    this.id = id;
  }

  failed(): void {
    if (this.id !== '') {
      native.ohosMeetReportCaptureStopped?.(this.id);
      this.id = '';
    }
  }

  async open(context: common.UIAbilityContext, front: boolean): Promise<void> {
    try {
      const manager = camera.getCameraManager(context);
      const facing = front ? camera.CameraPosition.CAMERA_POSITION_FRONT : camera.CameraPosition.CAMERA_POSITION_BACK;
      const device = manager.getSupportedCameras().find((d: camera.CameraDevice) => d.cameraPosition === facing);
      if (!device || native.ohosMeetPushCameraNv12 === undefined) {
        throw new Error('Camera unavailable');
      }
      const mode = camera.SceneMode.NORMAL_VIDEO;
      const profiles = manager.getSupportedOutputCapability(device, mode).previewProfiles;
      const profile = profiles.filter((p: camera.Profile) =>
        p.format === camera.CameraFormat.CAMERA_FORMAT_YUV_420_SP && p.size.width <= 1280 && p.size.height <= 720)
        .sort((a: camera.Profile, b: camera.Profile) => b.size.width - a.size.width)[0];
      if (!profile) {
        throw new Error('No compatible preview profile');
      }
      const input = manager.createCameraInput(device);
      this.input = input;
      input.on('error', device, () => this.failed());
      await input.open();
      // JPEG is the ImageReceiver surface API's placeholder. The preview profile
      // defines the actual buffer format (NV21), including possible row padding.
      const receiver = image.createImageReceiver(profile.size, image.ImageFormat.JPEG, 3);
      this.receiver = receiver;
      const preview = manager.createPreviewOutput(profile, await receiver.getReceivingSurfaceId());
      this.preview = preview;
      const session = manager.createSession<camera.VideoSession>(mode);
      this.session = session;
      session.on('error', () => this.failed());
      session.beginConfig();
      session.addInput(input);
      session.addOutput(preview);
      await session.commitConfig();
      receiver.on('imageArrival', () => {
        if (this.id !== '' && !this.reading) {
          this.reading = this.frame(receiver, device.cameraOrientation, front)
            .catch(() => this.failed()).finally(() => { this.reading = undefined; });
        }
      });
      await session.start();
    } catch (_) {
      this.failed();
      await this.close();
    }
  }

  private async frame(receiver: image.ImageReceiver, sensor: number, front: boolean): Promise<void> {
    const frame = await receiver.readLatestImage();
    try {
      const plane = await frame.getComponent(image.ComponentType.JPEG);
      const w = frame.size.width;
      const h = frame.size.height;
      const stride = plane.rowStride || w;
      const src = new Uint8Array(plane.byteBuffer);
      if (this.id === '') {
        return;
      }
      if (stride < w || w % 2 !== 0 || h % 2 !== 0 || src.length < stride * h * 3 / 2) {
        throw new Error('Invalid preview layout');
      }
      if (this.pixels.length !== w * h * 3 / 2) {
        this.pixels = new Uint8Array(w * h * 3 / 2);
      }
      for (let row = 0; row < h; row++) {
        this.pixels.set(src.subarray(row * stride, row * stride + w), row * w);
      }
      for (let row = h; row < h * 3 / 2; row++) {
        for (let x = 0; x < w; x += 2) {
          this.pixels[row * w + x] = src[row * stride + x + 1];
          this.pixels[row * w + x + 1] = src[row * stride + x];
        }
      }
      let rotation = 0;
      try {
        rotation = display.getDefaultDisplaySync().rotation * 90;
      } catch (_) {
        // Keep sensor orientation while switching displays.
      }
      const degrees = (sensor + (front ? rotation : -rotation) + 360) % 360;
      native.ohosMeetPushCameraNv12?.(this.pixels, w, h, Math.floor(frame.timestamp / 1000), degrees);
    } finally {
      await frame.release();
    }
  }

  async close(): Promise<void> {
    this.id = '';
    // A denied or interrupted start may leave any subset of these handles open.
    try { await this.session?.stop(); } catch (_) {}
    try { await this.reading; } catch (_) {}
    try { await this.preview?.release(); } catch (_) {}
    try { await this.input?.close(); } catch (_) {}
    try { await this.session?.release(); } catch (_) {}
    try { await this.receiver?.release(); } catch (_) {}
    this.input = undefined;
    this.preview = undefined;
    this.session = undefined;
    this.receiver = undefined;
  }
}
