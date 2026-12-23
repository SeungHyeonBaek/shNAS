import { chooseSaveTarget } from '/assets/editor-picker.js';

const params = new URLSearchParams(location.search);
const scope = params.get('scope') || 'home';
const path = params.get('path') || '';
const fragment = new URLSearchParams(location.hash.slice(1));
const guestEditGrant = fragment.get('guest-edit') || '';
if (location.hash) history.replaceState(null, '', location.pathname + location.search);
const $ = (selector) => document.querySelector(selector);
const csrf = () => document.cookie.match(/(?:^|;\s*)nas_csrf=([^;]+)/)?.[1] || '';

$('#editorTitle').textContent = path.split('/').pop() || 'Text';
$('#editorBack').onclick = () => { location.href = '/'; };

function status(message, error = false) {
  $('#editorStatus').textContent = message;
  $('#editorStatus').classList.toggle('error', error);
}
function saveAsUrl(session, name, directory) {
  const url = new URL(session.save_as_url, location.href);
  url.searchParams.set('name', name);
  url.searchParams.set('directory', directory || '');
  return url.href;
}

function printText(value, fileName) {
  const popup = window.open('', '_blank', 'width=900,height=800');
  if (!popup) throw new Error('인쇄 창이 차단되었습니다. 브라우저에서 팝업을 허용해 주세요.');
  const doc = popup.document;
  doc.title = `${fileName} — 인쇄`;
  const style = doc.createElement('style');
  style.textContent = '@page{size:auto;margin:16mm}body{margin:0;color:#111;font:13px/1.65 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;white-space:pre-wrap;overflow-wrap:anywhere}';
  const pre = doc.createElement('pre');
  pre.textContent = value;
  doc.head.append(style);
  doc.body.append(pre);
  popup.focus();
  setTimeout(() => { if (!popup.closed) popup.print(); }, 80);
}
async function jsonResponse(response) {
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body?.error?.message || body?.error?.code || '요청에 실패했습니다.');
  return body;
}

async function start() {
  if (!path) return status('열 파일을 찾을 수 없습니다.', true);
  try {
    const openSession = async () => jsonResponse(await fetch('/api/v2/files/text-session', {
      method: 'POST', credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf() },
      body: JSON.stringify({ v: 1, scope, path, guest_edit_grant: guestEditGrant }),
    }));
    let session = await openSession();
    const response = await fetch(session.content_url, { credentials: 'same-origin' });
    if (!response.ok) throw new Error('텍스트 파일을 불러오지 못했습니다.');
    $('#textEditor').value = await response.text();
    $('#textEditor').focus();
    $('#editorPrint').disabled = false;
    status('');
    $('#editorSave').onclick = async () => {
      $('#editorSave').disabled = true;
      status('저장 중입니다.');
      try {
        const payload = new TextEncoder().encode($('#textEditor').value);
        await jsonResponse(await fetch(session.save_url, {
          method: 'POST', credentials: 'same-origin',
          headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf() },
          body: payload,
        }));
        // A session is for the file as it was opened; the next save needs one for the file as it is now.
        session = await openSession();
        status('저장했습니다.');
      } catch (error) {
        status(error.message || '저장하지 못했습니다.', true);
      } finally {
        $('#editorSave').disabled = false;
      }
    };
    $('#editorSaveAs').onclick = async () => {
      const target = await chooseSaveTarget({
        scope, initialPath: path, initialName: path.split('/').pop() || '복사본.txt',
        suffix: '.txt', title: '다른 이름으로 저장',
      });
      if (!target) return;
      $('#editorSaveAs').disabled = true;
      status('다른 이름으로 저장 중입니다.');
      try {
        const payload = new TextEncoder().encode($('#textEditor').value);
        const saved = await jsonResponse(await fetch(saveAsUrl(session, target.name, target.directory), {
          method: 'POST', credentials: 'same-origin',
          headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf() },
          body: payload,
        }));
        status(`복사본을 저장했습니다: ${saved.path}`);
      } catch (error) {
        status(error.message || '다른 이름으로 저장하지 못했습니다.', true);
      } finally {
        $('#editorSaveAs').disabled = false;
      }
    };
    $('#editorPrint').onclick = () => {
      try {
        printText($('#textEditor').value, path.split('/').pop() || '텍스트');
      } catch (error) {
        status(error.message || '인쇄 창을 열지 못했습니다.', true);
      }
    };
    $('#editorSave').disabled = false;
    $('#editorSaveAs').disabled = false;
  } catch (error) {
    status(error.message || '텍스트 편집기를 불러오지 못했습니다.', true);
  }
}

$('#editorSave').disabled = true;
$('#editorSaveAs').disabled = true;
$('#editorPrint').disabled = true;
start();
