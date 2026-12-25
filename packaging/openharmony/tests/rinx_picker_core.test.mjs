import assert from 'node:assert/strict';
import fs from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const OPENHARMONY_ROOT = path.resolve(__dirname, '..');
const CORE_ETS_PATH = path.resolve(
  OPENHARMONY_ROOT,
  'entry/src/main/ets/entryability/RinxPickerCore.ets',
);
const PICKER_ETS_PATH = path.resolve(
  OPENHARMONY_ROOT,
  'entry/src/main/ets/entryability/RinxPicker.ets',
);
const INDEX_DTS_PATH = path.resolve(
  OPENHARMONY_ROOT,
  'entry/src/main/cpp/types/libmakepad/Index.d.ts',
);
const MODULE_JSON5_PATH = path.resolve(
  OPENHARMONY_ROOT,
  'entry/src/main/module.json5',
);

async function loadCoreModule() {
  const etsSource = fs.readFileSync(CORE_ETS_PATH, 'utf8');
  const jsSource = stripTypeScriptTypes(etsSource, { mode: 'strip' });
  const encoded = Buffer.from(jsSource, 'utf8').toString('base64');
  return import(`data:text/javascript;base64,${encoded}`);
}

const core = await loadCoreModule();

function createDeferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function selectOk(uri) {
  return { ok: true, cancelled: false, uri };
}

function selectCancelled() {
  return { ok: true, cancelled: true, uri: '' };
}

function selectFailed(errorCode) {
  return { ok: false, cancelled: false, uri: '', errorCode };
}

function openOk(fd, name = 'fallback.bin') {
  return { ok: true, file: { fd, name } };
}

function openFailed(errorCode) {
  return { ok: false, file: undefined, errorCode };
}

function createFakePlatform(overrides = {}) {
  const queue = [];
  const finished = [];
  const selectedKinds = [];
  const openedUris = [];
  const closedFds = [];
  const warnings = [];
  const intervals = new Map();
  let nextHandle = 1;

  const platform = {
    queue,
    finished,
    selectedKinds,
    openedUris,
    closedFds,
    warnings,
    intervals,
    takePicker() {
      return queue.length > 0 ? queue.shift() : '';
    },
    finishPicker(id, status, fd, name, mime) {
      finished.push({ id, status, fd, name, mime });
      return true;
    },
    async selectUri(kind) {
      selectedKinds.push(kind);
      return selectCancelled();
    },
    async openReadOnly(uri) {
      openedUris.push(uri);
      return openOk(42, 'fallback.bin');
    },
    closeFile(file) {
      closedFds.push(file.fd);
    },
    getFileUriName(_uri) {
      return '';
    },
    lookupMimeByExtension(_ext, _kind) {
      return '';
    },
    scheduleInterval(cb, _ms) {
      const handle = nextHandle++;
      intervals.set(handle, cb);
      return handle;
    },
    cancelInterval(handle) {
      intervals.delete(handle);
    },
    logWarn(message, code) {
      warnings.push({ message, code });
    },
    ...overrides,
  };
  return platform;
}

test('parsePickerPayload validates opaque non-empty id and all 4 kinds', () => {
  for (const kind of ['file', 'image', 'video', 'image_or_video']) {
    const res = core.parsePickerPayload(JSON.stringify({ id: `req-${kind}-1`, kind }));
    assert.equal(res.ok, true);
    assert.deepEqual(res.request, { id: `req-${kind}-1`, kind });
    assert.equal(res.invalidId, undefined);
  }

  assert.equal(core.parsePickerPayload('').ok, false);
  assert.equal(core.parsePickerPayload('{bad json').reason, 'invalid_json');
  assert.equal(core.parsePickerPayload('[]').reason, 'not_object');
  assert.equal(core.parsePickerPayload('null').reason, 'not_object');
  assert.equal(core.parsePickerPayload(JSON.stringify({ id: '', kind: 'file' })).reason, 'missing_id');
  assert.equal(core.parsePickerPayload(JSON.stringify({ id: 123, kind: 'file' })).reason, 'missing_id');

  const badKind = core.parsePickerPayload(JSON.stringify({ id: 'opaque-99', kind: 'audio' }));
  assert.equal(badKind.ok, false);
  assert.equal(badKind.invalidId, 'opaque-99');
  assert.equal(badKind.reason, 'invalid_kind');
});

test('resolveSafeFileName decodes URI names, strips paths/traversal/controls, and keeps extensions', () => {
  assert.equal(
    core.resolveSafeFileName(
      'file://media/Photo/12/IMG_1700000000_001/IMG_20260101_120000.jpg',
      'IMG_20260101_120000.jpg',
      '12.jpg',
    ),
    'IMG_20260101_120000.jpg',
  );

  // Percent-encoded UTF-8 Chinese filename with spaces
  assert.equal(
    core.resolveSafeFileName(
      'file://docs/storage/Users/currentUser/Documents/%E6%B5%8B%E8%AF%95%20%E6%96%87%E6%A1%A3.PDF?x=1#top',
      '%E6%B5%8B%E8%AF%95%20%E6%96%87%E6%A1%A3.PDF',
      '测试 文档.PDF',
    ),
    '测试 文档.PDF',
  );

  // Literal percent sign must not throw or corrupt filename
  assert.equal(
    core.resolveSafeFileName(
      'file://docs/storage/Users/currentUser/Documents/100%_report.pdf',
      '100%_report.pdf',
      '100%_report.pdf',
    ),
    '100%_report.pdf',
  );

  // Path traversal and encoded slashes must never leak directories
  assert.equal(
    core.resolveSafeFileName(
      'file://docs/storage/Users/currentUser/..%2F..%2Fetc%2Fpasswd.txt',
      '..%2F..%2Fetc%2Fpasswd.txt',
      '/data/storage/el2/base/secret/passwd.txt',
    ),
    'passwd.txt',
  );

  // Windows backslash paths and control characters are stripped
  assert.equal(
    core.resolveSafeFileName(
      'file://docs/a',
      '',
      'C:\\Users\\alice\\evil\r\nname\u0000.png',
    ),
    'evilname.png',
  );

  // Prefer candidate with valid extension over extensionless URI id
  assert.equal(
    core.resolveSafeFileName(
      'file://media/Photo/12345',
      '12345',
      'vacation.heic',
    ),
    'vacation.heic',
  );

  // Reject directory-only, dot, and dotdot names
  assert.equal(core.resolveSafeFileName('file://docs/a/b/', '..', '.'), '');
  assert.equal(core.resolveSafeFileName('file://docs', '...', '   '), '');

  // Keep extensionless legitimate names like README
  assert.equal(core.resolveSafeFileName('file://docs/storage/README', 'README', ''), 'README');

  // Preserve extension when truncating over-long names
  const longName = `${'a'.repeat(300)}.mp4`;
  const truncated = core.resolveSafeFileName(`file://docs/${longName}`, longName, '');
  assert.equal(truncated.length, 255);
  assert.equal(truncated.endsWith('.mp4'), true);
});

test('resolveMimeType prefers UTD, overrides generic octet-stream with known fallback, and rejects wildcards', () => {
  assert.equal(
    core.resolveMimeType('photo.JPG', 'image', () => 'image/jpeg; charset=utf-8'),
    'image/jpeg',
  );
  // Wildcard from platform must be ignored in favor of fallback
  assert.equal(
    core.resolveMimeType('clip.mp4', 'video', () => 'video/*'),
    'video/mp4',
  );
  // Generic octet-stream yields to more specific fallback when known
  assert.equal(
    core.resolveMimeType('shot.heic', 'image', () => 'application/octet-stream'),
    'image/heic',
  );
  // Unknown extension returns empty string rather than guessing
  assert.equal(
    core.resolveMimeType('archive.unknownext', 'file', () => ''),
    '',
  );
  // Extensionless file returns empty string
  assert.equal(
    core.resolveMimeType('README', 'file', () => 'text/plain'),
    '',
  );
  // .ts disambiguation: video kind -> video/mp2t, file kind -> empty unless UTD provides one
  assert.equal(core.resolveMimeType('stream.ts', 'video', () => ''), 'video/mp2t');
  assert.equal(core.resolveMimeType('index.ts', 'file', () => ''), '');
  assert.equal(core.resolveMimeType('index.ts', 'file', () => 'text/typescript'), 'text/typescript');
});

test('controller never polls or opens picker while backgrounded or before window is ready', async () => {
  const platform = createFakePlatform({
    async selectUri(kind) {
      platform.selectedKinds.push(kind);
      return selectOk('file://docs/a/report.pdf');
    },
  });
  platform.queue.push(JSON.stringify({ id: 'bg-1', kind: 'file' }));

  const controller = new core.RinxPickerController(platform, 100);
  assert.equal(controller.canPresent(), false);
  assert.equal(controller.isPolling(), false);

  await controller.poll();
  assert.equal(platform.selectedKinds.length, 0);
  assert.equal(platform.queue.length, 1);

  // Window ready alone (still background) must not poll
  controller.setWindowReady(true);
  assert.equal(controller.canPresent(), false);
  assert.equal(controller.isPolling(), false);
  await controller.poll();
  assert.equal(platform.queue.length, 1);

  // Foreground + window ready starts polling
  controller.setForeground(true);
  assert.equal(controller.canPresent(), true);
  assert.equal(controller.isPolling(), true);

  // Going background stops timer and blocks new polls
  controller.setForeground(false);
  assert.equal(controller.canPresent(), false);
  assert.equal(controller.isPolling(), false);
  await controller.poll();
  assert.equal(platform.queue.length, 1);

  // Window hidden blocks polling even if foreground hasn't flipped yet
  controller.setForeground(true);
  assert.equal(controller.isPolling(), true);
  controller.setWindowVisible(false);
  assert.equal(controller.canPresent(), false);
  assert.equal(controller.isPolling(), false);
  await controller.poll();
  assert.equal(platform.queue.length, 1);

  // Recovery: window visible again resumes polling
  controller.setWindowVisible(true);
  assert.equal(controller.canPresent(), true);
  assert.equal(controller.isPolling(), true);
  controller.destroy();
});

test('controller completes success flow, passes read-only fd, and closes fd in finally', async () => {
  const order = [];
  const platform = createFakePlatform({
    async selectUri(kind) {
      platform.selectedKinds.push(kind);
      return selectOk('file://media/Photo/7/IMG_1/IMG_2026.png');
    },
    async openReadOnly(uri) {
      platform.openedUris.push(uri);
      order.push('open');
      return openOk(77, '7.png');
    },
    getFileUriName() {
      return 'IMG_2026.png';
    },
    lookupMimeByExtension(ext, kind) {
      assert.equal(ext, '.png');
      assert.equal(kind, 'image');
      return 'image/png';
    },
    finishPicker(id, status, fd, name, mime) {
      order.push('finish');
      platform.finished.push({ id, status, fd, name, mime });
      return true;
    },
    closeFile(file) {
      order.push('close');
      platform.closedFds.push(file.fd);
    },
  });
  platform.queue.push(JSON.stringify({ id: 'ok-1', kind: 'image' }));

  const controller = new core.RinxPickerController(platform, 100);
  controller.setWindowReady(true);
  controller.setForeground(true);

  await controller.poll();

  assert.deepEqual(order, ['open', 'finish', 'close']);
  assert.deepEqual(platform.finished, [
    { id: 'ok-1', status: 0, fd: 77, name: 'IMG_2026.png', mime: 'image/png' },
  ]);
  assert.deepEqual(platform.closedFds, [77]);
  assert.equal(controller.isBusy(), false);
  controller.destroy();
});

test('controller closes fd even when rinxFinishPicker returns false or throws', async () => {
  const platform = createFakePlatform({
    async selectUri() {
      return selectOk('file://docs/a/doc.pdf');
    },
    async openReadOnly() {
      return openOk(88, 'doc.pdf');
    },
    finishPicker(id, status, fd, name, mime) {
      platform.finished.push({ id, status, fd, name, mime });
      return false;
    },
  });
  platform.queue.push(JSON.stringify({ id: 'stale-1', kind: 'file' }));

  const controller = new core.RinxPickerController(platform, 100);
  controller.setWindowReady(true);
  controller.setForeground(true);
  await controller.poll();

  assert.deepEqual(platform.closedFds, [88]);
  assert.equal(controller.isBusy(), false);
  assert.ok(platform.warnings.some((w) => w.message.includes('rejected')));

  // Now simulate finishPicker throwing
  const throwingPlatform = createFakePlatform({
    async selectUri() {
      return selectOk('file://docs/a/doc.pdf');
    },
    async openReadOnly() {
      return openOk(89, 'doc.pdf');
    },
    finishPicker() {
      throw new Error('napi boom');
    },
  });
  throwingPlatform.queue.push(JSON.stringify({ id: 'throw-1', kind: 'file' }));
  const controller2 = new core.RinxPickerController(throwingPlatform, 100);
  controller2.setWindowReady(true);
  controller2.setForeground(true);
  await controller2.poll();

  assert.deepEqual(throwingPlatform.closedFds, [89]);
  assert.equal(controller2.isBusy(), false);
  controller.destroy();
  controller2.destroy();
});

test('controller handles cancellation, picker/open errors, invalid fd, and invalid kind without leaking paths', async () => {
  const secretUri = 'file://docs/storage/Users/alice/private_dir/secret.pdf';

  // 1. User cancellation
  const cancelPlatform = createFakePlatform({
    async selectUri() {
      return selectCancelled();
    },
  });
  cancelPlatform.queue.push(JSON.stringify({ id: 'cancel-1', kind: 'image_or_video' }));
  const c1 = new core.RinxPickerController(cancelPlatform, 100);
  c1.setWindowReady(true);
  c1.setForeground(true);
  await c1.poll();
  assert.deepEqual(cancelPlatform.finished, [
    { id: 'cancel-1', status: 1, fd: -1, name: '', mime: '' },
  ]);
  assert.equal(cancelPlatform.openedUris.length, 0);
  c1.destroy();

  // 2. Picker returns failure code (and thrown error containing path must not leak to warnings)
  const pickerErrPlatform = createFakePlatform({
    async selectUri() {
      return selectFailed(13900042);
    },
  });
  pickerErrPlatform.queue.push(JSON.stringify({ id: 'err-1', kind: 'video' }));
  const c2 = new core.RinxPickerController(pickerErrPlatform, 100);
  c2.setWindowReady(true);
  c2.setForeground(true);
  await c2.poll();
  assert.deepEqual(pickerErrPlatform.finished, [
    { id: 'err-1', status: 2, fd: -1, name: '', mime: '' },
  ]);
  assert.equal(pickerErrPlatform.warnings[0].code, 13900042);
  c2.destroy();

  // 3. openReadOnly fails (never leaks secretUri into warnings)
  const openErrPlatform = createFakePlatform({
    async selectUri() {
      return selectOk(secretUri);
    },
    async openReadOnly() {
      return openFailed(13900002);
    },
  });
  openErrPlatform.queue.push(JSON.stringify({ id: 'open-err-1', kind: 'file' }));
  const c3 = new core.RinxPickerController(openErrPlatform, 100);
  c3.setWindowReady(true);
  c3.setForeground(true);
  await c3.poll();
  assert.deepEqual(openErrPlatform.finished, [
    { id: 'open-err-1', status: 2, fd: -1, name: '', mime: '' },
  ]);
  assert.equal(openErrPlatform.closedFds.length, 0);
  for (const w of openErrPlatform.warnings) {
    assert.equal(w.message.includes('private_dir'), false);
    assert.equal(w.message.includes('secret.pdf'), false);
  }
  c3.destroy();

  // 4. Invalid negative fd from openReadOnly still fails cleanly and calls closeFile
  const badFdPlatform = createFakePlatform({
    async selectUri() {
      return selectOk(secretUri);
    },
    async openReadOnly() {
      return openOk(-1, 'secret.pdf');
    },
  });
  badFdPlatform.queue.push(JSON.stringify({ id: 'bad-fd-1', kind: 'file' }));
  const c4 = new core.RinxPickerController(badFdPlatform, 100);
  c4.setWindowReady(true);
  c4.setForeground(true);
  await c4.poll();
  assert.deepEqual(badFdPlatform.finished, [
    { id: 'bad-fd-1', status: 2, fd: -1, name: '', mime: '' },
  ]);
  assert.deepEqual(badFdPlatform.closedFds, [-1]);
  c4.destroy();

  // 5. Unknown kind with valid id fails that id immediately
  const badKindPlatform = createFakePlatform();
  badKindPlatform.queue.push(JSON.stringify({ id: 'bad-kind-1', kind: 'folder' }));
  const c5 = new core.RinxPickerController(badKindPlatform, 100);
  c5.setWindowReady(true);
  c5.setForeground(true);
  await c5.poll();
  assert.deepEqual(badKindPlatform.finished, [
    { id: 'bad-kind-1', status: 2, fd: -1, name: '', mime: '' },
  ]);
  c5.destroy();
});

test('controller prevents duplicate triggers while in-flight and survives backgrounding during picker', async () => {
  const deferredSelect = createDeferred();
  const platform = createFakePlatform({
    async selectUri(kind) {
      platform.selectedKinds.push(kind);
      return deferredSelect.promise;
    },
    async openReadOnly() {
      return openOk(55, 'clip.mp4');
    },
    getFileUriName() {
      return 'clip.mp4';
    },
  });
  platform.queue.push(JSON.stringify({ id: 'req-1', kind: 'video' }));
  platform.queue.push(JSON.stringify({ id: 'req-2', kind: 'image' }));

  const controller = new core.RinxPickerController(platform, 100);
  controller.setWindowReady(true);
  controller.setForeground(true);

  const firstPoll = controller.poll();
  assert.equal(controller.isBusy(), true);

  // Duplicate poll while first picker is open must not dequeue req-2
  await controller.poll();
  assert.equal(platform.selectedKinds.length, 1);
  assert.equal(platform.queue.length, 1);

  // Opening the system picker puts EntryAbility into background; in-flight picker must still succeed
  controller.setForeground(false);
  assert.equal(platform.finished.length, 0);

  deferredSelect.resolve(selectOk('file://media/Photo/9/VID/clip.mp4'));
  await firstPoll;

  assert.deepEqual(platform.finished, [
    { id: 'req-1', status: 0, fd: 55, name: 'clip.mp4', mime: 'video/mp4' },
  ]);
  assert.deepEqual(platform.closedFds, [55]);
  assert.equal(controller.isBusy(), false);
  // Still backgrounded, so req-2 remains queued until foreground recovery
  assert.equal(platform.queue.length, 1);

  controller.setForeground(true);
  assert.equal(controller.isPolling(), true);
  controller.destroy();
});

test('destroy during in-flight openReadOnly finishes once with FAILED and still closes late fd', async () => {
  const deferredOpen = createDeferred();
  const platform = createFakePlatform({
    async selectUri() {
      return selectOk('file://docs/a/late.pdf');
    },
    async openReadOnly() {
      return deferredOpen.promise;
    },
  });
  platform.queue.push(JSON.stringify({ id: 'destroy-1', kind: 'file' }));

  const controller = new core.RinxPickerController(platform, 100);
  controller.setWindowReady(true);
  controller.setForeground(true);

  const inFlight = controller.poll();
  await Promise.resolve();
  await Promise.resolve();

  // Ability is destroyed while openReadOnly is still pending
  controller.destroy();
  // Second destroy must be idempotent
  controller.destroy();

  assert.deepEqual(platform.finished, [
    { id: 'destroy-1', status: 2, fd: -1, name: '', mime: '' },
  ]);

  // Late open resolves with an OS fd: controller MUST close it and MUST NOT call finishPicker again
  deferredOpen.resolve(openOk(99, 'late.pdf'));
  await inFlight;

  assert.equal(platform.finished.length, 1);
  assert.deepEqual(platform.closedFds, [99]);
  assert.equal(controller.isBusy(), false);
});

test('window stage destroy and recreate recovers cleanly', async () => {
  const platform = createFakePlatform({
    async selectUri() {
      return selectOk('file://docs/a/recovered.txt');
    },
    async openReadOnly() {
      return openOk(61, 'recovered.txt');
    },
    getFileUriName() {
      return 'recovered.txt';
    },
  });

  const controller = new core.RinxPickerController(platform, 100);
  controller.setWindowReady(true);
  controller.setForeground(true);
  assert.equal(controller.isPolling(), true);

  // Window stage destroyed -> polling paused
  controller.setWindowReady(false);
  assert.equal(controller.isPolling(), false);
  platform.queue.push(JSON.stringify({ id: 'rec-1', kind: 'file' }));
  await controller.poll();
  assert.equal(platform.queue.length, 1);

  // Window stage recreated while foregrounded -> polling resumes and processes request
  controller.setWindowReady(true);
  assert.equal(controller.isPolling(), true);
  await controller.poll();
  assert.deepEqual(platform.finished, [
    { id: 'rec-1', status: 0, fd: 61, name: 'recovered.txt', mime: 'text/plain' },
  ]);
  assert.deepEqual(platform.closedFds, [61]);
  controller.destroy();
});

test('static contract check: N-API d.ts, system picker API 12 usage, and no storage permissions', () => {
  const dts = fs.readFileSync(INDEX_DTS_PATH, 'utf8');
  assert.match(
    dts,
    /export const rinxInitOhosEnv:\s*\(\(filesDir:\s*string,\s*cacheDir:\s*string,\s*tempDir:\s*string\)\s*=>\s*boolean\)\s*\|\s*undefined;/,
  );
  assert.match(
    dts,
    /export const rinxDeliverOpenUrl:\s*\(\(url:\s*string\)\s*=>\s*boolean\)\s*\|\s*undefined;/,
  );
  assert.match(dts, /export const rinxTakePicker:\s*\(\(\)\s*=>\s*string\)\s*\|\s*undefined;/);
  assert.match(
    dts,
    /export const rinxFinishPicker:\s*\(\s*\(id:\s*string,\s*status:\s*number,\s*fd:\s*number,\s*name:\s*string,\s*mime:\s*string\)\s*=>\s*boolean\s*\)\s*\|\s*undefined;/,
  );

  const pickerSrc = fs.readFileSync(PICKER_ETS_PATH, 'utf8');
  assert.ok(pickerSrc.includes('photoAccessHelper.PhotoViewPicker'));
  assert.ok(pickerSrc.includes('photoAccessHelper.PhotoViewMIMETypes.IMAGE_TYPE'));
  assert.ok(pickerSrc.includes('photoAccessHelper.PhotoViewMIMETypes.VIDEO_TYPE'));
  assert.ok(pickerSrc.includes('photoAccessHelper.PhotoViewMIMETypes.IMAGE_VIDEO_TYPE'));
  assert.ok(pickerSrc.includes('picker.DocumentViewPicker(this.context)'));
  assert.ok(pickerSrc.includes('picker.DocumentSelectMode.FILE'));
  assert.ok(pickerSrc.includes('fs.open(uri, fs.OpenMode.READ_ONLY)'));
  assert.equal(pickerSrc.includes('fs.read'), false, 'File bytes must never be read into JS arrays');
  assert.equal(pickerSrc.includes('file.path'), false, 'Local file path must never be read or leaked');

  const moduleJson5 = fs.readFileSync(MODULE_JSON5_PATH, 'utf8');
  assert.equal(moduleJson5.includes('READ_IMAGEVIDEO'), false);
  assert.equal(moduleJson5.includes('READ_MEDIA'), false);
  assert.equal(moduleJson5.includes('READ_WRITE_DOWNLOAD_DIRECTORY'), false);
  assert.equal(moduleJson5.includes('FILE_ACCESS_PERSIST'), false);
});
