#!/usr/bin/env python3
"""Run interleaved A/B fixtures and produce an auditable performance summary."""
from pathlib import Path
import hashlib,json,os,statistics,subprocess,sys
ROOT=Path('/home/ubuntu/shnas-r204-perf')
OUT=Path('/home/ubuntu/shnas-performance-r204')
CANDIDATE=ROOT/'.release-target/release-optimized/shnas'
BASELINE=OUT/'shnas-r203-baseline'
os.umask(0o077)
version=json.loads(subprocess.check_output([str(CANDIDATE),'version-info']))
assert version['version']=='2.2.2' and version['schema']==73
assert version['source_revision']==(ROOT/'rust-source-id').read_text().strip()
manifest=json.loads((ROOT/'rust-source-manifest.json').read_text())
assert all(hashlib.sha256((ROOT/p).read_bytes()).hexdigest()==h for p,h in manifest.items())
env=dict(os.environ,LD_LIBRARY_PATH='/usr/local/lib/shnas-sqlite')
collected={'r203':[],'r204':[]};failure_counts={}
for trial in range(3):
    order=['r203','r204'] if trial%2==0 else ['r204','r203']
    for label in order:
        destination=OUT/f'matrix-{label}-{trial+1}.json'
        binary=BASELINE if label=='r203' else CANDIDATE
        result=subprocess.run([sys.executable,str(ROOT/'scripts/r204_benchmark.py'),'--binary',str(binary),'--web',str(ROOT/'web'),'--label',label,'--trials','1','--output',str(destination)],env=env,cwd=ROOT)
        assert destination.exists(),label+' benchmark failed before producing measurements'
        data=json.loads(destination.read_text());t=data['trials'][0];t['trial']=trial+1;collected[label].append(t)
        if label=='r204':assert result.returncode==0,'candidate request failure: inspect preserved raw measurements'
        elif result.returncode not in (0,1):raise RuntimeError('baseline execution failed')
summary={'v':1,'candidate':version,'method':{'order':['r203,r204','r204,r203','r203,r204'],'synthetic_entries':10000,'trials':3,'read_seconds_minimum':3,'no_retries':True,'same_cpu_affinity':True,'shared_host':True,'transport':'HTTP/1.1 loopback; authentication enabled; offload disabled for byte-verifiable comparison','no_durability_relaxation':True},'directory':{},'workloads':[]}
for field in ['cold_directory_ms','remaining_directory_walk_ms']:
    a=statistics.median(t[field] for t in collected['r203']);b=statistics.median(t[field] for t in collected['r204']);summary['directory'][field]={'r203':a,'r204':b,'speedup':a/b}
for name in [w['workload'] for w in collected['r203'][0]['workloads']]:
    values={label:[next(w for w in t['workloads'] if w['workload']==name) for t in trials] for label,trials in collected.items()}
    row={'workload':name}
    for label,results in values.items():
        successes=[sum(n for status,n in r['statuses'].items() if status in ('200','201','206')) for r in results]
        total=sum(r['requests'] for r in results);errors=total-sum(successes)
        row[label]={'successful_requests_per_second_median':statistics.median(n/r['elapsed_seconds'] for n,r in zip(successes,results)),
                    'p50_ms_median':statistics.median(r['latency_ms']['p50'] for r in results),
                    'p95_ms_median':statistics.median(r['latency_ms']['p95'] for r in results),
                    'p99_ms_median':statistics.median(r['latency_ms']['p99'] for r in results),
                    'requests_total':total,'errors_total':errors,
                    'cpu_us_per_success_median':statistics.median(r['cpu_seconds']*1e6/n for n,r in zip(successes,results)),
                    'rss_bytes_after_median':statistics.median(r['rss_bytes_after'] for r in results),
                    'wire_bytes_per_request_median':statistics.median(r['bytes']/r['requests'] for r in results)}
    row['successful_throughput_ratio']=row['r204']['successful_requests_per_second_median']/row['r203']['successful_requests_per_second_median']
    row['p95_ratio']=row['r204']['p95_ms_median']/row['r203']['p95_ms_median']
    row['clean_latency_comparison']=row['r203']['errors_total']==0 and row['r204']['errors_total']==0
    summary['workloads'].append(row)
(OUT/'performance-summary.json').write_text(json.dumps(summary,indent=2)+'\n')
(OUT/'interleaved-raw.json').write_text(json.dumps(collected,indent=2)+'\n')
print(json.dumps(summary,indent=2),flush=True)
