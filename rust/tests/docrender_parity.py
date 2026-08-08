#!/usr/bin/env python3
import base64, http.client, io, json, os, socket, subprocess, time, zipfile
from pathlib import Path
REPO=Path(__file__).resolve().parents[2]
SECRET="docrender-parity-secret"
def port():
    s=socket.socket();s.bind(("127.0.0.1",0));p=s.getsockname()[1];s.close();return p
def req(p,path,data=b"",headers=None):
    c=http.client.HTTPConnection("127.0.0.1",p,timeout=30);h=dict(headers or {});h.setdefault("Content-Length",str(len(data)));c.request("POST",path,data,h);r=c.getresponse();b=r.read();hs=dict((k.lower(),v) for k,v in r.getheaders());st=r.status;c.close();return st,b,hs
def get(p,path):
    c=http.client.HTTPConnection("127.0.0.1",p,timeout=10);c.request("GET",path);r=c.getresponse();b=r.read();st=r.status;c.close();return st,json.loads(b or b"{}")
def wait(p):
    end=time.time()+20
    while time.time()<end:
        try:
            if get(p,"/health")[0]==200:return
        except OSError:pass
        time.sleep(.2)
    raise RuntimeError("health timeout")
def eq(label,a,b):
    if a!=b:raise AssertionError(f"{label}: PY={a!r} RS={b!r}")
    print("PASS",label)
def main():
    pp,rp=port(),port();pn=f"docrender-py-{os.getpid()}";rn=f"docrender-rs-{os.getpid()}";dev=REPO/"rust"/"target"/"debug"/"shnas"
    base=["sudo","-n","docker","run","--rm","--network","host","-e","DOCRENDER_HOST=127.0.0.1","-e",f"DOCRENDER_SECRET={SECRET}"]
    p=subprocess.Popen(base+["--name",pn,"-e",f"DOCRENDER_PORT={pp}","shnas-docrender:latest"],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True)
    rust_image=os.environ.get("SHNAS_RUST_DOCRENDER_IMAGE")
    rust_args=base+["--name",rn,"-e",f"DOCRENDER_PORT={rp}"]
    if rust_image: rust_args += [rust_image,"shnas","docrender"]
    else: rust_args += ["-v",f"{dev}:/usr/local/bin/shnas:ro","shnas-docrender:latest","shnas","docrender"]
    r=subprocess.Popen(rust_args,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True)
    try:
        wait(pp);wait(rp)
        a,b=get(pp,"/health"),get(rp,"/health");eq("health status",a[0],b[0]);eq("health tools",a[1]["tools"],b[1]["tools"])
        a=req(pp,"/render/archive",b"x",{"X-Docrender-Suffix":".zip"});b=req(rp,"/render/archive",b"x",{"X-Docrender-Suffix":".zip"});eq("unauthorized",a[0],b[0])
        buf=io.BytesIO()
        with zipfile.ZipFile(buf,"w",zipfile.ZIP_DEFLATED) as z:
            z.writestr("dir/hello.txt","hello parity\n");z.writestr("root.bin",bytes(range(32)))
        payload=buf.getvalue();h={"X-Docrender-Auth":SECRET,"X-Docrender-Suffix":".zip"}
        a=req(pp,"/render/archive",payload,h);b=req(rp,"/render/archive",payload,h);eq("archive status",a[0],b[0]);eq("archive type",a[2]["content-type"],b[2]["content-type"]);eq("archive listing",json.loads(a[1]),json.loads(b[1]))
        member="dir/hello.txt";enc=base64.urlsafe_b64encode(member.encode()).rstrip(b"=").decode();mh={**h,"X-Docrender-Member":enc,"X-Docrender-Member-Size":str(len(b"hello parity\n"))}
        a=req(pp,"/render/member",payload,mh);b=req(rp,"/render/member",payload,mh);eq("member status",a[0],b[0]);eq("member bytes",a[1],b[1]);eq("member payload",a[1],b"hello parity\n")
        th={"X-Docrender-Auth":SECRET,"X-Docrender-Suffix":".txt","X-Docrender-Edge":"160"}
        raw="hello\nworld\n".encode();a=req(pp,"/render/thumbnail",raw,th);b=req(rp,"/render/thumbnail",raw,th);eq("text thumb status",a[0],b[0]);eq("text thumb type",a[2]["content-type"],b[2]["content-type"]);assert a[1].startswith(b"\xff\xd8") and b[1].startswith(b"\xff\xd8");print("PASS text thumb jpeg")
    finally:
        for proc in (p,r):
            if proc.poll() is None:proc.terminate()
        subprocess.run(["sudo","-n","docker","rm","-f",pn,rn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print("PARITY DOCRENDER PASS")
if __name__=="__main__":main()
