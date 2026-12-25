/* r215 actions: guarded dialogs, verified-trash Undo, explicit failed-only retry.
 * No credentials, file content or operation history is persisted by this module. */
(()=>{'use strict';if(window.ShNASFileActions)return;
const sessions=new Set(),banners=new Set();let pendingBatch=false;
const text=(a,b)=>document.documentElement.lang.startsWith('ko')?a:b;
function stamp(){return {generation:sessionGeneration,owner:me?.id,scope,path,page:currentPage};}
function current(x){return x&&x.generation===sessionGeneration&&x.owner===me?.id&&!!me;}
function makeButton(a,b,fn,cls=''){const e=document.createElement('button');e.type='button';e.className=cls;e.textContent=text(a,b);e.onclick=fn;return e;}
function reset(){for(const cancel of [...sessions])cancel();for(const b of [...banners]){clearTimeout(b.timer);b.node.remove();}banners.clear();pendingBatch=false;}
// Results of file actions wait here, at the edge of the screen, newest first.
function stack(){let node=document.querySelector('.ui-action-stack');if(!node){node=document.createElement('div');node.className='ui-action-stack';document.body.append(node);}return node;}
function confirm(message,options={}){
 const origin=stamp();if(!current(origin)||sessions.size)return Promise.resolve(false);
 return new Promise(resolve=>{
  const before=document.activeElement,dialog=document.createElement('dialog');dialog.className='ui-confirm-dialog';dialog.setAttribute('aria-labelledby','ui-confirm-title');dialog.setAttribute('aria-describedby','ui-confirm-message');
  const title=document.createElement('h2');title.id='ui-confirm-title';title.textContent=options.title||text('작업 확인','Confirm action');
  const body=document.createElement('p');body.id='ui-confirm-message';body.textContent=String(message).slice(0,10000);const actions=document.createElement('div');actions.className='modal-actions';let done=false,pointerOutside=false;
  function finish(accepted){if(done)return;done=true;sessions.delete(cancel);const valid=current(origin)&&origin.scope===scope&&origin.path===path&&origin.page===currentPage;try{dialog.close();}catch{}title.removeAttribute('id');body.removeAttribute('id');setTimeout(()=>dialog.remove(),200);if(before?.isConnected&&current(origin))before.focus({preventScroll:true});resolve(accepted&&valid);}
  const cancel=()=>finish(false),no=makeButton('취소','Cancel',cancel),yes=makeButton('계속','Continue',()=>finish(true),'lime');yes.dataset.confirmAccept='true';no.dataset.confirmCancel='true';no.autofocus=true;
  actions.append(no,yes);dialog.append(title,body,actions);dialog.addEventListener('cancel',event=>{event.preventDefault();cancel();});dialog.addEventListener('close',cancel);
  const outside=event=>{const r=dialog.getBoundingClientRect();return event.target===dialog&&(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom);};
  dialog.addEventListener('pointerdown',event=>{pointerOutside=outside(event);});dialog.addEventListener('click',event=>{if(pointerOutside&&outside(event))cancel();pointerOutside=false;});
  sessions.add(cancel);document.body.append(dialog);try{dialog.showModal();no.focus({preventScroll:true});}catch{cancel();}
 });
}
function banner(message,origin){
 const node=document.createElement('section');node.className='ui-action-result';node.setAttribute('role','status');const copy=document.createElement('span');copy.textContent=message;node.append(copy);
 const record={node,timer:0};function dismiss(){clearTimeout(record.timer);window.ShNASUX?window.ShNASUX.leave(node):node.remove();banners.delete(record);}
 node.append(makeButton('닫기','Dismiss',dismiss,'ui-result-close'));stack().prepend(node);record.timer=setTimeout(dismiss,90000);banners.add(record);
 // At most one result per action family remains visible; old receipts are not reused.
 while(banners.size>3){const old=banners.values().next().value;clearTimeout(old.timer);old.node.remove();banners.delete(old);}
 // Nothing is left to press: the message may leave on its own.
 const leave=ms=>{clearTimeout(record.timer);record.timer=setTimeout(dismiss,ms);},settled=()=>leave(6000);
 // Later than this the trash still has it.
 const undoable=()=>leave(20000),hold=()=>leave(90000);
 return {node,copy,dismiss,settled,undoable,hold,current:()=>current(origin)};
}
function receipt(data,fileScope,origin){
 if(!current(origin)||typeof data?.trash_id!=='string'||!data.trash_id||data.trash_id.length>256)return;
 const view=banner(text('휴지통으로 이동했습니다.','Moved to trash.'),origin);
 const undo=makeButton('실행 취소','Undo',async()=>{if(!view.current()){view.dismiss();return;}undo.disabled=true;view.hold();
  try{await post('/api/v2/trash/restore',{scope:fileScope,id:data.trash_id},{sessionGeneration:origin.generation});if(!view.current())return;view.copy.textContent=text('원래 위치로 복원했습니다.','Restored to its original location.');undo.remove();view.settled();if(scope===fileScope){void loadFiles();void loadQuota();}}
  catch(error){if(view.current()){view.copy.textContent=text('복원하지 못했습니다: ','Could not restore: ')+error.message;undo.disabled=false;}}
 });undo.dataset.undoTrash='true';view.node.insertBefore(undo,view.node.lastChild);view.undoable();
}
// What was ticked in another folder or space meanwhile stays ticked.
function settle(paths,origin){
 if(scope!==origin.scope)return;for(const path of paths)selected.delete(path);
 window.ShNASFileList.marks();void loadFiles();void loadQuota();
}
async function deleteFiles(entries){
 const origin=stamp();if(pendingBatch||!current(origin)||me.guest||!entries.length||entries.some(x=>!x||x.encrypted_vault||x.encrypted_vault_item||x.encrypted_vault_folder))return false;
 const description=text(entries.length+'개 항목 · '+origin.scope+'\n',''+entries.length+' items · '+origin.scope+'\n')+entries.slice(0,4).map(x=>x.name).join('\n')+(entries.length>4?'\n…':'')+'\n'+text('휴지통으로 이동합니다.','Items will be moved to trash.');
 if(!await confirm(description,{title:text('선택 항목 삭제','Delete selected items')}))return false;
 if(!current(origin)||scope!==origin.scope)return false;pendingBatch=true;const failed=[],restorable=[];let succeeded=0;
 try{
  for(const entry of entries){if(!current(origin)||scope!==origin.scope)return false;
   try{const value=await json('/api/v2/files/delete?'+new URLSearchParams({scope:origin.scope,path:entry.path}),{method:'DELETE',sessionGeneration:origin.generation});if(!current(origin))return false;succeeded++;if(scope===origin.scope)applyLocalDelete(entry);if(typeof value.trash_id==='string'&&value.trash_id.length<=256)restorable.push(value.trash_id);}
   catch(error){if(!current(origin))return false;failed.push({entry,error:error.message});}
  }
  if(!current(origin))return false;settle(entries.map(x=>x.path),origin);
  const view=banner(text(succeeded+'개를 휴지통으로 옮겼습니다'+(failed.length?' · '+failed.length+'개 실패':''),succeeded+' moved to trash'+(failed.length?' · '+failed.length+' failed':'')),origin);
  if(failed.length){const details=document.createElement('details');const summary=document.createElement('summary');summary.textContent=text('실패 내용','Failure details');details.append(summary);for(const f of failed){const p=document.createElement('p');p.textContent=f.entry.name+': '+f.error;details.append(p);}view.node.append(details);
   const retry=makeButton('실패한 항목만 다시 시도','Retry failed items',()=>{if(!view.current()||scope!==origin.scope)return;view.dismiss();void deleteFiles(failed.map(x=>x.entry));});retry.dataset.retryFailed='true';view.node.append(retry);
  }
  if(restorable.length){const undo=makeButton('실행 취소','Undo',async()=>{if(!view.current())return;undo.disabled=true;view.hold();const remaining=[];for(const id of restorable){if(!current(origin))return;try{await post('/api/v2/trash/restore',{scope:origin.scope,id},{sessionGeneration:origin.generation});}catch{remaining.push(id);}}
    restorable.splice(0,restorable.length,...remaining);if(!view.current())return;view.copy.textContent=remaining.length?text(remaining.length+'개 복원 실패 · 다시 시도할 수 있습니다.',remaining.length+' restore failures. Retry available.'):text('원래 위치로 복원했습니다.','Restored to where it was.');undo.disabled=false;if(!remaining.length){undo.remove();view.settled();}if(scope===origin.scope){void loadFiles();void loadQuota();}});undo.dataset.undoTrash='true';view.copy.after(undo);}
  if(!failed.length)restorable.length?view.undoable():view.settled();
  return true;
 }finally{if(current(origin))pendingBatch=false;}
}
async function transferFiles(mode,paths,destination,retry=false){
 const origin=stamp();if(!current(origin)||me.guest||pendingBatch||!['copy','move'].includes(mode)||!Array.isArray(paths)||!paths.length||typeof destination!=='string'||paths.some(p=>typeof p!=='string'||p===destination||destination.startsWith(p+'/')))return false;
 if(retry&&!await confirm(text('실패한 '+paths.length+'개 항목만 다시 처리할까요?\n','Retry only '+paths.length+' failed items?\n')+text('대상: ','Destination: ')+(destination||'/')))return false;
 if(!current(origin)||scope!==origin.scope)return false;pendingBatch=true;const failed=[];let completed=0;
 try{
  for(const filePath of paths){if(!current(origin)||scope!==origin.scope)return false;
   try{await post('/api/v2/files/'+mode,guestFileMutationBody({scope:origin.scope,path:filePath,destination},''),{sessionGeneration:origin.generation});if(!current(origin))return false;completed++;if(mode==='move'&&window.ShNASViewerActions?.file()?.path===filePath)applyLocalDelete(window.ShNASViewerActions.file());}
   catch(error){if(!current(origin))return false;failed.push({path:filePath,error:error.message});}
  }
  if(!current(origin))return false;settle(paths,origin);
  const view=banner(text(completed+'개 '+(mode==='copy'?'복사':'이동')+' 완료',completed+' '+(mode==='copy'?'copied':'moved'))+(failed.length?text(' · '+failed.length+'개 실패',' · '+failed.length+' failed'):''),origin);
  if(failed.length){const details=document.createElement('details'),summary=document.createElement('summary');summary.textContent=text('실패 내용','Failure details');details.append(summary);for(const row of failed){const line=document.createElement('p');line.textContent=row.path+': '+row.error;details.append(line);}view.node.append(details);
   const retryButton=makeButton('실패한 항목만 다시 시도','Retry failed items',()=>{if(!view.current()||scope!==origin.scope)return;view.dismiss();void transferFiles(mode,failed.map(x=>x.path),destination,true);});retryButton.dataset.retryFailed='true';view.node.append(retryButton);
  }else view.settled();
  return true;
 }finally{if(current(origin))pendingBatch=false;}
}
window.ShNASFileActions={confirm,receipt,deleteFiles,transferFiles,reset};
})();
