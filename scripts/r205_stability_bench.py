#!/usr/bin/env python3
"""Longer disposable benchmark. Reuses r204 workload semantics unchanged.
Extends samples, records host contention and both client/server CPU budgets.
Does not accept an existing server or production data path.
"""
import json, os, sys, time
from pathlib import Path
import r204_benchmark as bench
original = bench.bench
samples = []
def measured(port,pid,name,path,headers,count,concurrency,method='GET',size=None,duration=3.0):
    count = max(count,256) if method=='PUT' else count
    load_before = list(os.getloadavg())
    host_before = Path('/proc/stat').read_text().splitlines()[0]
    client_before = time.process_time()
    value = original(port,pid,name,path,headers,count,concurrency,method,size,duration=6.0)
    value['load_before'] = load_before
    value['load_after'] = list(os.getloadavg())
    value['host_cpu_before'] = host_before
    value['host_cpu_after'] = Path('/proc/stat').read_text().splitlines()[0]
    value['load_generator_cpu_seconds'] = time.process_time()-client_before
    samples.append(value)
    return value
if __name__=='__main__':
    bench.bench = measured
    output=Path(sys.argv[sys.argv.index('--output')+1])
    try:
        bench.main()
    finally:
        # A failure must retain both a failing exit code and the actual method.
        if output.is_file():
            value=json.loads(output.read_text())
            value['conditions']['minimum_read_workload_seconds']=6.0
            value['conditions']['minimum_write_samples']=256
            value['conditions']['server_client_share_two_cpu_affinity']=True
            value['conditions']['nice_level']=os.getpriority(os.PRIO_PROCESS,0)
            output.write_text(json.dumps(value,indent=2)+'\n')
