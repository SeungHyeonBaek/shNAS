#!/usr/bin/env python3
"""shnas.cloud 중앙 업데이트 서버 운영 도구.

릴리스 목록·상태 확인, 서명 갱신, 배포 철회, 오래된 파일 정리를 한 곳에서 한다.
새 릴리스 게시는 official_update.py publish를 쓴다. 서명 키가 필요한 명령은 root로 실행한다.
"""
from __future__ import annotations
import argparse,base64,collections,datetime,glob,gzip,json,os,re,sys,tempfile,time
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
import official_update as ou

WEB=Path(os.environ.get('SHNAS_UPDATES_ROOT','/var/www/shnas-updates'))
KEY=Path(os.environ.get('SHNAS_RELEASE_KEY','/etc/shnas/releases/official-ed25519.key'))
LOGS='/var/log/nginx/access.log*'
DAY=86400

def load(path):return json.loads(path.read_text())
def manifest(path):return ou.verify(load(path))
def unsigned(path):return json.loads(base64.b64decode(load(path)['signed']))
def releases():
 out=[]
 for p in sorted(WEB.glob('r*.json')):
  try:out.append((unsigned(p)['sequence'],p))
  except (ValueError,KeyError):print('경고: 읽을 수 없는 릴리스 파일',p.name,file=sys.stderr)
 return sorted(out)
def when(ts):return datetime.datetime.fromtimestamp(ts).strftime('%Y-%m-%d %H:%M')
def sign(m):
 if not os.access(KEY,os.R_OK):raise SystemExit('서명 키를 읽을 수 없습니다: '+str(KEY)+' (sudo로 실행하세요)')
 raw=json.dumps(m,sort_keys=True,separators=(',',':'),ensure_ascii=False).encode()
 with tempfile.TemporaryDirectory() as tmp:
  p=Path(tmp)/'payload';p.write_bytes(raw)
  sig=ou.run(['openssl','pkeyutl','-sign','-inkey',str(KEY),'-rawin','-in',str(p)])
 env={'signed':base64.b64encode(raw).decode(),'signature':sig.hex()};ou.verify(env)
 return json.dumps(env,indent=2).encode()+b'\n'
def channel_seq(channel='stable'):
 try:return unsigned(WEB/(channel+'.json'))['sequence']
 except FileNotFoundError:return None
def stable_seq():return channel_seq('stable')

def checks(days):
 """stable.json 조회 수와 서로 다른 IP 수(날짜별). IP는 출력하지 않는다."""
 since=time.time()-days*DAY;per=collections.defaultdict(set);hits=collections.Counter()
 pat=re.compile(r'^(\S+) \S+ \S+ \[([^\]]+)\] "(?:GET|HEAD) /updates/stable\.json')
 for f in glob.glob(LOGS):
  try:fh=gzip.open(f,'rt',errors='replace') if f.endswith('.gz') else open(f,errors='replace')
  except PermissionError:return None
  with fh:
   for line in fh:
    m=pat.match(line)
    if not m:continue
    t=datetime.datetime.strptime(m[2],'%d/%b/%Y:%H:%M:%S %z')
    if t.timestamp()<since:continue
    d=t.strftime('%m-%d');per[d].add(m[1]);hits[d]+=1
 return [(d,hits[d],len(per[d])) for d in sorted(per)]

def cmd_status(a):
 for ch in ('beta',):
  if (WEB/(ch+'.json')).is_file():
   b=manifest(WEB/(ch+'.json'));print(f"{ch}: {b['version']} (순번 {b['sequence']}, 대상 {b.get('rollout',100)}%, 만료 {when(b['expires'])})")
 m=manifest(WEB/'stable.json');left=(m['expires']-time.time())/DAY
 print(f"배포 중: {m['version']} (순번 {m['sequence']}, {m['server']['architecture']}, 대상 {m.get('rollout',100)}%)")
 print(f"게시 {when(m['published'])}, 서명 만료 {when(m['expires'])} ({left:.0f}일 남음)")
 if left<21:print('  → 만료가 가깝습니다: sudo python3 scripts/release_admin.py renew')
 print(f"서버 이미지 {m['server']['image_tag']}, 안드로이드 {m['android']['version']} ({m['android']['version_code']})")
 for n,x in m['artifacts'].items():print(f"  {n:20} {x['bytes']/1024**2:9.1f} MiB")
 total=sum(p.stat().st_size for p in WEB.rglob('*') if p.is_file())
 print(f"보관 릴리스 {len(releases())}개, 저장 용량 {total/1024**2:.0f} MiB")
 c=checks(a.days)
 if c is None:print('업데이트 확인 통계: 로그를 읽으려면 sudo로 실행하세요')
 else:
  print(f'최근 {a.days}일 업데이트 확인 (날짜 / 요청 / 서로 다른 IP)')
  for d,h,u in c or [('-',0,0)]:print(f'  {d}  {h:5}  {u:4}')

def cmd_list(a):
 cur=stable_seq();beta=channel_seq('beta')
 for seq,p in releases():
  m=unsigned(p);mark='*' if seq==cur else ('b' if seq==beta else ' ')
  print(f"{mark} {m['version']:6} 순번 {seq:4}  게시 {when(m['published'])}  만료 {when(m['expires'])}  {m['server']['image_tag']}")
 print('* = 현재 stable, b = 현재 beta')

def cmd_renew(a):
 if not 1<=a.days<=95:raise SystemExit('--days는 1~95 사이여야 합니다')
 m=unsigned(WEB/'stable.json');m['expires']=int(time.time())+a.days*DAY
 data=sign(m);ou.atomic(WEB/(m['version']+'.json'),data,0o644);ou.atomic(WEB/'stable.json',data,0o644)
 print(f"{m['version']} 서명을 갱신했습니다. 새 만료 {when(m['expires'])}")

def cmd_rollout(a):
 # Widen a staged rollout. Each NAS keeps its bucket, so raising the
 # percentage only adds installs; it never revokes an offer already made.
 path=WEB/(a.channel+'.json');m=unsigned(path);old=m.get('rollout',100)
 if not 1<=a.percent<=100:raise SystemExit('비율은 1~100이어야 합니다')
 if a.percent<old and not a.allow_shrink:raise SystemExit(f'현재 {old}%보다 줄이려면 --allow-shrink가 필요합니다 (이미 받은 NAS는 그대로)')
 m['rollout']=a.percent;data=sign(m);ou.atomic(WEB/(m['version']+'.json'),data,0o644);ou.atomic(path,data,0o644)
 print(f"{a.channel} {m['version']} 배포 대상을 {old}% → {a.percent}%로 바꿨습니다")

def cmd_promote(a):
 # Beta → stable once the beta has been observed. Reuses the signed artifacts.
 m=unsigned(WEB/'beta.json');cur=stable_seq()
 if cur is not None and m['sequence']<=cur:raise SystemExit('beta가 현재 stable보다 새롭지 않습니다')
 m['channel']='stable';m['rollout']=a.rollout;m['expires']=int(time.time())+a.days*DAY;data=sign(m)
 ou.atomic(WEB/(m['version']+'.json'),data,0o644);ou.atomic(WEB/'stable.json',data,0o644)
 print(f"{m['version']}를 stable로 올렸습니다 (대상 {a.rollout}%)")

def cmd_withdraw(a):
 target=WEB/(a.to+'.json')
 if not target.is_file():raise SystemExit('릴리스가 없습니다: '+a.to)
 cur=stable_seq();m=unsigned(target)
 if cur is not None and m['sequence']>=cur:raise SystemExit('현재 stable보다 이전 릴리스만 지정할 수 있습니다')
 m['expires']=int(time.time())+a.days*DAY;data=sign(m)
 ou.atomic(target,data,0o644);ou.atomic(WEB/'stable.json',data,0o644)
 print(f"stable을 {m['version']}로 되돌렸습니다. 이미 새 버전을 설치한 NAS는 그대로이고, 아직 받지 않은 NAS는 새 버전을 받지 않습니다.")

def cmd_prune(a):
 keep=releases()[-a.keep:];cur={stable_seq(),channel_seq('beta')}
 keep_paths={p for _,p in keep}|{p for s,p in releases() if s in cur}
 used={Path(x['url']).name for p in keep_paths for x in unsigned(p)['artifacts'].values()}
 drop=[p for _,p in releases() if p not in keep_paths]+[p for p in (WEB/'artifacts').iterdir() if p.is_file() and p.name not in used]
 if not drop:print('정리할 파일이 없습니다');return
 for p in drop:print(('삭제 ' if a.yes else '삭제 예정 ')+str(p.relative_to(WEB))+f' ({p.stat().st_size/1024**2:.1f} MiB)')
 if not a.yes:print('실제로 지우려면 --yes를 붙이세요');return
 for p in drop:p.unlink()

def main():
 p=argparse.ArgumentParser(description=__doc__,formatter_class=argparse.RawDescriptionHelpFormatter);s=p.add_subparsers(dest='cmd',required=True)
 x=s.add_parser('status',help='현재 배포 상태와 업데이트 확인 통계');x.add_argument('--days',type=int,default=7);x.set_defaults(f=cmd_status)
 s.add_parser('list',help='보관 중인 릴리스 목록').set_defaults(f=cmd_list)
 x=s.add_parser('renew',help='현재 stable 서명 만료 연장');x.add_argument('--days',type=int,default=90);x.set_defaults(f=cmd_renew)
 x=s.add_parser('withdraw',help='문제 있는 릴리스를 내리고 이전 릴리스로 stable 되돌리기');x.add_argument('--to',required=True,help='예: r222');x.add_argument('--days',type=int,default=90);x.set_defaults(f=cmd_withdraw)
 x=s.add_parser('rollout',help='단계적 배포 비율 조정');x.add_argument('percent',type=int);x.add_argument('--channel',choices=ou.CHANNELS,default='stable');x.add_argument('--allow-shrink',action='store_true');x.set_defaults(f=cmd_rollout)
 x=s.add_parser('promote',help='현재 beta를 stable로 올리기');x.add_argument('--rollout',type=int,default=10);x.add_argument('--days',type=int,default=90);x.set_defaults(f=cmd_promote)
 x=s.add_parser('prune',help='오래된 릴리스와 쓰지 않는 파일 정리');x.add_argument('--keep',type=int,default=3);x.add_argument('--yes',action='store_true');x.set_defaults(f=cmd_prune)
 a=p.parse_args()
 try:a.f(a)
 except (ValueError,OSError) as e:raise SystemExit('오류: '+str(e))
if __name__=='__main__':main()
