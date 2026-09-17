#!/usr/bin/env python3
"""Build-only deterministic gzip sidecars for public static assets.

Never compress API responses or user files. The input is an explicit web build
root. Symlinks and hidden paths are rejected/skipped; each output is round-trip
verified and stamped with the source mtime for HTTP revalidation coherence.
"""
from __future__ import annotations
import argparse, gzip, hashlib, json, os, tempfile
from pathlib import Path

EXTENSIONS={'.js','.css','.wasm','.html','.json','.svg','.txt','.xml','.webmanifest'}
MAX_FILE=32*1024*1024

def build(root:Path)->dict:
    if root.is_symlink() or not root.is_dir():raise ValueError('public build directory required')
    root=root.resolve();rows=[]
    for path in sorted(root.rglob('*')):
        relative=path.relative_to(root)
        if path.is_symlink():raise ValueError('symlink not allowed in public build: '+str(relative))
        if not path.is_file() or any(p.startswith('.') for p in relative.parts) or path.suffix not in EXTENSIONS:continue
        stat=path.stat()
        if not 1024<=stat.st_size<=MAX_FILE:
            sidecar=path.with_name(path.name+'.gz')
            if sidecar.is_symlink():raise ValueError('unsafe output')
            sidecar.unlink(missing_ok=True)
            continue
        raw=path.read_bytes();encoded=gzip.compress(raw,compresslevel=9,mtime=0)
        assert gzip.decompress(encoded)==raw,'gzip round-trip mismatch'
        output=path.with_name(path.name+'.gz')
        if output.is_symlink():raise ValueError('unsafe output')
        if len(encoded)>=len(raw)*.95:
            # Never leave an older build sidecar available after a source change.
            output.unlink(missing_ok=True);continue
        fd,name=tempfile.mkstemp(prefix='.gzip-build-',dir=path.parent)
        try:
            with os.fdopen(fd,'wb') as file:file.write(encoded)
            os.chmod(name,0o644);os.utime(name,ns=(stat.st_atime_ns,stat.st_mtime_ns));os.replace(name,output)
        finally:
            if os.path.exists(name):os.unlink(name)
        rows.append({'path':relative.as_posix(),'identity_bytes':len(raw),'gzip_bytes':len(encoded),
                     'sha256':hashlib.sha256(raw).hexdigest(),'gzip_sha256':hashlib.sha256(encoded).hexdigest()})
    return {'v':1,'algorithm':'gzip-9','files':rows,'identity_bytes':sum(r['identity_bytes'] for r in rows),'gzip_bytes':sum(r['gzip_bytes'] for r in rows)}

def main():
    p=argparse.ArgumentParser();p.add_argument('root',type=Path);p.add_argument('--manifest',type=Path);a=p.parse_args()
    result=build(a.root)
    if a.manifest:a.manifest.write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({k:v for k,v in result.items() if k!='files'}|{'files':len(result['files'])}))
if __name__=='__main__':main()
