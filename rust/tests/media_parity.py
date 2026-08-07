#!/usr/bin/env python3
import base64, json, os, shutil, sqlite3, subprocess, sys, tempfile
from pathlib import Path
from parity import REPO, SECRET, USERNAME, PASSWORD, assert_eq, cookies, create_fixture, env_for, free_port, request, rust_cmd, strip_dynamic, terminate, wait_health

PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")

def enable_media(root, uid):
    home = root / "homes" / uid
    (home / "worker.png").write_bytes(PNG)
    con = sqlite3.connect(root / ".shnas.db")
    try:
        con.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
        con.commit()
        con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    finally:
        con.close()

def worker_row(root, ident):
    con=sqlite3.connect(root / ".shnas.db")
    try:
        row=con.execute("SELECT state,attempts,submitter_id,result,payload FROM worker_jobs WHERE id=?",(ident,)).fetchone()
        return row
    finally: con.close()

def run_python_worker(root):
    code = """
import os, sqlite3, nasctl
c=sqlite3.connect(os.environ['NAS_DB']); c.row_factory=sqlite3.Row
try:
    print(nasctl.run_media_worker_once(c,'media-parity'))
finally:
    c.close()
"""
    env=env_for(root,0)
    env.update({"NAS_MEDIA_ARTIFACT_ROOT":str(root/".media-artifacts"),"NAS_MEDIA_TOOL":shutil.which("ffmpeg") or "ffmpeg"})
    p=subprocess.run([sys.executable,"-c",code],cwd=REPO,env=env,text=True,capture_output=True,check=True)
    return p.stdout.strip().splitlines()[-1]

def run_rust_worker(root):
    dev=REPO/"rust"/"target"/"debug"/"shnas"
    cmd=["sudo","-n","docker","run","--rm","--network","host","--user",f"{os.getuid()}:{os.getgid()}","-v",f"{root}:/data","-v",f"{dev}:/usr/local/bin/shnas:ro","-e","NAS_ROOT=/data","-e","NAS_DB=/data/.shnas.db","-e",f"NAS_SECRET={SECRET}","-e","NAS_MEDIA_ARTIFACT_ROOT=/data/.media-artifacts","-e","NAS_MEDIA_TOOL=/usr/bin/ffmpeg","shnas-rust:test","shnas","media-worker-once"]
    p=subprocess.run(cmd,cwd=REPO,text=True,capture_output=True,check=True)
    return json.loads(p.stdout.strip() or "{}").get("state")

def run_contract(pp,rp,uid,pyroot,rsroot):
    pl=request(pp,"POST","/api/v2/login",{"username":USERNAME,"password":PASSWORD}); rl=request(rp,"POST","/api/v2/login",{"username":USERNAME,"password":PASSWORD})
    ph={"Cookie":cookies(pl[2]),"X-CSRF-Token":pl[1]["csrf"]}; rh={"Cookie":cookies(rl[2]),"X-CSRF-Token":rl[1]["csrf"]}
    pg={"Cookie":ph["Cookie"]}; rg={"Cookie":rh["Cookie"]}

    p=request(pp,"GET","/api/v2/media/gallery?scope=home",headers=pg); r=request(rp,"GET","/api/v2/media/gallery?scope=home",headers=rg)
    assert_eq("media empty status",p[0],r[0]); assert_eq("media empty dto",strip_dynamic(p[1]),strip_dynamic(r[1]))

    bad={"v":1,"scope":"home","path":"worker.png","extra":True}
    p=request(pp,"POST","/api/v2/media/index",bad,ph); r=request(rp,"POST","/api/v2/media/index",bad,rh)
    assert_eq("media bad dto status",p[0],r[0]); assert_eq("media bad dto code",p[1]["error"]["code"],r[1]["error"]["code"])

    body={"v":1,"scope":"home","path":"worker.png"}
    p=request(pp,"POST","/api/v2/media/index",body,ph); r=request(rp,"POST","/api/v2/media/index",body,rh)
    assert_eq("media index status",p[0],r[0]); assert_eq("media index id",p[1]["id"],r[1]["id"]); assert_eq("media index kind",p[1]["kind"],r[1]["kind"])
    asset_id=p[1]["id"]

    p=request(pp,"GET","/api/v2/media/gallery?scope=home",headers=pg); r=request(rp,"GET","/api/v2/media/gallery?scope=home",headers=rg)
    assert_eq("media gallery status",p[0],r[0]); assert_eq("media gallery dto",strip_dynamic(p[1]),strip_dynamic(r[1]))

    p=request(pp,"GET",f"/api/v2/media/assets/{asset_id}",headers=pg,raw=True); r=request(rp,"GET",f"/api/v2/media/assets/{asset_id}",headers=rg,raw=True)
    assert_eq("media asset status",p[0],r[0]); assert_eq("media asset bytes",p[1],r[1]); assert_eq("media asset payload",p[1],PNG)

    body={"v":1,"scope":"home","path":"worker.png","preset":"thumbnail"}
    p=request(pp,"POST","/api/v2/media/derivatives",body,ph); r=request(rp,"POST","/api/v2/media/derivatives",body,rh)
    assert_eq("media derivative create status",p[0],r[0]); assert_eq("media derivative id",p[1]["derivative_id"],r[1]["derivative_id"])
    ident=p[1]["derivative_id"]
    assert_eq("media queued python row",worker_row(pyroot,ident)[0],"queued"); assert_eq("media queued rust row",worker_row(rsroot,ident)[0],"queued")

    assert_eq("python media worker",run_python_worker(pyroot),"succeeded")
    assert_eq("rust media worker",run_rust_worker(rsroot),"succeeded")
    prow,rrow=worker_row(pyroot,ident),worker_row(rsroot,ident)
    assert_eq("media terminal state",prow[0],rrow[0]); assert_eq("media attempts",prow[1],rrow[1]); assert_eq("media submitter",prow[2],rrow[2]); assert_eq("media result",json.loads(prow[3]),json.loads(rrow[3]))

    p=request(pp,"GET",f"/api/v2/media/derivatives/{ident}",headers=pg); r=request(rp,"GET",f"/api/v2/media/derivatives/{ident}",headers=rg)
    assert_eq("media derivative status",p[0],r[0]); assert_eq("media derivative dto",strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request(pp,"GET",f"/api/v2/media/derivatives/{ident}/artifact",headers=pg,raw=True); r=request(rp,"GET",f"/api/v2/media/derivatives/{ident}/artifact",headers=rg,raw=True)
    assert_eq("media artifact status",p[0],r[0]);
    assert p[1].startswith(b"\xff\xd8\xff") and p[1].endswith(b"\xff\xd9"); assert r[1].startswith(b"\xff\xd8\xff") and r[1].endswith(b"\xff\xd9"); print("PASS media artifact jpeg")
    assert_eq("media artifact python stored",p[1],(pyroot/".media-artifacts"/"homes"/uid/"derivatives"/(ident+".jpg")).read_bytes())
    assert_eq("media artifact rust stored",r[1],(rsroot/".media-artifacts"/"homes"/uid/"derivatives"/(ident+".jpg")).read_bytes())

def main():
    pp=rp=None; name=f"shnas-rust-media-{os.getpid()}"
    with tempfile.TemporaryDirectory(prefix="shnas-rust-media-") as temp:
        base=Path(temp)/"base"; base.mkdir(); uid=create_fixture(base); enable_media(base,uid)
        pyroot,rsroot=Path(temp)/"python",Path(temp)/"rust"; shutil.copytree(base,pyroot,copy_function=shutil.copy2); shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport=free_port(),free_port(); penv=env_for(pyroot,pport); penv.update({"NAS_FEATURE_MEDIA":"1","NAS_MEDIA_ARTIFACT_ROOT":str(pyroot/".media-artifacts"),"NAS_MEDIA_TOOL":shutil.which("ffmpeg") or "ffmpeg"})
        pp=subprocess.Popen([sys.executable,str(REPO/"server.py")],cwd=REPO,env=penv,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        cmd=rust_cmd(name,rsroot,rport,{"NAS_FEATURE_MEDIA":"1","NAS_MEDIA_ARTIFACT_ROOT":"/data/.media-artifacts","NAS_MEDIA_TOOL":"/usr/bin/ffmpeg"})
        rp=subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try: wait_health(pport); wait_health(rport); run_contract(pport,rport,uid,pyroot,rsroot)
        finally: terminate(pp); terminate(rp); subprocess.run(["sudo","-n","docker","rm","-f",name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print("PARITY MEDIA PASS")
if __name__=="__main__": main()
