#!/usr/bin/env python3
"""Read-only verification: refuse stale, orphaned, or unsafe public gzip files."""
from pathlib import Path
import argparse,gzip,json,zlib
MAX_BYTES=32*1024*1024

def verify(root:Path)->dict:
    if root.is_symlink() or not root.is_dir():
        return {'passed':False,'checked':0,'errors':[{'path':str(root),'reason':'real-directory-required'}]}
    errors=[];checked=0
    for output in sorted(root.rglob('*')):
        relative=output.relative_to(root).as_posix()
        if output.is_symlink():
            errors.append({'path':relative,'reason':'symlink-not-allowed'});continue
        if not output.is_file() or output.suffix!='.gz':continue
        source=output.with_suffix('')
        if not source.is_file() or source.is_symlink():
            errors.append({'path':relative,'reason':'orphan-or-unsafe-source'});continue
        try:
            if source.stat().st_size>MAX_BYTES or output.stat().st_size>MAX_BYTES:
                raise ValueError('size-budget-exceeded')
            raw=source.read_bytes()
            with gzip.open(output,'rb') as stream:decoded=stream.read(len(raw)+1)
            checked+=1
            if decoded!=raw:raise ValueError('stale-or-mismatched-content')
            if source.stat().st_mtime_ns!=output.stat().st_mtime_ns:raise ValueError('mtime-mismatch')
        except (OSError,EOFError,ValueError,zlib.error) as e:
            errors.append({'path':relative,'reason':str(e)})
    return {'passed':not errors,'checked':checked,'errors':errors}

def main():
    p=argparse.ArgumentParser();p.add_argument('root',type=Path);a=p.parse_args()
    result=verify(a.root);print(json.dumps(result,indent=2));raise SystemExit(0 if result['passed'] else 1)
if __name__=='__main__':main()
