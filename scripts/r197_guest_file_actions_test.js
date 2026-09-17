#!/usr/bin/env node
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const root = path.resolve(__dirname, '..');
const read = relative => fs.readFileSync(path.join(root, relative), 'utf8');
const app = read('web/app.js');
const index = read('web/index.html');
const sw = read('web/sw.js');
const expectedVersion = index.match(/<script\b[^>]*\bsrc=["']\/assets\/app\.js\?v=([^"']+)["']/)?.[1] || '';
const release = index.match(/<meta\s+name=["']shnas-release["']\s+content=["']([^"']+)["']/i)?.[1] || '';
const releaseNumber = release.match(/r(\d+)/i)?.[1] || '';
let checks = 0;

function check(value, message) {
  assert.ok(value, message);
  checks += 1;
}

function capture(source, expression, message) {
  const match = source.match(expression);
  check(match, message);
  return match;
}

// The targeted functions contain balanced object/template-expression braces. Counting
// them keeps this test independent of a JavaScript parser while avoiding line-layout
// assumptions.
function functionSource(source, signature) {
  const start = source.indexOf(signature);
  check(start >= 0, `missing ${signature}`);
  const open = source.indexOf('{', start);
  check(open >= 0, `missing body for ${signature}`);
  let depth = 0;
  for (let i = open; i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    if (source[i] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  assert.fail(`unterminated body for ${signature}`);
}

function translationValue(section, key) {
  const escaped = key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = section.match(new RegExp(`['"]${escaped}['"]\\s*:\\s*['"]([^'"]+)['"]`));
  return match?.[1] || '';
}

(async () => {
  // Render the normal-folder menu and invoke its download action. This checks the
  // behavior rather than relying on a particular template-literal layout.
  const actionsSource = functionSource(app, 'function actions(');
  const elements = new Map();
  const archiveCalls = [];
  const directFileCalls = [];
  const toastCalls = [];
  let menuHtml = '';
  const context = {
    activeActionFile: null,
    rowMenu(html) { menuHtml = html; },
    esc(value) { return String(value); },
    t(key) { return key; },
    $(selector) {
      if (!elements.has(selector)) elements.set(selector, {});
      return elements.get(selector);
    },
    closeRowMenu() {},
    toast(message) { toastCalls.push(message); },
    async downloadArchive(...args) { archiveCalls.push(args); },
    async startFileDownload(...args) { directFileCalls.push(args); },
  };
  vm.createContext(context);
  vm.runInContext(actionsSource, context);
  context.actions({name: 'Documents', path: 'Documents', directory: true}, null);
  check(/<button\b[^>]*\bid=["']download["']/.test(menuHtml), 'folder menu must render a Download button');
  check(typeof elements.get('#download')?.onclick === 'function', 'folder Download button must have a handler');
  await elements.get('#download').onclick();
  check(
    JSON.stringify(archiveCalls) === JSON.stringify([[['Documents'], 'Documents']]),
    'folder Download must call downloadArchive([x.path], x.name)',
  );
  check(directFileCalls.length === 0, 'folder Download must not use the single-file downloader');
  check(toastCalls.includes('download.preparingFolder'), 'folder Download must show ZIP preparation feedback');
  check(/async\s+function\s+downloadArchive\s*\(/.test(app), 'existing archive downloader must remain available');

  const koStart = app.indexOf('ko:{');
  const enStart = app.indexOf('en:{', koStart + 1);
  const stringsEnd = app.indexOf('\n};', enStart + 1);
  check(koStart >= 0 && enStart > koStart && stringsEnd > enStart, 'KO and EN translation sections must exist');
  const koPreparation = translationValue(app.slice(koStart, enStart), 'download.preparingFolder');
  const enPreparation = translationValue(app.slice(enStart, stringsEnd), 'download.preparingFolder');
  check(/폴더/.test(koPreparation) && /ZIP/i.test(koPreparation), 'KO folder ZIP preparation translation must exist');
  check(/folder/i.test(enPreparation) && /ZIP/i.test(enPreparation), 'EN folder ZIP preparation translation must exist');

  const directUploadSource = functionSource(app, 'async function ensureDirectUpload(');
  check(/\/api\/v2\/upload-token/.test(directUploadSource), 'direct upload token request must remain enabled');
  check(!/\bme\s*(?:\?\.|\.)\s*guest\b/.test(directUploadSource), 'ensureDirectUpload must not block guests');

  const setPageSource = functionSource(app, 'function setPage(').replace(/\s+/g, '');
  check(
    setPageSource.includes("if(me?.guest&&page!=='files')return"),
    'guest routing must allow only the Shared file browser',
  );
  check(!/\btryAutoGuestLogin\s*\(/.test(app), 'public Shared storage must never auto-login');
  check(
    app.includes('d.user?.guest&&!anonymousSharedOpening'),
    'a guest capability restored by reload must be revoked at boot',
  );
  check(
    /anonymousSharedOpening=true;[\s\S]{0,240}\/api\/v2\/guest/.test(app),
    'Shared storage must open only after an explicit click in this page lifetime',
  );
  check(
    /fetch\('\/api\/v2\/logout',[\s\S]{0,260}X-CSRF-Token/.test(app),
    'leaving or reloading Shared storage must revoke its anonymous server session',
  );
  const koGuestCta = translationValue(app.slice(koStart, enStart), 'guest.cta');
  const enGuestCta = translationValue(app.slice(enStart, stringsEnd), 'guest.cta');
  check(koGuestCta === '공유 저장소', 'KO public CTA must be 공유 저장소');
  check(enGuestCta === 'Shared storage', 'EN public CTA must be Shared storage');
  check(/id=["']guestLogin["'][^>]*>[\s\S]*?공유 저장소<\/button>/.test(index), 'login HTML fallback must say 공유 저장소');

  const concurrency = capture(
    app,
    /\bUPLOAD_CONCURRENCY\s*=\s*(\d+)/,
    'missing upload concurrency capacity',
  );
  const capacity = Number(concurrency[1]);
  check(capacity === 6, 'adaptive upload capacity must be six slots');

  const pumpSource = functionSource(app, 'function pumpUploads(');
  const adaptiveRegion = app.slice(concurrency.index, app.indexOf('function pumpUploads('));
  const costFunctionMatch = adaptiveRegion.match(
    /function\s+([A-Za-z_$][\w$]*)\s*\(\s*u\s*\)\s*\{[\s\S]*?uploadTransportPlan\s*\(\s*u\.file\s*\)[\s\S]*?\.parallel[\s\S]*?\}/,
  );
  check(costFunctionMatch, 'missing adaptive upload concurrency cost helper');
  const costFunctionName = costFunctionMatch[1];
  const compactCost = costFunctionMatch[0].replace(/\s+/g, '');
  const mapsLargeToTwo = /\.parallel(?:>1|>=2)\?2:1/.test(compactCost);
  const mapsSmallToOne = /\.parallel(?:<=1|===?1)\?1:2/.test(compactCost);
  check(mapsLargeToTwo || mapsSmallToOne, 'parallel uploads must cost two slots and small uploads one slot');
  const costUses = pumpSource.match(new RegExp(`\\b${costFunctionName}\\s*\\(`, 'g')) || [];
  check(costUses.length >= 2, 'pumpUploads must account for both active and queued upload costs');
  const compactPump = pumpSource.replace(/\s+/g, '');
  check(
    compactPump.includes('UPLOAD_CONCURRENCY') &&
      (/active\+cost(?:>|>=)UPLOAD_CONCURRENCY/.test(compactPump) ||
        /active\+cost(?:<|<=)UPLOAD_CONCURRENCY/.test(compactPump)),
    'pumpUploads must enforce capacity using the queued upload cost',
  );
  check(Math.floor(capacity / 2) === 3, 'capacity must preserve at most three large parallel uploads');
  check(Math.floor(capacity / 1) === 6, 'capacity must allow six small uploads');

  const mobileUploadTag = capture(
    index,
    /<button\b[^>]*\bid=["']mobileUpload["'][^>]*>/,
    'missing mobile upload button',
  )[0];
  const classAttribute = capture(
    mobileUploadTag,
    /\bclass=["']([^"']*)["']/,
    'mobile upload button must have classes',
  )[1];
  check(classAttribute.split(/\s+/).includes('mobile-only'), 'mobile upload button must be mobile-only');

  const appQuery = capture(
    index,
    /<script\b[^>]*\bsrc=["']\/assets\/app\.js\?v=([^"']+)["'][^>]*>/,
    'missing versioned app.js script',
  )[1];
  check(appQuery === expectedVersion, `index app.js query must be ${expectedVersion}`);
  const swAppVersion = capture(sw, /\bAPP_VERSION\s*=\s*['"]([^'"]+)['"]/, 'missing service-worker APP_VERSION')[1];
  check(swAppVersion === expectedVersion, `service-worker APP_VERSION must be ${expectedVersion}`);
  const swVersion = capture(sw, /\bVERSION\s*=\s*['"]([^'"]+)['"]/, 'missing service-worker cache VERSION')[1];
  check(releaseNumber && new RegExp(`(?:^|[-_])[vr]${releaseNumber}(?:[-_]|$)`, 'i').test(swVersion), `service-worker cache VERSION must match ${release || 'current release'}`);

  console.log(`r197 guest file actions regression: ${checks} checks passed`);
})().catch(error => {
  console.error(error.stack || error);
  process.exitCode = 1;
});
