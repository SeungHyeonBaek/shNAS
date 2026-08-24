#!/usr/bin/env python3
import argparse, concurrent.futures, json, statistics, time, urllib.request, urllib.error

def percentile(values, p):
    if not values: return 0.0
    values=sorted(values); pos=(len(values)-1)*p; lo=int(pos); hi=min(lo+1,len(values)-1); frac=pos-lo
    return values[lo]*(1-frac)+values[hi]*frac

def one(url, headers, timeout):
    started=time.perf_counter(); size=0; status=0
    try:
        req=urllib.request.Request(url,headers=headers,method="GET")
        with urllib.request.urlopen(req,timeout=timeout) as r:
            status=r.status
            while True:
                chunk=r.read(1024*1024)
                if not chunk: break
                size+=len(chunk)
    except urllib.error.HTTPError as e:
        status=e.code; e.read()
    return time.perf_counter()-started,size,status

def main():
    p=argparse.ArgumentParser(description="Read-only shNAS HTTP latency/throughput benchmark")
    p.add_argument("url"); p.add_argument("--requests",type=int,default=30); p.add_argument("--concurrency",type=int,default=4); p.add_argument("--timeout",type=float,default=30)
    p.add_argument("--header",action="append",default=[],help="HTTP header as Name: Value")
    p.add_argument("--output")
    a=p.parse_args(); headers={}
    for raw in a.header:
        if ":" not in raw: p.error("--header must be Name: Value")
        k,v=raw.split(":",1); headers[k.strip()]=v.strip()
    started=time.perf_counter(); results=[]
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1,a.concurrency)) as ex:
        futures=[ex.submit(one,a.url,headers,a.timeout) for _ in range(max(1,a.requests))]
        for f in concurrent.futures.as_completed(futures): results.append(f.result())
    elapsed=time.perf_counter()-started; lat=[v[0]*1000 for v in results]; total=sum(v[1] for v in results); statuses={}
    for _,_,status in results: statuses[str(status)]=statuses.get(str(status),0)+1
    out={"v":1,"kind":"http-read","url":a.url,"requests":len(results),"concurrency":a.concurrency,"latency_ms":{"min":min(lat),"p50":percentile(lat,.5),"p95":percentile(lat,.95),"p99":percentile(lat,.99),"max":max(lat),"mean":statistics.mean(lat)},"bytes":total,"elapsed_seconds":elapsed,"throughput_bytes_per_second":total/elapsed if elapsed else 0,"statuses":statuses}
    text=json.dumps(out,ensure_ascii=False,indent=2); print(text)
    if a.output: open(a.output,"w",encoding="utf-8").write(text+"\n")
if __name__=="__main__": main()
