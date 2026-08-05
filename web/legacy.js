/* Legacy client for consoles and old browsers: ES5 only, XHR only, no modern syntax.
   It reuses the same authenticated v2 API as the modern client. */
(function () {
  'use strict';
  var STRINGS = {
    ko: {
      username: '사용자 이름', password: '비밀번호', totp: '인증 앱 코드', login: '로그인',
      logout: '로그아웃', upload: '업로드', uploading: '업로드 중입니다.', uploaded: '업로드했습니다.',
      newFolder: '새 폴더 이름', createFolder: '폴더 만들기', createdFolder: '폴더를 만들었습니다.',
      parent: '상위 폴더', reload: '새로고침', loading: '불러오는 중입니다.', empty: '항목이 없습니다.',
      download: '내려받기', open: '열기', failed: '요청을 완료하지 못했습니다.',
      pickFile: '파일을 선택하세요.', needName: '폴더 이름을 입력하세요.',
      needCredentials: '사용자 이름과 비밀번호를 입력하세요.', free: '남음', items: '개 항목'
    },
    en: {
      username: 'Username', password: 'Password', totp: 'Authenticator code', login: 'Sign in',
      logout: 'Sign out', upload: 'Upload', uploading: 'Uploading.', uploaded: 'Upload complete.',
      newFolder: 'New folder name', createFolder: 'Create folder', createdFolder: 'Folder created.',
      parent: 'Parent folder', reload: 'Reload', loading: 'Loading.', empty: 'No items.',
      download: 'Download', open: 'Open', failed: 'The request could not be completed.',
      pickFile: 'Choose a file first.', needName: 'Enter a folder name.',
      needCredentials: 'Enter your username and password.', free: 'free', items: ' items'
    }
  };
  var lang = pickLang();
  var csrf = '';
  var scope = 'home';
  var path = '';

  function pickLang() {
    var stored = null;
    try { stored = window.localStorage && localStorage.getItem('shnas-legacy-lang'); } catch (e) { stored = null; }
    if (stored === 'ko' || stored === 'en') return stored;
    var tag = String(navigator.language || navigator.userLanguage || 'en').toLowerCase();
    return tag.indexOf('ko') === 0 ? 'ko' : 'en';
  }
  function t(key) { return (STRINGS[lang] && STRINGS[lang][key]) || STRINGS.en[key] || key; }
  function el(id) { return document.getElementById(id); }
  function show(node, visible) {
    if (!node) return;
    node.className = String(node.className || '').replace(/\s*hidden/g, '') + (visible ? '' : ' hidden');
  }
  function setText(node, text) { if (node) node.innerHTML = ''; if (node) node.appendChild(document.createTextNode(text)); }
  function fmt(size) {
    var units = ['B', 'KB', 'MB', 'GB', 'TB'], index = 0, value = Number(size) || 0;
    while (value >= 1024 && index < units.length - 1) { value /= 1024; index++; }
    return (index === 0 ? value : value.toFixed(1)) + ' ' + units[index];
  }
  function request(method, url, body, isJson, done) {
    var xhr = new XMLHttpRequest();
    xhr.open(method, url, true);
    if (csrf) xhr.setRequestHeader('X-CSRF-Token', csrf);
    if (isJson) xhr.setRequestHeader('Content-Type', 'application/json');
    xhr.onreadystatechange = function () {
      if (xhr.readyState !== 4) return;
      var payload = null;
      try { payload = xhr.responseText ? JSON.parse(xhr.responseText) : {}; } catch (e) { payload = null; }
      done(xhr.status, payload);
    };
    xhr.send(body === undefined ? null : body);
  }
  function errorText(payload) {
    if (!payload || !payload.error) return t('failed');
    if (typeof payload.error === 'string') return payload.error;
    return payload.error.message || payload.error.code || t('failed');
  }
  function applyLang() {
    setText(el('labelUser'), t('username'));
    setText(el('labelPass'), t('password'));
    setText(el('labelTotp'), t('totp'));
    setText(el('loginButton'), t('login'));
    setText(el('logout'), t('logout'));
    setText(el('uploadButton'), t('upload'));
    setText(el('folderButton'), t('createFolder'));
    setText(el('up'), t('parent'));
    setText(el('reload'), t('reload'));
    el('folderName').placeholder = t('newFolder');
    setText(el('langToggle'), lang === 'ko' ? 'EN' : '한국어');
    document.documentElement.lang = lang;
  }
  function status(text) { setText(el('status'), text || ''); }

  function renderRows(entries) {
    var body = el('rows');
    body.innerHTML = '';
    if (!entries.length) {
      var blank = body.insertRow(-1);
      blank.insertCell(-1).appendChild(document.createTextNode(t('empty')));
      return;
    }
    for (var i = 0; i < entries.length; i++) {
      var entry = entries[i], row = body.insertRow(-1);
      var nameCell = row.insertCell(-1), sizeCell = row.insertCell(-1), actCell = row.insertCell(-1);
      sizeCell.className = 'size';
      actCell.className = 'act';
      var link = document.createElement('a');
      link.href = '#';
      link.className = entry.directory ? 'dir' : '';
      link.appendChild(document.createTextNode((entry.directory ? '[ ] ' : '') + entry.name));
      link.onclick = openEntry(entry);
      nameCell.appendChild(link);
      sizeCell.appendChild(document.createTextNode(entry.directory ? '-' : fmt(entry.size)));
      if (!entry.directory) {
        var download = document.createElement('a');
        download.href = '/api/v2/files/download?scope=' + encodeURIComponent(scope) + '&path=' + encodeURIComponent(entry.path);
        download.appendChild(document.createTextNode(t('download')));
        actCell.appendChild(download);
      }
    }
  }
  function openEntry(entry) {
    return function () {
      if (entry.directory) { path = entry.path; loadFiles(); }
      else { window.location.href = '/api/v2/files/download?scope=' + encodeURIComponent(scope) + '&path=' + encodeURIComponent(entry.path); }
      return false;
    };
  }
  function loadFiles() {
    status(t('loading'));
    setText(el('crumbs'), scope + (path ? ' / ' + path : ''));
    request('GET', '/api/v2/files/list?scope=' + encodeURIComponent(scope) + '&path=' + encodeURIComponent(path), undefined, false, function (code, payload) {
      if (code !== 200 || !payload || !payload.items) { status(errorText(payload)); return; }
      renderRows(payload.items);
      status(payload.items.length + t('items'));
      loadQuota();
    });
  }
  function loadQuota() {
    if (scope !== 'home') {
      request('GET', '/api/v2/storage?scope=' + encodeURIComponent(scope), undefined, false, function (code, payload) {
        setText(el('quota'), code === 200 && payload ? fmt(payload.free) + ' ' + t('free') : '');
      });
      return;
    }
    request('GET', '/api/v2/me', undefined, false, function (code, payload) {
      if (code !== 200 || !payload || !payload.user) { setText(el('quota'), ''); return; }
      var user = payload.user;
      if (payload.csrf) csrf = payload.csrf;
      setText(el('quota'), typeof user.quota_bytes === 'number' && user.quota_bytes > 0
        ? fmt(Math.max(0, user.quota_bytes - user.usage_bytes)) + ' ' + t('free') : '');
    });
  }
  function enterApp(payload) {
    csrf = payload && payload.csrf ? payload.csrf : csrf;
    show(el('gate'), false);
    show(el('app'), true);
    loadFiles();
  }
  function login(event) {
    if (event && event.preventDefault) event.preventDefault();
    var username = el('username').value, password = el('password').value, code = el('totp').value;
    if (!username || !password) { setText(el('loginError'), t('needCredentials')); return false; }
    var body = { username: username, password: password };
    if (code) body.totp_code = code;
    setText(el('loginError'), '');
    request('POST', '/api/v2/login', JSON.stringify(body), true, function (statusCode, payload) {
      if (statusCode === 200) { el('password').value = ''; el('totp').value = ''; enterApp(payload); return; }
      var text = errorText(payload);
      if (payload && payload.error && (payload.error.code === 'totp-required' || payload.error.code === 'challenge-required')) {
        show(el('labelTotp'), true); show(el('totp'), true);
      }
      setText(el('loginError'), text);
    });
    return false;
  }
  function uploadFile(event) {
    if (event && event.preventDefault) event.preventDefault();
    var input = el('file'), file = input && input.files && input.files[0];
    if (!file) { status(t('pickFile')); return false; }
    status(t('uploading'));
    var url = '/api/v2/files/upload?scope=' + encodeURIComponent(scope) + '&path=' + encodeURIComponent(path) + '&name=' + encodeURIComponent(file.name);
    var xhr = new XMLHttpRequest();
    xhr.open('PUT', url, true);
    xhr.setRequestHeader('X-CSRF-Token', csrf);
    xhr.onreadystatechange = function () {
      if (xhr.readyState !== 4) return;
      if (xhr.status === 201 || xhr.status === 200) { input.value = ''; status(t('uploaded')); loadFiles(); return; }
      var payload = null;
      try { payload = JSON.parse(xhr.responseText || '{}'); } catch (e) { payload = null; }
      status(errorText(payload));
    };
    xhr.send(file);
    return false;
  }
  function createFolder(event) {
    if (event && event.preventDefault) event.preventDefault();
    var name = el('folderName').value;
    if (!name) { status(t('needName')); return false; }
    request('POST', '/api/v2/files/mkdir', JSON.stringify({ scope: scope, path: path, name: name }), true, function (code, payload) {
      if (code === 200 || code === 201) { el('folderName').value = ''; status(t('createdFolder')); loadFiles(); return; }
      status(errorText(payload));
    });
    return false;
  }
  function selectScope(next) { scope = next; path = ''; loadFiles(); }

  el('loginForm').onsubmit = login;
  el('uploadForm').onsubmit = uploadFile;
  el('folderForm').onsubmit = createFolder;
  el('scopeHome').onclick = function () { selectScope('home'); };
  el('scopeShared').onclick = function () { selectScope('shared'); };
  el('reload').onclick = function () { loadFiles(); };
  el('up').onclick = function () {
    if (!path) return;
    var parts = path.split('/');
    parts.pop();
    path = parts.join('/');
    loadFiles();
  };
  el('logout').onclick = function () {
    request('POST', '/api/v2/logout', '{}', true, function () {
      csrf = '';
      show(el('app'), false);
      show(el('gate'), true);
    });
  };
  el('langToggle').onclick = function () {
    lang = lang === 'ko' ? 'en' : 'ko';
    try { localStorage.setItem('shnas-legacy-lang', lang); } catch (e) {}
    applyLang();
    if (String(el('app').className).indexOf('hidden') < 0) loadFiles();
  };

  applyLang();
  request('GET', '/api/v2/me', undefined, false, function (code, payload) {
    if (code === 200 && payload) enterApp(payload);
  });
})();
