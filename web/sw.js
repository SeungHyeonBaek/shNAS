const VERSION='shnas-shell-v44-vault-upload-queue';
const SHELL=['/assets/app.css','/assets/persona4-theme.css','/assets/dragonball-live.css','/assets/app.js','/assets/manifest.json'];
const shellPath=path=>SHELL.includes(path);
self.addEventListener('install',event=>event.waitUntil(caches.open(VERSION).then(cache=>cache.addAll(SHELL))));
self.addEventListener('activate',event=>event.waitUntil(caches.keys().then(keys=>Promise.all(keys.filter(key=>key!==VERSION).map(key=>caches.delete(key)))).then(()=>self.clients.claim())));
self.addEventListener('fetch',event=>{
 const request=event.request,url=new URL(request.url);
 if(request.method!=='GET'||request.headers.has('Authorization')||url.origin!==location.origin||url.pathname.startsWith('/api/')||!shellPath(url.pathname)||url.search)return;
 event.respondWith(caches.match(request,{ignoreSearch:false}).then(cached=>cached||fetch(request)));
});
