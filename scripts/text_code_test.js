#!/usr/bin/env node
'use strict';
// A text file is read in the encoding it has and written back with its own line ends.
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const source=fs.readFileSync(path.join(__dirname,'../web/text-code.js'),'utf8');
(async()=>{
 const {readText,writeText}=await import('data:text/javascript,'+encodeURIComponent(source));
 const again=bytes=>{const file=readText(bytes);return Buffer.from(writeText(file.text.replace(/\r\n?/g,'\n'),file))};
 for(const text of ['','a','a\nb\n','a\r\nb\r\n','a\rb\r','\ufeffa\r\nb','한글 é 🙂\n'])assert.equal(again(Buffer.from(text)).toString(),text,JSON.stringify(text));
 const korean=readText(Buffer.from([0xb0,0xa1,0x0d,0x0a,0xb3,0xaa]));
 assert.deepEqual([korean.text,korean.encoding,korean.newline],['가\r\n나','euc-kr','\r\n']);
 assert.equal(readText(Buffer.from([0xff,0xfe,0x00,0xac,0x0a,0x00])).text,'가\n');
 assert.equal(readText(Buffer.from([0x63,0x61,0x66,0xe9,0x20])).text,'café ');
 assert.equal(readText(Buffer.from([0x61,0x00,0x62])).binary,true);
 const cut=readText(Buffer.from('안녕하세요 로그').subarray(0,-1));
 assert.deepEqual([cut.text.startsWith('안녕하세요 '),cut.encoding,cut.damaged],[true,'utf-8',true],'a log that was cut off stays Korean');
 const stray=readText(Buffer.from([0xb0,0xa1,0xb3,0xaa,0xff,0x20,0xb0,0xa1]));
 assert.deepEqual([stray.text.startsWith('가나'),stray.encoding,stray.damaged],[true,'euc-kr',true]);
 assert.equal(readText(Buffer.from([0x49,0x74,0x92,0x73,0x20,0xc4,0x72,0x7a,0x74,0x65])).text,'It’s Ärzte');
 assert.equal(readText(Buffer.from('a\r\nb\nc\nd')).newline,'\n','most lines decide');
 console.log('text code: ok');
})();
