/* r311: hands files or a link to another app of the device, through the share sheet of the system. */
window.ShNASSend=(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
/** Opens the sheet. False: the press is too long ago, and the browser wants another one. */
async function sheet(data){
 try{await navigator.share(data);return true}
 catch(error){if(error.name==='AbortError')return true;if(error.name==='NotAllowedError')return false;throw error}
}
let stop=()=>{};
async function link(address,title){if(!await sheet({title,url:address}))throw Error(text('한 번 더 눌러 주세요.','Please press once more.'))}
/** The files are fetched first, for the sheet takes them whole. */
async function files(entries,space){
 const total=entries.reduce((sum,x)=>sum+(x.size||0),0),controller=new AbortController(),generation=sessionGeneration;
 const dialog=document.createElement('dialog');dialog.className='ui-confirm-dialog send-dialog';dialog.setAttribute('aria-labelledby','sendTitle');
 const node=(tag,values)=>Object.assign(document.createElement(tag),values);
 const title=node('h2',{id:'sendTitle',textContent:text('다른 앱으로 보내기','Send to another app')}),status=node('p',{textContent:text('파일을 가져오는 중입니다.','Getting the files ready.')}),bar=node('progress',{max:Math.max(total,1),value:0});
 status.setAttribute('role','status');bar.setAttribute('aria-label',title.textContent);
 const actions=node('div',{className:'modal-actions'}),cancel=node('button',{type:'button',textContent:t('action.cancel')}),go=node('button',{type:'button',className:'lime',textContent:text('보내기','Send'),hidden:true});
 const close=()=>{controller.abort();if(dialog.open)dialog.close();dialog.remove()};stop();stop=close;
 cancel.onclick=close;dialog.addEventListener('cancel',event=>{event.preventDefault();close()});
 actions.append(cancel,go);dialog.append(title,status,bar,actions);document.body.append(dialog);dialog.showModal();
 try{
  const ready=[];let had=0;
  for(const entry of entries){
   const answer=await request('/api/v2/files/download?'+new URLSearchParams({scope:space,path:entry.path}),{signal:controller.signal}),parts=[],reader=answer.body.getReader();
   for(;;){const {done,value}=await reader.read();if(done)break;parts.push(value);had+=value.length;bar.value=had}
   ready.push(new File(parts,entry.name,{type:sendKind(entry)}));
  }
  if(controller.signal.aborted||generation!==sessionGeneration)return close();
  const fails=error=>{status.textContent=error.message;bar.hidden=go.hidden=true};
  // The first try may come too long after the press. After a fresh one a refusal is about the files.
  const send=async fresh=>{
   go.disabled=true;
   try{
    if(await sheet({files:ready}))return close();
    if(fresh)throw Error(text('이 브라우저는 이 파일을 다른 앱으로 넘기지 못합니다. 내려받거나 공유 링크를 쓰세요.','This browser does not pass these files on. Download them or use a share link.'));
    bar.hidden=true;go.hidden=false;status.textContent=text('준비됐습니다. 보내기를 누르세요.','Ready. Press Send.');
   }catch(error){fails(error)}finally{go.disabled=false;if(!go.hidden)go.focus()}
  };
  go.onclick=()=>void send(true);
  await send(false);
 }catch(error){
  if(controller.signal.aborted)return;
  status.textContent=error.message;bar.hidden=true;
 }
}
return {link,files,stop:()=>stop()};
})();
