#!/usr/bin/env python3
from __future__ import annotations
import argparse, json, pathlib, sys

def main() -> int:
    ap=argparse.ArgumentParser()
    ap.add_argument('--matrix',required=True)
    ap.add_argument('--profile',required=True)
    ap.add_argument('--schema',required=True,type=int)
    ap.add_argument('--server-key')
    ap.add_argument('--output')
    a=ap.parse_args()
    matrix=json.loads(pathlib.Path(a.matrix).read_text())
    profile=matrix['profiles'].get(a.profile)
    if profile is None:
        raise SystemExit(f'unknown-profile:{a.profile}')
    issues=[]
    if a.schema < int(profile['minimum_schema']):
        issues.append(f"schema-too-old:{a.schema}<{profile['minimum_schema']}")
    baseline=None
    if a.server_key:
        baseline=matrix['server_baselines'].get(a.server_key)
        if baseline is None:
            issues.append(f'unknown-server-key:{a.server_key}')
        else:
            if int(baseline['schema']) != a.schema:
                issues.append(f"schema-baseline-mismatch:{a.schema}!={baseline['schema']}")
            if a.profile not in baseline.get('profiles',[]):
                issues.append(f'profile-not-runtime-verified-for-server:{a.profile}')
    result={
        'format':1,'state':'pass' if not issues else 'fail','profile':a.profile,
        'schema':a.schema,'minimum_schema':int(profile['minimum_schema']),
        'server_key':a.server_key,'required_contracts':profile['required_contracts'],
        'issues':issues,
    }
    text=json.dumps(result,sort_keys=True,indent=2)+'\n'
    if a.output: pathlib.Path(a.output).write_text(text)
    print(text,end='')
    return 0 if not issues else 2
if __name__=='__main__': raise SystemExit(main())
