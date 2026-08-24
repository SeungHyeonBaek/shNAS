(() => {
  'use strict';

  const root = document.documentElement;
  const body = document.body;
  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
  const standalone = window.matchMedia('(display-mode: standalone)');
  root.dataset.polish = 'r113-design6';
  root.dataset.platform = window.ShNASAndroid ? 'android-app' : (standalone.matches ? 'pwa' : 'web');

  const syncActivePage = () => {
    const filesPage = document.querySelector('#filesPage');
    body.classList.toggle('polish-files-active', !!filesPage && !filesPage.classList.contains('hidden'));
  };
  for (const page of document.querySelectorAll('#filesPage,#trashPage,#settingsPage,#adminPage')) {
    new MutationObserver(syncActivePage).observe(page, {attributes:true, attributeFilter:['class']});
  }
  syncActivePage();

  const syncVisualViewport = () => {
    const viewport = window.visualViewport;
    const height = Math.max(1, Math.round(viewport?.height || window.innerHeight || 1));
    root.style.setProperty('--shnas-visual-height', `${height}px`);
    const keyboardOpen = !!viewport && viewport.scale <= 1.05 && (window.innerHeight - viewport.height) > 140;
    body.classList.toggle('polish-keyboard-open', keyboardOpen);
  };
  window.visualViewport?.addEventListener('resize', syncVisualViewport, {passive:true});
  window.visualViewport?.addEventListener('scroll', syncVisualViewport, {passive:true});
  window.addEventListener('resize', syncVisualViewport, {passive:true});
  standalone.addEventListener?.('change', () => {
    if (!window.ShNASAndroid) root.dataset.platform = standalone.matches ? 'pwa' : 'web';
  });
  syncVisualViewport();

  const isDefaultTheme = () => !['persona4', 'dragonball'].includes(root.dataset.customTheme || '');
  const isTypingTarget = target => !!target?.closest?.('input, textarea, select, [contenteditable="true"], [role="textbox"]');

  function syncSearchShortcutHint() {
    const search = document.querySelector('.head-actions .search');
    const input = document.querySelector('#search');
    if (!search || !input) return;
    search.querySelector('.polish-search-key')?.remove();
    if (!isDefaultTheme()) return;
    const key = document.createElement('kbd');
    key.className = 'polish-search-key';
    key.setAttribute('aria-hidden', 'true');
    const platform = navigator.userAgentData?.platform || navigator.platform || '';
    key.textContent = /Mac|iPhone|iPad/i.test(platform) ? '⌘K' : 'Ctrl K';
    search.append(key);
    input.setAttribute('aria-keyshortcuts', '/ Control+K Meta+K');
  }

  function focusSearch() {
    const input = document.querySelector('#search');
    const filesPage = document.querySelector('#filesPage');
    if (!input || filesPage?.classList.contains('hidden')) return false;
    input.focus({preventScroll: true});
    input.select();
    return true;
  }

  document.addEventListener('keydown', event => {
    if (event.defaultPrevented) return;
    const commandSearch = (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k';
    const slashSearch = event.key === '/' && !event.ctrlKey && !event.metaKey && !event.altKey && !isTypingTarget(event.target);
    if ((commandSearch || slashSearch) && focusSearch()) event.preventDefault();
    if (event.key === 'Escape' && document.activeElement?.id === 'search' && !document.activeElement.value) {
      document.activeElement.blur();
    }
  });

  const fileList = document.querySelector('#fileList');
  if (fileList) {
    const syncRowSelection = row => {
      if (!(row instanceof HTMLElement) || !row.classList.contains('file-row')) return;
      const checkbox = row.querySelector(':scope > input[type="checkbox"]');
      row.classList.toggle('is-selected', !!checkbox?.checked);
    };

    const stageRows = nodes => {
      const rows = nodes.flatMap(node => {
        if (!(node instanceof HTMLElement)) return [];
        if (node.matches('.file-row, .media-card')) return [node];
        return [...node.querySelectorAll('.file-row, .media-card')];
      });
      rows.forEach(syncRowSelection);
      if (reducedMotion.matches || !isDefaultTheme()) return;
      rows.slice(0, 10).forEach((row, index) => {
        if (row.dataset.polishStaged === '1') return;
        row.dataset.polishStaged = '1';
        row.style.setProperty('--polish-index', String(index));
        row.classList.add('polish-row-in');
        row.addEventListener('animationend', () => row.classList.remove('polish-row-in'), {once: true});
      });
    };

    stageRows([...fileList.children]);
    new MutationObserver(records => stageRows(records.flatMap(record => [...record.addedNodes])))
      .observe(fileList, {childList: true});

    fileList.addEventListener('change', event => {
      if (!(event.target instanceof HTMLInputElement) || event.target.type !== 'checkbox') return;
      syncRowSelection(event.target.closest('.file-row'));
    });
  }

  const selectionActions = document.querySelector('#selectionActions');
  const archiveHead = document.querySelector('#filesPage .archive-head');
  if (selectionActions) {
    const syncSelection = () => {
      const active = !selectionActions.hidden;
      body.classList.toggle('polish-selection', active);
      archiveHead?.classList.toggle('polish-has-selection', active);
    };
    new MutationObserver(syncSelection).observe(selectionActions, {attributes: true, attributeFilter: ['hidden']});
    syncSelection();
  }

  const inspector = document.querySelector('#inspector');
  if (inspector) {
    const syncInspector = () => body.classList.toggle('polish-inspector-open', !inspector.classList.contains('hidden'));
    new MutationObserver(syncInspector).observe(inspector, {attributes: true, attributeFilter: ['class']});
    syncInspector();
  }

  const settingsGrid = document.querySelector('#settingsPage > .settings-grid');
  if (settingsGrid) {
    const cardClass = new Map([
      ['settings.language', 'polish-card-language'],
      ['settings.theme', 'polish-card-theme'],
      ['settings.account', 'polish-card-account'],
      ['profile.title', 'polish-card-profile'],
      ['settings.storage', 'polish-card-storage'],
      ['settings.storageMine', 'polish-card-storage'],
      ['settings.storageAppliance', 'polish-card-storage'],
      ['settings.customTheme', 'polish-card-custom-theme']
    ]);
    const classify = node => {
      if (!(node instanceof HTMLElement) || !node.classList.contains('setting-card')) return;
      if (node.id === 'customThemeCard') node.classList.add('polish-card-custom-theme');
      const key = node.querySelector(':scope > h3')?.dataset.i18n;
      const name = cardClass.get(key);
      if (name) node.classList.add(name);
    };
    [...settingsGrid.children].forEach(classify);
    new MutationObserver(records => records.flatMap(record => [...record.addedNodes]).forEach(classify))
      .observe(settingsGrid, {childList: true});
  }

  new MutationObserver(syncSearchShortcutHint).observe(root, {attributes: true, attributeFilter: ['data-custom-theme']});
  syncSearchShortcutHint();
})();
