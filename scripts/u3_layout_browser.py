# U3 layout sweep: off-screen controls, clipped text, overlapping controls and small touch targets
# on core screens at 1440px and 390px. Same login inputs as u4_axe_browser.py.
import hmac,hashlib,struct,time,base64,json
from pathlib import Path
from playwright.sync_api import sync_playwright
B='http://127.0.0.1:18084'
env=dict(l.split('=',1) for l in Path('/tmp/f1.env').read_text().splitlines() if '=' in l)
sec=Path('/tmp/f1.totp').read_text().strip()
def code():
  s=base64.b32decode(sec+'='*((8-len(sec)%8)%8));h=hmac.new(s,struct.pack('>Q',int(time.time())//30),hashlib.sha1).digest();o=h[-1]&15
  return '%06d'%((struct.unpack('>I',h[o:o+4])[0]&0x7fffffff)%1000000)
AUDIT=r"""(()=>{
const vis=e=>{const s=getComputedStyle(e);if(s.visibility==='hidden'||s.display==='none'||+s.opacity===0)return false;const r=e.getBoundingClientRect();return r.width>1&&r.height>1};
const name=e=>(e.id?'#'+e.id:e.tagName.toLowerCase()+(e.className&&typeof e.className==='string'?'.'+e.className.trim().split(/\s+/).slice(0,2).join('.'):''))+' "'+(e.textContent||e.getAttribute('aria-label')||'').trim().slice(0,24)+'"';
const out={offscreen:[],clipped:[],overlap:[],small:[]};const W=innerWidth;
const fixed=e=>{for(let p=e;p;p=p.parentElement){const s=getComputedStyle(p).position;if(s==='fixed'||s==='sticky')return true}return false};const ctrls=[...document.querySelectorAll('button,a[href],input:not([type=hidden]),select,summary,[role=button],label')].filter(e=>vis(e)&&!e.closest('[aria-hidden=true],.hidden,[hidden]')&&!e.matches('.skip-link'));
for(const e of ctrls){const r=e.getBoundingClientRect();if(r.right>W+1||r.left<-1){let p=e.parentElement,sc=false;while(p){const s=getComputedStyle(p);if(/(auto|scroll)/.test(s.overflowX)&&p.scrollWidth>p.clientWidth){sc=true;break}p=p.parentElement}if(!sc)out.offscreen.push(name(e)+' '+Math.round(r.left)+'..'+Math.round(r.right))}
 const hit=e.closest('label')||e.labels?.[0]||e;const hr=hit.getBoundingClientRect();if(W<600&&(Math.max(hr.height,r.height)<32||Math.max(hr.width,r.width)<24)&&e.tagName!=='LABEL'&&e.tagName!=='A')out.small.push(name(e)+' '+Math.round(r.width)+'x'+Math.round(r.height))}
for(const e of document.querySelectorAll('body *')){if(!vis(e)||e.closest('.hidden,[hidden],svg'))continue;if(!e.childNodes.length||![...e.childNodes].some(n=>n.nodeType===3&&n.textContent.trim()))continue;const s=getComputedStyle(e);
 if(e.scrollWidth>e.clientWidth+2&&s.overflowX!=='visible'&&s.textOverflow!=='ellipsis'&&!/(auto|scroll)/.test(s.overflowX))out.clipped.push(name(e)+' w'+e.clientWidth+'/'+e.scrollWidth);
 if(e.scrollHeight>e.clientHeight+3&&s.overflowY==='hidden'&&!s.webkitLineClamp?.match(/\d/)&&s.textOverflow!=='ellipsis')out.clipped.push(name(e)+' h'+e.clientHeight+'/'+e.scrollHeight)}
const c2=ctrls.filter(e=>!e.closest('#rail')||W>=600);
for(let i=0;i<c2.length;i++)for(let j=i+1;j<c2.length;j++){const a=c2[i],b=c2[j];if(a.contains(b)||b.contains(a)||fixed(a)!==fixed(b)||a.parentElement===b.parentElement&&(a.tagName==='INPUT'||b.tagName==='INPUT'))continue;const r=a.getBoundingClientRect(),q=b.getBoundingClientRect();const x=Math.min(r.right,q.right)-Math.max(r.left,q.left),y=Math.min(r.bottom,q.bottom)-Math.max(r.top,q.top);if(x>3&&y>3){const t=document.elementFromPoint((Math.max(r.left,q.left)+Math.min(r.right,q.right))/2,(Math.max(r.top,q.top)+Math.min(r.bottom,q.bottom))/2);if(t&&(a.contains(t)||b.contains(t)))out.overlap.push(name(a)+' X '+name(b))}}
for(const k in out)out[k]=[...new Set(out[k])].slice(0,15);return out})()"""
res={}
with sync_playwright() as p:
  br=p.chromium.launch()
  for w,h in ((1440,900),(390,844)):
    ctx=br.new_context(viewport={'width':w,'height':h},locale='ko-KR',bypass_csp=True);pg=ctx.new_page()
    pg.goto(B+'/');pg.wait_for_timeout(2500);res[f'{w}-login']=pg.evaluate(AUDIT)
    time.sleep(31-time.time()%30)
    pg.request.post(B+'/api/v2/login',data={'username':env['NAS_USER'],'password':env['NAS_PASSWORD'],'totp_code':code()},headers={'Origin':B})
    pg.goto(B+'/');pg.wait_for_timeout(3500)
    pg.evaluate("document.querySelector('#setupChecklist')?.open&&document.querySelector('#setupChecklist').close()")
    for page in ('files','settings','admin','appcenter','trash','calendar','contacts'):
      pg.evaluate(f"document.querySelector('#rail [data-page={page}]')?.click()");pg.wait_for_timeout(2500)
      pg.evaluate("scrollTo(0,0)")
      res[f'{w}-{page}']=pg.evaluate(AUDIT);pg.screenshot(path=f'/tmp/u3_{w}_{page}.png',full_page=False)
      print(w,page,{k:len(v) for k,v in res[f'{w}-{page}'].items()},flush=True)
    ctx.close()
  br.close()
Path('/tmp/u3.json').write_text(json.dumps(res,ensure_ascii=False,indent=1))
bad={k:v for k,v in res.items() if any(v.values())}
print('FAIL' if bad else 'PASS',json.dumps(bad,ensure_ascii=False));print('DONE')
