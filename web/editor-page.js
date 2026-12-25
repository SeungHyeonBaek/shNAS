// What the pages of the editors share: language, theme, requests and questions.

const chosen = localStorage.getItem('shnas-locale');
export const locale = ['ko', 'en'].includes(chosen) ? chosen
  : (navigator.languages || [navigator.language || 'en']).map(tag => String(tag).toLowerCase().split('-')[0])
    .find(tag => tag === 'ko' || tag === 'en') || 'en';
export const L = (ko, en) => (locale === 'ko' ? ko : en);

export function applyLook() {
  const theme = localStorage.getItem('shnas-theme');
  document.documentElement.dataset.theme = ['light', 'dark'].includes(theme) ? theme : 'system';
  document.documentElement.lang = locale;
}

export const csrf = () => decodeURIComponent(document.cookie.match(/(?:^|;\s*)nas_csrf=([^;]+)/)?.[1] || '');

/** The folder of a file, in the page of all files. */
export function folderUrl(scope, path) {
  const params = new URLSearchParams();
  if (scope && scope !== 'home') params.set('scope', scope);
  const folder = String(path || '').split('/').slice(0, -1).join('/');
  if (folder) params.set('path', folder);
  const query = String(params);
  return '/' + (query && '?' + query);
}

const REASONS = {
  'not-found': () => L('원래 파일이 옮겨졌거나 지워졌습니다. 다른 이름으로 저장하세요.', 'The file was moved or deleted. Save it under another name.'),
  'editor-source-too-large': () => L('파일이 너무 커서 여기서는 고칠 수 없습니다.', 'The file is too large to edit here.'),
  'invalid-editor-body': () => L('내용이 너무 커서 저장할 수 없습니다.', 'The text is too large to save.'),
  'unsupported-media': () => L('이 형식은 편집할 수 없습니다.', 'This kind of file cannot be edited here.'),
  'destination-exists': () => L('같은 이름의 파일이 있습니다. 다른 이름을 쓰세요.', 'A file with this name exists. Choose another name.'),
  'invalid-save-as-name': () => L('이 이름으로는 저장할 수 없습니다. 확장자를 확인하세요.', 'It cannot be saved under this name. Check its ending.'),
  'shared-owner-required': () => L('다른 사람이 올린 파일이라 고칠 수 없습니다.', 'Somebody else added this file, so you cannot change it.'),
  'editor-conflict': () => L('파일이 다른 곳에서 바뀌었습니다. 다시 여세요.', 'The file was changed elsewhere. Open it again.'),
  forbidden: () => L('이 파일을 고칠 권한이 없습니다.', 'You may not change this file.'),
  'guest-file-password-invalid': () => L('편집할 수 있는 시간이 지났습니다. 글을 복사해 두고 파일을 다시 여세요.', 'The time to edit has passed. Copy your text and open the file again.'),
};

/** A request with an answer in JSON. The error it throws has `code` and `status`, and words for people. */
export async function send(url, { body, type = 'application/json', ...options } = {}) {
  let response;
  try {
    response = await fetch(url, {
      credentials: 'same-origin', cache: 'no-store', ...options, body,
      headers: body === undefined ? {} : { 'Content-Type': type, 'X-CSRF-Token': csrf() },
    });
  } catch {
    throw Object.assign(new Error(L('서버에 연결할 수 없습니다. 연결을 확인하고 다시 해 보세요.', 'The server cannot be reached. Check the connection and try again.')), { code: 'offline', status: 0 });
  }
  if (response.ok) return options.raw ? response.arrayBuffer() : response.json();
  const { code = '', message = '' } = (await response.json().catch(() => ({})))?.error || {};
  const words = response.status === 401
    ? L('로그인이 끝났습니다. 다른 탭에서 로그인한 뒤 다시 저장하세요. 쓴 글은 여기에 남아 있습니다.', 'You were signed out. Sign in in another tab and save again. Your text is still here.')
    : REASONS[code]?.() || (response.status === 507 ? L('남은 공간이 없어 저장하지 못했습니다.', 'There is no space left to save it.') : message || code || L('요청에 실패했습니다.', 'The request failed.'));
  throw Object.assign(new Error(words), { code, status: response.status });
}

/** Who is signed in now: `{id, guest}`. */
export async function whoami() {
  const { user } = await send('/api/v2/me');
  return { id: user.id, guest: !!user.guest };
}

/** Asks with one button for each of `choices` ([value, words]); the first is the one to suggest. Escape gives ''. */
export function ask(title, text, choices) {
  return new Promise(resolve => {
    const dialog = document.createElement('dialog');
    dialog.className = 'editor-ask';
    const heading = document.createElement('h2'), words = document.createElement('p'), row = document.createElement('div');
    heading.id = 'editorAskTitle'; heading.textContent = title; words.textContent = text;
    dialog.setAttribute('aria-labelledby', heading.id);
    choices.forEach(([value, label], i) => {
      const button = document.createElement('button');
      button.type = 'button'; button.textContent = label; button.value = value;
      if (!i) button.className = 'lime';
      button.onclick = () => dialog.close(value);
      row.append(button);
    });
    dialog.append(heading, words, row);
    dialog.addEventListener('close', () => { dialog.remove(); resolve(dialog.returnValue); });
    document.body.append(dialog);
    dialog.showModal();
  });
}
