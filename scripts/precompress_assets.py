#!/usr/bin/env python3
"""Build-only deterministic gzip and brotli sidecars for public static assets.

Never compress API responses or user files. The input is an explicit web build
root. Symlinks and hidden paths are rejected/skipped; each output is round-trip
verified and stamped with the source mtime for HTTP revalidation coherence.
Brotli sidecars need the `brotli` module; `--brotli require` turns its absence
into a build failure instead of silently shipping gzip only.
"""
from __future__ import annotations
import argparse, gzip, hashlib, json, os, tempfile
from pathlib import Path
try:
    import brotli
except ImportError:
    brotli=None

EXTENSIONS={'.js','.css','.wasm','.html','.json','.svg','.txt','.xml','.webmanifest'}
MAX_FILE=32*1024*1024

def _write(source:Path,output:Path,encoded:bytes,stat)->None:
    if output.is_symlink():raise ValueError('unsafe output')
    fd,name=tempfile.mkstemp(prefix='.precompress-build-',dir=source.parent)
    try:
        with os.fdopen(fd,'wb') as file:file.write(encoded)
        os.chmod(name,0o644);os.utime(name,ns=(stat.st_atime_ns,stat.st_mtime_ns));os.replace(name,output)
    finally:
        if os.path.exists(name):os.unlink(name)

def _drop(output:Path)->None:
    if output.is_symlink():raise ValueError('unsafe output')
    # Never leave an older build sidecar available after a source change.
    output.unlink(missing_ok=True)

def build(root:Path,use_brotli:bool=brotli is not None)->dict:
    if root.is_symlink() or not root.is_dir():raise ValueError('public build directory required')
    if use_brotli and brotli is None:raise ValueError('brotli module required')
    root=root.resolve();rows=[]
    for path in sorted(root.rglob('*')):
        relative=path.relative_to(root)
        if path.is_symlink():raise ValueError('symlink not allowed in public build: '+str(relative))
        if not path.is_file() or any(p.startswith('.') for p in relative.parts) or path.suffix not in EXTENSIONS:continue
        stat=path.stat();gz=path.with_name(path.name+'.gz');br=path.with_name(path.name+'.br')
        if not 1024<=stat.st_size<=MAX_FILE:
            _drop(gz);_drop(br);continue
        raw=path.read_bytes();row={'path':relative.as_posix(),'identity_bytes':len(raw),'sha256':hashlib.sha256(raw).hexdigest()}
        encoded=gzip.compress(raw,compresslevel=9,mtime=0)
        assert gzip.decompress(encoded)==raw,'gzip round-trip mismatch'
        if len(encoded)>=len(raw)*.95:_drop(gz)
        else:
            _write(path,gz,encoded,stat);row|={'gzip_bytes':len(encoded),'gzip_sha256':hashlib.sha256(encoded).hexdigest()}
        if use_brotli:
            encoded=brotli.compress(raw,quality=11)
            assert brotli.decompress(encoded)==raw,'brotli round-trip mismatch'
            if len(encoded)>=len(raw)*.95:_drop(br)
            else:
                _write(path,br,encoded,stat);row|={'br_bytes':len(encoded),'br_sha256':hashlib.sha256(encoded).hexdigest()}
        else:_drop(br)
        if 'gzip_bytes' in row or 'br_bytes' in row:rows.append(row)
    total=lambda key:sum(r.get(key,r['identity_bytes']) for r in rows)
    return {'v':2,'algorithms':['gzip-9']+(['brotli-11'] if use_brotli else []),'files':rows,
            'identity_bytes':sum(r['identity_bytes'] for r in rows),'gzip_bytes':total('gzip_bytes'),
            **({'br_bytes':total('br_bytes')} if use_brotli else {})}

def main():
    p=argparse.ArgumentParser();p.add_argument('root',type=Path);p.add_argument('--manifest',type=Path)
    p.add_argument('--brotli',choices=('auto','require','off'),default='auto');a=p.parse_args()
    if a.brotli=='require' and brotli is None:raise SystemExit('brotli module required: install py3-brotli or pip brotli')
    result=build(a.root,use_brotli=a.brotli!='off' and brotli is not None)
    if a.manifest:a.manifest.write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({k:v for k,v in result.items() if k!='files'}|{'files':len(result['files'])}))
if __name__=='__main__':main()
