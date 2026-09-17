#!/usr/bin/env python3
"""Validate r204 benchmark evidence without concealing failed requests.

This is an initial regression guard, not a statistical significance test or a
certification against all products. Thresholds are explicit, machine-readable,
and independent of the peer comparison; a faster peer is never hidden.
"""
from __future__ import annotations
import argparse, json, math
from pathlib import Path


def check(summary:dict,http:dict)->dict:
    checks=[]
    def add(name,passed,detail):checks.append({'name':name,'passed':bool(passed),'detail':detail})
    add('functional-http-regressions',http.get('passed') is True,{'count':http.get('count')})
    add('runtime-identity-matches',summary.get('candidate')==http.get('runtime'),summary.get('candidate'))
    method=summary.get('method',{})
    add('three-interleaved-trials',method.get('trials')==3 and method.get('order')==['r203,r204','r204,r203','r203,r204'],method)
    add('no-retry-or-durability-relaxation',method.get('no_retries') is True and method.get('no_durability_relaxation') is True,{k:method.get(k) for k in ['no_retries','no_durability_relaxation']})
    rows=summary.get('workloads',[])
    expected={'list-first-c1','list-first-c8','list-deep-c8','download-64KiB-c1','download-64KiB-c8','static-app-gzip-c8','download-8MiB-c4','upload-64KiB-c4'}
    add('all-eight-workloads-present',len(rows)==len(expected) and {r.get('workload') for r in rows}==expected,sorted(r.get('workload','') for r in rows))
    for row in rows:
        name=row['workload'];candidate=row['r204'];baseline=row['r203']
        add(name+':zero-candidate-errors',candidate['errors_total']==0 and candidate['requests_total']>0,{'requests':candidate['requests_total'],'errors':candidate['errors_total'],'baseline_errors':baseline['errors_total']})
        throughput=row['successful_throughput_ratio'];tail=row['p95_ratio']
        add(name+':throughput-regression-bound',math.isfinite(throughput) and throughput>=0.90,{'ratio':throughput,'minimum':0.90})
        add(name+':tail-regression-bound',math.isfinite(tail) and tail<=1.25,{'ratio':tail,'maximum':1.25,'baseline_has_errors':not row['clean_latency_comparison']})
        if name.startswith('list-'):
            add(name+':listing-improvement',throughput>=2.0,{'successful_throughput_ratio':throughput,'minimum':2.0})
    cold=summary.get('directory',{}).get('cold_directory_ms',{})
    add('cold-directory-index-improvement',cold.get('speedup',0)>=3.0,cold)
    return {'v':1,'kind':'r204-experimental-regression-gate','passed':all(c['passed'] for c in checks),'checks':checks,'limits':['shared-host closed-loop microbenchmarks, not a production SLA','tolerances are initial release guards, not confidence intervals','all-product superiority must be tested separately'],'policy':{'minimum_throughput_ratio':0.90,'maximum_p95_ratio':1.25,'minimum_listing_ratio':2.0,'minimum_cold_directory_ratio':3.0,'candidate_error_budget':0}}


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--summary',type=Path,required=True);parser.add_argument('--http',type=Path,required=True);parser.add_argument('--output',type=Path,required=True);args=parser.parse_args()
    result=check(json.loads(args.summary.read_text()),json.loads(args.http.read_text()))
    args.output.write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({'passed':result['passed'],'checks':len(result['checks']),'failures':[r for r in result['checks'] if not r['passed']]},indent=2))
    raise SystemExit(0 if result['passed'] else 1)
if __name__=='__main__':main()
