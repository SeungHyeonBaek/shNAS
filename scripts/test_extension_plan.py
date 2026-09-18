import copy,json,os,tempfile,time,unittest
from pathlib import Path
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding,PublicFormat
from extension_plan import verify_plan,ManifestError,read_regular

NOW=1789718400
class Tests(unittest.TestCase):
    def setUp(self):
        self.key=Ed25519PrivateKey.generate();self.pub=self.key.public_key().public_bytes(Encoding.Raw,PublicFormat.Raw)
        self.m={'manifest_version':1,'core_api':1,'id':'sample-viewer','name':'Sample viewer','version':'1.0.0','sequence':2,'expires_at':NOW+86400,
            'kind':'viewer','capabilities':['documents.preview'],'image':'sha256:'+'a'*64,'platforms':['linux/arm64'],
            'resources':{'memory_mb':256,'cpu_millis':500,'pids':64,'tmp_mb':64},
            'service':{'port':8090,'uid':1000,'gid':1000,'command':['/usr/bin/viewer'],'healthcheck':['/usr/bin/readiness']}}
    def plan(self,m=None,**kwargs):
        raw=json.dumps(m or self.m).encode();return verify_plan(raw,self.key.sign(raw),self.pub,platform=kwargs.get('platform','linux/arm64'),minimum_sequence=kwargs.get('minimum',2),now=kwargs.get('now',NOW))
    def rejects(self,m):
        with self.assertRaises(ManifestError):self.plan(m)
    def test_valid_signature_and_deterministic_plan(self):
        a=self.plan();self.assertEqual(a,self.plan());self.assertTrue(a['signature_verified']);self.assertTrue(a['dry_run'])
    def test_tampered_manifest_rejected(self):
        raw=json.dumps(self.m).encode()
        with self.assertRaises(ManifestError):verify_plan(raw+b' ',self.key.sign(raw),self.pub,platform='linux/arm64',minimum_sequence=2,now=NOW)
    def test_wrong_signer_rejected(self):
        raw=json.dumps(self.m).encode();wrong=Ed25519PrivateKey.generate()
        with self.assertRaises(ManifestError):verify_plan(raw,wrong.sign(raw),self.pub,platform='linux/arm64',minimum_sequence=2,now=NOW)
    def test_signature_shape_rejected(self):
        raw=json.dumps(self.m).encode()
        for sig,key in [(b'',self.pub),(b'x'*65,self.pub),(b'x'*64,b'x'*31)]:
            with self.assertRaises(ManifestError):verify_plan(raw,sig,key,platform='linux/arm64',minimum_sequence=2,now=NOW)
    def test_unsigned_exec_fields_rejected_even_when_signed(self):
        for field in ['privileged','volumes','devices','network_mode','entrypoint','hooks','environment','publisher_key','extends']:
            with self.subTest(field=field):m=copy.deepcopy(self.m);m[field]=True;self.rejects(m)
    def test_nested_override_fields_rejected(self):
        for parent,field in [('resources','privileged'),('service','volumes')]:
            m=copy.deepcopy(self.m);m[parent][field]=['/:/host'];self.rejects(m)
    def test_root_and_special_ids_rejected(self):
        for field in ['uid','gid']:
            for value in [0,1,True,'1000',-1,1000.0,65535]:
                with self.subTest(field=field,value=value):m=copy.deepcopy(self.m);m['service'][field]=value;self.rejects(m)
    def test_digest_pinned_image_required(self):
        for image in ['viewer:latest','viewer:1.0','sha256:'+'a'*63,'repo@sha256:'+'A'*64,'${IMAGE}']:
            m=copy.deepcopy(self.m);m['image']=image;self.rejects(m)
    def test_repository_digest_supported(self):
        self.m['image']='registry.example/private/viewer@sha256:'+'a'*64;self.assertTrue(self.plan()['signature_verified'])
    def test_minimum_sequence_blocks_replay(self):
        with self.assertRaises(ManifestError):self.plan(minimum=3)
    def test_expiration_is_enforced(self):
        for expiry in [NOW,NOW-1,NOW+367*86400,True]:
            m=copy.deepcopy(self.m);m['expires_at']=expiry;self.rejects(m)
    def test_platform_compatibility(self):
        with self.assertRaises(ManifestError):self.plan(platform='linux/amd64')
        self.m['platforms'].append('linux/amd64');self.assertEqual(self.plan(platform='linux/amd64')['platform'],'linux/amd64')
    def test_core_api_compatibility(self):
        for value in [0,2,True,'1']:
            m=copy.deepcopy(self.m);m['core_api']=value;self.rejects(m)
    def test_capabilities_known_unique_and_nonempty(self):
        for value in [[],['filesystem.root'],['documents.preview']*2,'documents.preview',[None]]:
            m=copy.deepcopy(self.m);m['capabilities']=value;self.rejects(m)
    def test_resource_limits_are_strict_integers(self):
        for key in ['memory_mb','cpu_millis','pids','tmp_mb']:
            for value in [True,'256',-1,0,1000000,0.5]:
                with self.subTest(key=key,value=value):m=copy.deepcopy(self.m);m['resources'][key]=value;self.rejects(m)
    def test_tmpfs_budget_within_memory(self):
        self.m['resources']['tmp_mb']=256;self.rejects(self.m)
    def test_command_vector_required(self):
        self.m['service']['command']='sh -c run';self.rejects(self.m)
    def test_compose_interpolation_and_control_chars_rejected(self):
        for value in ['${HOME}','a\nb','a\x00b']:
            m=copy.deepcopy(self.m);m['service']['command']=[value];self.rejects(m)
    def test_network_no_ports_and_mounts_by_construction(self):
        c=self.plan()['compose'];s=next(iter(c['services'].values()))
        for field in ['ports','volumes','devices','network_mode','userns_mode','pid','env_file','post_start']:self.assertNotIn(field,s)
        self.assertTrue(all(n['internal'] for n in c['networks'].values()))
        self.assertEqual(s['cap_drop'],['ALL']);self.assertTrue(s['read_only']);self.assertFalse(s['privileged'])
    def test_runtime_resources_and_logs_are_bounded(self):
        s=next(iter(self.plan()['compose']['services'].values()));self.assertEqual(s['mem_limit'],s['memswap_limit']);self.assertGreater(s['cpus'],0);self.assertEqual(s['pids_limit'],64);self.assertTrue(s['init']);self.assertEqual(s['logging']['options']['max-file'],'3')
    def test_duplicate_json_keys_and_non_finite_rejected(self):
        for raw in [b'{"id":1,"id":2}',b'{"v":NaN}',b'['*1200+b']'*1200]:
            with self.assertRaises(ManifestError):verify_plan(raw,self.key.sign(raw),self.pub,platform='linux/arm64',minimum_sequence=2,now=NOW)
    def test_oversized_manifest_rejected(self):
        raw=b' '*65537
        with self.assertRaises(ManifestError):verify_plan(raw,self.key.sign(raw),self.pub,platform='linux/arm64',minimum_sequence=2,now=NOW)
    def test_file_reader_refuses_symlink_and_oversize(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/'m';p.write_bytes(b'12345');link=Path(d)/'link';link.symlink_to(p)
            self.assertEqual(read_regular(p,5),b'12345')
            with self.assertRaises(ManifestError):read_regular(p,4)
            with self.assertRaises(OSError):read_regular(link,5)
    def test_fifo_does_not_block_or_get_accepted(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/'fifo';os.mkfifo(p)
            with self.assertRaises(ManifestError):read_regular(p,5)
    def test_healthcheck_is_exec_form(self):
        s=next(iter(self.plan()['compose']['services'].values()));self.assertEqual(s['healthcheck']['test'],['CMD','/usr/bin/readiness'])
if __name__=='__main__':unittest.main(verbosity=2)
