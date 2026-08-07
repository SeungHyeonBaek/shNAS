#!/usr/bin/env python3
import json, os, shutil, subprocess, sys, tempfile, zipfile
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
from parity import REPO, SECRET, USERNAME, PASSWORD, assert_eq, cookies, create_fixture, env_for, free_port, request, rust_cmd, terminate, wait_health
DOCSECRET="web-doc-parity-secret"
def stable_archive(body):
    x=json.loads(json.dumps(body));
    for item in x.get("entries",[]): item.pop("modified",None)
    x.pop("request_id",None); return x
def main():
    pp=rp=dp=None; rn=f"shnas-rust-doc-{os.getpid()}"; dn=f"shnas-doc-sidecar-{os.getpid()}"
    with tempfile.TemporaryDirectory(prefix="shnas-rust-doc-") as temp:
        base=Path(temp)/"base";base.mkdir();uid=create_fixture(base);home=base/"homes"/uid
        (home/"notes.txt").write_text("hello\nworld\n안녕하세요\n",encoding="utf-8")
        with zipfile.ZipFile(home/"sample.zip","w",zipfile.ZIP_DEFLATED) as z:
            z.writestr("dir/hello.txt","hello archive\n");z.writestr("dir/nested.bin",bytes(range(64)));z.writestr("root.txt","root\n")
        import sqlite3
        c=sqlite3.connect(base/".shnas.db");c.execute("PRAGMA wal_checkpoint(TRUNCATE)");c.close()
        pyroot,rsroot=Path(temp)/"python",Path(temp)/"rust";shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport,dport=free_port(),free_port(),free_port()
        dp=subprocess.Popen(["sudo","-n","docker","run","--rm","--name",dn,"--network","host","-e","DOCRENDER_HOST=127.0.0.1","-e",f"DOCRENDER_PORT={dport}","-e",f"DOCRENDER_SECRET={DOCSECRET}","shnas-docrender:latest"],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True)
        penv=env_for(pyroot,pport);penv.update({"NAS_DOCRENDER_URL":f"http://127.0.0.1:{dport}","NAS_DOCRENDER_SECRET":DOCSECRET})
        pp=subprocess.Popen([sys.executable,str(REPO/"server.py")],cwd=REPO,env=penv,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        cmd=rust_cmd(rn,rsroot,rport,{"NAS_DOCRENDER_URL":f"http://127.0.0.1:{dport}","NAS_DOCRENDER_SECRET":DOCSECRET})
        rp=subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait_health(pport);wait_health(rport)
            pl=request(pport,"POST","/api/v2/login",{"username":USERNAME,"password":PASSWORD});rl=request(rport,"POST","/api/v2/login",{"username":USERNAME,"password":PASSWORD})
            ph={"Cookie":cookies(pl[2]),"X-CSRF-Token":pl[1]["csrf"]};rh={"Cookie":cookies(rl[2]),"X-CSRF-Token":rl[1]["csrf"]};pg={"Cookie":ph["Cookie"]};rg={"Cookie":rh["Cookie"]}
            p=request(pport,"GET","/api/v2/files/thumbnail?scope=home&path=notes.txt",headers=pg,raw=True);r=request(rport,"GET","/api/v2/files/thumbnail?scope=home&path=notes.txt",headers=rg,raw=True);assert_eq("text thumbnail status",p[0],r[0]);assert p[1].startswith(b"\xff\xd8") and r[1].startswith(b"\xff\xd8");print("PASS text thumbnail jpeg")
            p=request(pport,"GET","/api/v2/files/archive-list?scope=home&path=sample.zip",headers=pg);r=request(rport,"GET","/api/v2/files/archive-list?scope=home&path=sample.zip",headers=rg);assert_eq("archive list status",p[0],r[0]);assert_eq("archive list dto",stable_archive(p[1]),stable_archive(r[1]))
            p=request(pport,"GET","/api/v2/files/archive-list?scope=home&path=sample.zip&inner=dir",headers=pg);r=request(rport,"GET","/api/v2/files/archive-list?scope=home&path=sample.zip&inner=dir",headers=rg);assert_eq("archive inner status",p[0],r[0]);assert_eq("archive inner dto",stable_archive(p[1]),stable_archive(r[1]))
            path="/api/v2/files/archive-member?scope=home&path=sample.zip&member=dir%2Fhello.txt"
            p=request(pport,"GET",path,headers=pg,raw=True);r=request(rport,"GET",path,headers=rg,raw=True);assert_eq("archive member status",p[0],r[0]);assert_eq("archive member bytes",p[1],r[1]);assert_eq("archive member payload",p[1],b"hello archive\n")
            body={"v":1,"scope":"home","path":"sample.zip"};p=request(pport,"POST","/api/v2/files/extract",body,ph);r=request(rport,"POST","/api/v2/files/extract",body,rh);assert_eq("extract status",p[0],r[0]);pn={k:v for k,v in p[1].items() if k!="request_id"};rn2={k:v for k,v in r[1].items() if k!="request_id"};assert_eq("extract dto",pn,rn2)
            for rel in ["sample/dir/hello.txt","sample/dir/nested.bin","sample/root.txt"]:assert_eq("extract bytes "+rel,(pyroot/"homes"/uid/rel).read_bytes(),(rsroot/"homes"/uid/rel).read_bytes())
        finally:
            terminate(pp);terminate(rp)
            if dp and dp.poll() is None:dp.terminate()
            subprocess.run(["sudo","-n","docker","rm","-f",rn,dn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print("PARITY DOCUMENTS PASS")
if __name__=="__main__":main()
