// Verifies the service worker's plaintext->ciphertext offset mapping against the
// same AES-GCM layout the browser upload path produces. A wrong mapping would show
// up as silent corruption, so this runs on every build.
const crypto=require('crypto');
const {webcrypto}=crypto;
const subtle=webcrypto.subtle;
const TAG=28;
function aad(id,index,size){return Buffer.from('shNAS-vault-v1:part:'+id+':'+index+':'+size)}
async function build(id,size,chunkSize){
 const raw=webcrypto.getRandomValues(new Uint8Array(32));
 const key=await subtle.importKey('raw',raw,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
 // getRandomValues caps at 64 KiB per call, so a multi-megabyte body is filled in
 // slices. The content only needs to be non-repeating, not cryptographic.
 const plain=new Uint8Array(size);
 for(let offset=0;offset<size;offset+=65536)webcrypto.getRandomValues(plain.subarray(offset,Math.min(size,offset+65536)));
 const chunkCount=Math.ceil(size/chunkSize);
 const parts=[];
 for(let index=0;index<chunkCount;index++){
  const from=index*chunkSize,to=Math.min(size,from+chunkSize);
  const nonce=webcrypto.getRandomValues(new Uint8Array(12));
  const sealed=new Uint8Array(await subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:aad(id,index,size)},key,plain.subarray(from,to)));
  const payload=new Uint8Array(nonce.length+sealed.length);
  payload.set(nonce);payload.set(sealed,nonce.length);
  parts.push(payload);
 }
 const cipher=Buffer.concat(parts.map(Buffer.from));
 return {key,plain,cipher,chunkCount,chunkSize,size,id};
}
// Mirrors sw.js: chunk index -> ciphertext byte range.
function rangeOf(session,index){
 const plainLength=Math.min(session.chunkSize,Math.max(0,session.size-index*session.chunkSize));
 const start=index*(session.chunkSize+TAG);
 return {start,end:start+plainLength+TAG-1,plainLength};
}
async function chunkPlain(session,index){
 const {start,end,plainLength}=rangeOf(session,index);
 const payload=session.cipher.subarray(start,end+1);
 if(payload.length!==plainLength+TAG)throw new Error('range-mismatch index='+index);
 return new Uint8Array(await subtle.decrypt(
  {name:'AES-GCM',iv:payload.subarray(0,12),additionalData:aad(session.id,index,session.size)},
  session.key,payload.subarray(12)
 ));
}
async function span(session,start,end){
 const out=[];
 let index=Math.floor(start/session.chunkSize),cursor=start;
 while(cursor<=end&&index<session.chunkCount){
  const plain=await chunkPlain(session,index);
  const base=index*session.chunkSize;
  const from=Math.max(0,cursor-base),to=Math.min(plain.length,end-base+1);
  if(to>from){out.push(Buffer.from(plain.subarray(from,to)));cursor=base+to}
  index++;
 }
 return Buffer.concat(out);
}
function parseRange(raw,size){
 if(!raw)return {start:0,end:Math.max(0,size-1),partial:false};
 const m=/^bytes=(\d*)-(\d*)$/.exec(String(raw).trim());
 if(!m)return null;
 const left=m[1],right=m[2];
 let start,end;
 if(left){start=Number(left);end=right?Number(right):size-1}
 else if(right){const c=Number(right);if(!c)return null;start=Math.max(0,size-c);end=size-1}
 else return null;
 if(!Number.isFinite(start)||!Number.isFinite(end)||start>end||start>=size)return null;
 return {start,end:Math.min(end,size-1),partial:true};
}
let failures=0,checks=0;
function check(name,pass){
 checks++;
 if(!pass){failures++;console.log('FAIL '+name)}
}
(async()=>{
 // Sizes chosen so the last chunk is partial in one case and exact in the other.
 for(const [size,chunkSize] of [[5_000_000,1_048_576],[4_194_304,1_048_576],[1,1_048_576],[3_145_729,1_048_576]]){
  const session=await build('item-'+size,size,chunkSize);
  check('ciphertext-size s='+size,session.cipher.length===size+session.chunkCount*TAG);
  const whole=await span(session,0,size-1);
  check('whole-file s='+size,Buffer.from(session.plain).equals(whole));
  const spots=[0,1,chunkSize-1,chunkSize,chunkSize+1,Math.floor(size/2),size-2,size-1].filter(v=>v>=0&&v<size);
  for(const start of spots){
   const end=Math.min(size-1,start+Math.floor(chunkSize*1.5));
   const got=await span(session,start,end);
   const want=Buffer.from(session.plain.subarray(start,end+1));
   check('span '+start+'-'+end+' s='+size,got.equals(want));
  }
  // A seek near the end is what a scrub does, and it must not read past the file.
  const tail=await span(session,Math.max(0,size-5),size-1);
  check('tail s='+size,tail.equals(Buffer.from(session.plain.subarray(Math.max(0,size-5)))));
 }
 check('range-open',JSON.stringify(parseRange('bytes=100-',1000))==='{"start":100,"end":999,"partial":true}');
 check('range-suffix',JSON.stringify(parseRange('bytes=-100',1000))==='{"start":900,"end":999,"partial":true}');
 check('range-clamped',JSON.stringify(parseRange('bytes=0-99999',1000))==='{"start":0,"end":999,"partial":true}');
 check('range-none',parseRange('',1000).partial===false);
 check('range-bad-unit',parseRange('items=0-1',1000)===null);
 check('range-inverted',parseRange('bytes=500-100',1000)===null);
 check('range-past-end',parseRange('bytes=1000-',1000)===null);
 check('range-empty-suffix',parseRange('bytes=-0',1000)===null);
 console.log((failures?'VAULT_RANGE_FAIL ':'VAULT_RANGE_OK ')+(checks-failures)+'/'+checks+' checks');
 process.exit(failures?1:0);
})().catch(error=>{console.log('VAULT_RANGE_ERROR '+error.message);process.exit(1)});
