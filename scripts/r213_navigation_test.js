const assert=require('node:assert/strict');
const {decodePreferences:d,swipeDirection:s,adjacentIndex:a}=require('../web/media-navigation-r213.js');
let count=0;function test(name,fn){fn();count++;console.log('PASS '+name);}
test('buttons opt in, swipe independent',()=>assert.deepEqual(d(null),{buttons:false,swipe:true}));
test('stored true and false are retained',()=>assert.deepEqual(d('{"v":1,"buttons":true,"swipe":false}'),{buttons:true,swipe:false}));
for(const raw of ['', 'no-json', '[]','null','{"v":2,"buttons":true}','a'.repeat(513)])test('invalid bounded preference '+String(raw).slice(0,30),()=>assert.deepEqual(d(raw),{buttons:false,swipe:true}));
test('truthy strings cannot enable buttons',()=>assert.deepEqual(d('{"v":1,"buttons":"true","swipe":0}'),{buttons:false,swipe:true}));
const g={width:390,dx:-120,dy:2,elapsed:200};
test('left swipe means next',()=>assert.equal(s(g),1));test('right means previous',()=>assert.equal(s({...g,dx:120}),-1));
for(const change of [{cancelled:true},{multitouch:true},{dx:32},{dy:90},{width:NaN},{elapsed:Infinity},{elapsed:NaN},{elapsed:2000},{elapsed:-1},{dx:Infinity}])test('invalid or conflicting gesture '+JSON.stringify(change),()=>assert.equal(s({...g,...change}),0));
const rows=[{kind:'video'},{kind:'image'},{kind:'document'},{kind:'video'}],kind=r=>r.kind;
test('video navigation skips non-videos',()=>assert.equal(a(rows,0,1,'video',kind),3));test('reverse skips non-videos',()=>assert.equal(a(rows,3,-1,'video',kind),0));
test('last does not wrap',()=>assert.equal(a(rows,3,1,'video',kind),-1));test('invalid current item rejected',()=>assert.equal(a(rows,-1,1,'video',kind),-1));
console.log(JSON.stringify({kind:'r213-navigation-unit',passed:true,count}));
