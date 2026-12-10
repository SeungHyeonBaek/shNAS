#!/usr/bin/env python3
"""App-center trust invariants with temporary state only; no Docker mutation."""
import argparse,asyncio,json,tempfile,os
from pathlib import Path
from app_center import Engine,Failure,canonical,clean_directory

def main():
 p=argparse.ArgumentParser();p.add_argument('--output',required=True,type=Path);a=p.parse_args();a.output.parent.mkdir(parents=True,exist_ok=True);checks=[];source=Path(__file__).resolve().parents[1]
 def check(name,value):checks.append({'name':name,'passed':bool(value)})
 with tempfile.TemporaryDirectory(dir=a.output.parent) as td:
  root=Path(td);cfg={'state_root':str(root/'state'),'library_root':str(root/'library'),'catalog':str(source/'scripts/fixtures/app_center_test_catalog.json')};engine=Engine(cfg);app=engine.apps['memos'];opts={'internet':False,'library':False}
  engine.db.execute("INSERT INTO installs(id,state,revision,recipe,options,updated) VALUES(?,'stopped',1,?,?,0)",('memos',canonical(app),canonical(opts)));engine.db.commit();app['available']=False
  check('withdrawn app still stoppable',engine.plan('memos','stop')['action']=='stop');check('withdrawn app still removable',engine.plan('memos','remove')['data_preserved'])
  try:engine.plan('memos','update');ok=False
  except Failure as e:ok=e.code=='unsupported-platform'
  check('withdrawn image never newly installed',ok)
  try:engine.options(engine.apps['it-tools'],{'library':True});ok=False
  except Failure as e:ok=e.code=='permission-review-required'
  check('unlisted mount grant rejected',ok)
  engine.db.close();target=root/'outside';target.write_text('unchanged');(root/'state/state.sqlite').unlink();(root/'state/state.sqlite').symlink_to(target)
  try:Engine(cfg);ok=False
  except Failure as e:ok=e.code=='unsafe-storage'
  check('state symlink cannot replace outside file',ok and target.read_text()=='unchanged')
  fake=root/'lookalike';fake.write_text('file')
  try:clean_directory(fake);ok=False
  except Failure:ok=True
  check('storage path must be directory',ok)
 code=(source/'scripts/app_center.py').read_text()
 check('child process output bounded while reading','if total>limit' in code and 'p.communicate()' not in code)
 check('IPv6 explicitly disabled',"'--ipv6=false'" in code and "data.get('EnableIPv6')" in code)
 check('offline app DNS explicitly constrained',"argv+=['--dns','127.0.0.1']" in code)
 ui=(source/'web/app-center-r217.js').read_text()
 check('in-flight permission plans fenced','review!==reviewSequence' in ui)
 check('permission summary rendered in review and import','permissions(plan.permissions)' in ui and 'permissions(v.permissions)' in ui)
 check('same review reuses operation ID','request_id:requestId' in ui)
 report={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks};a.output.write_text(json.dumps(report,indent=2));print(json.dumps(report));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
