import {
  AbilityConstant,
  bundleManager,
  Configuration,
  ConfigurationConstant,
  OpenLinkOptions,
  UIAbility,
  Want,
} from '@kit.AbilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { display, window } from '@kit.ArkUI';
import { BusinessError, deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import makepad from 'libmakepad.so';
import { RinxMeetBridge } from './RinxMeetBridge';
import { RinxExports } from './RinxExports';
import { RinxPicker } from './RinxPicker';
import { socketClose, socketOpen, socketSend } from './Sockets';

const DOMAIN = 0xCA11;

// Any app can start this exported ability with any parameters, and each `makepad.<NAME>` one
// would become the app's environment variable MAKEPAD_<NAME>. Only a development build passes
// them on; any release library ignores them regardless of this flag.
const FORWARD_LAUNCH_PARAMETERS: boolean = false;

/** The ability shell: the app is libmakepad.so, which draws into the page's XComponent. */
export default class EntryAbility extends UIAbility {
  private mainWindow: window.Window | undefined = undefined;
  private density: number = 1;
  private meetBridge: RinxMeetBridge | undefined = undefined;
  private rinxExports: RinxExports | undefined = undefined;
  private rinxPicker: RinxPicker | undefined = undefined;
  private openUrlTimer: number = -1;

  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    // Initialize Hagency sandbox directories before the native runtime starts.
    try {
      makepad.rinxInitOhosEnv?.(this.context.filesDir, this.context.cacheDir, this.context.tempDir);
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'rinxInitOhosEnv failed: %{public}s', JSON.stringify(e));
    }

    let launch = '';
    const parameters = want.parameters;
    if (FORWARD_LAUNCH_PARAMETERS && parameters !== undefined) {
      for (const key of Object.keys(parameters)) {
        if (key.startsWith('makepad.')) {
          launch += `${key.substring(8)}=${parameters[key]}\n`;
        }
      }
    }

    let appBuild = '';
    try {
      const info = bundleManager.getBundleInfoForSelfSync(bundleManager.BundleFlag.GET_BUNDLE_INFO_DEFAULT);
      appBuild = `${info.versionName} ${info.versionCode} ${info.updateTime}`;
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'bundle info: %{public}s', JSON.stringify(e));
    }

    this.refreshDensity();
    const night = this.context.config.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    makepad.start(
      this.context.filesDir,
      this.context.cacheDir,
      this.density,
      deviceInfo.osFullName,
      appBuild,
      night,
      this.context.resourceManager,
      (name: string, value: string, data?: ArrayBuffer) => this.call(name, value, data),
      launch,
    );

    this.meetBridge = new RinxMeetBridge(this.context);
    this.meetBridge.start();
    this.deliverWantUri(want);
    this.rinxExports = new RinxExports(this.context);
    this.rinxExports.start();
    this.rinxPicker = new RinxPicker(this.context);
    this.startOpenUrlPoller();
  }

  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.deliverWantUri(want);
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    try {
      windowStage.loadContent('pages/Index', (err: BusinessError) => {
        if (err.code) {
          hilog.error(DOMAIN, 'makepad', 'loadContent failed: %{public}s', JSON.stringify(err) ?? '');
        }
      });
    } catch (_) {
      hilog.error(DOMAIN, 'makepad', 'Could not load main page');
      return;
    }
    this.rinxPicker?.setWindowReady(true);
    try {
      windowStage.on('windowStageEvent', (event: window.WindowStageEventType) => {
        if (event === window.WindowStageEventType.ACTIVE) {
          makepad.focus(true);
          this.rinxPicker?.setWindowVisible(true);
        } else if (event === window.WindowStageEventType.SHOWN) {
          this.rinxPicker?.setWindowVisible(true);
        } else if (event === window.WindowStageEventType.INACTIVE) {
          makepad.focus(false);
        } else if (event === window.WindowStageEventType.HIDDEN) {
          this.rinxPicker?.setWindowVisible(false);
        }
      });
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'windowStageEvent listener failed: %{public}s', JSON.stringify(e));
    }
    windowStage.getMainWindow().then((mainWindow) => {
      this.mainWindow = mainWindow;
      this.meetBridge?.setWindow(mainWindow);
      try {
        // The input method is told which window its editor is in.
        makepad.windowId(mainWindow.getWindowProperties().id);
      } catch (e) {
        hilog.warn(DOMAIN, 'makepad', 'window id: %{public}s', JSON.stringify(e));
      }
      // Edge to edge: the app draws under the system bars and is told what they cover.
      mainWindow.setWindowLayoutFullScreen(true).catch((e: BusinessError) => {
        hilog.warn(DOMAIN, 'makepad', 'layout full screen failed: %{public}d', e.code);
      });
      mainWindow.on('avoidAreaChange', () => this.reportAvoidArea());
      mainWindow.on('keyboardHeightChange', (height: number) => makepad.keyboard(height, height > 0));
      this.reportAvoidArea();
    }).catch((e: BusinessError) => {
      hilog.warn(DOMAIN, 'makepad', 'main window unavailable: %{public}d', e.code);
    });
  }

  private refreshDensity(): void {
    try {
      const next = display.getDefaultDisplaySync().densityPixels;
      if (Number.isFinite(next) && next > 0) {
        this.density = next;
      }
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'display: %{public}s', JSON.stringify(e));
    }
  }

  /** Forward OAuth callback / deep-link URI from Want into Rust. */
  private deliverWantUri(want: Want): void {
    const uri = want.uri;
    if (uri === undefined || uri.length === 0) {
      return;
    }
    try {
      if (!makepad.rinxDeliverMeetUrl?.(uri)) {
        makepad.rinxDeliverOpenUrl?.(uri);
      }
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'rinxDeliverOpenUrl failed: %{public}s', JSON.stringify(e));
    }
  }

  private startOpenUrlPoller(): void {
    if (this.openUrlTimer !== -1) {
      return;
    }
    this.openUrlTimer = setInterval(() => {
      this.pollOpenUrl();
    }, 250);
  }

  private stopOpenUrlPoller(): void {
    if (this.openUrlTimer !== -1) {
      clearInterval(this.openUrlTimer);
      this.openUrlTimer = -1;
    }
  }

  private pollOpenUrl(): void {
    let url: string | undefined = undefined;
    try {
      url = makepad.rinxTakeOpenUrl?.();
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'rinxTakeOpenUrl failed: %{public}s', JSON.stringify(e));
      return;
    }
    if (url === undefined || url.length === 0) {
      return;
    }
    this.openExternalUrl(url);
  }

  private isSafeExternalUrl(url: string): boolean {
    if (url.length === 0 || url.length > 8192) {
      return false;
    }
    for (let i = 0; i < url.length; i++) {
      const code = url.charCodeAt(i);
      if (code < 0x20 || code === 0x7f) {
        return false;
      }
    }
    const lower = url.toLowerCase();
    return lower.startsWith('https://') || lower.startsWith('http://') || lower.startsWith('mailto:');
  }

  private openExternalUrl(url: string): void {
    const trimmed = url.trim();
    if (!this.isSafeExternalUrl(trimmed)) {
      hilog.warn(DOMAIN, 'makepad', 'rejected unsafe external URL');
      return;
    }
    const options: OpenLinkOptions = { appLinkingOnly: false };
    this.context.openLink(trimmed, options).catch((openErr: BusinessError) => {
      hilog.warn(
        DOMAIN,
        'makepad',
        'openLink failed (%{public}d), falling back to startAbility',
        openErr.code,
      );
      const fallbackWant: Want = {
        action: 'ohos.want.action.viewData',
        entities: ['entity.system.browsable'],
        uri: trimmed,
      };
      this.context.startAbility(fallbackWant).catch((startErr: BusinessError) => {
        hilog.warn(
          DOMAIN,
          'makepad',
          'fallback startAbility failed: %{public}d %{public}s',
          startErr.code,
          startErr.message,
        );
      });
    });
  }

  /** The status bar, the cutout and the navigation indicator, in vp. */
  private reportAvoidArea(): void {
    const mainWindow = this.mainWindow;
    if (mainWindow === undefined) {
      return;
    }
    this.refreshDensity();
    try {
      const system = mainWindow.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
      const cutout = mainWindow.getWindowAvoidArea(window.AvoidAreaType.TYPE_CUTOUT);
      const indicator = mainWindow.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);
      const top = Math.max(system.topRect.height, cutout.topRect.height);
      const bottom = Math.max(system.bottomRect.height, indicator.bottomRect.height);
      const left = Math.max(system.leftRect.width, cutout.leftRect.width);
      const right = Math.max(system.rightRect.width, cutout.rightRect.width);
      makepad.avoidArea(
        top / this.density,
        right / this.density,
        bottom / this.density,
        left / this.density,
      );
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', 'avoid area query failed: %{public}s', JSON.stringify(e));
    }
  }

  /** What the app asks of the ability (the shell's `napi::call`). */
  private call(name: string, value: string, data?: ArrayBuffer): void {
    const mainWindow = this.mainWindow;
    try {
      if (name === 'socketSend') {
        socketSend(value, data);
      } else if (name === 'socketOpen') {
        socketOpen(value);
      } else if (name === 'socketClose') {
        socketClose(value);
      } else if (name === 'openUrl') {
        if (value.length > 0) {
          this.openExternalUrl(value);
        }
      } else if (name === 'terminate') {
        this.context.terminateSelf();
      } else if (name === 'backUnhandled') {
        this.context.moveAbilityToBackground();
      } else if (name === 'copyToClipboard') {
        pasteboard.getSystemPasteboard().setData(
          pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, value),
        );
      } else if (mainWindow === undefined) {
        return;
      } else if (name === 'fullScreen') {
        mainWindow.setSpecificSystemBarEnabled('status', value !== '1');
        mainWindow.setSpecificSystemBarEnabled('navigationIndicator', value !== '1');
      } else if (name === 'statusBarDarkIcons') {
        mainWindow.setWindowSystemBarProperties({
          statusBarContentColor: value === '1' ? '#000000' : '#FFFFFF',
        });
      } else if (name === 'keepScreenOn') {
        mainWindow.setWindowKeepScreenOn(value === '1');
      }
    } catch (e) {
      hilog.warn(DOMAIN, 'makepad', '%{public}s failed: %{public}s', name, JSON.stringify(e));
    }
  }

  onConfigurationUpdate(newConfig: Configuration): void {
    makepad.nightMode(newConfig.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK);
  }

  onWindowStageDestroy(): void {
    this.rinxPicker?.setWindowReady(false);
    this.meetBridge?.setWindow(undefined);
    this.mainWindow = undefined;
  }

  onForeground(): void {
    makepad.foreground();
    this.meetBridge?.setForeground(true);
    this.rinxExports?.start();
    this.rinxPicker?.setForeground(true);
    this.startOpenUrlPoller();
    this.reportAvoidArea();
  }

  onBackground(): void {
    this.stopOpenUrlPoller();
    this.rinxPicker?.setForeground(false);
    this.meetBridge?.setForeground(false);
    makepad.background();
  }

  onDestroy(): void {
    this.stopOpenUrlPoller();
    this.meetBridge?.stop();
    this.meetBridge = undefined;
    this.rinxPicker?.destroy();
    this.rinxPicker = undefined;
    this.rinxExports?.stop();
    this.rinxExports = undefined;
    makepad.destroy();
  }
}
