(() => {
  const FORMATS = [
    { value: 'hwp', label: 'HWP 형식' },
    { value: 'hwpx', label: 'HWPX 형식' },
  ];
  let overlay = null;

  const close = () => {
    overlay?.remove();
    overlay = null;
  };

  const dispatchNativeSave = (format) => {
    const item = document.querySelector(`[data-cmd="file:save-as-${format}"]`);
    if (!item || item.classList.contains('disabled')) return;
    item.dispatchEvent(new MouseEvent('click', {
      bubbles: true,
      cancelable: true,
      view: window,
    }));
  };

  const open = () => {
    if (overlay) return;
    overlay = document.createElement('div');
    overlay.className = 'shnas-save-format-overlay';
    overlay.setAttribute('role', 'dialog');
    overlay.setAttribute('aria-modal', 'true');
    overlay.setAttribute('aria-labelledby', 'shnasSaveFormatTitle');

    const card = document.createElement('section');
    card.className = 'shnas-save-format-card';
    const title = document.createElement('h2');
    title.id = 'shnasSaveFormatTitle';
    title.textContent = '저장 형식 선택';
    const hint = document.createElement('p');
    hint.textContent = '문서 내용을 저장할 형식을 선택하세요.';
    const options = document.createElement('div');
    options.className = 'shnas-save-format-options';
    for (const format of FORMATS) {
      const button = document.createElement('button');
      button.type = 'button';
      button.textContent = format.label;
      button.addEventListener('click', () => {
        close();
        dispatchNativeSave(format.value);
      });
      options.appendChild(button);
    }
    const cancel = document.createElement('button');
    cancel.type = 'button';
    cancel.className = 'shnas-save-format-cancel';
    cancel.textContent = '취소';
    cancel.addEventListener('click', close);
    card.append(title, hint, options, cancel);
    overlay.appendChild(card);
    overlay.addEventListener('click', (event) => {
      if (event.target === overlay) close();
    });
    document.body.appendChild(overlay);
    options.querySelector('button')?.focus();
  };

  const intercept = (event) => {
    if (event.type === 'click') {
      const item = event.target.closest?.('[data-cmd="file:save-as"]');
      if (!item || item.classList.contains('disabled')) return;
      if (window.shnasSourceFormat === 'hml') return;
      event.preventDefault();
      event.stopImmediatePropagation();
      open();
      return;
    }
    if (!(event.ctrlKey || event.metaKey) || !event.shiftKey || event.key.toLowerCase() !== 's') return;
    if (event.target.closest?.('input,textarea,select,[contenteditable="true"]')) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    open();
  };

  document.addEventListener('click', intercept, true);
  document.addEventListener('keydown', intercept, true);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && overlay) {
      event.preventDefault();
      close();
    }
  }, true);
})();
