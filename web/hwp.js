import { createEditor } from '/assets/vendor/rhwp-sdk/index.js';
import { chooseSaveTarget } from '/assets/editor-picker.js?v=20261226-r312-editors';
import { L, csrf, folderUrl } from '/assets/editor-page.js?v=20261226-r312-editors';

const params = new URLSearchParams(location.search);
const scope = params.get('scope') || 'home';
const path = params.get('path') || '';
const fragment = new URLSearchParams(location.hash.slice(1));
const guestEditGrant = fragment.get('guest-edit') || '';
if (location.hash) history.replaceState(null, '', location.pathname + location.search);
const $ = (selector) => document.querySelector(selector);
$('#editorTitle').textContent = path.split('/').pop() || 'HWP';
$('#editorBack').textContent = L('보관함으로', 'Back to files');
$('#editorStatus').textContent = L('편집기를 준비하는 중입니다.', 'Preparing the editor.');
$('#editorBack').onclick = () => { location.href = folderUrl(scope, path); };

function status(message, error = false) {
  $('#editorStatus').textContent = message;
  $('#editorStatus').classList.toggle('error', error);
}

const THEME_MODES = new Set(['system', 'light', 'dark']);

function themeMode(value) {
  return THEME_MODES.has(value) ? value : 'system';
}

function effectiveTheme(mode) {
  const prefersDark = window.matchMedia?.('(prefers-color-scheme: dark)').matches === true;
  return mode === 'dark' || (mode === 'system' && prefersDark) ? 'dark' : 'light';
}

function shellTheme() {
  return themeMode(localStorage.getItem('shnas-theme') || 'system');
}

function applyShellTheme(mode) {
  const value = themeMode(mode);
  const effective = effectiveTheme(value);
  document.documentElement.dataset.themeMode = value;
  document.documentElement.dataset.theme = effective;
  document.documentElement.style.colorScheme = `only ${effective}`;
  return value;
}

function readRhwpTheme(frameWindow) {
  try {
    const settings = JSON.parse(frameWindow.localStorage.getItem('rhwp-settings') || '{}');
    return themeMode(settings?.theme?.mode);
  } catch {
    return 'system';
  }
}

function writeRhwpTheme(frameWindow, mode) {
  try {
    const settings = JSON.parse(frameWindow.localStorage.getItem('rhwp-settings') || '{}');
    const next = {
      ...settings,
      theme: { ...(settings?.theme || {}), mode: themeMode(mode) },
    };
    frameWindow.localStorage.setItem('rhwp-settings', JSON.stringify(next));
  } catch {
    // The editor can still be themed for this page if storage is unavailable.
  }
}

function applyRhwpTheme(frameWindow, mode) {
  const value = themeMode(mode);
  const effective = effectiveTheme(value);
  const frameDocument = frameWindow.document;
  const root = frameDocument.documentElement;
  root.dataset.themeMode = value;
  root.dataset.themeEffective = effective;
  root.style.colorScheme = `only ${effective}`;
  frameDocument.querySelector('meta[name="color-scheme"]')?.setAttribute('content', `only ${effective}`);
  frameDocument.querySelector('meta[name="theme-color"]')?.setAttribute(
    'content', effective === 'dark' ? '#2b3037' : '#f5f5f5',
  );
}

function installThemeBridge(editor) {
  const frameWindow = editor._iframe?.contentWindow;
  if (!frameWindow) throw new Error(L('rhwp 테마 환경을 초기화하지 못했습니다.', 'The editor could not be started.'));
  let lastMode = applyShellTheme(shellTheme());

  const syncTo = (mode) => {
    const value = applyShellTheme(mode);
    localStorage.setItem('shnas-theme', value);
    writeRhwpTheme(frameWindow, value);
    applyRhwpTheme(frameWindow, value);
    lastMode = value;
  };

  syncTo(lastMode);
  const reconcile = () => {
    const selectedShellMode = shellTheme();
    const frameRoot = frameWindow.document.documentElement;
    const selectedRhwpMode = themeMode(frameRoot.dataset.themeMode || readRhwpTheme(frameWindow));
    if (selectedRhwpMode !== lastMode && selectedShellMode === lastMode) {
      // A native rhwp menu command changed the iframe first.
      syncTo(selectedRhwpMode);
      return;
    }
    if (selectedShellMode !== lastMode) {
      // Settings in another shNAS tab changed the shared preference.
      syncTo(selectedShellMode);
      return;
    }
    if (frameRoot.dataset.themeEffective !== effectiveTheme(lastMode)) {
      applyRhwpTheme(frameWindow, lastMode);
      applyShellTheme(lastMode);
    }
  };
  const onStorage = (event) => {
    if (event.key === 'shnas-theme' || event.key === 'rhwp-settings') reconcile();
  };
  const media = window.matchMedia?.('(prefers-color-scheme: dark)');
  const onMediaChange = () => { if (shellTheme() === 'system') reconcile(); };
  const timer = window.setInterval(reconcile, 300);
  window.addEventListener('storage', onStorage);
  document.addEventListener('shnas:theme', reconcile);
  media?.addEventListener?.('change', onMediaChange);
  window.addEventListener('pagehide', () => {
    window.clearInterval(timer);
    window.removeEventListener('storage', onStorage);
    document.removeEventListener('shnas:theme', reconcile);
    media?.removeEventListener?.('change', onMediaChange);
  }, { once: true });
}

function saveAsUrl(session, name, directory, format) {
  const url = new URL(session.save_as_url, location.href);
  url.searchParams.set('name', name);
  url.searchParams.set('directory', directory || '');
  if (format) url.searchParams.set('format', format);
  return url.href;
}

function nativeFormat(name) {
  const format = String(name || '').match(/\.([^.]+)$/)?.[1]?.toLowerCase();
  if (!['hwp', 'hwpx', 'hml'].includes(format)) throw new Error(L('rhwp 저장 형식을 확인할 수 없습니다.', 'It cannot be saved in this format.'));
  return format;
}

async function writeBytes(value) {
  if (value && typeof value.arrayBuffer === 'function') return new Uint8Array(await value.arrayBuffer());
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
  throw new TypeError(L('지원하지 않는 저장 데이터입니다.', 'It cannot be saved in this format.'));
}

function installNativeStorageBridge(editor, session) {
  const frameWindow = editor._iframe?.contentWindow;
  if (!frameWindow) throw new Error(L('rhwp 저장 환경을 초기화하지 못했습니다.', 'The editor could not be started.'));
  const abortError = () => {
    const ErrorType = frameWindow.DOMException || DOMException;
    return new ErrorType(L('저장이 취소되었습니다.', 'Saving was cancelled.'), 'AbortError');
  };
  let saveSequence = 0;
  const saveToNas = async (target, format, payload) => {
    const sequence = ++saveSequence;
    status(L('저장 중입니다.', 'Saving.'));
    try {
      const saved = await jsonResponse(await fetch(saveAsUrl(session, target.name, target.directory, format), {
        method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf() },
        body: payload,
      }));
      if (sequence === saveSequence) status(L(`저장했습니다: ${saved.path}`, `Saved: ${saved.path}`));
      return saved;
    } catch (error) {
      if (sequence === saveSequence) status(error.message || L('저장하지 못했습니다.', 'It could not be saved.'), true);
      throw error;
    }
  };
  const makeHandle = (target, format) => {
    let bytes = new Uint8Array();
    return {
      kind: 'file',
      name: target.name,
      async getFile() {
        return new frameWindow.File([bytes], target.name, { type: 'application/octet-stream' });
      },
      async createWritable() {
        let closed = false;
        return {
          async write(value) { bytes = await writeBytes(value); },
          async close() {
            if (closed) return;
            closed = true;
            await saveToNas(target, format, bytes);
          },
          async abort() { closed = true; bytes = new Uint8Array(); },
        };
      },
      async queryPermission() { return 'granted'; },
      async requestPermission() { return 'granted'; },
    };
  };
  // rhwp performs the format dialog first, then asks the browser for a file
  // handle. Replacing only this final browser primitive keeps every native rhwp
  // command, format choice, shortcut, validation, and dirty-state transition.
  frameWindow.showSaveFilePicker = async (options = {}) => {
    const suggestedName = String(options.suggestedName || session.file_name || '문서.hwp');
    const format = nativeFormat(suggestedName);
    const target = await chooseSaveTarget({
      scope,
      initialPath: path,
      initialName: suggestedName,
      suffix: `.${format}`,
      copyInitialName: false,
      replaceExtension: true,
      title: L('저장 위치 선택', 'Choose where to save'),
    });
    if (!target) throw abortError();
    return makeHandle(target, format);
  };
}

async function jsonResponse(response) {
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body?.error?.message || body?.error?.code || L('요청에 실패했습니다.', 'The request failed.'));
  return body;
}

const RHWP_STUDIO_URL = '/assets/rhwp-studio-r186.html?asset=20260902-r186-hwp-isolated-studio';

async function clearLegacyRhwpRuntime() {
  try {
    if ('serviceWorker' in navigator) {
      const registrations = await navigator.serviceWorker.getRegistrations();
      await Promise.all(registrations.filter((registration) => {
        try { return new URL(registration.scope).pathname.startsWith('/assets/vendor/rhwp/'); }
        catch { return false; }
      }).map((registration) => registration.unregister()));
    }
    if (typeof caches !== 'undefined') {
      const names = await caches.keys();
      await Promise.all(names.filter((name) =>
        name === 'wasm-cache' || name.includes('/assets/vendor/rhwp/') || name.toLowerCase().includes('rhwp')
      ).map((name) => caches.delete(name)));
    }
  } catch {
    // The isolated studio is outside the legacy SW scope, so cleanup is best-effort.
  }
}

async function start() {
  if (!path) return status(L('열 파일을 찾을 수 없습니다.', 'There is no file to open.'), true);
  const initialTheme = applyShellTheme(shellTheme());
  writeRhwpTheme(window, initialTheme);
  let session;
  try {
    session = await jsonResponse(await fetch('/api/v2/files/hwp-session', {
      method: 'POST', credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf() },
      body: JSON.stringify({ v: 1, scope, path, guest_edit_grant: guestEditGrant }),
    }));
    const response = await fetch(session.content_url, { credentials: 'same-origin' });
    if (!response.ok) throw new Error(L('한글 파일을 불러오지 못했습니다.', 'The document could not be loaded.'));
    const bytes = new Uint8Array(await response.arrayBuffer());
    status(L('편집기를 시작하는 중입니다.', 'Starting the editor.'));
    await clearLegacyRhwpRuntime();
    const editor = await createEditor('#editorHost', {
      studioUrl: new URL(RHWP_STUDIO_URL, location.href).href,
      renderer: 'canvas2d',
      requestTimeoutMs: 120000,
    });
    editor._iframe.contentWindow.shnasSourceFormat = session.format;
    await editor.loadFile(bytes, session.file_name, { suppressDialogs: true });
    installThemeBridge(editor);
    installNativeStorageBridge(editor, session);
    status('');
  } catch (error) {
    status(error.message || L('HWP 편집기를 불러오지 못했습니다.', 'The editor could not be loaded.'), true);
  }
}

start();
