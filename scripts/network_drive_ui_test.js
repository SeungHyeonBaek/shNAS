#!/usr/bin/env node
// Addresses and states of the network drive section.
const assert=require('node:assert/strict');
const {address,guess,order,view}=require('../web/network-drive-r263.js');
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
assert.deepEqual(view({...on,issued:false},false).actions,['issue']);
assert.equal(view({...on,addresses:[]},false).text,'noAddress');
// A forgotten computer must be removable even while the service is down.
assert.deepEqual(view({...on,running:false},false),{text:'notRunning',actions:['revoke']});
console.log('network drive section: ok');
