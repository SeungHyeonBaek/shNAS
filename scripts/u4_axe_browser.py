# U4 axe-core WCAG 2.1 A/AA scan of core screens at 1440px and 390px.
# Needs Playwright, /tmp/axe.min.js (axe-core 4.10.2), /tmp/f1.env (NAS_USER, NAS_PASSWORD) and /tmp/f1.totp. Server: B below.
import hmac,hashlib,struct,time,base64,json
from pathlib import Path
from playwright.sync_api import sync_playwright
B='http://127.0.0.1:18084'
env=dict(l.split('=',1) for l in Path('/tmp/f1.env').read_text().splitlines() if '=' in l)
sec=Path('/tmp/f1.totp').read_text().strip()
AXE=Path('/tmp/axe.min.js').read_text()
def code():
  s=base64.b32decode(sec+'='*((8-len(sec)%8)%8));h=hmac.new(s,struct.pack('>Q',int(time.time())//30),hashlib.sha1).digest();o=h[-1]&15
  return '%06d'%((struct.unpack('>I',h[o:o+4])[0]&0x7fffffff)%1000000)
def axe(pg,name,out):
  if not pg.evaluate("!!window.axe"):pg.evaluate(AXE)
  res=pg.evaluate("axe.run(document,{runOnly:{type:'tag',values:['wcag2a','wcag2aa','wcag21a','wcag21aa']},resultTypes:['violations']}).then(r=>r.violations.map(v=>({id:v.id,impact:v.impact,help:v.help,n:v.nodes.length,nodes:v.nodes.slice(0,6).map(n=>({t:n.target.join(' '),s:n.failureSummary.slice(0,220),h:n.html.slice(0,160)}))})))")
  out[name]=res;print(name,sum(v['n'] for v in res),[(v['id'],v['n']) for v in res],flush=True)
out={}
with sync_playwright() as p:
  br=p.chromium.launch()
  for w,h in ((1440,900),(390,844)):
    ctx=br.new_context(viewport={'width':w,'height':h},locale='ko-KR',bypass_csp=True);pg=ctx.new_page()
    pg.goto(B+'/');pg.wait_for_timeout(2500);axe(pg,f'{w}-login',out)
    time.sleep(31-time.time()%30)
    pg.request.post(B+'/api/v2/login',data={'username':env['NAS_USER'],'password':env['NAS_PASSWORD'],'totp_code':code()},headers={'Origin':B})
    pg.evaluate("localStorage.setItem('shnas.setup.muted.'+'x','1')")
    pg.goto(B+'/');pg.wait_for_timeout(3500)
    pg.evaluate("document.querySelector('#setupChecklist')?.open&&document.querySelector('#setupChecklist').close()")
    axe(pg,f'{w}-files',out)
    pg.evaluate("window.shnasOpenSetupChecklist&&shnasOpenSetupChecklist()");pg.wait_for_timeout(1500);axe(pg,f'{w}-setup',out);pg.keyboard.press('Escape')
    for page in ('settings','admin','appcenter','trash','calendar','contacts'):
      pg.evaluate(f"document.querySelector('#rail [data-page={page}]')?.click()");pg.wait_for_timeout(2500);axe(pg,f'{w}-{page}',out)
    pg.evaluate("document.querySelector('#rail [data-page=files]')?.click()");pg.wait_for_timeout(1500)
    pg.keyboard.press('Control+k');pg.wait_for_timeout(600);axe(pg,f'{w}-palette',out);pg.keyboard.press('Escape')
    ctx.close()
  br.close()
Path('/tmp/axe.json').write_text(json.dumps(out,ensure_ascii=False,indent=1))
print('DONE')
