/* r291: unpacking an archive. The server does the work; this shows how far it is and can stop it. */
(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,content='')=>{const node=document.createElement(tag);if(content)node.textContent=content;if(tag==='button')node.type='button';return node;};
const count=number=>Number(number||0).toLocaleString();
const reason=code=>{const key='error.'+code,said=t(key);return said===key?text('압축을 풀지 못했습니다.','The archive could not be unpacked.'):said;};
const route='/api/v2/files/extract';
function panel(){
 const node=el('section'),copy=el('span');node.className='ui-action-result';node.dataset.unpack='1';node.setAttribute('role','status');node.append(copy);
 let stack=$('.ui-action-stack');if(!stack){stack=el('div');stack.className='ui-action-stack';document.body.append(stack);}
 stack.append(node);
 return {node,say:content=>{copy.textContent=content;},button(content,action){const button=el('button',content);button.addEventListener('click',action);node.append(button);return button;}};
}
/** Asks for the password of an archive; "" when somebody closes the question. */
function ask(entry,wrong){return new Promise(done=>{
 modal('<h2 id="modalTitle"></h2><p id="unpackHint" class="muted" role="status"></p><form id="unpackForm" class="form"></form>');
 $('#modalTitle').textContent=text(`“${entry.name}” 비밀번호`,`Password of “${entry.name}”`);
 $('#unpackHint').textContent=wrong?reason('archive-password-wrong'):text('압축 파일에 비밀번호가 걸려 있습니다. 저장하지 않고 이번에 풀 때만 씁니다.','This archive has a password. It is used once and not saved.');
 const label=el('label',text('비밀번호','Password')),input=el('input'),go=el('button',text('압축 풀기','Unpack'));
 input.type='password';input.name='password';input.required=true;input.maxLength=256;input.autocomplete='off';go.type='submit';go.className='lime';label.append(input);
 let given='';
 $('#unpackForm').append(label,go);
 $('#unpackForm').addEventListener('submit',event=>{event.preventDefault();given=input.value;$('#modal').close();});
 $('#modal').addEventListener('close',()=>done(given),{once:true});input.focus();
});}
async function start(entry,password=''){
 const where=scope,generation=sessionGeneration,view=panel(),options={sessionGeneration:generation};
 const current=()=>generation===sessionGeneration&&!!me;
 let job=null,stopped=false;
 const stop=view.button(text('취소','Cancel'),()=>{stopped=true;stop.disabled=true;if(job)void request(route+'/'+job.id,{method:'DELETE',...options}).catch(()=>{});});
 const show=()=>view.say(job?.entries?text(`“${entry.name}” 푸는 중 · ${count(job.entries)}개 · ${fmt(job.bytes)}`,`Unpacking “${entry.name}” · ${count(job.entries)} files · ${fmt(job.bytes)}`):text(`“${entry.name}” 압축을 푸는 중…`,`Unpacking “${entry.name}”…`));
 show();
 try{
  job=await post(route,{v:1,scope:where,path:entry.path,...(password?{password}:{})},options);
  if(stopped&&job.state==='running')await request(route+'/'+job.id,{method:'DELETE',...options});
  for(let wait=1000;job.state==='running';wait=Math.min(wait*1.3,5000)){
   show();await new Promise(done=>setTimeout(done,wait));
   if(!current()){view.node.remove();return;}
   job=await json(route+'/'+job.id,options);
  }
  if(job.state!=='done')throw Object.assign(Error(reason(job.error)),{code:job.error});
 }catch(error){
  if(!current()||error.code==='archive-cancelled'||(stopped&&error.name==='AbortError')){view.node.remove();return;}
  if(['archive-password-required','archive-password-wrong'].includes(error.code)){
   view.node.remove();const given=await ask(entry,error.code==='archive-password-wrong');
   if(given&&current()&&scope===where)await start(entry,given);
   return;
  }
  view.say(error.message);stop.remove();view.button(text('닫기','Dismiss'),()=>view.node.remove());return;
 }
 if(!current()){view.node.remove();return;}
 const name=job.path.split('/').pop();stop.remove();
 view.say(text(`“${name}” 폴더에 ${count(job.entries)}개를 풀었습니다.`,`Unpacked ${count(job.entries)} files into “${name}”.`)+(job.skipped?text(` 바로 가기 ${count(job.skipped)}개는 건너뛰었습니다.`,` ${count(job.skipped)} links were left out.`):''));
 view.button(text('열기','Open'),()=>{view.node.remove();if(!current())return;closeRowMenu();if(scope!==where)scope=where;path=job.path;setPage('files');syncRoute(true);void loadFiles();});
 view.button(text('닫기','Dismiss'),()=>view.node.remove());
 setTimeout(()=>view.node.remove(),30000);
 if(scope===where&&currentPage==='files')void loadFiles();
 void loadQuota();
}
window.ShNASUnpack=Object.freeze({start});
})();
