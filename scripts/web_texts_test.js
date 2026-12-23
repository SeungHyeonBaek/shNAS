#!/usr/bin/env node
'use strict';
// Every text exists in both languages, every text a script or page names exists, and no text is
// left behind when the screen that showed it goes away.
const fs=require('node:fs'),path=require('node:path'),acorn=require('acorn');
const web=path.resolve(__dirname,'..','web'),KEY=/^[a-zA-Z]+\.[\w.-]+$/,PREFIX=/^[a-zA-Z]+\.([\w-]+\.)*[\w-]*$/,MARKUP=/data-(?:i18n[a-z-]*|tip-key)="([^"]+)"/g;
const files=fs.readdirSync(web).filter(f=>/\.(js|html)$/.test(f)&&!/^(rhwp|office|hwp)/.test(f));
const texts={ko:new Set(),en:new Set()},named=new Set(),called=new Map(),prefixes=new Set();
const language=source=>/STRINGS\.(ko|en)\b/.exec(source)?.[1];
for(const file of files){
  const source=fs.readFileSync(path.join(web,file),'utf8');
  if(file.endsWith('.html')){for(const m of source.matchAll(MARKUP)){named.add(m[1]);called.set(m[1],file)}continue}
  (function walk(n,lang){
    if(!n||typeof n!=='object')return;
    if(Array.isArray(n))return n.forEach(x=>walk(x,lang));
    if(n.type==='VariableDeclarator'&&n.id.name==='STRINGS'&&n.init.type==='ObjectExpression'){for(const p of n.init.properties)walk(p.value,p.key.name||p.key.value);return}
    if(n.type==='CallExpression'&&source.startsWith('Object.assign(STRINGS',n.start)){lang=language(source.slice(n.start,n.start+40));if(lang){n.arguments.slice(1).forEach(x=>walk(x,lang));return}}
    if(n.type==='Property'&&lang&&KEY.test(n.key.value||'')){texts[lang]?.add(n.key.value);walk(n.value,null);return}
    // t('some.key') must exist. Any other literal that equals a key counts as a use of it.
    if(n.type==='CallExpression'&&n.callee.name==='t'&&n.arguments[0]?.type==='Literal'&&KEY.test(n.arguments[0].value)&&!n.arguments[0].value.endsWith('.'))called.set(n.arguments[0].value,file);
    if(n.type==='Literal'&&typeof n.value==='string'){named.add(n.value);for(const m of n.value.matchAll(MARKUP))named.add(m[1]);if(PREFIX.test(n.value)&&n.value.endsWith('.'))prefixes.add(n.value)}
    if(n.type==='BinaryExpression'&&n.operator==='+'&&n.left.type==='Literal'&&PREFIX.test(n.left.value))prefixes.add(n.left.value);
    if(n.type==='TemplateLiteral'&&n.expressions.length){const start=n.quasis[0].value.cooked||'';if(PREFIX.test(start))prefixes.add(start)}
    if(n.type==='TemplateElement')for(const m of (n.value.cooked||'').matchAll(MARKUP))named.add(m[1]);
    for(const k in n)if(k!=='type')walk(n[k],lang);
  })(acorn.parse(source,{ecmaVersion:'latest',sourceType:/^(import|export) /m.test(source)?'module':'script'}),null);
}
const all=new Set([...texts.ko,...texts.en]),problems={
  only_korean:[...texts.ko].filter(k=>!texts.en.has(k)),only_english:[...texts.en].filter(k=>!texts.ko.has(k)),
  missing:[...called].filter(([k])=>!all.has(k)).map(([k,f])=>f+' '+k),
  unused:[...all].filter(k=>!named.has(k)&&![...prefixes].some(p=>k.startsWith(p))),
};
if(all.size<1000)throw Error('the text tables were not found');
const passed=Object.values(problems).every(list=>!list.length);
console.log(JSON.stringify({passed,texts:all.size,problems},null,2));
process.exit(passed?0:1);
