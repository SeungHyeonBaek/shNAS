'use strict';
// A file made in the page reaches the person: as a download in a browser, in pieces in the app.
const assert=require('assert'),fs=require('fs'),path=require('path'),vm=require('vm');
const source=fs.readFileSync(path.join(__dirname,'../web/save-file-r272.js'),'utf8');
class FileReader{readAsDataURL(blob){blob.arrayBuffer().then(buffer=>{this.result='data:;base64,'+Buffer.from(buffer).toString('base64');this.onload()})}}
function page(app){
 const links=[],window={ShNASAndroid:app};
 const document={documentElement:{lang:'en'},body:{append(){}},createElement:()=>({click(){links.push(this)},remove(){}})};
 vm.runInNewContext(source,{window,document,FileReader,Blob,Error,Object,setTimeout:()=>0,URL:{createObjectURL:()=>'blob:x',revokeObjectURL(){}}});
 return {save:window.shnasSaveFile,links};
}
function app(room=Infinity){
 const saved={},open={},cancelled=[];
 return {saved,cancelled,beginSave(name){open.a={name,parts:[]};return 'a'},
  appendSave(id,piece){room-=piece.length;if(room<0)return false;open[id].parts.push(Buffer.from(piece,'base64'));return true},
  finishSave(id){saved[open[id].name]=Buffer.concat(open[id].parts);return true},cancelSave(id){cancelled.push(id)}};
}
(async()=>{
 const browser=page();await browser.save(new Blob(['x']),'../a/nas.kit');
 assert.deepStrictEqual(browser.links.map(link=>link.download),['nas.kit']);
 const big=Buffer.alloc(4*1024*1024+7);for(let i=0;i<big.length;i++)big[i]=i*31>>3;
 const phone=app(),shell=page(phone);await shell.save(new Blob([big]),'big.bin');await shell.save(new Blob([]),'empty');
 assert(phone.saved['big.bin'].equals(big));assert.strictEqual(phone.saved.empty.length,0);assert.strictEqual(shell.links.length,0);
 const full=app(100);await assert.rejects(page(full).save(new Blob([big]),'big.bin'),/could not be saved/);
 assert.deepStrictEqual([Object.keys(full.saved),full.cancelled],[[],['a']]);
 const old=page({});await assert.rejects(old.save(new Blob(['x']),'nas.kit'),/Update the app/);assert.throws(old.save.ready,/Update the app/);
 // Everything the page saves goes through here, or the app would lose it without a word.
 for(const name of fs.readdirSync(path.join(__dirname,'../web')).filter(name=>name.endsWith('.js')&&name!=='save-file-r272.js'))
  assert(!/createObjectURL[\s\S]{0,300}\.download=/.test(fs.readFileSync(path.join(__dirname,'../web',name),'utf8')),name+' saves a file by itself');
 console.log('save file: passed');
})();
