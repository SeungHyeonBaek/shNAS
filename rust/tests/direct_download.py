#!/usr/bin/env python3
import os, subprocess, tempfile, urllib.parse
from pathlib import Path
from parity import REPO, USERNAME, PASSWORD, create_fixture, rust_cmd, free_port, wait_health, request, request_binary, cookies, header, terminate


def eq(label,a,b):
    if a!=b: raise AssertionError(f'{label}: {a!r} != {b!r}')
    print('PASS',label)


def main():
    with tempfile.TemporaryDirectory(prefix='shnas-direct-download-') as temp:
        root=Path(temp); create_fixture(root); port=free_port(); name=f'shnas-direct-download-{os.getpid()}'
        proc=subprocess.Popen(rust_cmd(name,root,port,{'NAS_DIRECT_DOWNLOAD':'1'}),cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait_health(port)
            status,body,headers=request(port,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD})
            eq('direct login',status,200); cookie=cookies(headers); csrf=body['csrf']
            payload=b'direct-download-body-'+bytes(range(128))
            q=urllib.parse.urlencode({'scope':'home','path':'','name':'direct.bin'})
            status,_,_=request_binary(port,'PUT','/api/v2/files/upload?'+q,payload,{'Cookie':cookie,'X-CSRF-Token':csrf,'Content-Type':'application/octet-stream'})
            eq('direct upload',status,201)
            q=urllib.parse.urlencode({'scope':'home','path':'direct.bin'})
            status,data,h=request_binary(port,'GET','/api/v2/files/download?'+q,b'',{'Cookie':cookie},False)
            eq('direct download status',status,200); eq('direct download body',data,payload); eq('direct download no accel',header(h,'x-accel-redirect'),None); eq('direct attachment','attachment;' in (header(h,'content-disposition') or ''),True)
            status,data,h=request_binary(port,'GET','/api/v2/files/download?'+q,b'',{'Cookie':cookie,'Range':'bytes=7-23'},False)
            eq('direct range status',status,206); eq('direct range body',data,payload[7:24]); eq('direct range header',header(h,'content-range'),f'bytes 7-23/{len(payload)}')
            status,data,h=request_binary(port,'HEAD','/api/v2/files/download?'+q,b'',{'Cookie':cookie},False)
            eq('direct head status',status,200); eq('direct head body',data,b''); eq('direct head length',header(h,'content-length'),str(len(payload)))
            status,data,h=request_binary(port,'GET','/api/v2/files/preview?'+q,b'',{'Cookie':cookie},False)
            eq('direct preview status',status,200); eq('direct preview body',data,payload); eq('direct inline','inline;' in (header(h,'content-disposition') or ''),True)
        finally:
            terminate(proc); subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('DIRECT DOWNLOAD PASS')

if __name__=='__main__': main()
