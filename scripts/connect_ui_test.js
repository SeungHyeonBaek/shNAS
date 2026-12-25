#!/usr/bin/env node
// Addresses and states of the sections that connect other devices (SMB and WebDAV).
const assert=require('node:assert/strict');
const {address,order,view}=require('../web/network-drive-r263.js'),{guess}=require('../web/connect-kit-r264.js'),dav=require('../web/internet-drive-r264.js');
assert.equal(address('windows','192.168.0.5','bob.k'),'\\\\192.168.0.5\\bob.k');
assert.equal(address('mac','192.168.0.5','Family photos'),'smb://192.168.0.5/Family%20photos');
assert.equal(address('windows','fd00::5','a'),'\\\\fd00--5.ipv6-literal.net\\a');
assert.equal(address('linux','fd00::5','a'),'smb://[fd00::5]/a');
assert.deepEqual(['Windows NT 10.0','Macintosh; Intel Mac OS X','X11; Linux x86_64','Linux; Android 15','iPhone; CPU iPhone OS 18 like Mac OS X'].map(guess),['windows','mac','linux','mobile','mobile']);
assert.deepEqual(order(['fd00::5','100.64.1.2','192.168.0.5'],'nas.example.com'),['192.168.0.5','100.64.1.2','fd00::5']);
assert.deepEqual(order(['192.168.0.5','100.64.1.2'],'100.64.1.2')[0],'100.64.1.2');
const on={enabled:true,running:true,issued:true,addresses:['192.168.0.5']};
assert.deepEqual(view({...on,enabled:false},false),{text:'off',actions:[]});
assert.deepEqual(view({...on,enabled:false},true).actions,['enable']);
// Left out of this NAS: turning it on would do nothing.
assert.deepEqual(view({...on,enabled:false,installed:false},true),{text:'missingAdmin',actions:['add']});
assert.deepEqual(view({...on,installed:false},false),{text:'off',actions:[]});
assert.deepEqual(view({...on,issued:false},false).actions,['issue']);
assert.equal(view({...on,addresses:[]},false).text,'noAddress');
// A forgotten computer must be removable even while the service is down.
assert.deepEqual(view({...on,running:false},false),{text:'notRunning',actions:['revoke']});

assert.equal(dav.address('windows','https://nas.example.com:8443','/dav/home/'),'https://nas.example.com:8443/dav/home/');
assert.equal(dav.address('linux','https://nas.example.com','/dav/shared/'),'davs://nas.example.com/dav/shared/');
const web={enabled:true,issued:false,account_password:true};
assert.deepEqual(dav.view({...web,enabled:false},false,true),{text:'off',actions:[]});
assert.deepEqual(dav.view({...web,enabled:false},true,true).actions,['enable']);
assert.deepEqual(dav.view(web,false,true),{text:'either',actions:['how','issue']});
// With a second factor there is nothing to connect with until a password is made.
assert.deepEqual(dav.view({...web,account_password:false},false,true),{text:'needed',actions:['issue']});
assert.deepEqual(dav.view({...web,issued:true},false,true).actions,['how','issue','revoke']);
assert.deepEqual(dav.view({...web,issued:true},false,false),{text:'plain',actions:['revoke']});
// Calendars alone need a password too, and what was made can go when all is off.
const alone={...web,enabled:false,pim:true};
assert.deepEqual(dav.view(alone,false,true),{text:'either',actions:['calendars','issue']});
assert.deepEqual(dav.view({...alone,issued:true},true,true),{text:'issued',actions:['calendars','issue','enable','revoke']});
assert.deepEqual(dav.view({...web,pim:true},false,true).actions,['how','calendars','issue']);
assert.deepEqual(dav.view({...web,enabled:false,issued:true},false,true),{text:'off',actions:['revoke']});

const sftp=require('../web/sftp-r297.js'),ssh={installed:true,enabled:true,usable:true,running:true,listening:true,problem:'',issued:true,addresses:['192.168.0.5'],port:2222};
assert.deepEqual(sftp.view(ssh,false),{text:'issued',actions:['how','issue','keys','revoke']});
for(const [change,admin,text,actions] of [[{installed:false,enabled:false},true,'missingAdmin',['add']],[{installed:false},false,'off',[]],[{enabled:false},true,'offAdmin',['enable']],[{enabled:false},false,'off',[]],
 [{usable:false},false,'name',[]],[{running:false},false,'notRunning',['revoke']],[{problem:'port-in-use'},false,'portInUse',['revoke']],[{problem:'sshd-config'},false,'broken',['revoke']],
 [{issued:false,listening:false},false,'ready',['issue','keys']],[{listening:false},false,'starting',['how','issue','keys','revoke']],[{addresses:[]},false,'noAddress',['how','issue','keys','revoke']]])
 assert.deepEqual(sftp.view({...ssh,...change},admin),{text,actions});
assert.deepEqual(sftp.command.rclone('192.168.0.5',2222,'bob.k')[0],'rclone config create nas sftp host=192.168.0.5 port=2222 user=bob.k shell_type=none');
assert.deepEqual(sftp.command.rclone('nas.lan',2222,'bob',true),['rclone config create nas sftp host=nas.lan port=2222 user=bob key_file=~/.ssh/id_ed25519 shell_type=none','rclone copy ./photos nas:photos --progress']);
assert.deepEqual(sftp.command.rsync('192.168.0.5',2222,'bob',false),["rsync -a -e 'ssh -p 2222' ./photos/ bob@192.168.0.5::home/photos/"]);
assert.equal(sftp.command.rsync('fd00::5',2222,'bob',true)[1],"rsync -a --delete -e 'ssh -p 2222' ./photos/ bob@[fd00::5]::home/photos/");

const nfs=require('../web/nfs-r288.js');
assert.deepEqual(nfs.split(' 192.168.0.5,192.168.0.6\n192.168.0.5; fd00::/64 '),['192.168.0.5','192.168.0.6','fd00::/64']);
assert.equal(nfs.command('linux','192.168.0.5','/shared'),"sudo mount -t nfs -o vers=3,tcp,port=2049,mountport=2049,nolock '192.168.0.5:/shared' /mnt/nas");
assert.match(nfs.command('mac','fd00::5','/a'),/resvport.*'\[fd00::5\]:\/a' ~\/nas$/);
assert.equal(nfs.fstab('192.168.0.5','/shared').split(' ').length,6);
const open={enabled:true,running:true,listening:true,problem:'',addresses:['192.168.0.5'],folders:[{shared:true}]};
assert.equal(nfs.view(open),'on');
const tv=require('../web/tv-r292.js'),shown={enabled:true,running:true,listening:true,problem:'',addresses:['192.168.0.5'],folders:[{shown:true,available:true},{shown:false,available:true}]};
assert.equal(tv.view(shown),'on');
for(const [change,said] of [[{installed:false},'missing'],[{enabled:false},'off'],[{folders:[{shown:false,available:true}]},'nothing'],[{folders:[{shown:true,available:false}]},'gone'],[{running:false},'notRunning'],[{problem:'port-in-use'},'portInUse'],[{problem:'calls-port-in-use'},'callsPortInUse'],[{problem:'anything'},'portUnavailable'],[{listening:false},'starting'],[{addresses:[]},'noAddress']])assert.equal(tv.view({...shown,...change}),said);
for(const [change,said] of [[{enabled:false},'off'],[{running:false},'notRunning'],[{problem:'port-in-use'},'portInUse'],[{problem:'port-unavailable'},'portUnavailable'],[{folders:[{shared:false}]},'nothing'],[{listening:false},'starting'],[{addresses:[]},'noAddress']])assert.equal(nfs.view({...open,...change}),said);
console.log('connect sections: ok');
