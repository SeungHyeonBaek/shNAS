#!/usr/bin/env python3
import argparse,json,sys

def load(path):
    with open(path,encoding="utf-8") as f:return json.load(f)
def dig(obj,path):
    for part in path.split('.'):
        if not isinstance(obj,dict) or part not in obj:return None
        obj=obj[part]
    return obj

def main():
    p=argparse.ArgumentParser(description="Fail a shNAS release when software performance regresses beyond policy")
    p.add_argument("baseline");p.add_argument("candidate");p.add_argument("--latency-regression-percent",type=float,default=10.0);p.add_argument("--throughput-regression-percent",type=float,default=5.0);p.add_argument("--output")
    a=p.parse_args();b=load(a.baseline);c=load(a.candidate);checks=[]
    for key in ["latency_ms.p50","latency_ms.p95","latency_ms.p99"]:
        bv=dig(b,key);cv=dig(c,key)
        if isinstance(bv,(int,float)) and isinstance(cv,(int,float)) and bv>0:
            delta=(cv-bv)/bv*100;checks.append({"metric":key,"baseline":bv,"candidate":cv,"delta_percent":delta,"limit_percent":a.latency_regression_percent,"passed":delta<=a.latency_regression_percent})
    key="throughput_bytes_per_second";bv=dig(b,key);cv=dig(c,key)
    if isinstance(bv,(int,float)) and isinstance(cv,(int,float)) and bv>0:
        delta=(cv-bv)/bv*100;checks.append({"metric":key,"baseline":bv,"candidate":cv,"delta_percent":delta,"limit_percent":-a.throughput_regression_percent,"passed":delta>=-a.throughput_regression_percent})
    ok=bool(checks) and all(x["passed"] for x in checks);out={"v":1,"passed":ok,"checks":checks}
    text=json.dumps(out,ensure_ascii=False,indent=2);print(text)
    if a.output:open(a.output,"w",encoding="utf-8").write(text+"\n")
    sys.exit(0 if ok else 1)
if __name__=="__main__":main()
