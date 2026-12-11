#!/usr/bin/env python3
"""Read-only verification: refuse stale, orphaned, or unsafe public gzip/brotli files."""
from pathlib import Path
import argparse,gzip,json,zlib
try:
    import brotli
except ImportError:
    brotli=None
MAX_BYTES=32*1024*1024

def _decode(output:Path,limit:int)->bytes:
    if output.suffix=='.gz':
        with gzip.open(output,'rb') as stream:return stream.read(limit)
    if brotli is None:raise ValueError('brotli-module-required')
    try:
        # The output cap mirrors gzip's read(limit): a hostile sidecar cannot expand past it.
        decoder=brotli.Decompressor();decoded=decoder.process(output.read_bytes(),output_buffer_limit=limit)
    except brotli.error as e:raise ValueError('invalid-brotli') from e
    if len(decoded)<limit and not decoder.is_finished():raise ValueError('truncated-brotli')
    return decoded[:limit]

def verify(root:Path)->dict:
    if root.is_symlink() or not root.is_dir():
        return {'passed':False,'checked':0,'errors':[{'path':str(root),'reason':'real-directory-required'}]}
    errors=[];checked=0
    for output in sorted(root.rglob('*')):
        relative=output.relative_to(root).as_posix()
        if output.is_symlink():
            errors.append({'path':relative,'reason':'symlink-not-allowed'});continue
        if not output.is_file() or output.suffix not in ('.gz','.br'):continue
        source=output.with_suffix('')
        if not source.is_file() or source.is_symlink():
            errors.append({'path':relative,'reason':'orphan-or-unsafe-source'});continue
        try:
            if source.stat().st_size>MAX_BYTES or output.stat().st_size>MAX_BYTES:
                raise ValueError('size-budget-exceeded')
            raw=source.read_bytes()
            decoded=_decode(output,len(raw)+1)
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
