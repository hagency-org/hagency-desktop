export type PickerKind = 'file' | 'image' | 'video' | 'image_or_video';

export const PICKER_STATUS_OK: number = 0;
export const PICKER_STATUS_CANCELLED: number = 1;
export const PICKER_STATUS_FAILED: number = 2;

const MAX_SAFE_FILENAME_LEN: number = 255;
const MAX_EXTENSION_LEN: number = 17; // '.' + up to 16 chars

export interface PickerRequest {
  id: string;
  kind: PickerKind;
}

export interface ParsedPickerPayload {
  ok: boolean;
  request: PickerRequest | undefined;
  invalidId: string | undefined;
  reason: string;
}

export interface OpenedPickerFile {
  fd: number;
  name: string;
}

export interface PickerSelectionResult {
  ok: boolean;
  cancelled: boolean;
  uri: string;
  errorCode?: number;
}

export interface OpenFileResult {
  ok: boolean;
  file: OpenedPickerFile | undefined;
  errorCode?: number;
}

export interface PickerPlatform {
  takePicker(): string;
  finishPicker(id: string, status: number, fd: number, name: string, mime: string): boolean;
  selectUri(kind: PickerKind): Promise<PickerSelectionResult>;
  openReadOnly(uri: string): Promise<OpenFileResult>;
  closeFile(file: OpenedPickerFile): void;
  getFileUriName(uri: string): string;
  lookupMimeByExtension(extWithDot: string, kind: PickerKind): string;
  scheduleInterval(callback: () => void, intervalMs: number): number;
  cancelInterval(handle: number): void;
  logWarn(message: string, detailCode?: number): void;
}

interface RawPickerPayload {
  id?: Object;
  kind?: Object;
}

interface ErrorWithCode {
  code?: number;
}

const VALID_MIME_PATTERN: RegExp = /^[a-z0-9][a-z0-9!#$&^_.+-]*\/[a-z0-9][a-z0-9!#$&^_.+-]*$/;
const VALID_EXTENSION_PATTERN: RegExp = /^\.[A-Za-z0-9][A-Za-z0-9+-]{0,15}$/;
const CONTROL_CHAR_PATTERN: RegExp = /[\u0000-\u001F\u007F]/g;
const DOTS_ONLY_PATTERN: RegExp = /^\.+$/;

const FALLBACK_MIME_MAP: Map<string, string> = new Map<string, string>([
  // Images
  ['.jpg', 'image/jpeg'],
  ['.jpeg', 'image/jpeg'],
  ['.jpe', 'image/jpeg'],
  ['.png', 'image/png'],
  ['.gif', 'image/gif'],
  ['.webp', 'image/webp'],
  ['.heic', 'image/heic'],
  ['.heif', 'image/heif'],
  ['.avif', 'image/avif'],
  ['.bmp', 'image/bmp'],
  ['.ico', 'image/x-icon'],
  ['.svg', 'image/svg+xml'],
  ['.tif', 'image/tiff'],
  ['.tiff', 'image/tiff'],
  ['.dng', 'image/x-adobe-dng'],
  // Videos
  ['.mp4', 'video/mp4'],
  ['.m4v', 'video/mp4'],
  ['.mov', 'video/quicktime'],
  ['.webm', 'video/webm'],
  ['.mkv', 'video/x-matroska'],
  ['.3gp', 'video/3gpp'],
  ['.3g2', 'video/3gpp2'],
  ['.avi', 'video/x-msvideo'],
  ['.mpeg', 'video/mpeg'],
  ['.mpg', 'video/mpeg'],
  ['.flv', 'video/x-flv'],
  ['.wmv', 'video/x-ms-wmv'],
  // Audio
  ['.mp3', 'audio/mpeg'],
  ['.m4a', 'audio/mp4'],
  ['.aac', 'audio/aac'],
  ['.wav', 'audio/wav'],
  ['.ogg', 'audio/ogg'],
  ['.opus', 'audio/opus'],
  ['.flac', 'audio/flac'],
  ['.amr', 'audio/amr'],
  // Documents & text & archives
  ['.pdf', 'application/pdf'],
  ['.txt', 'text/plain'],
  ['.md', 'text/markdown'],
  ['.markdown', 'text/markdown'],
  ['.csv', 'text/csv'],
  ['.tsv', 'text/tab-separated-values'],
  ['.json', 'application/json'],
  ['.xml', 'application/xml'],
  ['.html', 'text/html'],
  ['.htm', 'text/html'],
  ['.rtf', 'application/rtf'],
  ['.doc', 'application/msword'],
  ['.docx', 'application/vnd.openxmlformats-officedocument.wordprocessingml.document'],
  ['.xls', 'application/vnd.ms-excel'],
  ['.xlsx', 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet'],
  ['.ppt', 'application/vnd.ms-powerpoint'],
  ['.pptx', 'application/vnd.openxmlformats-officedocument.presentationml.presentation'],
  ['.odt', 'application/vnd.oasis.opendocument.text'],
  ['.ods', 'application/vnd.oasis.opendocument.spreadsheet'],
  ['.odp', 'application/vnd.oasis.opendocument.presentation'],
  ['.epub', 'application/epub+zip'],
  ['.zip', 'application/zip'],
  ['.gz', 'application/gzip'],
  ['.tgz', 'application/gzip'],
  ['.tar', 'application/x-tar'],
  ['.bz2', 'application/x-bzip2'],
  ['.xz', 'application/x-xz'],
  ['.7z', 'application/x-7z-compressed'],
  ['.rar', 'application/vnd.rar'],
  ['.apk', 'application/vnd.android.package-archive'],
  ['.hap', 'application/octet-stream'],
]);

export function isPickerKind(value: string): boolean {
  return value === 'file' || value === 'image' || value === 'video' || value === 'image_or_video';
}

export function parsePickerPayload(raw: string): ParsedPickerPayload {
  if (raw.length === 0) {
    return { ok: false, request: undefined, invalidId: undefined, reason: 'empty' };
  }
  let parsed: Object | null = null;
  try {
    parsed = JSON.parse(raw) as Object | null;
  } catch (_) {
    return { ok: false, request: undefined, invalidId: undefined, reason: 'invalid_json' };
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return { ok: false, request: undefined, invalidId: undefined, reason: 'not_object' };
  }
  const obj = parsed as RawPickerPayload;
  if (typeof obj.id !== 'string' || obj.id.length === 0) {
    return { ok: false, request: undefined, invalidId: undefined, reason: 'missing_id' };
  }
  const id: string = obj.id;
  if (typeof obj.kind !== 'string' || !isPickerKind(obj.kind)) {
    return { ok: false, request: undefined, invalidId: id, reason: 'invalid_kind' };
  }
  const kind: PickerKind = obj.kind as PickerKind;
  return {
    ok: true,
    request: { id: id, kind: kind },
    invalidId: undefined,
    reason: '',
  };
}

export function safeDecodeUriComponent(value: string): string {
  if (value.indexOf('%') === -1) {
    return value;
  }
  try {
    return decodeURIComponent(value);
  } catch (_) {
    return value;
  }
}

export function extractRawUriTail(uri: string): string {
  if (uri.length === 0) {
    return '';
  }
  let end = uri.length;
  const hashIdx = uri.indexOf('#');
  if (hashIdx !== -1 && hashIdx < end) {
    end = hashIdx;
  }
  const queryIdx = uri.indexOf('?');
  if (queryIdx !== -1 && queryIdx < end) {
    end = queryIdx;
  }
  const withoutQuery = uri.slice(0, end);
  // Strip scheme://authority prefix if there is no path segment after authority.
  const schemeIdx = withoutQuery.indexOf('://');
  if (schemeIdx !== -1) {
    const firstSlashAfterAuth = withoutQuery.indexOf('/', schemeIdx + 3);
    if (firstSlashAfterAuth === -1) {
      return '';
    }
    const pathPart = withoutQuery.slice(firstSlashAfterAuth + 1);
    if (pathPart.length === 0 || pathPart.endsWith('/')) {
      return '';
    }
    const lastSlash = pathPart.lastIndexOf('/');
    return lastSlash === -1 ? pathPart : pathPart.slice(lastSlash + 1);
  }
  if (withoutQuery.endsWith('/') || withoutQuery.endsWith('\\')) {
    return '';
  }
  const normalized = withoutQuery.replace(/\\/g, '/');
  const lastSlash = normalized.lastIndexOf('/');
  return lastSlash === -1 ? normalized : normalized.slice(lastSlash + 1);
}

export function extractFileExtension(safeName: string): string {
  const lastDot = safeName.lastIndexOf('.');
  if (lastDot <= 0 || lastDot >= safeName.length - 1) {
    return '';
  }
  const rawExt = safeName.slice(lastDot);
  if (rawExt.length > MAX_EXTENSION_LEN || !VALID_EXTENSION_PATTERN.test(rawExt)) {
    return '';
  }
  return rawExt.toLowerCase();
}

export function sanitizeFileName(raw: string, decodePercent: boolean): string {
  if (raw.length === 0) {
    return '';
  }
  const decoded = decodePercent ? safeDecodeUriComponent(raw) : raw;
  const normalizedSlashes = decoded.replace(/\\/g, '/');
  if (normalizedSlashes.endsWith('/')) {
    return '';
  }
  const lastSlash = normalizedSlashes.lastIndexOf('/');
  const baseSegment = lastSlash === -1 ? normalizedSlashes : normalizedSlashes.slice(lastSlash + 1);
  const cleaned = baseSegment.replace(CONTROL_CHAR_PATTERN, '').trim();
  if (cleaned.length === 0 || cleaned === '.' || cleaned === '..' || DOTS_ONLY_PATTERN.test(cleaned)) {
    return '';
  }
  if (cleaned.length <= MAX_SAFE_FILENAME_LEN) {
    return cleaned;
  }
  const ext = extractFileExtension(cleaned);
  if (ext.length > 0 && ext.length < MAX_SAFE_FILENAME_LEN) {
    const stemMax = MAX_SAFE_FILENAME_LEN - ext.length;
    const stem = cleaned.slice(0, stemMax).trim();
    if (stem.length > 0 && !DOTS_ONLY_PATTERN.test(stem)) {
      return `${stem}${ext}`;
    }
  }
  return cleaned.slice(0, MAX_SAFE_FILENAME_LEN).trim();
}

export function resolveSafeFileName(
  uri: string,
  fileUriName: string | undefined,
  openedFileName: string | undefined,
): string {
  const candidates: Array<string> = [
    sanitizeFileName(fileUriName ?? '', true),
    sanitizeFileName(extractRawUriTail(uri), true),
    sanitizeFileName(openedFileName ?? '', false),
  ];
  // Prefer the first valid candidate that preserves a real file extension.
  for (let i = 0; i < candidates.length; i++) {
    const candidate = candidates[i];
    if (candidate.length > 0 && extractFileExtension(candidate).length > 0) {
      return candidate;
    }
  }
  // Otherwise accept the first valid extensionless file name (e.g. README).
  for (let i = 0; i < candidates.length; i++) {
    const candidate = candidates[i];
    if (candidate.length > 0) {
      return candidate;
    }
  }
  return '';
}

export function normalizeMimeType(raw: string): string {
  if (raw.length === 0) {
    return '';
  }
  const semiIdx = raw.indexOf(';');
  const main = (semiIdx === -1 ? raw : raw.slice(0, semiIdx)).trim().toLowerCase();
  if (main.length === 0 || main.indexOf('*') !== -1) {
    return '';
  }
  if (!VALID_MIME_PATTERN.test(main)) {
    return '';
  }
  return main;
}

export function fallbackMimeForExtension(extWithDot: string, kind: PickerKind): string {
  if (extWithDot === '.ts' && (kind === 'video' || kind === 'image_or_video')) {
    return 'video/mp2t';
  }
  const mapped = FALLBACK_MIME_MAP.get(extWithDot);
  return mapped !== undefined ? mapped : '';
}

export function resolveMimeType(
  safeName: string,
  kind: PickerKind,
  lookupByExtension: (extWithDot: string, preferredKind: PickerKind) => string,
): string {
  const ext = extractFileExtension(safeName);
  if (ext.length === 0) {
    return '';
  }
  let platformMime = '';
  try {
    platformMime = normalizeMimeType(lookupByExtension(ext, kind));
  } catch (_) {
    platformMime = '';
  }
  const fallbackMime = fallbackMimeForExtension(ext, kind);
  if (platformMime.length > 0 && platformMime !== 'application/octet-stream') {
    return platformMime;
  }
  if (fallbackMime.length > 0) {
    return fallbackMime;
  }
  return platformMime;
}

export function extractErrorCode(err: Object | null | undefined): number | undefined {
  if (err === null || err === undefined || typeof err !== 'object') {
    return undefined;
  }
  const withCode = err as ErrorWithCode;
  if (typeof withCode.code === 'number' && Number.isFinite(withCode.code)) {
    return withCode.code;
  }
  return undefined;
}

export class RinxPickerController {
  private readonly platform: PickerPlatform;
  private readonly pollIntervalMs: number;
  private timer: number = -1;
  private busy: boolean = false;
  private activeId: string = '';
  private sessionSeq: number = 0;
  private activeSession: number = 0;
  private foreground: boolean = false;
  private windowReady: boolean = false;
  private windowVisible: boolean = false;
  private destroyed: boolean = false;

  constructor(platform: PickerPlatform, pollIntervalMs: number = 100) {
    this.platform = platform;
    this.pollIntervalMs = pollIntervalMs;
  }

  canPresent(): boolean {
    return !this.destroyed && this.foreground && this.windowReady && this.windowVisible;
  }

  isPolling(): boolean {
    return this.timer !== -1;
  }

  isBusy(): boolean {
    return this.busy;
  }

  setWindowReady(ready: boolean): void {
    if (this.destroyed) {
      return;
    }
    this.windowReady = ready;
    this.windowVisible = ready;
    this.syncTimer();
  }

  setWindowVisible(visible: boolean): void {
    if (this.destroyed) {
      return;
    }
    this.windowVisible = visible;
    this.syncTimer();
  }

  setForeground(foreground: boolean): void {
    if (this.destroyed) {
      return;
    }
    this.foreground = foreground;
    if (foreground && this.windowReady) {
      this.windowVisible = true;
    } else if (!foreground) {
      this.windowVisible = false;
    }
    this.syncTimer();
  }

  destroy(): void {
    if (this.destroyed) {
      return;
    }
    this.destroyed = true;
    this.foreground = false;
    this.windowReady = false;
    this.windowVisible = false;
    this.stopTimer();
    if (this.activeId.length > 0) {
      const pendingId = this.activeId;
      this.activeId = '';
      try {
        this.platform.finishPicker(pendingId, PICKER_STATUS_FAILED, -1, '', '');
      } catch (e) {
        this.platform.logWarn('rinxFinishPicker failed during destroy', extractErrorCode(e as Object));
      }
    }
  }

  private syncTimer(): void {
    if (this.canPresent()) {
      if (this.timer === -1) {
        this.timer = this.platform.scheduleInterval(() => {
          this.poll();
        }, this.pollIntervalMs);
      }
    } else {
      this.stopTimer();
    }
  }

  private stopTimer(): void {
    if (this.timer !== -1) {
      this.platform.cancelInterval(this.timer);
      this.timer = -1;
    }
  }

  async poll(): Promise<void> {
    if (this.destroyed || this.busy || !this.canPresent()) {
      return;
    }

    let rawSpec = '';
    try {
      rawSpec = this.platform.takePicker();
    } catch (e) {
      this.platform.logWarn('rinxTakePicker threw', extractErrorCode(e as Object));
      return;
    }
    if (rawSpec.length === 0) {
      return;
    }

    const parsed = parsePickerPayload(rawSpec);
    if (!parsed.ok || parsed.request === undefined) {
      if (parsed.invalidId !== undefined) {
        try {
          this.platform.finishPicker(parsed.invalidId, PICKER_STATUS_FAILED, -1, '', '');
        } catch (e) {
          this.platform.logWarn('rinxFinishPicker failed for invalid request', extractErrorCode(e as Object));
        }
      }
      this.platform.logWarn(`invalid picker payload: ${parsed.reason}`);
      return;
    }

    const request = parsed.request;
    this.busy = true;
    this.activeId = request.id;
    this.sessionSeq += 1;
    const sessionToken = this.sessionSeq;
    this.activeSession = sessionToken;

    let openedFile: OpenedPickerFile | undefined = undefined;
    let status: number = PICKER_STATUS_FAILED;
    let fd: number = -1;
    let name: string = '';
    let mime: string = '';

    try {
      const selection = await this.platform.selectUri(request.kind);
      if (this.destroyed || this.activeId !== request.id) {
        return;
      }
      if (selection.cancelled) {
        status = PICKER_STATUS_CANCELLED;
      } else if (!selection.ok || selection.uri.trim().length === 0) {
        status = PICKER_STATUS_FAILED;
        if (!selection.ok) {
          this.platform.logWarn(`picker ${request.kind} select failed`, selection.errorCode);
        }
      } else {
        const opened = await this.platform.openReadOnly(selection.uri);
        openedFile = opened.file;
        if (this.destroyed || this.activeId !== request.id) {
          return;
        }
        if (!opened.ok || openedFile === undefined || !Number.isInteger(openedFile.fd) || openedFile.fd < 0) {
          status = PICKER_STATUS_FAILED;
          if (!opened.ok) {
            this.platform.logWarn(`picker ${request.kind} open failed`, opened.errorCode);
          }
        } else {
          let uriName = '';
          try {
            uriName = this.platform.getFileUriName(selection.uri);
          } catch (_) {
            uriName = '';
          }
          name = resolveSafeFileName(selection.uri, uriName, openedFile.name);
          mime = resolveMimeType(
            name,
            request.kind,
            (extWithDot: string, preferredKind: PickerKind): string =>
              this.platform.lookupMimeByExtension(extWithDot, preferredKind),
          );
          fd = openedFile.fd;
          status = PICKER_STATUS_OK;
        }
      }
    } catch (e) {
      status = PICKER_STATUS_FAILED;
      fd = -1;
      name = '';
      mime = '';
      this.platform.logWarn(`picker ${request.kind} failed`, extractErrorCode(e as Object));
    } finally {
      try {
        if (this.activeId === request.id) {
          this.activeId = '';
          let accepted = false;
          if (status === PICKER_STATUS_OK && fd >= 0) {
            accepted = this.platform.finishPicker(request.id, PICKER_STATUS_OK, fd, name, mime);
          } else {
            const finalStatus =
              status === PICKER_STATUS_CANCELLED ? PICKER_STATUS_CANCELLED : PICKER_STATUS_FAILED;
            accepted = this.platform.finishPicker(request.id, finalStatus, -1, '', '');
          }
          if (!accepted) {
            this.platform.logWarn('rinxFinishPicker rejected stale or duplicate request');
          }
        }
      } catch (finishErr) {
        this.platform.logWarn('rinxFinishPicker threw', extractErrorCode(finishErr as Object));
      } finally {
        if (openedFile !== undefined) {
          try {
            this.platform.closeFile(openedFile);
          } catch (closeErr) {
            this.platform.logWarn('picker close fd failed', extractErrorCode(closeErr as Object));
          }
        }
        if (this.activeSession === sessionToken) {
          this.busy = false;
        }
      }
    }
  }
}
