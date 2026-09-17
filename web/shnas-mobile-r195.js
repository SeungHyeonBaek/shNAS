/* Repair stale locks and give Android WebView a real scroll container. */
(() => {
  'use strict';
  const root = document.documentElement;
  const body = document.body;
  if (!root || !body) return;
  const app = document.querySelector('#app');
  const main = app?.querySelector(':scope > main') || document.querySelector('#app > main');

  const repair = () => {
    const viewer = document.querySelector('#viewer');
    if (!viewer || viewer.classList.contains('hidden')) {
      body.classList.remove('viewer-open', 'viewer-maximised');
    }
    const rail = document.querySelector('#rail');
    const scrim = document.querySelector('#scrim');
    if (!rail?.classList.contains('open') && !scrim?.classList.contains('open')) {
      body.classList.remove('drawer-open');
    }
    const active = root.dataset.platform === 'android-app' && !!app && !app.classList.contains('hidden');
    root.classList.toggle('android-main-scroll-root', active);
  };

  const surfaces = ['#viewer', '#rail', '#scrim', '#app']
    .map(selector => document.querySelector(selector)).filter(Boolean);
  if (surfaces.length && typeof MutationObserver === 'function') {
    const observer = new MutationObserver(repair);
    surfaces.forEach(node => observer.observe(node, {attributes: true, attributeFilter: ['class', 'hidden']}));
  }

  if (main) {
    main.addEventListener('scroll', () => {
      if (!root.classList.contains('android-main-scroll-root')) return;
      window.dispatchEvent(new Event('scroll'));
    }, {passive: true});
  }

  window.addEventListener('pageshow', repair, {passive: true});
  window.addEventListener('focus', repair, {passive: true});
  document.addEventListener('visibilitychange', repair, {passive: true});
  repair();
  // Asset URLs are release-unique. Do not report a second native cache version: an
  // older polish bundle may report a different value and make the WebView reload forever.
  const uploadFab = document.querySelector('#mobileUpload');
  const fileUploadLabel = document.querySelector('#fileInput')?.closest('label');
  if (uploadFab) {
    const bottomNav = document.querySelector('.bottom');
    const syncFabPosition = () => {
      if (!bottomNav) return;
      const navBox = bottomNav.getBoundingClientRect();
      const clearance = Math.max(8, Math.round(window.innerHeight - navBox.top + 8));
      root.style.setProperty('--mobile-upload-bottom', clearance + 'px');
    };
    const syncFabAvailability = () => {
      uploadFab.classList.toggle('scope-upload-hidden', !!fileUploadLabel?.classList.contains('hidden'));
    };
    if (fileUploadLabel && typeof MutationObserver === 'function') {
      new MutationObserver(syncFabAvailability).observe(fileUploadLabel, {attributes:true, attributeFilter:['class']});
    }
    if (bottomNav && typeof ResizeObserver === 'function') new ResizeObserver(syncFabPosition).observe(bottomNav);
    if (typeof MutationObserver === 'function') new MutationObserver(syncFabPosition).observe(root, {attributes:true, attributeFilter:['data-custom-theme']});
    window.addEventListener('resize', syncFabPosition, {passive:true});
    window.visualViewport?.addEventListener('resize', syncFabPosition, {passive:true});
    uploadFab.addEventListener('click', () => {
      requestAnimationFrame(() => {
        const menu = document.querySelector('#rowMenu');
        if (menu && menu.dataset.owner === uploadFab.dataset.menuFor) menu.classList.add('mobile-upload-popover');
      });
    });
    syncFabAvailability();
    requestAnimationFrame(syncFabPosition);
  }
})();
