(() => {
  const card = document.querySelector('[data-request-endpoint]');
  const form = document.querySelector('#requestForm');
  const files = document.querySelector('#requestFiles');
  const password = document.querySelector('#requestPassword');
  const passwordLabel = document.querySelector('#requestPasswordLabel');
  const status = document.querySelector('#requestStatus');
  const results = document.querySelector('#requestResults');
  if (!card || !form || !files) return;
  const required = card.dataset.passwordRequired === '1';
  password.required = required;
  passwordLabel.hidden = !required && !password.value;
  password.addEventListener('input', () => { passwordLabel.hidden = false; });
  const message = async response => {
    try {
      const body = await response.json();
      return body?.error?.message || body?.error || `HTTP ${response.status}`;
    } catch { return `HTTP ${response.status}`; }
  };
  form.addEventListener('submit', async event => {
    event.preventDefault();
    const selected = [...files.files];
    if (!selected.length) return;
    form.querySelector('button').disabled = true;
    files.disabled = true;
    password.disabled = true;
    results.replaceChildren();
    let completed = 0;
    status.textContent = `0 / ${selected.length}`;
    try {
      for (const file of selected) {
        const row = document.createElement('li');
        row.textContent = `${file.name} · uploading`;
        results.append(row);
        const query = `?name=${encodeURIComponent(file.name)}`;
        const response = await fetch(card.dataset.requestEndpoint + query, {
          method: 'PUT', body: file,
          headers: { 'Content-Type': file.type || 'application/octet-stream', 'X-Share-Password': password.value }
        });
        if (!response.ok) throw new Error(await message(response));
        row.textContent = `${file.name} · uploaded`;
        completed += 1;
        status.textContent = `${completed} / ${selected.length}`;
      }
      status.textContent = '업로드가 완료되었습니다. / Upload complete.';
      form.reset();
      passwordLabel.hidden = required;
    } catch (error) {
      status.textContent = error.message || '업로드에 실패했습니다. / Upload failed.';
    } finally {
      form.querySelector('button').disabled = false;
      files.disabled = false;
      password.disabled = false;
    }
  });
})();
