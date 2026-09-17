#!/usr/bin/env python3
import gzip,os,tempfile,unittest
from pathlib import Path
from verify_public_assets import verify
class PublicAssetTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.root=Path(self.tmp.name)
        self.source=self.root/'app.js';self.source.write_bytes(b'public fixture'*128)
        self.output=self.root/'app.js.gz';self.output.write_bytes(gzip.compress(self.source.read_bytes(),mtime=0));self.stamp()
    def tearDown(self):self.tmp.cleanup()
    def stamp(self):
        m=self.source.stat().st_mtime_ns;os.utime(self.output,ns=(m,m))
    def test_valid_sidecar(self):self.assertTrue(verify(self.root)['passed'])
    def test_stale_same_length(self):
        self.source.write_bytes(b'x'*self.source.stat().st_size);self.stamp();self.assertFalse(verify(self.root)['passed'])
    def test_orphan(self):
        self.source.unlink();self.assertFalse(verify(self.root)['passed'])
    def test_corrupt(self):
        self.output.write_bytes(b'not gzip');self.assertFalse(verify(self.root)['passed'])
    def test_truncated(self):
        self.output.write_bytes(self.output.read_bytes()[:8]);self.assertFalse(verify(self.root)['passed'])
    def test_symlink(self):
        (self.root/'link.js').symlink_to(self.source);self.assertFalse(verify(self.root)['passed'])
    def test_mtime(self):
        os.utime(self.output,ns=(1,1));self.assertFalse(verify(self.root)['passed'])
    def test_longer_decompressed_data(self):
        self.output.write_bytes(gzip.compress(self.source.read_bytes()+b'x'));self.stamp();self.assertFalse(verify(self.root)['passed'])
    def test_invalid_deflate(self):
        content=bytearray(self.output.read_bytes());content[10]=255;self.output.write_bytes(content);self.stamp();self.assertFalse(verify(self.root)['passed'])
if __name__=='__main__':unittest.main()
