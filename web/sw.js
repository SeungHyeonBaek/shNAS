const VERSION='shnas-shell-v157-r121-backup-progress';
const ASSET_VERSION='20260819-r121-backup-progress';
const POLISH_VERSION='20260819-r121-backup-progress';
const SHELL=[`/assets/app.css?v=${ASSET_VERSION}`,`/assets/persona4-theme.css?v=${ASSET_VERSION}`,'/assets/dragonball-live.css?v=20260806-fz9',`/assets/shnas-polish.css?v=${POLISH_VERSION}`,`/assets/shnas-refine.css?v=${POLISH_VERSION}`,`/assets/app.js?v=${ASSET_VERSION}`,`/assets/shnas-polish.js?v=${POLISH_VERSION}`,`/assets/manifest.json?v=${ASSET_VERSION}`,'/assets/icon-32.png?v=20260819-r121-backup-progress-appicon','/assets/icon-180.png?v=20260819-r121-backup-progress-appicon','/assets/icon-192.png?v=20260819-r121-backup-progress-appicon','/assets/icon-512.png?v=20260819-r121-backup-progress-appicon'];
const shellKey=url=>url.pathname+url.search;
self.addEventListener('install',event=>event.waitUntil(caches.open(VERSION).then(cache=>cache.addAll(SHELL)).then(()=>self.skipWaiting())));
self.addEventListener('activate',event=>event.waitUntil(caches.keys().then(keys=>Promise.all(keys.filter(key=>key!==VERSION).map(key=>caches.delete(key)))).then(()=>self.clients.claim())));
self.addEventListener('message',event=>{if(event.data==='SKIP_WAITING'||event.data?.type==='SKIP_WAITING'){self.skipWaiting();if(typeof event.waitUntil==='function')event.waitUntil(self.skipWaiting())}});
self.addEventListener('fetch',event=>{
 const request=event.request,url=new URL(request.url);
 if(request.method!=='GET'||request.headers.has('Authorization')||url.origin!==location.origin||url.pathname.startsWith('/api/')||!SHELL.includes(shellKey(url)))return;
 event.respondWith(caches.match(request,{ignoreSearch:false}).then(cached=>cached||fetch(request)));
});
