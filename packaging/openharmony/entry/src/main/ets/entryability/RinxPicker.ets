import { common } from '@kit.AbilityKit';
import { uniformTypeDescriptor } from '@kit.ArkData';
import { fileIo as fs, fileUri, picker } from '@kit.CoreFileKit';
import { photoAccessHelper } from '@kit.MediaLibraryKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import native from 'libmakepad.so';
import {
  extractErrorCode,
  normalizeMimeType,
  OpenedPickerFile,
  OpenFileResult,
  PickerKind,
  PickerPlatform,
  PickerSelectionResult,
  RinxPickerController,
} from './RinxPickerCore';

const DOMAIN = 0xCA11;

interface NativeOpenedFile extends OpenedPickerFile {
  handle: fs.File;
}

function photoMimeTypeForKind(kind: PickerKind): photoAccessHelper.PhotoViewMIMETypes {
  if (kind === 'image') {
    return photoAccessHelper.PhotoViewMIMETypes.IMAGE_TYPE;
  }
  if (kind === 'video') {
    return photoAccessHelper.PhotoViewMIMETypes.VIDEO_TYPE;
  }
  return photoAccessHelper.PhotoViewMIMETypes.IMAGE_VIDEO_TYPE;
}

function queryUtdMime(extWithDot: string, belongsTo?: string): string {
  try {
    const typeId: string = belongsTo !== undefined
      ? uniformTypeDescriptor.getUniformDataTypeByFilenameExtension(extWithDot, belongsTo)
      : uniformTypeDescriptor.getUniformDataTypeByFilenameExtension(extWithDot);
    if (typeId === undefined || typeId.length === 0) {
      return '';
    }
    const descriptor = uniformTypeDescriptor.getTypeDescriptor(typeId);
    if (descriptor === null || descriptor === undefined) {
      return '';
    }
    const mimeTypes: Array<string> = descriptor.mimeTypes;
    if (mimeTypes === undefined || mimeTypes.length === 0) {
      return '';
    }
    for (let i = 0; i < mimeTypes.length; i++) {
      const normalized = normalizeMimeType(mimeTypes[i]);
      if (normalized.length > 0) {
        return normalized;
      }
    }
  } catch (_) {
    return '';
  }
  return '';
}

class HarmonyPickerPlatform implements PickerPlatform {
  private readonly context: common.UIAbilityContext;

  constructor(context: common.UIAbilityContext) {
    this.context = context;
  }

  takePicker(): string {
    return native.rinxTakePicker?.() ?? '';
  }

  finishPicker(id: string, status: number, fd: number, name: string, mime: string): boolean {
    return native.rinxFinishPicker?.(id, status, fd, name, mime) ?? false;
  }

  async selectUri(kind: PickerKind): Promise<PickerSelectionResult> {
    if (kind === 'file') {
      try {
        const documentPicker = new picker.DocumentViewPicker(this.context);
        const options = new picker.DocumentSelectOptions();
        options.maxSelectNumber = 1;
        options.selectMode = picker.DocumentSelectMode.FILE;
        const uris: Array<string> = await documentPicker.select(options);
        if (uris === undefined || uris === null || uris.length === 0) {
          return { ok: true, cancelled: true, uri: '' };
        }
        const selected = uris[0] ?? '';
        if (selected.trim().length === 0) {
          return { ok: false, cancelled: false, uri: '' };
        }
        return { ok: true, cancelled: false, uri: selected };
      } catch (e) {
        return {
          ok: false,
          cancelled: false,
          uri: '',
          errorCode: extractErrorCode(e as Object),
        };
      }
    }

    try {
      const photoPicker = new photoAccessHelper.PhotoViewPicker();
      const options = new photoAccessHelper.PhotoSelectOptions();
      options.MIMEType = photoMimeTypeForKind(kind);
      options.maxSelectNumber = 1;
      const result: photoAccessHelper.PhotoSelectResult = await photoPicker.select(options);
      if (result === undefined || result === null || result.photoUris === undefined || result.photoUris.length === 0) {
        return { ok: true, cancelled: true, uri: '' };
      }
      const selected = result.photoUris[0] ?? '';
      if (selected.trim().length === 0) {
        return { ok: false, cancelled: false, uri: '' };
      }
      return { ok: true, cancelled: false, uri: selected };
    } catch (e) {
      return {
        ok: false,
        cancelled: false,
        uri: '',
        errorCode: extractErrorCode(e as Object),
      };
    }
  }

  async openReadOnly(uri: string): Promise<OpenFileResult> {
    let file: fs.File | undefined = undefined;
    try {
      file = await fs.open(uri, fs.OpenMode.READ_ONLY);
      const fd: number = file.fd;
      let safeOpenedName = '';
      try {
        safeOpenedName = file.name ?? '';
      } catch (_) {
        safeOpenedName = '';
      }
      const opened: NativeOpenedFile = {
        fd: fd,
        name: safeOpenedName,
        handle: file,
      };
      return { ok: true, file: opened };
    } catch (err) {
      if (file !== undefined) {
        try {
          fs.closeSync(file);
        } catch (_) {
          // Ignore close error while unwinding openReadOnly.
        }
      }
      return {
        ok: false,
        file: undefined,
        errorCode: extractErrorCode(err as Object),
      };
    }
  }

  closeFile(file: OpenedPickerFile): void {
    const nativeFile = file as NativeOpenedFile;
    try {
      fs.closeSync(nativeFile.handle);
    } catch (err) {
      this.logWarn('picker close fd failed', extractErrorCode(err as Object));
    }
  }

  getFileUriName(uri: string): string {
    try {
      const parsed = new fileUri.FileUri(uri);
      return parsed.name ?? '';
    } catch (_) {
      return '';
    }
  }

  lookupMimeByExtension(extWithDot: string, kind: PickerKind): string {
    if (kind === 'image') {
      const scoped = queryUtdMime(extWithDot, uniformTypeDescriptor.UniformDataType.IMAGE);
      if (scoped.length > 0) {
        return scoped;
      }
    } else if (kind === 'video') {
      const scoped = queryUtdMime(extWithDot, uniformTypeDescriptor.UniformDataType.VIDEO);
      if (scoped.length > 0) {
        return scoped;
      }
    } else if (kind === 'image_or_video') {
      const scoped = queryUtdMime(extWithDot, uniformTypeDescriptor.UniformDataType.MEDIA);
      if (scoped.length > 0) {
        return scoped;
      }
    }
    return queryUtdMime(extWithDot);
  }

  scheduleInterval(callback: () => void, intervalMs: number): number {
    return setInterval(callback, intervalMs);
  }

  cancelInterval(handle: number): void {
    clearInterval(handle);
  }

  logWarn(message: string, detailCode?: number): void {
    if (detailCode !== undefined) {
      hilog.warn(DOMAIN, 'makepad', '%{public}s (code=%{public}d)', message, detailCode);
    } else {
      hilog.warn(DOMAIN, 'makepad', '%{public}s', message);
    }
  }
}

// Host UI only: system PhotoViewPicker / DocumentViewPicker bridge for Hagency uploads.
export class RinxPicker {
  private readonly controller: RinxPickerController;

  constructor(context: common.UIAbilityContext) {
    this.controller = new RinxPickerController(new HarmonyPickerPlatform(context));
  }

  setWindowReady(ready: boolean): void {
    this.controller.setWindowReady(ready);
  }

  setWindowVisible(visible: boolean): void {
    this.controller.setWindowVisible(visible);
  }

  setForeground(foreground: boolean): void {
    this.controller.setForeground(foreground);
  }

  destroy(): void {
    this.controller.destroy();
  }
}
