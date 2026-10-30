#!/usr/bin/env python3
"""Update channels and staged rollout: signed feeds, bucket stability, admin commands.
Uses a throwaway Ed25519 key and a temporary feed directory; no network."""
import base64,json,os,subprocess,sys,tempfile,time
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
import official_update as ou
checks=[]
def check(name,ok):checks.append({'name':name,'passed':bool(ok)});print(('PASS ' if ok else 'FAIL ')+name)
def raises(fn):
 try:fn()
 except (ValueError,SystemExit,subprocess.CalledProcessError):return True
 return False
with tempfile.TemporaryDirectory() as tmp:
 t=Path(tmp);key=t/'k.pem';pub=t/'p.pem';web=t/'web';web.mkdir();state=t/'state';state.mkdir()
 subprocess.run(['openssl','genpkey','-algorithm','ed25519','-out',str(key)],check=True,capture_output=True)
 subprocess.run(['openssl','pkey','-in',str(key),'-pubout','-out',str(pub)],check=True,capture_output=True)
 ou.KEY=pub;ou.verify.__defaults__=(pub,)
 def sign(m):
  raw=json.dumps(m,sort_keys=True,separators=(',',':')).encode();(t/'raw').write_bytes(raw)
  sig=subprocess.check_output(['openssl','pkeyutl','-sign','-inkey',str(key),'-rawin','-in',str(t/'raw')])
  return {'signed':base64.b64encode(raw).decode(),'signature':sig.hex()}
 def man(seq,channel='stable',rollout=None):
  m={'format':1,'channel':channel,'sequence':seq,'version':'r'+str(seq),'published':int(time.time()),'expires':int(time.time())+86400,'notes':[],
     'server':{'architecture':'arm64','image_id':'sha256:'+'a'*64,'image_tag':'shnas-rust:r'+str(seq),'compatible_from':[],'backend_sha256':'b'*64,'migration':'none'},'android':{'version':'1','version_code':1},'artifacts':{}}
  if rollout is not None:m['rollout']=rollout
  return m
 check('legacy stable manifest without rollout verifies',ou.verify(sign(man(10))).get('rollout',100)==100)
 check('beta manifest verifies',ou.verify(sign(man(11,'beta',20)))['channel']=='beta')
 check('unknown channel rejected',raises(lambda:ou.verify(sign(man(11,'nightly')))))
 check('rollout 0 rejected',raises(lambda:ou.verify(sign(man(11,rollout=0)))))
 check('rollout above 100 rejected',raises(lambda:ou.verify(sign(man(11,rollout=101)))))
 env=sign(man(11,'beta',50));raw=json.loads(base64.b64decode(env['signed']));raw['rollout']=100
 env['signed']=base64.b64encode(json.dumps(raw,sort_keys=True,separators=(',',':')).encode()).decode()
 check('editing rollout breaks the signature',raises(lambda:ou.verify(env)))
 check('feed URL only for known channels',ou.channel_url('beta').endswith('/updates/beta.json') and raises(lambda:ou.channel_url('../x')))
 # beta follows the newest of beta and stable
 feeds={'stable':man(12),'beta':man(11,'beta')}
 ou.fetch_channel=lambda name:feeds[name]
 check('beta NAS takes newer stable fix',ou.fetch('beta')['sequence']==12)
 feeds['beta']=man(13,'beta')
 check('beta NAS takes newer beta',ou.fetch('beta')['sequence']==13)
 check('stable NAS ignores beta',ou.fetch('stable')['sequence']==12)
 def no_beta(name):
  if name=='beta':raise ou.urllib.error.HTTPError('u',404,'nf',None,None)
  return feeds[name]
 ou.fetch_channel=no_beta
 check('beta NAS falls back to stable when beta.json is missing',ou.fetch('beta')['sequence']==12)
 ou.fetch_channel=lambda name:feeds[name]
 # install id and buckets
 check('no install id before first apply',ou.install_id(state) is None)
 iid=ou.install_id(state,create=True)
 check('install id is stable',ou.install_id(state,create=True)==iid and len(iid)==32)
 check('install id file is private',(state/'install-id').stat().st_mode&0o777==0o600)
 ids=[os.urandom(16).hex() for _ in range(4000)]
 share=sum(ou.eligible(man(20,rollout=25),i) for i in ids)/len(ids)
 check('25 percent rollout offers about a quarter of installs (%.3f)'%share,0.22<share<0.28)
 grow=all(ou.eligible(man(20,rollout=60),i) for i in ids if ou.eligible(man(20,rollout=25),i))
 check('widening a rollout keeps everyone already offered',grow)
 check('100% rollout offers installs without an id',ou.eligible(man(20),None))
 check('partial rollout needs an id',not ou.eligible(man(20,rollout=99),None))
 a=sum(ou.eligible(man(20,rollout=10),i) for i in ids);both=sum(ou.eligible(man(20,rollout=10),i) and ou.eligible(man(21,rollout=10),i) for i in ids)
 check('each release picks a different early group',both<a*0.5)
 # channel selection
 check('default channel is stable',ou.selected_channel(state)=='stable')
 (state/'channel').write_text('beta\n')
 check('saved channel is used',ou.selected_channel(state)=='beta' and ou.selected_channel(state,'stable')=='stable')
 (state/'channel').write_text('evil\n')
 check('invalid saved channel falls back to stable',ou.selected_channel(state)=='stable')
 # release_admin rollout / promote
 os.environ['SHNAS_UPDATES_ROOT']=str(web);os.environ['SHNAS_RELEASE_KEY']=str(key)
 import release_admin as ra
 for seq,ch,ro in [(30,'stable',None),(31,'beta',10)]:
  data=json.dumps(sign(man(seq,ch,ro))).encode();(web/('r%d.json'%seq)).write_bytes(data);(web/(ch+'.json')).write_bytes(data)
 class A:pass
 x=A();x.channel='beta';x.percent=50;x.allow_shrink=False;ra.cmd_rollout(x)
 b=ou.verify(json.loads((web/'beta.json').read_text()))
 check('admin widens beta rollout and re-signs',b['rollout']==50 and b['sequence']==31)
 x.percent=20
 check('admin refuses to shrink without flag',raises(lambda:ra.cmd_rollout(x)))
 y=A();y.rollout=10;y.days=30;ra.cmd_promote(y)
 s=ou.verify(json.loads((web/'stable.json').read_text()))
 check('promote moves beta to stable with a fresh rollout',s['channel']=='stable' and s['sequence']==31 and s['rollout']==10)
 check('promote refuses when beta is not newer',raises(lambda:ra.cmd_promote(y)))
res={'kind':'update-channels','passed':all(c['passed'] for c in checks),'count':len(checks)}
print(json.dumps(res));sys.exit(0 if res['passed'] else 1)

