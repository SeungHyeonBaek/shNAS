#!/usr/bin/env python3
import contextlib
import copy
import http.client
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

REPO = Path(__file__).resolve().parents[2]
SECRET = "rust-parity-secret-20260807"
USERNAME = "rustparity"
PASSWORD = "ParityPass123!"


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def env_for(root, port):
    env = os.environ.copy()
    env.update({
        "NAS_ROOT": str(root),
        "NAS_DB": str(root / ".shnas.db"),
        "NAS_HOST": "127.0.0.1",
        "NAS_PORT": str(port),
        "NAS_SECRET": SECRET,
        "NAS_USER": USERNAME,
        "NAS_PASSWORD": PASSWORD,
        "NAS_FEATURE_RESUMABLE_UPLOAD": "1",
        "NAS_FEATURE_WEBDAV": "1",
        "NAS_FEATURE_MEDIA": "0",
        "NAS_FEATURE_BACKUP": "0",
        "NAS_FEATURE_RESTORE": "0",
        "NAS_FEATURE_SMART_INGEST": "0",
        "NAS_FEATURE_DEDUPE": "0",
        "PYTHONUNBUFFERED": "1",
    })
    return env


def rust_cmd(name, root, port, extra_env=None):
    cmd=["sudo","-n","docker","run","--rm","--name",name,"--network","host","--user",f"{os.getuid()}:{os.getgid()}","-v",f"{root}:/data"]
    dev=REPO/"rust"/"target"/"debug"/"shnas"
    image=os.environ.get("SHNAS_RUST_IMAGE","shnas-rust:test")
    if dev.is_file() and "SHNAS_RUST_IMAGE" not in os.environ:cmd += ["-v",f"{dev}:/usr/local/bin/shnas:ro"]
    cmd += ["-e","NAS_ROOT=/data","-e","NAS_DB=/data/.shnas.db","-e","NAS_HOST=127.0.0.1","-e",f"NAS_PORT={port}","-e",f"NAS_SECRET={SECRET}"]
    for key,value in (extra_env or {}).items():cmd += ["-e",f"{key}={value}"]
    cmd += [image,"shnas","server"]
    return cmd

def create_fixture(root):
    code = r'''
from pathlib import Path
import os, sqlite3, time
import server
server.initialize()
c=server.db()
try:
    c.execute("UPDATE users SET state='active',must_change_password=0,password_changed=?,last_seen=? WHERE username=?", (int(time.time()), int(time.time()), os.environ['NAS_USER']))
    user=c.execute("SELECT id FROM users WHERE username=?", (os.environ['NAS_USER'],)).fetchone()
    uid=user['id']
    c.commit()
finally:
    c.close()
home=server.home_root(uid)
(home/'Folder').mkdir(exist_ok=True)
(home/'Folder'/'inside.txt').write_text('inside\n', encoding='utf-8')
(home/'alpha.txt').write_text('alpha parity\n', encoding='utf-8')
(home/'zeta.bin').write_bytes(bytes(range(64)))
(server.shared_root()/'shared.txt').write_text('shared parity\n', encoding='utf-8')
c=server.db()
try:
    c.execute('PRAGMA wal_checkpoint(TRUNCATE)')
finally:
    c.close()
print(uid)
'''
    proc = subprocess.run([sys.executable, "-c", code], cwd=REPO, env=env_for(root, 0), text=True, capture_output=True, check=True)
    return proc.stdout.strip().splitlines()[-1]


def wait_health(port, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            status, body, _ = request(port, "GET", "/api/health")
            if status == 200 and body.get("status") == "ok":
                return
        except OSError:
            pass
        time.sleep(0.15)
    raise RuntimeError(f"health timeout on {port}")


def request(port, method, path, body=None, headers=None, raw=False):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    headers = dict(headers or {})
    payload = None
    if body is not None:
        payload = json.dumps(body).encode()
        headers.setdefault("Content-Type", "application/json")
    conn.request(method, path, payload, headers)
    response = conn.getresponse()
    data = response.read()
    result_headers = response.getheaders()
    status = response.status
    conn.close()
    if raw:
        return status, data, result_headers
    return status, json.loads(data or b"{}"), result_headers



def request_binary(port, method, path, payload=b"", headers=None, parse_json=True):
    conn=http.client.HTTPConnection("127.0.0.1",port,timeout=30)
    headers=dict(headers or {})
    headers.setdefault("Content-Length",str(len(payload)))
    conn.request(method,path,payload,headers)
    response=conn.getresponse();data=response.read();result_headers=response.getheaders();status=response.status;conn.close()
    if not parse_json:return status,data,result_headers
    return status,json.loads(data or b"{}"),result_headers

def cookies(headers):
    return "; ".join(v.split(";", 1)[0] for k, v in headers if k.lower() == "set-cookie")


def header(headers, name):
    name = name.lower()
    for key, value in headers:
        if key.lower() == name:
            return value
    return None


def strip_dynamic(value):
    value = copy.deepcopy(value)
    if isinstance(value, dict):
        value.pop("request_id", None)
        for key in list(value):
            if key in {"csrf", "device_id", "next_cursor"}:
                value[key] = "<dynamic>" if value[key] else ""
            else:
                value[key] = strip_dynamic(value[key])
    elif isinstance(value, list):
        value = [strip_dynamic(v) for v in value]
    return value


def assert_eq(label, left, right):
    if left != right:
        raise AssertionError(f"{label}\nPY={left!r}\nRS={right!r}")
    print(f"PASS {label}")


def normalize_storage(body):
    body = strip_dynamic(body)
    for key in ("physical_total", "physical_used", "physical_free"):
        body.pop(key, None)
    # Top-level free is capped by live filesystem free space, which can move
    # between the sequential Python and Rust requests. quota_free_bytes keeps
    # the stable policy value in the semantic comparison.
    body.pop("free", None)
    appliance = body.get("appliance", {})
    for key in ("total", "used", "free"):
        appliance.pop(key, None)
    return body


def run_contract(py_port, rs_port, uid, py_root, rs_root):
    # Authentication errors.
    p = request(py_port, "POST", "/api/v2/login", {"username": USERNAME, "password": "wrong"})
    r = request(rs_port, "POST", "/api/v2/login", {"username": USERNAME, "password": "wrong"})
    assert_eq("invalid login status", p[0], r[0])
    assert_eq("invalid login dto", strip_dynamic(p[1]), strip_dynamic(r[1]))

    py_login = request(py_port, "POST", "/api/v2/login", {"username": USERNAME, "password": PASSWORD})
    rs_login = request(rs_port, "POST", "/api/v2/login", {"username": USERNAME, "password": PASSWORD})
    assert_eq("login status", py_login[0], rs_login[0])
    assert_eq("login stable dto", {"user":py_login[1]["user"],"restricted":py_login[1]["restricted"]}, {"user":rs_login[1]["user"],"restricted":rs_login[1]["restricted"]})
    py_cookie, rs_cookie = cookies(py_login[2]), cookies(rs_login[2])
    py_csrf, rs_csrf = py_login[1]["csrf"], rs_login[1]["csrf"]

    # Identity and capabilities.
    p = request(py_port, "GET", "/api/v2/me", headers={"Cookie":py_cookie})
    r = request(rs_port, "GET", "/api/v2/me", headers={"Cookie":rs_cookie})
    assert_eq("me status", p[0], r[0])
    pn, rn = strip_dynamic(p[1]), strip_dynamic(r[1])
    assert_eq("me user id", pn["user"]["id"], uid)
    assert_eq("me dto", pn, rn)

    # Listing, including cursor paging.
    p = request(py_port, "GET", "/api/v2/files/list?scope=home&path=", headers={"Cookie":py_cookie})
    r = request(rs_port, "GET", "/api/v2/files/list?scope=home&path=", headers={"Cookie":rs_cookie})
    assert_eq("list status", p[0], r[0])
    assert_eq("list dto", strip_dynamic(p[1]), strip_dynamic(r[1]))

    p = request(py_port, "GET", "/api/v2/files/list?scope=home&path=&paged=1&limit=50", headers={"Cookie":py_cookie})
    r = request(rs_port, "GET", "/api/v2/files/list?scope=home&path=&paged=1&limit=50", headers={"Cookie":rs_cookie})
    assert_eq("paged list status", p[0], r[0])
    assert_eq("paged list dto", strip_dynamic(p[1]), strip_dynamic(r[1]))

    # Storage policy; physical filesystem counters are intentionally ignored.
    p = request(py_port, "GET", "/api/v2/storage?scope=home", headers={"Cookie":py_cookie})
    r = request(rs_port, "GET", "/api/v2/storage?scope=home", headers={"Cookie":rs_cookie})
    assert_eq("storage status", p[0], r[0])
    assert_eq("storage semantic dto", normalize_storage(p[1]), normalize_storage(r[1]))

    # Download is authorized by the app and delegated to the same Nginx internal URI.
    p = request(py_port, "GET", "/api/v2/files/download?scope=home&path=alpha.txt", headers={"Cookie":py_cookie}, raw=True)
    r = request(rs_port, "GET", "/api/v2/files/download?scope=home&path=alpha.txt", headers={"Cookie":rs_cookie}, raw=True)
    assert_eq("download status", p[0], r[0])
    assert_eq("download accel target", header(p[2], "x-accel-redirect"), header(r[2], "x-accel-redirect"))
    assert_eq("download disposition", header(p[2], "content-disposition"), header(r[2], "content-disposition"))

    # File mutation lifecycle: mkdir -> rename -> copy -> move.
    common_py={"Cookie":py_cookie,"X-CSRF-Token":py_csrf}
    common_rs={"Cookie":rs_cookie,"X-CSRF-Token":rs_csrf}
    operations=[
        ("mkdir", {"scope":"home","path":"","name":"ParityDir"}, 201),
        ("rename", {"scope":"home","path":"alpha.txt","name":"renamed.txt"}, 200),
        ("copy", {"scope":"home","path":"renamed.txt","destination":"ParityDir"}, 201),
        ("move", {"scope":"home","path":"zeta.bin","destination":"ParityDir"}, 200),
    ]
    for action,payload,expected in operations:
        p=request(py_port,"POST",f"/api/v2/files/{action}",payload,common_py)
        r=request(rs_port,"POST",f"/api/v2/files/{action}",payload,common_rs)
        assert_eq(f"mutation {action} python status",p[0],expected)
        assert_eq(f"mutation {action} status",p[0],r[0])
        assert_eq(f"mutation {action} dto",strip_dynamic(p[1]),strip_dynamic(r[1]))

    def stable_listing(body):
        return {"path":body["path"],"items":[{k:v for k,v in item.items() if k not in {"modified","revision"}} for item in body["items"]]}
    p=request(py_port,"GET","/api/v2/files/list?scope=home&path=",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET","/api/v2/files/list?scope=home&path=",headers={"Cookie":rs_cookie})
    assert_eq("post mutation list",stable_listing(p[1]),stable_listing(r[1]))
    p=request(py_port,"GET","/api/v2/files/list?scope=home&path=ParityDir",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET","/api/v2/files/list?scope=home&path=ParityDir",headers={"Cookie":rs_cookie})
    assert_eq("post mutation nested list",stable_listing(p[1]),stable_listing(r[1]))

    # Trash move and restore use distinct random ids, so compare stable fields and
    # feed each server its own id on the next request.
    pdel=request(py_port,"POST","/api/v2/files/delete",{"scope":"home","path":"renamed.txt"},common_py)
    rdel=request(rs_port,"POST","/api/v2/files/delete",{"scope":"home","path":"renamed.txt"},common_rs)
    assert_eq("trash move status",pdel[0],rdel[0])
    py_tid,rs_tid=pdel[1]["trash_id"],rdel[1]["trash_id"]
    p=request(py_port,"GET","/api/v2/trash?scope=home",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET","/api/v2/trash?scope=home",headers={"Cookie":rs_cookie})
    def stable_trash(body):
        return {"retain_days":body["retain_days"],"trash":[{"path":x["path"],"size":x["size"]} for x in body["trash"]]}
    assert_eq("trash list stable dto",stable_trash(p[1]),stable_trash(r[1]))
    p=request(py_port,"POST","/api/v2/trash/restore",{"scope":"home","id":py_tid},common_py)
    r=request(rs_port,"POST","/api/v2/trash/restore",{"scope":"home","id":rs_tid},common_rs)
    assert_eq("trash restore status",p[0],r[0]);assert_eq("trash restore dto",strip_dynamic(p[1]),strip_dynamic(r[1]))

    # Version capture, remove original, restore version, then purge the old trash payload.
    pvc=request(py_port,"POST","/api/v2/versions/capture",{"scope":"home","path":"renamed.txt"},common_py)
    rvc=request(rs_port,"POST","/api/v2/versions/capture",{"scope":"home","path":"renamed.txt"},common_rs)
    assert_eq("version capture status",pvc[0],rvc[0])
    py_vid,rs_vid=pvc[1]["id"],rvc[1]["id"]
    p=request(py_port,"GET","/api/v2/versions?scope=home",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET","/api/v2/versions?scope=home",headers={"Cookie":rs_cookie})
    def stable_versions(body):return [{"path":x["path"],"size":x["size"]} for x in body["versions"]]
    assert_eq("versions stable dto",stable_versions(p[1]),stable_versions(r[1]))
    pdel=request(py_port,"POST","/api/v2/files/delete",{"scope":"home","path":"renamed.txt"},common_py)
    rdel=request(rs_port,"POST","/api/v2/files/delete",{"scope":"home","path":"renamed.txt"},common_rs)
    py_tid2,rs_tid2=pdel[1]["trash_id"],rdel[1]["trash_id"]
    p=request(py_port,"POST","/api/v2/versions/restore",{"scope":"home","id":py_vid},common_py)
    r=request(rs_port,"POST","/api/v2/versions/restore",{"scope":"home","id":rs_vid},common_rs)
    assert_eq("version restore status",p[0],r[0]);assert_eq("version restore dto",strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request(py_port,"DELETE",f"/api/v2/trash/{py_tid2}?scope=home",headers=common_py)
    r=request(rs_port,"DELETE",f"/api/v2/trash/{rs_tid2}?scope=home",headers=common_rs)
    assert_eq("trash purge one status",p[0],r[0]);assert_eq("trash purge one dto",strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request(py_port,"GET","/api/v2/files/list?scope=home&path=",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET","/api/v2/files/list?scope=home&path=",headers={"Cookie":rs_cookie})
    assert_eq("post lifecycle list",stable_listing(p[1]),stable_listing(r[1]))

    # Direct streaming PUT upload.
    direct_payload=bytes((i*17+3)%256 for i in range(256*1024+37))
    direct_path="/api/v2/files/upload?scope=home&path=&name=direct.bin"
    p=request_binary(py_port,"PUT",direct_path,direct_payload,{**common_py,"Content-Type":"application/octet-stream"})
    r=request_binary(rs_port,"PUT",direct_path,direct_payload,{**common_rs,"Content-Type":"application/octet-stream"})
    assert_eq("direct upload status",p[0],r[0])
    def stable_item(body):return {k:v for k,v in body.items() if k not in {"request_id","modified","revision"}}
    assert_eq("direct upload dto",stable_item(p[1]),stable_item(r[1]))
    assert_eq("direct upload python bytes",(py_root/"homes"/uid/"direct.bin").read_bytes(),direct_payload)
    assert_eq("direct upload rust bytes",(rs_root/"homes"/uid/"direct.bin").read_bytes(),direct_payload)

    # Legacy sequential resumable upload, including idempotent create and status.
    sequential=bytes((i*29+11)%256 for i in range(2*1024*1024+333))
    create_dto={"v":1,"scope":"home","path":"","name":"sequential.bin","total_bytes":len(sequential),"idempotency_key":"parity-sequential-v1"}
    pc=request(py_port,"POST","/api/v2/uploads/resumable",create_dto,common_py)
    rc=request(rs_port,"POST","/api/v2/uploads/resumable",create_dto,common_rs)
    assert_eq("sequential create status",pc[0],rc[0]);py_sid,rs_sid=pc[1]["id"],rc[1]["id"]
    pc2=request(py_port,"POST","/api/v2/uploads/resumable",create_dto,common_py);rc2=request(rs_port,"POST","/api/v2/uploads/resumable",create_dto,common_rs)
    assert_eq("sequential idempotent status",pc2[0],rc2[0]);assert_eq("python idempotent id",pc2[1]["id"],py_sid);assert_eq("rust idempotent id",rc2[1]["id"],rs_sid)
    split=700*1024
    for start,end_exclusive in ((0,split),(split,len(sequential))):
        payload=sequential[start:end_exclusive];end=end_exclusive-1
        ph={**common_py,"Content-Type":"application/octet-stream","Content-Range":f"bytes {start}-{end}/{len(sequential)}"}
        rh={**common_rs,"Content-Type":"application/octet-stream","Content-Range":f"bytes {start}-{end}/{len(sequential)}"}
        p=request_binary(py_port,"PUT",f"/api/v2/uploads/resumable/{py_sid}",payload,ph)
        r=request_binary(rs_port,"PUT",f"/api/v2/uploads/resumable/{rs_sid}",payload,rh)
        assert_eq(f"sequential chunk {start} status",p[0],r[0])
        assert_eq(f"sequential chunk {start} bytes",p[1]["received_bytes"],r[1]["received_bytes"])
    p=request(py_port,"GET",f"/api/v2/uploads/resumable/{py_sid}",headers={"Cookie":py_cookie})
    r=request(rs_port,"GET",f"/api/v2/uploads/resumable/{rs_sid}",headers={"Cookie":rs_cookie})
    assert_eq("sequential status",{k:p[1][k] for k in ("received_bytes","total_bytes","state")},{k:r[1][k] for k in ("received_bytes","total_bytes","state")})
    p=request(py_port,"POST","/api/v2/uploads/resumable/complete",{"v":1,"id":py_sid},common_py)
    r=request(rs_port,"POST","/api/v2/uploads/resumable/complete",{"v":1,"id":rs_sid},common_rs)
    assert_eq("sequential complete status",p[0],r[0]);assert_eq("sequential complete path",p[1]["path"],r[1]["path"])
    assert_eq("sequential final python bytes",(py_root/"homes"/uid/p[1]["path"]).read_bytes(),sequential)
    assert_eq("sequential final rust bytes",(rs_root/"homes"/uid/r[1]["path"]).read_bytes(),sequential)

    # Parallel resumable: three parts, out of order, and one duplicate retry.
    part_size=4*1024*1024
    parallel=bytes((i*7+19)%256 for i in range(2*part_size+12345))
    pdto={"v":1,"scope":"home","path":"","name":"parallel.bin","total_bytes":len(parallel),"part_size":part_size}
    pc=request(py_port,"POST","/api/v2/uploads/resumable",pdto,common_py);rc=request(rs_port,"POST","/api/v2/uploads/resumable",pdto,common_rs)
    assert_eq("parallel create status",pc[0],rc[0]);py_pid,rs_pid=pc[1]["id"],rc[1]["id"]
    for index in (2,0,1):
        start=index*part_size;payload=parallel[start:min(len(parallel),start+part_size)];end=start+len(payload)-1
        ph={**common_py,"Content-Type":"application/octet-stream","Content-Range":f"bytes {start}-{end}/{len(parallel)}"};rh={**common_rs,"Content-Type":"application/octet-stream","Content-Range":f"bytes {start}-{end}/{len(parallel)}"}
        p=request_binary(py_port,"PUT",f"/api/v2/uploads/resumable/{py_pid}?part={index}",payload,ph);r=request_binary(rs_port,"PUT",f"/api/v2/uploads/resumable/{rs_pid}?part={index}",payload,rh)
        assert_eq(f"parallel part {index} status",p[0],r[0]);assert_eq(f"parallel part {index} size",p[1]["size"],r[1]["size"])
    index=1;start=index*part_size;payload=parallel[start:start+part_size];end=start+len(payload)-1
    p=request_binary(py_port,"PUT",f"/api/v2/uploads/resumable/{py_pid}?part=1",payload,{**common_py,"Content-Range":f"bytes {start}-{end}/{len(parallel)}"})
    r=request_binary(rs_port,"PUT",f"/api/v2/uploads/resumable/{rs_pid}?part=1",payload,{**common_rs,"Content-Range":f"bytes {start}-{end}/{len(parallel)}"})
    assert_eq("parallel duplicate status",p[0],r[0]);assert_eq("parallel duplicate present",p[1].get("already_present"),r[1].get("already_present"))
    p=request(py_port,"GET",f"/api/v2/uploads/resumable/{py_pid}?parts=1",headers={"Cookie":py_cookie});r=request(rs_port,"GET",f"/api/v2/uploads/resumable/{rs_pid}?parts=1",headers={"Cookie":rs_cookie})
    assert_eq("parallel parts status",{k:p[1][k] for k in ("received_bytes","total_bytes","state","part_size","received_parts")},{k:r[1][k] for k in ("received_bytes","total_bytes","state","part_size","received_parts")})
    p=request(py_port,"POST","/api/v2/uploads/resumable/complete",{"v":1,"id":py_pid},common_py);r=request(rs_port,"POST","/api/v2/uploads/resumable/complete",{"v":1,"id":rs_pid},common_rs)
    assert_eq("parallel complete status",p[0],r[0]);assert_eq("parallel complete path",p[1]["path"],r[1]["path"])
    assert_eq("parallel final python bytes",(py_root/"homes"/uid/p[1]["path"]).read_bytes(),parallel)
    assert_eq("parallel final rust bytes",(rs_root/"homes"/uid/r[1]["path"]).read_bytes(),parallel)

    # Cancellation removes preallocated staging and marker state.
    cancel_payload=bytes((i*13)%256 for i in range(part_size))
    cdto={"v":1,"scope":"home","path":"","name":"cancel.bin","total_bytes":len(cancel_payload),"part_size":part_size}
    pc=request(py_port,"POST","/api/v2/uploads/resumable",cdto,common_py);rc=request(rs_port,"POST","/api/v2/uploads/resumable",cdto,common_rs);py_cid,rs_cid=pc[1]["id"],rc[1]["id"]
    end=len(cancel_payload)-1
    request_binary(py_port,"PUT",f"/api/v2/uploads/resumable/{py_cid}?part=0",cancel_payload,{**common_py,"Content-Range":f"bytes 0-{end}/{len(cancel_payload)}"})
    request_binary(rs_port,"PUT",f"/api/v2/uploads/resumable/{rs_cid}?part=0",cancel_payload,{**common_rs,"Content-Range":f"bytes 0-{end}/{len(cancel_payload)}"})
    p=request_binary(py_port,"DELETE",f"/api/v2/uploads/resumable/{py_cid}",b"",common_py);r=request_binary(rs_port,"DELETE",f"/api/v2/uploads/resumable/{rs_cid}",b"",common_rs)
    assert_eq("cancel status",p[0],r[0]);assert_eq("cancel dto",{k:p[1][k] for k in ("v","cancelled")},{k:r[1][k] for k in ("v","cancelled")})
    assert_eq("python cancel staging removed",(py_root/"homes"/uid/".uploads"/f"{py_cid}.part").exists(),False)
    assert_eq("rust cancel staging removed",(rs_root/"homes"/uid/".uploads"/f"{rs_cid}.part").exists(),False)
    assert_eq("python cancel markers removed",(py_root/"homes"/uid/".uploads"/f"{py_cid}.parts").exists(),False)
    assert_eq("rust cancel markers removed",(rs_root/"homes"/uid/".uploads"/f"{rs_cid}.parts").exists(),False)

    # Public shares: full + range transfers consume max_downloads atomically.
    share_dto={"scope":"home","path":"direct.bin","expires":0,"max_downloads":2,"password":"","upload_only":False}
    ps=request(py_port,"POST","/api/v2/shares",share_dto,common_py);rs=request(rs_port,"POST","/api/v2/shares",share_dto,common_rs)
    assert_eq("share create status",ps[0],rs[0]);py_share,rs_share=ps[1]["id"],rs[1]["id"]
    p=request_binary(py_port,"GET",f"/s/{py_share}",b"",{},False);r=request_binary(rs_port,"GET",f"/s/{rs_share}",b"",{},False)
    assert_eq("share full status",p[0],r[0]);assert_eq("share full bytes",p[1],r[1]);assert_eq("share full payload",p[1],direct_payload)
    p=request_binary(py_port,"GET",f"/s/{py_share}",b"",{"Range":"bytes=10-99"},False);r=request_binary(rs_port,"GET",f"/s/{rs_share}",b"",{"Range":"bytes=10-99"},False)
    assert_eq("share range status",p[0],r[0]);assert_eq("share range bytes",p[1],r[1]);assert_eq("share range payload",p[1],direct_payload[10:100])
    p=request_binary(py_port,"GET",f"/s/{py_share}",b"",{},False);r=request_binary(rs_port,"GET",f"/s/{rs_share}",b"",{},False)
    assert_eq("share exhausted status",p[0],r[0]);assert_eq("share exhausted status value",p[0],404)
    p=request(py_port,"GET","/api/v2/shares?scope=home",headers={"Cookie":py_cookie});r=request(rs_port,"GET","/api/v2/shares?scope=home",headers={"Cookie":rs_cookie})
    def stable_shares(body):return sorted([{"path":x["path"],"revoked":x["revoked"],"max_downloads":x["max_downloads"],"download_count":x["download_count"],"upload_only":x["upload_only"],"password_protected":x["password_protected"]} for x in body["shares"]],key=lambda x:x["path"])
    assert_eq("share list stable dto",stable_shares(p[1]),stable_shares(r[1]))

    # Protected link uses the browser unlock cookie rather than exposing a password in the URL.
    protected_dto={"scope":"home","path":"sequential.bin","expires":0,"max_downloads":0,"password":"share-pass-123","upload_only":False}
    ps=request(py_port,"POST","/api/v2/shares",protected_dto,common_py);rs=request(rs_port,"POST","/api/v2/shares",protected_dto,common_rs);py_protected,rs_protected=ps[1]["id"],rs[1]["id"]
    p=request_binary(py_port,"GET",f"/s/{py_protected}",b"",{},False);r=request_binary(rs_port,"GET",f"/s/{rs_protected}",b"",{},False)
    assert_eq("protected gate status",p[0],r[0]);assert_eq("protected gate marker",b"Protected link" in p[1],b"Protected link" in r[1])
    form=b"password=share-pass-123"
    p=request_binary(py_port,"POST",f"/s/{py_protected}/unlock",form,{"Content-Type":"application/x-www-form-urlencoded"},False);r=request_binary(rs_port,"POST",f"/s/{rs_protected}/unlock",form,{"Content-Type":"application/x-www-form-urlencoded"},False)
    assert_eq("share unlock status",p[0],r[0]);assert_eq("share unlock redirect",header(p[2],"location").replace(py_protected,"<id>"),header(r[2],"location").replace(rs_protected,"<id>"))
    py_share_cookie=cookies(p[2]);rs_share_cookie=cookies(r[2])
    p=request_binary(py_port,"GET",f"/s/{py_protected}",b"",{"Cookie":py_share_cookie},False);r=request_binary(rs_port,"GET",f"/s/{rs_protected}",b"",{"Cookie":rs_share_cookie},False)
    assert_eq("protected share status",p[0],r[0]);assert_eq("protected share bytes",p[1],r[1]);assert_eq("protected share payload",p[1],sequential)

    # Upload-only file request page and streaming public PUT.
    request_dto={"scope":"home","path":"ParityDir","expires":0,"max_downloads":0,"password":"","upload_only":True}
    ps=request(py_port,"POST","/api/v2/shares",request_dto,common_py);rs=request(rs_port,"POST","/api/v2/shares",request_dto,common_rs);py_req,rs_req=ps[1]["id"],rs[1]["id"]
    p=request_binary(py_port,"GET",f"/r/{py_req}",b"",{},False);r=request_binary(rs_port,"GET",f"/r/{rs_req}",b"",{},False)
    assert_eq("request page status",p[0],r[0]);assert_eq("request page marker",b"File request" in p[1],b"File request" in r[1])
    request_payload=bytes((i*31+5)%256 for i in range(131071))
    p=request_binary(py_port,"PUT",f"/r/{py_req}?name=public.bin",request_payload);r=request_binary(rs_port,"PUT",f"/r/{rs_req}?name=public.bin",request_payload)
    assert_eq("request upload status",p[0],r[0]);assert_eq("request upload dto",p[1],r[1]);assert_eq("request python bytes",(py_root/"homes"/uid/"ParityDir"/"public.bin").read_bytes(),request_payload);assert_eq("request rust bytes",(rs_root/"homes"/uid/"ParityDir"/"public.bin").read_bytes(),request_payload)
    p=request_binary(py_port,"DELETE",f"/api/v2/shares/{py_req}?scope=home",b"",common_py);r=request_binary(rs_port,"DELETE",f"/api/v2/shares/{rs_req}?scope=home",b"",common_rs)
    assert_eq("share revoke status",p[0],r[0]);assert_eq("share revoke dto",strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request_binary(py_port,"GET",f"/r/{py_req}",b"",{},False);r=request_binary(rs_port,"GET",f"/r/{rs_req}",b"",{},False);assert_eq("revoked request status",p[0],r[0]);assert_eq("revoked request status value",p[0],404)

    # CSRF and logout semantics.
    p = request(py_port, "POST", "/api/v2/logout", {}, {"Cookie":py_cookie,"X-CSRF-Token":"bad"})
    r = request(rs_port, "POST", "/api/v2/logout", {}, {"Cookie":rs_cookie,"X-CSRF-Token":"bad"})
    assert_eq("csrf status", p[0], r[0])
    assert_eq("csrf dto", strip_dynamic(p[1]), strip_dynamic(r[1]))
    p = request(py_port, "POST", "/api/v2/logout", {}, {"Cookie":py_cookie,"X-CSRF-Token":py_csrf})
    r = request(rs_port, "POST", "/api/v2/logout", {}, {"Cookie":rs_cookie,"X-CSRF-Token":rs_csrf})
    assert_eq("logout status", p[0], r[0])
    assert_eq("logout dto", strip_dynamic(p[1]), strip_dynamic(r[1]))
    p = request(py_port, "GET", "/api/v2/me", headers={"Cookie":py_cookie})
    r = request(rs_port, "GET", "/api/v2/me", headers={"Cookie":rs_cookie})
    assert_eq("post logout status", p[0], r[0])
    assert_eq("post logout dto", strip_dynamic(p[1]), strip_dynamic(r[1]))


def terminate(proc):
    if proc is None or proc.poll() is not None:
        return
    with contextlib.suppress(ProcessLookupError):
        proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        with contextlib.suppress(ProcessLookupError): proc.kill()
        proc.wait(timeout=5)


def main():
    py_proc = rust_proc = None
    name = f"shnas-rust-parity-{os.getpid()}"
    with tempfile.TemporaryDirectory(prefix="shnas-rust-parity-") as temp:
        base = Path(temp) / "base"
        base.mkdir()
        uid = create_fixture(base)
        py_root, rs_root = Path(temp)/"python", Path(temp)/"rust"
        shutil.copytree(base, py_root, copy_function=shutil.copy2)
        shutil.copytree(base, rs_root, copy_function=shutil.copy2)
        py_port, rs_port = free_port(), free_port()
        py_proc = subprocess.Popen([sys.executable, str(REPO/"server.py")], cwd=REPO, env=env_for(py_root, py_port), stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, start_new_session=True)
        cmd=rust_cmd(name,rs_root,rs_port,{"NAS_FEATURE_RESUMABLE_UPLOAD":"1","NAS_FEATURE_WEBDAV":"1"})
        rust_proc = subprocess.Popen(cmd, cwd=REPO, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, start_new_session=True)
        try:
            wait_health(py_port); wait_health(rs_port)
            run_contract(py_port, rs_port, uid, py_root, rs_root)
        finally:
            terminate(py_proc); terminate(rust_proc)
            subprocess.run(["sudo","-n","docker","rm","-f",name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print("PARITY CORE PASS")

if __name__ == "__main__":
    main()
