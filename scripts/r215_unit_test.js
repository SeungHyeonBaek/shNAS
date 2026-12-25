'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');const web=path.join(__dirname,'../web');const {parseSubtitles,parseSmi,decodeSubtitles,cleanHistory}=require(path.join(web,'media-experience-r215.js'));let count=0;
function test(name,fn){fn();count++;console.log('PASS '+name);}
test('SRT milliseconds and multiple cues',()=>{const c=parseSubtitles('1\n00:01:01,250 --> 00:01:05,000\n안녕\n\n2\n00:02:00,000 --> 00:02:01,000\nworld');assert.equal(c.length,2);assert.equal(c[0].start,61.25);});
test('WebVTT BOM, CRLF, optional hours',()=>{const c=parseSubtitles('\uFEFFWEBVTT\r\n\r\n01:02.005 --> 01:04.400\r\nTest');assert.equal(c[0].start,62.005);});
test('Subtitle markup never becomes executable HTML',()=>{assert.equal(parseSubtitles('1\n00:00:01,000 --> 00:00:02,000\n<img src=x onerror=alert(1)>hello')[0].text,'hello');});
test('Backward cue rejected',()=>assert.throws(()=>parseSubtitles('00:00:05.000 --> 00:00:04.000\nx')));
test('No cues rejected',()=>assert.throws(()=>parseSubtitles('plain text')));
const SMI=`<SAMI><HEAD><STYLE><!-- .KRCC {Name:Korean; lang:ko-KR;} --></STYLE></HEAD><BODY>
<SYNC Start=1000><P Class=KRCC>첫 줄<br>둘째 &amp; <i>줄</i>
<SYNC Start=1000><P Class=ENCC>first
<SYNC Start=3500><P Class=KRCC>&nbsp;
<sync start="4000"><p class="KRCC">마지막</BODY></SAMI>`;
test('SAMI: a line lasts until the next of its language',()=>assert.deepEqual(parseSmi(SMI),[{language:'KRCC',cues:[{start:1,text:'첫 줄\n둘째 & 줄',end:3.5},{start:4,text:'마지막',end:9}]},{language:'ENCC',cues:[{start:1,text:'first',end:6}]}]));
test('SAMI without a line rejected',()=>assert.throws(()=>parseSmi('<SAMI><BODY><SYNC Start=1><P>&nbsp;')));
test('SAMI markup never becomes HTML',()=>assert.equal(parseSmi('<sync start=1><p>&lt;b&gt;<img src=x onerror=alert(1)>x')[0].cues[0].text,'<b>x'));
test('SAMI made to be slow is not',()=>{const began=Date.now();for(const bad of ['<sync ','<sync start=1 ','<!--','<sync start=1><p ','<sync start=1>'+'<'.repeat(60000)])try{parseSmi(bad.repeat(bad.length>100?60:Math.floor(4e6/bad.length)))}catch{}assert.ok(Date.now()-began<4000,String(Date.now()-began))});
test('SRT made to be slow is not',()=>{const began=Date.now(),cue='00:00:01.000 --> 00:00:02.000';for(const bad of [cue+' '.repeat(4e6)+'\u2028x\u2028x',(cue+'\n'+'<'.repeat(8190)+'\n\n').repeat(480),(cue+'\n'+'x\n'.repeat(4000)+'\n').repeat(480)])parseSubtitles(bad.slice(0,4*1024*1024));assert.ok(Date.now()-began<4000,String(Date.now()-began))});
test('SAMI with more languages than there are rejected',()=>assert.throws(()=>parseSmi(Array.from({length:20},(_,i)=>`<sync start=${i}><p class=X${i}>x`).join('')),/languages/));
test('Encoding is found without being asked',()=>{const buffer=(...bytes)=>new Uint8Array(bytes).buffer;assert.equal(decodeSubtitles(new TextEncoder().encode('안녕').buffer),'안녕');assert.equal(decodeSubtitles(buffer(0xbe,0xc8,0xb3,0xe7)),'안녕');assert.equal(decodeSubtitles(buffer(0xff,0xfe,0x48,0xc5)),'안');assert.throws(()=>decodeSubtitles(buffer(0xff,0xff,0xff)))});
test('Files above bound rejected',()=>assert.throws(()=>parseSubtitles('x'.repeat(4*1024*1024+1))));
test('Oversized cue rejected',()=>assert.throws(()=>parseSubtitles('00:00:01.000 --> 00:00:02.000\n'+'x'.repeat(8193))));
const now=Date.now(),good={id:'a'.repeat(64),t:12,d:40,saved:now};
test('History accepts bounded identity-only schema',()=>assert.deepEqual(cleanHistory([{...good,url:'/private/path',name:'secret'}]),[good]));
test('History removes invalid, complete, expired and future entries',()=>assert.equal(cleanHistory([good,{...good,id:'path'},{...good,t:39},{...good,saved:now-31*86400000},{...good,saved:now+86400000}]).length,1));
test('History caps at 100',()=>assert.equal(cleanHistory(Array.from({length:200},(_,i)=>({...good,id:i.toString(16).padStart(64,'0')}))).length,100));
test('Malformed history falls back safely',()=>assert.deepEqual(cleanHistory('{'),[]));
const app=fs.readFileSync(path.join(web,'app-ui-r217.js'),'utf8'),position=fs.readFileSync(path.join(web,'browse-position-r215.js'),'utf8'),nav=fs.readFileSync(path.join(web,'media-navigation-r215.js'),'utf8'),details=fs.readFileSync(path.join(web,'ui-details-r215.js'),'utf8');
test('Return position is memory-only and principal-fenced',()=>{assert.ok(!/localStorage|sessionStorage|indexedDB/.test(position));assert.ok(position.includes('saved.identity!==identity()'));});
test('Closing viewer no longer falls back to first file row',()=>{const code=app.slice(app.indexOf('function closeViewer(){'),app.indexOf('function viewerFocusable'));assert.ok(code.includes('ShNASBrowsePosition?.restore'));assert.ok(!code.includes("#fileList [data-path]"));});
test('Search publication guarded beyond request abort',()=>{assert.ok(app.includes('sequence===searchSequence'));assert.ok(app.includes('requestedScope===scope&&requestedPath===path'));assert.ok(app.includes("'compositionend'"));});
test('Password remasks on theme transition',()=>assert.ok(details.includes('!enabled||!visible(p.input)')));
test('Gallery loader restricted to approved immutable public assets',()=>assert.ok(app.includes("Object.hasOwn(files,name)")));
test('Navigation passes fit/repeat through exported playback state',()=>assert.ok(nav.includes('old?.exportPlayback?.()')&&nav.includes('current.applyPlayback?.(playback)')));
console.log(JSON.stringify({passed:true,count,scope:'Pure parsers, persistence bounds and source contracts; browser suite covers state and geometry.'}));
