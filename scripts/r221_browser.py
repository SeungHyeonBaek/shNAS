#!/usr/bin/env python3
"""Real UI, disposable encrypted media and fault injection; no NAS data."""
import argparse, base64, contextlib, hashlib, http.server, json, mimetypes, subprocess, tempfile, threading, urllib.parse
from pathlib import Path
from playwright.sync_api import sync_playwright
from r214_ui_browser import SETUP, ROWS
from r213_media_focus_browser import png

FIXTURE = r'''async data=>{
 clearVaultThumbnailUrls();clearVaultViewerUrls();vaultNames.clear();
 vaultKey=await importVaultDataKey(crypto.getRandomValues(new Uint8Array(32)));
 vaultSessionId='11111111-1111-4111-8111-111111111111';
 vaultMeta={id:vaultSessionId,name:'Synthetic vault',items:[]};vaultFolders=[vaultMeta];
 path=vaultFolderPath(vaultSessionId);sortKey='name';ascending=true;
 window.fixturePayloads=new Map();window.fixtureThumbs=new Map();window.fixtureGets=new Map();window.fixtureFailures=1;
 window.fixtureDelay=120;window.fixtureOriginalRequest=request;
 items=[];
 for(const [index,name] of ['a.webm','b.webm','c.png','d.png'].entries()){
  const id='fixture_item_'+String(index).padStart(20,'0'),type=index<2?'video/webm':'image/png';
  const plain=b64Bytes(index<2?data.video:data.image),rawKey=crypto.getRandomValues(new Uint8Array(32)),fileKey=await importVaultDataKey(rawKey);
  const meta={name,type,file_key:bytesB64(await vaultEncrypt(vaultKey,rawKey,'filekey:'+id))};
  const item={id,vault_id:vaultSessionId,plaintext_size:plain.length,chunk_size:plain.length,chunk_count:1,thumbnail:true};
  fixturePayloads.set(id,await vaultEncrypt(fileKey,plain,`part:${id}:0:${plain.length}`));
  fixtureThumbs.set(id,await vaultEncrypt(fileKey,b64Bytes(data.image),'thumb:'+id));
  vaultNames.set(id,meta);vaultMeta.items.push(item);
  items.push({name,path:vaultFolderPath(vaultSessionId)+'/'+id,type,size:plain.length,modified:1,directory:false,encrypted_vault_item:true,vault_item_id:id,vault_id:vaultSessionId});
 }
 request=async (url,options={})=>{
  const match=String(url).match(/^\/api\/v2\/vault\/items\/([^/]+)(\/thumbnail)?$/);
  if(!match)return fixtureOriginalRequest(url,options);
  const [,id,thumb]=match;
  if(options.method==='PUT'){fixtureThumbs.set(id,options.body);return new Response('{}')}
  fixtureGets.set(id+(thumb||''),(fixtureGets.get(id+(thumb||''))||0)+1);
  await new Promise((resolve,reject)=>{const timer=setTimeout(resolve,thumb?20:fixtureDelay);options.signal?.addEventListener('abort',()=>{clearTimeout(timer);reject(new DOMException('Aborted','AbortError'))},{once:true})});
  if(options.signal?.aborted)throw new DOMException('Aborted','AbortError');
  if(thumb&&id===items[0].vault_item_id&&fixtureFailures-->0)throw Error('synthetic temporary connection loss');
  return new Response((thumb?fixtureThumbs:fixturePayloads).get(id),{headers:{'Content-Type':'application/octet-stream'}});
 };
 renderFiles();await loadVaultListThumbnails();
}'''

def main():
    p=argparse.ArgumentParser();p.add_argument('--output',type=Path,required=True);p.add_argument('--baseline',action='store_true');p.add_argument('--web',type=Path);p.add_argument('--width',type=int);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
    web=(a.web or Path(__file__).resolve().parents[1]/'web').resolve();checks=[];errors=[]
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self,*args):pass
        def do_GET(self):
            path=urllib.parse.urlsplit(self.path).path
            target=(web/('index.html' if path=='/' else path.removeprefix('/assets/'))).resolve()
            ok=target.is_relative_to(web) and target.is_file()
            data=target.read_bytes() if ok else b'{}'
            self.send_response(200 if ok else 403);self.send_header('Content-Type',mimetypes.guess_type(target.name)[0] or 'application/octet-stream');self.send_header('Content-Length',str(len(data)));self.end_headers()
            with contextlib.suppress(BrokenPipeError):self.wfile.write(data)
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start();base=f'http://127.0.0.1:{server.server_port}'
    with tempfile.TemporaryDirectory(dir=a.output) as tmp:
        movie=Path(tmp)/'fixture.webm'
        subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-f','lavfi','-i','testsrc2=size=160x90:rate=12','-t','4','-c:v','libvpx','-threads','1','-an',str(movie)],check=True)
        data={'video':base64.b64encode(movie.read_bytes()).decode(),'image':base64.b64encode(png(64,48)).decode()}
        with sync_playwright() as pw:
            browser=pw.chromium.launch(executable_path='/snap/bin/chromium',args=['--disable-dev-shm-usage','--no-proxy-server'])
            for width,height,touch in [(1440,900,False),(390,844,True),(844,390,True)]:
                if a.width and a.width!=width:continue
                ctx=browser.new_context(viewport={'width':width,'height':height},has_touch=touch,is_mobile=touch,service_workers='block',locale='ko-KR')
                page=ctx.new_page();page.set_default_timeout(6000);case=[];page.on('pageerror',lambda e:case.append(str(e)))
                page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(base+'/') else r.abort())
                def check(name,value,detail=None):
                    checks.append({'name':f'{width} {name}','passed':bool(value),'detail':detail})
                    if not value:print('FAIL',width,name,detail,flush=True)
                def ready():page.wait_for_function("!!viewerPlayer && viewerPlayer.media.readyState>=2")
                try:
                    page.goto(base,wait_until='domcontentloaded');page.wait_for_function("typeof renderFiles==='function'&&!!window.ShNASUIDetails");page.wait_for_timeout(400);page.evaluate(SETUP,ROWS)
                    page.evaluate("setTheme('dark')")
                    if not touch:
                        page.locator('#viewToggle').hover();page.wait_for_timeout(450)
                        page.screenshot(path=str(a.output/f'{width}-tooltip.png'))
                        result=page.evaluate('''()=>{const tip=document.querySelector('#shnasTooltip');if(!tip||!tip.getClientRects().length)return false;const r=tip.getBoundingClientRect();return [...[.15,.5,.85]].every(v=>document.elementFromPoint(r.left+r.width*v,r.bottom-3)===tip)&&r.bottom<innerHeight&&r.left>=8&&r.right<=innerWidth-8}''')
                        check('tooltip text paints above list header',result)
                        page.keyboard.press('Escape');check('escape dismisses tooltip',page.locator('#shnasTooltip:visible').count()==0)
                    page.locator('.design-density summary').click();page.wait_for_timeout(200)
                    geometry=page.locator('.density button').evaluate_all('es=>es.map(e=>{const r=e.getBoundingClientRect(),hit=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2);return {visible:e.contains(hit),rect:{x:r.x,y:r.y,w:r.width,h:r.height},hit:hit?.outerHTML.slice(0,180),open:e.closest("details").open,popover:e.closest(".density").matches(":popover-open")}})');check('density menu paints above list header',all(e['visible'] for e in geometry),geometry)
                    page.screenshot(path=str(a.output/f'{width}-density.png'))
                    page.keyboard.press('Escape')
                    for theme in ['light','dark']:
                        page.evaluate('theme=>setTheme(theme)',theme)
                        page.keyboard.press('Tab');page.locator('#viewToggle').focus();page.wait_for_timeout(150)
                        check(theme+' keyboard tooltip is visible',page.locator('#shnasTooltip:visible').count()==1)
                        page.keyboard.press('Escape')
                        page.evaluate("modal('<h2 id=\"modalTitle\">Fixture</h2><button id=\"fixtureTip\" data-tip=\"This is a long tooltip used to verify wrapping, placement and visibility above a modal dialog.\">Tooltip</button>')")
                        page.keyboard.press('Tab');page.locator('#fixtureTip').focus();page.wait_for_timeout(150)
                        check(theme+' modal tooltip stays above dialog and within viewport',page.evaluate("(()=>{const t=document.querySelector('#shnasTooltip');if(!t||t.hidden)return false;const r=t.getBoundingClientRect();return document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)===t&&r.x>=8&&r.right<=innerWidth-8&&r.y>=8&&r.bottom<=innerHeight-8})()"))
                        page.keyboard.press('Escape');page.evaluate("document.querySelector('#modal').close()")
                    page.evaluate(FIXTURE,data);page.wait_for_timeout(2200)
                    check('temporary thumbnail failure retries without refresh',page.evaluate('vaultThumbnailUrls.has(items[0].vault_item_id)'),page.evaluate('Object.fromEntries(fixtureGets)'))
                    check('decrypted thumbnail decodes',page.locator('[data-vault-list-thumb] img').evaluate_all('es=>es.length===4&&es.every(e=>e.complete&&e.naturalWidth>0)'))
                    page.evaluate("""async()=>{
                     clearVaultThumbnailUrls();
                     const corrupt=vaultMeta.items[3],meta=vaultNames.get(corrupt.id),key=await vaultItemKey(corrupt,meta);
                     fixtureThumbs.set(corrupt.id,await vaultEncrypt(key,new TextEncoder().encode('not an image'),'thumb:'+corrupt.id));
                     const legacy=vaultMeta.items[2];fixtureThumbs.set(legacy.id,await vaultEncrypt(vaultKey,await vaultDecrypt(await vaultItemKey(legacy,vaultNames.get(legacy.id)),fixtureThumbs.get(legacy.id),'thumb:'+legacy.id),'thumb:'+legacy.id));
                     await loadVaultListThumbnails();
                    }""")
                    page.wait_for_function('vaultThumbnailUrls.size===4');page.wait_for_timeout(100)
                    check('invalid stored thumbnail is regenerated from encrypted original',page.evaluate("fixtureGets.get(items[3].vault_item_id)===1&&vaultThumbnailUrls.has(items[3].vault_item_id)"))
                    check('legacy thumbnail migrates to per-file encryption',page.evaluate("async()=>{const item=vaultMeta.items[2];try{return (await vaultDecrypt(await vaultItemKey(item,vaultNames.get(item.id)),fixtureThumbs.get(item.id),'thumb:'+item.id)).length>0}catch{return false}}"))
                    page.evaluate('openVaultListItem(items[0])');ready();page.wait_for_timeout(150)
                    page.evaluate('viewerPlayer.media.muted=true;viewerPlayer.media.playbackRate=1.5;viewerPlayer.media.loop=true;viewerPlayer.media.play()')
                    page.evaluate('window.fixtureNavigation=ShNASMediaNavigation.navigate(1)');ready();page.wait_for_timeout(650)
                    result=page.evaluate('''async()=>({success:await fixtureNavigation,name:document.querySelector('#viewerTitle').textContent,playing:!!viewerPlayer&&!viewerPlayer.media.paused,rate:viewerPlayer?.media.playbackRate,repeat:viewerPlayer?.media.loop})''')
                    check('secure next finishes and preserves playback',result['success'] and result['name']=='b.webm' and result['playing'] and result['rate']==1.5,result)
                    page.evaluate('window.fixtureNavigation=ShNASMediaNavigation.navigate(-1)');page.wait_for_timeout(650)
                    check('secure previous works after next',page.evaluate('async()=>await fixtureNavigation && viewerPath===items[0].path'));check('previous decrypted media is released',page.evaluate('vaultViewerUrls.size===1'))
                    page.keyboard.press(']');page.wait_for_function('viewerPath===items[1].path&&!!viewerPlayer');check('keyboard opens the next secure video',page.evaluate('viewerPath===items[1].path'));page.evaluate('closeViewer();openVaultListItem(items[2])');page.wait_for_function('!!viewerImage');page.evaluate('stepViewer(1)');page.wait_for_function('viewerPath===items[3].path && !!viewerImage');check('secure images next and decode',page.evaluate('viewerImage.image.complete&&viewerImage.image.naturalWidth>0'))
                    page.evaluate('closeViewer();gallery=true;items.reverse();loadVaultGallery()');page.wait_for_timeout(200)
                    page.evaluate('openVaultListItem(vaultGalleryVirtualState.rows[0])');page.wait_for_function('!!viewerImage')
                    check('gallery neighbours match visible card order',page.evaluate('viewerNeighbours().rows.map(x=>x.path).join()===vaultGalleryVirtualState.rows.map(x=>x.path).join()'))
                    page.evaluate('closeViewer();clearVaultViewerUrls();gallery=false;items.reverse();openVaultListItem(items[0])');ready()
                    page.evaluate('fixtureDelay=700;window.fixtureNavigation=ShNASMediaNavigation.navigate(1);setTimeout(()=>lockVault(false),40)');page.wait_for_timeout(1000)
                    result=page.evaluate('async()=>({result:await fixtureNavigation,locked:!vaultKey,urls:vaultViewerUrls.size,thumbs:vaultThumbnailUrls.size,hidden:document.querySelector("#viewer").classList.contains("hidden")})');check('locking cancels pending next and clears plaintext',not result['result'] and result['locked'] and result['urls']==0 and result['thumbs']==0 and result['hidden'],result)
                except Exception as e:check('scenario completes',False,str(e))
                check('no unhandled script errors',not case,case);errors.extend(case);ctx.close()
            browser.close()
    server.shutdown()
    report={'passed':all(c['passed'] for c in checks) and not errors,'checks':checks,'count':len(checks),'errors':errors,'source_sha256':{f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in web.iterdir() if f.name in ['index.html','sw.js','app-ui-r217.js','ui-design-r220.css','ui-design-r220.js','media-navigation-r215.js','media-focus-r213.js','ui-overlays-r221.js']}}
    (a.output/'report.json').write_text(json.dumps(report,indent=2));print(json.dumps({'passed':report['passed'],'count':report['count']}))
    if not report['passed'] and not a.baseline:raise SystemExit(1)
if __name__=='__main__':main()
