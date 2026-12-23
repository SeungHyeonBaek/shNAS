// Every activity the server records must have a readable name in both languages.
const fs=require('fs'),path=require('path'),assert=require('assert');
const root=path.join(__dirname,'..'),app=['ko','en'].map(name=>fs.readFileSync(path.join(root,`web/strings-${name}-r276.js`),'utf8')).join('');
const files=dir=>fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(dir,e.name)):e.name.endsWith('.rs')?[path.join(dir,e.name)]:[]);
const actions=new Set();
for(const file of files(path.join(root,'rust/src'))){
 const source=fs.readFileSync(file,'utf8').split(/#\[cfg\(test\)\]\s*mod tests/)[0];
 for(const call of source.matchAll(/\baudit\w*\(|INSERT INTO audit_log/g))
  for(const name of source.slice(call.index,call.index+260).split(';')[0].matchAll(/["']([a-z_-]+(?:\.[a-z_-]+)+)["']/g))actions.add(name[1]);
}
assert(actions.size>100,'the scan must still find the audit calls');
const count=name=>app.split(`'audit.${name}':`).length-1;
const missing=[...actions].filter(name=>count(name)!==2).sort();
assert.deepStrictEqual(missing,[],'activities without exactly one Korean and one English name');
console.log(`ok ${actions.size} activity names`);
