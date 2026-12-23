/* r272: one way to hand over a file this page made itself: a recovery kit, a decrypted file,
   an add-on manifest. A browser downloads it. The Android app cannot download such a file, so
   it is given to the app piece by piece, and nobody is told it was saved before it was. */
(()=>{'use strict';
const PIECE=1536*1024; // a multiple of three, so every piece is whole base64
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const base64=blob=>new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(reader.result.slice(reader.result.indexOf(',')+1));reader.onerror=()=>reject(reader.error);reader.readAsDataURL(blob);});
// Throws when this app is too old to save anything.
function ready(){if(window.ShNASAndroid&&typeof window.ShNASAndroid.beginSave!=='function')throw Error(text('이 버전의 앱은 이 파일을 저장할 수 없습니다. 앱을 업데이트하거나 휴대폰의 브라우저에서 저장하세요.','This version of the app cannot save this file. Update the app, or save it in the browser of your phone.'));}
async function toApp(app,blob,name){
 const failed=()=>Error(text('휴대폰에 저장하지 못했습니다. 빈 공간을 확인하세요.','It could not be saved on the phone. Check the free space.'));
 const id=app.beginSave(name,blob.type||'application/octet-stream');if(!id)throw failed();
 try{
  for(let at=0;at<blob.size;at+=PIECE)if(!app.appendSave(id,await base64(blob.slice(at,at+PIECE))))throw failed();
  if(!app.finishSave(id))throw failed();
 }catch(error){app.cancelSave(id);throw error;}
}
function toBrowser(blob,name){
 const url=URL.createObjectURL(blob),link=Object.assign(document.createElement('a'),{href:url,download:name,rel:'noopener'});
 document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(url),60000);
}
window.shnasSaveFile=Object.assign(async(blob,name)=>{
 ready();
 const safe=String(name||'').split(/[\\/]/).pop()||'shnas-file';
 if(window.ShNASAndroid)await toApp(window.ShNASAndroid,blob,safe);else toBrowser(blob,safe);
},{ready});
})();
