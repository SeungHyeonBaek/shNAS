const VERSION='shnas-shell-v59-download-ticket';
const ASSET_VERSION='20260809-downloadticket1';
const SHELL=[`/assets/app.css?v=${ASSET_VERSION}`,`/assets/persona4-theme.css?v=${ASSET_VERSION}`,'/assets/dragonball-live.css?v=20260806-fz9',`/assets/app.js?v=${ASSET_VERSION}`,'/assets/manifest.json','/assets/icon.svg?v=20260807-limecloudsh2-transparent','/assets/icon-192.png?v=20260807-limecloudsh2-transparent','/assets/icon-512.png?v=20260807-limecloudsh2-transparent'];
const shellKey=url=>url.pathname+url.search;
self.addEventListener('install',event=>event.waitUntil(caches.open(VERSION).then(cache=>cache.addAll(SHELL)).then(()=>self.skipWaiting())));
self.addEventListener('activate',event=>event.waitUntil(caches.keys().then(keys=>Promise.all(keys.filter(key=>key!==VERSION).map(key=>caches.delete(key)))).then(()=>self.clients.claim())));
self.addEventListener('fetch',event=>{
 const request=event.request,url=new URL(request.url);
 if(request.method!=='GET'||request.headers.has('Authorization')||url.origin!==location.origin||url.pathname.startsWith('/api/')||!SHELL.includes(shellKey(url)))return;
 event.respondWith(caches.match(request,{ignoreSearch:false}).then(cached=>cached||fetch(request)));
});
