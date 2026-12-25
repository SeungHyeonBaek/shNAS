import { L, csrf } from '/assets/editor-page.js?v=20261226-r312-editors';

const LIST_URL = '/api/v2/files/list';

function makeElement(tag, className, text = '') {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (text) element.textContent = text;
  return element;
}

function parentPath(path) {
  const parts = String(path || '').split('/').filter(Boolean);
  parts.pop();
  return parts.join('/');
}

function childPath(directory, name) {
  return directory ? `${directory}/${name}` : name;
}

function copyName(name, suffix = '') {
  const value = String(name || '').trim() || L(`복사본${suffix}`, `Copy${suffix}`);
  const dot = value.lastIndexOf('.');
  if (dot > 0) return `${value.slice(0, dot)} (${L('복사', 'copy')})${value.slice(dot)}`;
  return `${value} (${L('복사', 'copy')})${suffix}`;
}

function withSuffix(name, suffix = '', replaceExtension = false) {
  if (!suffix) return name;
  const normalized = suffix.startsWith('.') ? suffix : `.${suffix}`;
  if (replaceExtension && /\.[^./\\]+$/.test(name)) {
    return `${name.replace(/\.[^./\\]+$/, '')}${normalized}`;
  }
  if (/\.[^./\\]+$/.test(name)) return name;
  return `${name}${normalized}`;
}

function listUrl(scope, directory) {
  const url = new URL(LIST_URL, location.href);
  url.searchParams.set('scope', scope);
  url.searchParams.set('path', directory);
  return url.href;
}

async function readJson(response) {
  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw new Error(body?.error?.message || body?.error?.code || L('폴더 목록을 불러오지 못했습니다.', 'The folders could not be loaded.'));
  }
  return body;
}

/**
 * Choose a NAS directory and a filename for an editor copy.
 * The returned directory is always relative to the selected NAS scope.
 */
export function chooseSaveTarget({
  scope = 'home',
  initialPath = '',
  initialName = '',
  suffix = '',
  copyInitialName = true,
  replaceExtension = false,
  title = L('다른 이름으로 저장', 'Save as'),
} = {}) {
  const dialog = makeElement('dialog', 'editor-save-picker');
  const card = makeElement('form', 'editor-save-picker-card');
  const head = makeElement('header', 'editor-save-picker-head');
  const heading = makeElement('h2', '', title);
  const close = makeElement('button', 'editor-save-picker-close', '×');
  close.type = 'button';
  close.setAttribute('aria-label', L('닫기', 'Close'));
  head.append(heading, close);

  const pathBar = makeElement('div', 'editor-save-picker-path');
  const up = makeElement('button', 'editor-save-picker-up', L('상위 폴더', 'Up'));
  up.type = 'button';
  const breadcrumbs = makeElement('div', 'editor-save-picker-breadcrumbs');
  pathBar.append(up, breadcrumbs);

  const status = makeElement('p', 'editor-save-picker-status');
  status.setAttribute('role', 'status');
  const folders = makeElement('div', 'editor-save-picker-folders');
  folders.setAttribute('role', 'list');

  const nameLabel = makeElement('label', 'editor-save-picker-name', L('파일 이름', 'File name'));
  const nameInput = makeElement('input');
  nameInput.type = 'text';
  nameInput.required = true;
  nameInput.maxLength = 255;
  nameInput.autocomplete = 'off';
  nameInput.spellcheck = false;
  nameInput.value = copyInitialName
    ? copyName(initialName, suffix)
    : withSuffix(initialName, suffix, replaceExtension);
  nameLabel.append(nameInput);

  const actions = makeElement('footer', 'editor-save-picker-actions');
  const newFolder = makeElement('button', 'editor-save-picker-new-folder', L('새 폴더', 'New folder'));
  newFolder.type = 'button';
  const cancel = makeElement('button', '', L('취소', 'Cancel'));
  cancel.type = 'button';
  const save = makeElement('button', 'lime', L('저장', 'Save'));
  save.type = 'submit';
  actions.append(newFolder, cancel, save);

  card.append(head, pathBar, status, folders, nameLabel, actions);
  dialog.append(card);
  document.body.append(dialog);

  const state = { directory: parentPath(initialPath), loading: false, request: 0, done: false };

  const finish = (value) => {
    if (state.done) return;
    state.done = true;
    if (dialog.open) dialog.close();
    dialog.remove();
    resolver(value);
  };

  const renderBreadcrumbs = () => {
    breadcrumbs.replaceChildren();
    const root = makeElement('button', '', L('맨 위 폴더', 'Top folder'));
    root.type = 'button';
    root.onclick = () => { state.directory = ''; load(); };
    breadcrumbs.append(root);
    const parts = state.directory.split('/').filter(Boolean);
    let accumulated = '';
    for (const part of parts) {
      const separator = makeElement('span', 'editor-save-picker-separator', '/');
      accumulated = childPath(accumulated, part);
      const button = makeElement('button', '', part);
      button.type = 'button';
      const target = accumulated;
      button.onclick = () => { state.directory = target; load(); };
      breadcrumbs.append(separator, button);
    }
    up.disabled = !state.directory || state.loading;
  };

  const load = async () => {
    const request = ++state.request;
    state.loading = true;
    save.disabled = true;
    newFolder.disabled = true;
    status.classList.remove('error');
    status.textContent = L('폴더를 불러오는 중입니다.', 'Loading the folders.');
    folders.replaceChildren();
    renderBreadcrumbs();
    try {
      const body = await readJson(await fetch(listUrl(scope, state.directory), {
        credentials: 'same-origin', cache: 'no-store',
      }));
      if (request !== state.request || state.done) return;
      const entries = Array.isArray(body.items) ? body.items : [];
      const directories = entries.filter((entry) => entry && entry.directory)
        .sort((a, b) => String(a.name).localeCompare(String(b.name), 'ko'));
      if (!directories.length) {
        folders.append(makeElement('p', 'editor-save-picker-empty', L('하위 폴더가 없습니다.', 'There are no folders here.')));
      } else {
        for (const entry of directories) {
          const button = makeElement('button', 'editor-save-picker-folder');
          button.type = 'button';
          button.setAttribute('role', 'listitem');
          button.append(makeElement('span', 'editor-save-picker-folder-icon', '▰'));
          button.append(makeElement('span', 'editor-save-picker-folder-name', entry.name));
          button.onclick = () => { state.directory = childPath(state.directory, entry.name); load(); };
          folders.append(button);
        }
      }
      status.textContent = state.directory ? L(`저장 위치: ${state.directory}`, `Save in: ${state.directory}`) : L('저장 위치: 맨 위 폴더', 'Save in: top folder');
      save.disabled = false;
      newFolder.disabled = false;
    } catch (error) {
      if (request !== state.request || state.done) return;
      status.textContent = error.message || L('폴더 목록을 불러오지 못했습니다.', 'The folders could not be loaded.');
      status.classList.add('error');
    } finally {
      if (request === state.request) {
        state.loading = false;
        renderBreadcrumbs();
      }
    }
  };

  let resolver;
  const promise = new Promise((resolve) => { resolver = resolve; });
  const cancelPicker = () => finish(null);
  close.onclick = cancelPicker;
  cancel.onclick = cancelPicker;
  dialog.addEventListener('cancel', (event) => { event.preventDefault(); cancelPicker(); });
  card.addEventListener('submit', (event) => {
    event.preventDefault();
    const name = withSuffix(nameInput.value.trim(), suffix, replaceExtension);
    if (!name || state.loading) return;
    finish({ directory: state.directory, name });
  });
  up.onclick = () => { state.directory = parentPath(state.directory); load(); };
  newFolder.onclick = async () => {
    const name = window.prompt(L('새 폴더 이름', 'Name of the new folder'));
    if (!name?.trim() || state.loading) return;
    state.loading = true;
    newFolder.disabled = true;
    try {
      await readJson(await fetch('/api/v2/files/mkdir', {
        method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf() },
        body: JSON.stringify({ v: 1, scope, path: state.directory, name: name.trim() }),
      }));
      state.directory = childPath(state.directory, name.trim());
      await load();
    } catch (error) {
      state.loading = false;
      newFolder.disabled = false;
      status.textContent = error.message || L('폴더를 만들지 못했습니다.', 'The folder could not be made.');
      status.classList.add('error');
    }
  };

  renderBreadcrumbs();
  dialog.showModal();
  load();
  nameInput.focus();
  nameInput.select();
  return promise;
}
