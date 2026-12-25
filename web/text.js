import { chooseSaveTarget } from '/assets/editor-picker.js?v=20261226-r312-editors';
import { L, applyLook, ask, folderUrl, send, whoami } from '/assets/editor-page.js?v=20261226-r312-editors';
import { readText, writeText } from '/assets/text-code.js?v=20261226-r312-editors';

const params = new URLSearchParams(location.search);
const scope = params.get('scope') || 'home';
let path = params.get('path') || '';
const guestEditGrant = new URLSearchParams(location.hash.slice(1)).get('guest-edit') || '';
if (location.hash) history.replaceState(null, '', location.pathname + location.search);
const $ = (selector) => document.querySelector(selector);
const box = $('#textEditor');
const name = () => path.split('/').pop() || L('텍스트', 'Text');

let session = null;   // the right to save over the file as it was when it was read
let file = {};        // how the file is written
let original = null;  // its bytes
let sent = null;      // the bytes of the last save, which may have arrived although no answer came
let saved = '';       // the text that is in the file; null when that is not known
let stale = false;    // the text was begun on an older state of the file
let guest = !!guestEditGrant;
let leaving = false;

applyLook();
$('#editorBack').textContent = L('보관함으로', 'Back to files');
$('#editorPrint').textContent = L('인쇄', 'Print');
$('#editorSaveAs').textContent = L('다른 이름으로 저장', 'Save as');
$('#editorSave').textContent = L('저장', 'Save');
$('#editorRevert').textContent = L('원래 파일로', 'Use the file instead');
box.setAttribute('aria-label', L('텍스트 편집기', 'Text editor'));

const changed = () => box.value !== saved;
function status(message, error = false) {
  $('#editorStatus').textContent = message;
  $('#editorStatus').title = message;
  $('#editorStatus').classList.toggle('error', error);
}
function show() {
  $('#editorTitle').textContent = name();
  document.title = (changed() ? '• ' : '') + name();
}
function ready(on) {
  for (const id of ['#editorSave', '#editorSaveAs', '#editorPrint']) $(id).disabled = !on;
}

// A phone may drop the page at any time, so the text also stays in this tab until it is saved.
const draftKey = () => `shnas-draft:${scope}:${path}`;
const ownerOf = one => new URL(one.save_url, location.href).searchParams.get('owner');
const markOf = one => `${one.mtime_ns}.${one.size}`;
let draftTimer = 0;
function keepDraft() {
  clearTimeout(draftTimer);
  if (!session) return;
  try {
    if (changed() && !leaving) sessionStorage.setItem(draftKey(), JSON.stringify({ owner: ownerOf(session), mark: stale ? '' : markOf(session), text: box.value, session, file: { ...file, text: '' }, guest }));
    else sessionStorage.removeItem(draftKey());
  } catch { sessionStorage.removeItem(draftKey()); }
}
function readDraft(owner) {
  try {
    const draft = JSON.parse(sessionStorage.getItem(draftKey()));
    return draft?.owner === owner && typeof draft.text === 'string' && draft.session ? draft : null;
  } catch { return null; }
}

const openSession = () => send('/api/v2/files/text-session', { method: 'POST', body: JSON.stringify({ v: 1, scope, path, guest_edit_grant: guestEditGrant }) });
const upload = (url, bytes) => send(url, { method: 'POST', type: 'application/octet-stream', body: bytes });
const same = (a, b) => !!a && !!b && a.length === b.length && a.every((value, i) => value === b[i]);
const gone = () => L('원래 파일이 없어졌습니다. 글을 복사해 두세요.', 'The file is gone. Keep a copy of your text.');

let last = Promise.resolve();
/** Runs one action after the other with the buttons off, and says what went wrong. */
function run(action) {
  return last = last.then(async () => {
    if (!session) return false;
    ready(false);
    try { return await action(); } catch (error) {
      status(guest && error.code === 'not-found' ? gone() : error.message, true);
      return false;
    } finally { ready(true); show(); keepDraft(); }
  });
}

/** The right to save the file as it is now, for the same person as before. */
async function renew() {
  if ((await whoami()).id !== ownerOf(session)) throw Error(L('지금은 다른 계정으로 로그인되어 있습니다. 원래 계정으로 로그인한 뒤 저장하세요.', 'Another account is signed in now. Sign in with the first one and save again.'));
  return openSession();
}

function written(text, bytes, next) {
  session = next; original = bytes; saved = text; stale = false; file.encoding = 'utf-8'; file.damaged = false;
  $('#editorRevert').hidden = true;
}

async function save() {
  const text = box.value, bytes = writeText(text, file);
  if (!stale && same(bytes, original)) { status(L('저장했습니다.', 'Saved.')); return true; }
  status(L('저장 중입니다.', 'Saving.'));
  let answer = null;
  const before = sent;
  if (!stale) try { sent = bytes; answer = await upload(session.save_url, bytes); } catch (error) {
    if (!['editor-conflict', 'forbidden'].includes(error.code)) throw error;
  }
  if (!answer) {
    // The file is not as it was, or the right to save it has run out. Nobody's words are written over unasked.
    const fresh = await renew();
    const now = new Uint8Array(await send(fresh.content_url, { raw: true }));
    const ours = same(now, bytes) || same(now, before) || !stale && same(now, original);
    if (!ours) {
      status('');
      const choice = await ask(L('파일이 다른 곳에서 바뀌었습니다', 'The file was changed elsewhere'),
        L('그대로 저장하면 그 내용을 덮어씁니다.', 'Saving now replaces what is there.'),
        [['copy', L('다른 이름으로 저장', 'Save as')], ['mine', L('덮어쓰기', 'Replace it')], ['', L('계속 편집', 'Keep editing')]]);
      if (choice !== 'mine') { session = fresh; stale = true; }
      if (choice === 'copy') return saveAs();
      if (choice !== 'mine') { status(L('저장하지 않았습니다.', 'Not saved.')); return false; }
    }
    session = fresh;
    sent = bytes;
    answer = await upload(session.save_url, bytes);
  }
  written(text, bytes, { ...session, ...answer });
  status(L('저장했습니다.', 'Saved.'));
  return true;
}

async function saveAs() {
  const target = await chooseSaveTarget({ scope, initialPath: path, initialName: name(), suffix: '.txt', title: L('다른 이름으로 저장', 'Save as') });
  if (!target) { status(''); return false; }
  status(L('저장 중입니다.', 'Saving.'));
  const text = box.value, bytes = writeText(text, file);
  const send = () => {
    const url = new URL(session.save_as_url, location.href);
    url.searchParams.set('name', target.name);
    url.searchParams.set('directory', target.directory || '');
    return upload(url.href, bytes);
  };
  let answer;
  try { answer = await send(); } catch (error) {
    if (error.code !== 'forbidden') throw error;
    session = await renew();
    stale = true;
    answer = await send();
  }
  if (!answer.save_url) { status(L(`복사본을 저장했습니다: ${answer.path}`, `Saved a copy: ${answer.path}`)); return true; }
  // As in other editors, the work goes on in the new file. The answer has all that is needed for it.
  sessionStorage.removeItem(draftKey());
  path = answer.path;
  params.set('path', path);
  history.replaceState(null, '', location.pathname + '?' + params);
  written(text, bytes, answer);
  status(L(`새 파일에서 이어서 씁니다: ${path}`, `Now editing the new file: ${path}`));
  return true;
}

async function leave() {
  if (changed() && session) {
    const choice = await ask(L('저장하지 않은 글이 있습니다', 'Your text is not saved'), name(),
      [['save', L('저장하고 나가기', 'Save and leave')], ['drop', L('저장하지 않고 나가기', 'Leave without saving')], ['', L('계속 편집', 'Keep editing')]]);
    if (choice === 'save') {
      box.readOnly = true;  // what is typed now would be lost
      const done = await run(save);
      box.readOnly = false;
      if (!done || changed()) return;
    } else if (choice !== 'drop') return;
    leaving = true;
    keepDraft();
  }
  location.href = folderUrl(scope, path);
}

const fillPrint = () => { $('#textPrint').textContent = box.value; };

/** Text that was kept, when the file itself cannot be opened. */
async function rescue(error) {
  if (error.status === 401) return status(L('로그인이 끝났습니다. 다른 탭에서 로그인한 뒤 이 페이지를 새로 고치세요.', 'You were signed out. Sign in in another tab, then reload this page.'), true);
  const who = await whoami().catch(() => null), draft = who && readDraft(who.id);
  if (!draft) return status(guest && error.code === 'not-found' ? gone() : error.message, true);
  ({ session, file } = draft);
  guest = who.guest;
  saved = null;
  stale = true;
  box.value = draft.text;
  box.readOnly = false;
  ready(true);
  show();
  status(guest ? gone() : error.message, true);
}

async function start() {
  show();
  if (!path) return status(L('열 파일을 찾을 수 없습니다.', 'There is no file to open.'), true);
  status(L('파일을 불러오는 중입니다.', 'Loading the file.'));
  try {
    const opened = await openSession();
    original = new Uint8Array(await send(opened.content_url, { raw: true }));
    file = readText(original);
    if (file.binary) return status(L('글자가 아닌 내용이 있어 여기서는 고칠 수 없습니다.', 'It holds more than text, so it cannot be edited here.'), true);
    session = opened;
    box.value = file.text;
    saved = box.value;
  } catch (error) { return rescue(error); }
  const draft = readDraft(ownerOf(session));
  status('');
  if (draft && draft.text !== saved) {
    box.value = draft.text;
    guest = !!draft.guest;
    stale = draft.mark !== markOf(session);
    $('#editorRevert').hidden = false;
    status(L('저장하지 않은 글을 되살렸습니다.', 'Your unsaved text is back.'));
  } else if (file.damaged) {
    status(L('읽을 수 없는 글자(\ufffd)가 있습니다. 저장하면 그 부분은 되돌릴 수 없습니다.', 'Some letters (\ufffd) cannot be read. Saving does not bring them back.'), true);
  } else if (file.encoding !== 'utf-8') {
    status(L('예전 방식으로 쓴 파일입니다. 저장하면 UTF-8로 바뀝니다.', 'This file uses an older encoding. Saving turns it into UTF-8.'));
  }
  box.readOnly = false;
  box.focus();
  box.setSelectionRange(0, 0);
  ready(true);
  show();
}

box.addEventListener('input', () => {
  if ($('#editorStatus').textContent && !$('#editorStatus').classList.contains('error')) status('');
  show();
  clearTimeout(draftTimer);
  draftTimer = setTimeout(keepDraft, box.value.length > 1e6 ? 5000 : 800);
});
window.addEventListener('pagehide', keepDraft);
document.addEventListener('visibilitychange', () => { if (document.hidden) keepDraft(); });
window.addEventListener('beforeunload', (event) => { if (session && changed() && !leaving) { event.preventDefault(); event.returnValue = ''; } });
window.addEventListener('pageshow', () => { leaving = false; });
window.addEventListener('beforeprint', fillPrint);
window.addEventListener('keydown', (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== 's') return;
  event.preventDefault();
  if (!event.repeat && !document.querySelector('dialog[open]')) void run(save);
});
$('#editorSave').onclick = () => run(save);
$('#editorSaveAs').onclick = () => run(saveAs);
$('#editorPrint').onclick = () => { fillPrint(); window.print(); };
$('#editorRevert').onclick = async () => {
  if (await ask(L('되살린 글을 버릴까요?', 'Give up the text that came back?'), name(), [['drop', L('글 버리기', 'Give it up')], ['', L('계속 편집', 'Keep editing')]]) !== 'drop') return;
  box.value = saved; stale = false; $('#editorRevert').hidden = true; status(''); show(); keepDraft(); box.focus(); };
$('#editorBack').onclick = leave;
box.readOnly = true;
ready(false);
start();
