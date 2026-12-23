#!/usr/bin/env node
'use strict';
// The page's scripts share one global scope, and some arrive only when a page is opened. This
// refuses a script that uses a name nobody declares, which is what is left behind when a
// function moves to another file and one of the things it needs does not.
const fs=require('node:fs'),path=require('node:path'),acorn=require('acorn');
const web=path.resolve(__dirname,'..','web'),read=file=>fs.readFileSync(path.join(web,file),'utf8');
const BROWSER=new Set(`undefined NaN Infinity arguments globalThis window self document navigator location history screen console performance crypto caches indexedDB localStorage sessionStorage
Object Array String Number Boolean Symbol BigInt Math JSON Date RegExp Promise Proxy Reflect Intl Map Set WeakMap WeakSet WeakRef Error TypeError RangeError SyntaxError AggregateError DOMException
ArrayBuffer SharedArrayBuffer DataView Uint8Array Uint8ClampedArray Uint16Array Uint32Array Int8Array Int16Array Int32Array Float32Array Float64Array BigUint64Array
parseInt parseFloat isNaN isFinite encodeURIComponent decodeURIComponent encodeURI decodeURI btoa atob escape unescape structuredClone queueMicrotask
setTimeout clearTimeout setInterval clearInterval requestAnimationFrame cancelAnimationFrame requestIdleCallback cancelIdleCallback fetch alert confirm prompt open close print matchMedia getComputedStyle getSelection scrollTo scrollBy scrollY scrollX innerWidth innerHeight devicePixelRatio visualViewport addEventListener removeEventListener dispatchEvent isSecureContext origin postMessage createImageBitmap reportError
Event CustomEvent MouseEvent PointerEvent KeyboardEvent InputEvent DragEvent MessageEvent PopStateEvent EventTarget EventSource WebSocket Worker MessageChannel BroadcastChannel AbortController AbortSignal
URL URLSearchParams Headers Request Response FormData Blob File FileReader FileList XMLHttpRequest TextEncoder TextDecoder ReadableStream WritableStream TransformStream CompressionStream DecompressionStream
Node Element HTMLElement HTMLInputElement HTMLTextAreaElement HTMLSelectElement HTMLButtonElement HTMLMediaElement HTMLVideoElement HTMLAudioElement HTMLImageElement HTMLDialogElement HTMLAnchorElement HTMLCanvasElement HTMLFormElement SVGElement DocumentFragment DOMParser XMLSerializer NodeFilter Range Image Audio Option MediaSource ManagedMediaSource SourceBuffer MediaMetadata ImageData OffscreenCanvas VideoFrame VideoDecoder VideoEncoder EncodedVideoChunk AudioContext webkitAudioContext OfflineAudioContext DataTransfer CSS
MutationObserver ResizeObserver IntersectionObserver PerformanceObserver Notification PushManager PublicKeyCredential ServiceWorkerRegistration VTTCue`.split(/\s+/));
const skip=new Set(['type','start','end']);
const patternNames=n=>!n?[]:n.type==='Identifier'?[n.name]:n.type==='ObjectPattern'?n.properties.flatMap(p=>patternNames(p.type==='RestElement'?p.argument:p.value)):n.type==='ArrayPattern'?n.elements.flatMap(patternNames):n.type==='AssignmentPattern'?patternNames(n.left):n.type==='RestElement'?patternNames(n.argument):[];
const isFunction=n=>/^(FunctionDeclaration|FunctionExpression|ArrowFunctionExpression)$/.test(n.type);
const children=n=>Object.keys(n).filter(k=>!skip.has(k)).flatMap(k=>Array.isArray(n[k])?n[k].map(c=>[c,k]):[[n[k],k]]).filter(([c])=>c&&typeof c==='object'&&c.type);

// Names a function (or the file) declares itself. Blocks are not told apart; that is enough here.
function declared(root){
  const names=new Set();
  (function walk(n){
    if(n.type==='VariableDeclarator')patternNames(n.id).forEach(x=>names.add(x));
    if(n.type==='CatchClause')patternNames(n.param).forEach(x=>names.add(x));
    if((n.type==='FunctionDeclaration'||n.type==='ClassDeclaration')&&n!==root){names.add(n.id.name);if(n.type==='FunctionDeclaration')return}
    if(isFunction(n)&&n!==root)return;
    children(n).forEach(([c])=>walk(c));
  })(root);
  if(isFunction(root)){root.params.flatMap(patternNames).forEach(x=>names.add(x));if(root.id)names.add(root.id.name)}
  return names;
}
function analyze(source){
  const tree=acorn.parse(source,{ecmaVersion:'latest',locations:true}),free=new Map(),shared=declared(tree),asked=new Set();
  // window.NAME = … is a declaration too; so is root.NAME = … in a file that also runs in Node.
  // typeof NAME and window.NAME ask whether an optional name exists; after that it may be used.
  (function walk(n,scopes,parent,key){
    if(n.type==='AssignmentExpression'&&n.left.type==='MemberExpression'&&/^(window|globalThis|self|root|global)$/.test(n.left.object.name)&&!n.left.computed)shared.add(n.left.property.name);
    if(n.type==='MemberExpression'&&n.object.name==='window'&&!n.computed)asked.add(n.property.name);
    if(n.type==='UnaryExpression'&&n.operator==='typeof'&&n.argument.type==='Identifier')asked.add(n.argument.name);
    if(isFunction(n))scopes=[...scopes,declared(n)];
    if(n.type==='Identifier'){
      const plainName=(parent?.type==='MemberExpression'&&key==='property'&&!parent.computed)||(/^(Property|MethodDefinition|PropertyDefinition)$/.test(parent?.type)&&key==='key'&&!parent.computed)||/^(LabeledStatement|BreakStatement|ContinueStatement|MetaProperty)$/.test(parent?.type);
      if(!plainName&&!scopes.some(s=>s.has(n.name))&&!free.has(n.name))free.set(n.name,n.loc.start.line);
      return;
    }
    children(n).forEach(([c,k])=>walk(c,scopes,n,k));
  })(tree,[],null,'');
  asked.forEach(name=>free.delete(name));
  return {free,shared};
}
function unknownNames(sources){
  const parts=Object.entries(sources).map(([file,source])=>({file,...analyze(source)})),known=new Set(parts.flatMap(p=>[...p.shared]));
  return parts.flatMap(({file,free})=>[...free].filter(([name])=>!known.has(name)&&!BROWSER.has(name)).map(([name,line])=>`${file}:${line} ${name}`));
}

// The check itself: a missing name is found, a declared or local one is not reported.
const selfTest=unknownNames({'a.js':'const used=1;function f(x){const y=x;return y+used+other(y)}','b.js':'function other(z){try{lost(z)}catch(e){return e}}window.seen=1;seen;({key:1}).key'});
if(selfTest.join()!=='b.js:1 lost')throw Error('self test: '+selfTest);

const loaded=[...read('index.html').matchAll(/<script\b[^>]*\bsrc="\/assets\/([^"?]+)/g)].map(m=>m[1]).filter(f=>!f.startsWith('vendor/'));
const onDemand=[...read('app-ui-r217.js').matchAll(/['"]([a-z0-9-]+\.js)\?v=/g)].map(m=>m[1]);
const files=[...new Set([...loaded,...onDemand])].filter(f=>!/^(office|player)\.js$/.test(f));
const unknown=unknownNames(Object.fromEntries(files.map(f=>[f,read(f)])));
console.log(JSON.stringify({passed:!unknown.length,files:files.length,unknown},null,2));
process.exit(unknown.length?1:0);
