// Makepad OpenHarmony HAL N-API exports (platform/hal/src/backend/ohos/napi.rs).
export const start: (
  filesDir: string,
  cacheDir: string,
  density: number,
  osVersion: string,
  appBuild: string,
  nightMode: boolean,
  resourceManager: object,
  call: (name: string, value: string, data?: ArrayBuffer) => void,
  launch: string
) => void;
export const foreground: () => void;
export const background: () => void;
export const destroy: () => void;
export const focus: (on: boolean) => void;
export const avoidArea: (top: number, right: number, bottom: number, left: number) => void;
export const keyboard: (height: number, open: boolean) => void;
export const backPress: () => void;
export const nightMode: (on: boolean) => void;
export const windowId: (id: number) => void;
// TLS socket callbacks from ArkTS to the HAL's socket bridge (socket.rs).
export const socketOpened: (id: string, ok: boolean, certificate: ArrayBuffer | undefined) => void;
export const socketData: (id: string, data: ArrayBuffer) => void;
export const socketSent: (id: string, ok: boolean) => void;
export const socketClosed: (id: string) => void;

// Hagency / Rinx N-API extensions (sandbox paths, OAuth deep link & browser bridge, private export, picker).
export const rinxInitOhosEnv: ((filesDir: string, cacheDir: string, tempDir: string) => boolean) | undefined;
export const rinxDeliverOpenUrl: ((url: string) => boolean) | undefined;
export const rinxTakeOpenUrl: (() => string) | undefined;
export const rinxTakeExport: (() => string) | undefined;
export const rinxAuthorizeExport: ((id: string) => boolean) | undefined;
export const rinxWriteExport: ((id: string, fd: number) => boolean) | undefined;
export const rinxFinishExport: ((id: string, status: number) => void) | undefined;
export const rinxTakePicker: (() => string) | undefined;
export const rinxFinishPicker: (
  (id: string, status: number, fd: number, name: string, mime: string) => boolean
) | undefined;

// Hagency Meet control and media callbacks are optional in hosts without the RTC backend.
export const rinxDeliverMeetUrl: ((uri: string) => boolean) | undefined;
export const ohosMeetTakeCommandJson: (() => string) | undefined;
export const ohosMeetReportPermissionResult: ((id: string, granted: boolean) => boolean) | undefined;
export const ohosMeetReportCaptureStopped: ((id: string) => boolean) | undefined;
export const ohosMeetOnFoldDisplayModeChanged: (
  (width: number, height: number, posture: number, degrees: number) => boolean
) | undefined;
export const ohosMeetOnLifecycle: ((state: number) => boolean) | undefined;
export const ohosMeetOnPower: ((state: number, saver: boolean) => boolean) | undefined;
export const ohosMeetOnRouteDisconnected: ((bluetooth: boolean) => void) | undefined;
export const ohosMeetPushCameraNv12: (
  (data: Uint8Array, w: number, h: number, pts: number, deg: number) => boolean
) | undefined;
export const ohosMeetPushScreenNv12: (
  (data: Uint8Array, w: number, h: number, pts: number, deg: number) => boolean
) | undefined;
export const ohosMeetPushEncodedH264: ((data: Uint8Array, pts: number, screen: boolean) => boolean) | undefined;
export interface RemotePacket {
  data: Uint8Array;
  ptsUs: number;
  streamId: number;
  screen: boolean;
}
export const ohosMeetPopRemoteH264: (() => RemotePacket | null) | undefined;
export const ohosMeetPushMicPcm16: ((samples: Int16Array) => boolean) | undefined;
export const ohosMeetPullSpeakerPcm16: ((samples: Int16Array) => number) | undefined;
