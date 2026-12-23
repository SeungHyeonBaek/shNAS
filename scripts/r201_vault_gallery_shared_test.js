#!/usr/bin/env node
'use strict';

const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const root=path.resolve(__dirname,'..');
const read=file=>fs.readFileSync(path.join(root,file),'utf8');
const app=read('web/app-ui-r217.js')+read('web/vault-r276.js')+read('web/strings-ko-r276.js')+read('web/strings-en-r276.js'),css=read('web/shnas.css'),player=read('web/shnas-player-r215.js'),playerCss=css,index=read('web/index.html'),sw=read('web/sw.js'),rust=read('rust/src/vault.rs').replace(/\s/g,'');
let checks=0;
const check=(condition,message)=>{assert.ok(condition,message);checks++};

check(!/tryAutoGuestLogin/.test(app),'Shared storage must not auto-login');
check(/d\.user\?\.guest&&!anonymousSharedOpening/.test(app),'reload-restored anonymous session must be revoked');
check(/'guest\.cta':'공유 저장소'/.test(app)&&/'guest\.cta':'Shared storage'/.test(app),'Shared storage labels must be explicit');
check(/id="guestLogin"[^>]*[\s\S]*?>공유 저장소<\/button>/.test(index),'login fallback label must match');
check(/\/assets\/shnas\.css\?v=[0-9]{8}-r[0-9]+-/.test(index),'design-system stylesheet must be versioned');
check(/\/assets\/shnas\.css\?v=/.test(sw),'design-system stylesheet must be available offline');

check(/VAULT_EAGER_RENDER_LIMIT=2000/.test(app),'secure list must have a bounded eager render policy');
check(/pauseAt=Number\.POSITIVE_INFINITY/.test(app),'secure index scan must not wait for scroll demand');
check(/vaultBrowseItems\(folder,secureSubpath,null,publishVaultProgress\)/.test(app),'secure rows must publish once after the complete scan');
check(/fileRenderRows\.length<=VAULT_EAGER_RENDER_LIMIT/.test(app),'normal-sized secure folders must render all rows together');

check(/image\.loading='eager'/.test(app),'observer-scheduled blob thumbnails must not be deferred a second time');
check(/classList\.add\('thumb','has-thumb'\)/.test(app)&&/classList\.remove\('vault-lock'\)/.test(app),'mounted thumbnails must replace lock styling');
check(/vaultDecrypt\(activeKey,payload,`thumb:\$\{item\.id\}`\)/.test(app),'legacy vault-key thumbnails must remain readable');
check(/vaultThumbnailRepairCandidates/.test(app)&&/repair:!!job\.repair/.test(app),'bad stored thumbnails must enter bounded repair');
check(/THUMB_ATTEMPT_VERSION:u32=2/.test(rust),'thumbnail attempt markers must be versioned');
check(/THUMB_ATTEMPT_RETRY_SECONDS:i64=24\*60\*60/.test(rust),'failed thumbnail generation must become retryable');
check(/libc::LOCK_EX/.test(rust)&&/libc::O_NOFOLLOW/.test(rust),'thumbnail claims must be process-safe and symlink-safe');

check(!/function vaultGalleryCardHtml[\s\S]{0,400}<b>/.test(app),'secure gallery cards must not render filenames');
check(!/data-media-path[\s\S]{0,260}<b>/.test(app),'regular gallery cards must not render filenames');
check(/minmax\(min\(240px,100%\),1fr\)/.test(css),'desktop gallery must use large photo cells');
check(/repeat\(2,minmax\(0,1fr\)\)/.test(css),'mobile gallery must use two photo columns');
check(/cardHeight=Math\.ceil\(cardWidth\)/.test(app),'virtual gallery geometry must be square');
check(/prefers-reduced-motion:reduce/.test(css),'gallery loading motion must respect user preference');

check(/return draggedVaultPaths\.length>0\|\|/.test(app),'drag state must survive browsers that hide custom MIME types');
check(/restoreVaultDraggedPaths\(event\)/.test(app),'drop must restore serialized secure selections');
check(/secureEntries=entries\.filter\(entry=>entry\.encrypted_vault_item\|\|entry\.encrypted_vault_folder\)/.test(app),'selection move must include secure subfolders');
check(/if\(x\.encrypted_vault_folder\)[\s\S]{0,500}<button id="move">/.test(app),'secure subfolder menu must offer Move');
check(/VAULT_METADATA_BATCH_MAX:usize=1024/.test(rust)&&/VAULT_METADATA_BATCH_MAX=1024/.test(app),'large secure-folder moves must share the same atomic batch limit');

check(/\.sp-player\[data-kind="video"\] \.sp-media[\s\S]{0,180}position:absolute/.test(css),'video poster must own the complete player stage before metadata');
check(/object-fit:contain/.test(css),'video poster must preserve its aspect ratio');
check(/controlsLocked=false,orientationLocked=false/.test(player),'mobile player must own an explicit control-lock state');
check(/navigator\.wakeLock\.request\('screen'\)/.test(player)&&/releaseWakeLock\(\)/.test(player),'video playback must hold and release the screen wake lock');
check(/screen\.orientation\.lock/.test(player)&&/screen\.orientation\?\.unlock/.test(player),'mobile player must lock and release rotation when supported');
check(/sp-hint-on/.test(player)&&/@keyframes sp-skip-pop/.test(playerCss),'ten-second seek feedback must use a visible animation');
check(/\.sp-controls-locked \.sp-unlock/.test(playerCss),'a locked player must retain a reachable unlock control');
check(/safe-area-inset-bottom/.test(playerCss)&&/orientation:landscape/.test(playerCss),'mobile player controls must account for notches and landscape layout');
check(/prefers-reduced-motion:reduce/.test(playerCss),'player motion must respect user preference');

console.log(`r201 vault/shared/gallery regression: ${checks} checks passed`);
