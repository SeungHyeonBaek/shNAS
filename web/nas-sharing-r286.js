/* r286: sharing with people on other NAS. The page lists what came, what was sent and, for an
   administrator, the NAS that are trusted. Files of a received share are read through this server. */
(()=>{'use strict';
Object.assign(STRINGS.ko,{
 'error.federation-disabled':'다른 NAS와 공유가 꺼져 있습니다. 관리자가 관리 화면의 기능에서 켤 수 있습니다.',
 'error.federation-local-domain-unset':'이 NAS의 인터넷 주소가 정해지지 않았습니다. 서버의 .env에 NAS_PUBLIC_ORIGIN을 넣으세요.',
 'error.federation-invalid-address':'주소를 이름@nas.example.com 형식으로 입력하세요.','error.federation-invalid-domain':'NAS 주소를 nas.example.com 형식으로 입력하세요. IP 주소는 쓸 수 없습니다.',
 'error.federation-peer-is-self':'이 NAS의 주소입니다. 같은 NAS의 사람에게는 팀 폴더나 링크로 공유하세요.','error.federation-peer-unknown':'연결하지 않은 NAS입니다. 관리자가 먼저 연결해야 합니다.',
 'error.federation-peer-disabled':'상대 NAS에서 다른 NAS와 공유가 꺼져 있습니다.','error.federation-peer-outbound-disabled':'이 NAS로 보내지 않도록 설정되어 있습니다.','error.federation-peer-inbound-disabled':'이 NAS에서 받지 않도록 설정되어 있습니다.',
 'error.federation-target-not-public':'인터넷에서 열 수 있는 주소가 아닙니다. 집 안의 NAS라면 서버의 .env에 NAS_FEDERATION_ALLOW_PRIVATE_PEERS=1을 넣으세요.',
 'error.federation-dns-failed':'그 주소를 찾을 수 없습니다. 주소를 확인하세요.','error.federation-discovery-status':'그 주소에서 공유를 지원하는 NAS를 찾지 못했습니다.','error.federation-share-rejected':'상대 NAS가 공유를 받지 않았습니다. 받는 사람 이름과, 상대 NAS가 이 NAS를 연결했는지 확인하세요.',
 'error.federation-share-gone':'보낸 사람이 공유를 끝냈거나 파일이 옮겨졌습니다.','error.federation-peer-unreachable':'상대 NAS에 연결할 수 없습니다. 켜져 있는지 확인하고 다시 시도하세요.','error.federation-peer-failed':'상대 NAS가 요청을 처리하지 못했습니다.',
 'error.federation-peer-answer-invalid':'상대 NAS의 응답을 읽을 수 없습니다.','error.federation-listing-too-large':'폴더에 항목이 너무 많아 열 수 없습니다.','error.federation-file-not-ready':'상대 NAS가 이 파일을 아직 검사하고 있습니다. 잠시 후 다시 시도하세요.','error.federation-file-refused':'상대 NAS의 바이러스 검사를 통과하지 못한 파일입니다.',
});
Object.assign(STRINGS.en,{
 'error.federation-disabled':'Sharing with other NAS is off. An administrator can turn it on under Features on the admin page.',
 'error.federation-local-domain-unset':'This NAS has no internet address yet. Put NAS_PUBLIC_ORIGIN in .env on the server.',
 'error.federation-invalid-address':'Enter an address like name@nas.example.com.','error.federation-invalid-domain':'Enter the address of the NAS like nas.example.com. An IP address does not work.',
 'error.federation-peer-is-self':'That is this NAS. Use a team folder or a link for people here.','error.federation-peer-unknown':'That NAS is not connected. An administrator has to connect it first.',
 'error.federation-peer-disabled':'Sharing with other NAS is off on that NAS.','error.federation-peer-outbound-disabled':'Sending to that NAS is off.','error.federation-peer-inbound-disabled':'Receiving from that NAS is off.',
 'error.federation-target-not-public':'That address is not on the internet. For a NAS at home put NAS_FEDERATION_ALLOW_PRIVATE_PEERS=1 in .env on the server.',
 'error.federation-dns-failed':'That address was not found. Check it.','error.federation-discovery-status':'No NAS that supports sharing answers at that address.','error.federation-share-rejected':'The other NAS did not take the share. Check the name of the person, and that the other NAS has connected this one.',
 'error.federation-share-gone':'The share has ended, or the file was moved.','error.federation-peer-unreachable':'The other NAS does not answer. Check that it is on, then try again.','error.federation-peer-failed':'The other NAS could not do this.',
 'error.federation-peer-answer-invalid':'The answer of the other NAS could not be read.','error.federation-listing-too-large':'This folder has too many items to open.','error.federation-file-not-ready':'The other NAS is still checking this file. Try again in a moment.','error.federation-file-refused':'This file did not pass the virus check of the other NAS.',
});
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,name='',content='')=>{const node=document.createElement(tag);if(name)node.className=name;if(content)node.textContent=content;if(tag==='button')node.type='button';return node;};
const failed=error=>{if(error.name!=='AbortError')toast(error.message,true);};
const button=(content,action,name='')=>{const node=el('button',name,content);node.addEventListener('click',()=>{node.disabled=true;Promise.resolve(action()).catch(failed).finally(()=>{node.disabled=false;});});return node;};
const incoming='/api/v2/federation/incoming',outgoing='/api/v2/federation/shares',peers='/api/v2/admin/federation/peers';
const rows=value=>Array.isArray(value)?value:[];
const inside=(share,kind,path='')=>`${incoming}/${encodeURIComponent(share.id)}/${kind}?`+new URLSearchParams({path});
let turn=0;

function row(title,detail,...actions){
 const node=el('article','lifecycle-row'),words=el('div');words.append(el('b','',title),el('small','',detail));
 node.append(words,...actions);return node;
}
function block(title,empty,list,...extra){
 const node=el('section','admin-section'),top=el('div','admin-top'),items=el('div','lifecycle-list');
 top.append(el('h3','',title),...extra);items.append(...list);node.append(top,items);
 if(!list.length)items.append(el('p','muted',empty));
 return node;
}
const kind=share=>share.resource_type==='folder'?text('폴더','Folder'):text('파일','File');
function save(share,path,name){const link=el('a');link.href=inside(share,'file',path);link.download=name;document.body.append(link);link.click();link.remove();}
const answer=(share,accept)=>post(`${incoming}/${encodeURIComponent(share.id)}`,{accept});

function received(share){
 const about=`${kind(share)} · ${share.owner}`;
 if(share.state==='pending')return row(share.name,about+' · '+text('수락을 기다립니다','waiting for you'),
  button(text('수락','Accept'),async()=>{await answer(share,true);await load();},'lime'),button(text('거절','Decline'),async()=>{await answer(share,false);await load();}));
 return row(share.name,about,
  share.resource_type==='folder'?button(text('열기','Open'),()=>open(share,'')):button(text('다운로드','Download'),()=>save(share,'',share.name)),
  button(text('목록에서 빼기','Remove'),async()=>{
   if(!await confirmAction(text(`"${share.name}" 공유를 목록에서 뺄까요? 다시 보려면 상대가 새로 공유해야 합니다.`,`Remove "${share.name}" from the list? To see it again it has to be shared again.`)))return;
   await answer(share,false);await load();
  }));
}
function sent(share){
 return row(share.name,`${kind(share)} · ${share.share_with} · ${dateTime(share.created)}`,button(text('공유 끝내기','Stop sharing'),async()=>{
  if(!await confirmAction(text(`${share.share_with}에게 공유한 "${share.name}"을 끝낼까요? 원본 파일은 그대로 있습니다.`,`Stop sharing "${share.name}" with ${share.share_with}? Your files stay.`)))return;
  await request(`${outgoing}/${encodeURIComponent(share.id)}`,{method:'DELETE'});await load();
 }));
}
function trusted(peer){
 const ways=[peer.outbound_enabled&&text('보내기','send'),peer.inbound_enabled&&text('받기','receive')].filter(Boolean).join(' · ');
 return row(peer.domain,ways||text('멈춤','paused'),button(text('연결 끊기','Disconnect'),async()=>{
  if(!await confirmAction(text(`${peer.domain}과 연결을 끊을까요? 이 NAS와 주고받은 공유가 모두 목록에서 사라집니다. 파일은 그대로 있습니다.`,`Disconnect ${peer.domain}? Every share with it is removed from the lists. Files stay.`)))return;
  await request(`${peers}/${encodeURIComponent(peer.domain)}`,{method:'DELETE'});await load();
 }));
}

/** A form with one text field; what the server refuses is said in the form. */
function ask({title,hint,label,example,submit,options=[],action}){
 modal('<h2 id="modalTitle"></h2><p class="muted"></p><form class="form" id="nasForm"><label><span></span><input required autofocus autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="255" list="nasOptions"></label><datalist id="nasOptions"></datalist><p class="error" role="alert"></p><div class="modal-actions"><button class="lime" type="submit"></button></div></form>');
 $('#modalTitle').textContent=title;$('#modalBody .muted').textContent=hint;
 const form=$('#nasForm'),input=form.querySelector('input'),send=form.querySelector('button');
 form.querySelector('label span').textContent=label;input.placeholder=example;send.textContent=submit;
 $('#nasOptions').append(...options.map(value=>{const node=el('option');node.value=value;return node;}));input.focus();
 form.addEventListener('submit',async event=>{event.preventDefault();send.disabled=true;form.querySelector('.error').textContent='';try{await action(input.value.trim());$('#modal').close();}catch(error){form.querySelector('.error').textContent=error.message;send.disabled=false;}});
}
const connect=()=>ask({title:text('NAS 연결','Connect a NAS'),hint:text('두 NAS의 관리자가 서로를 연결해야 공유를 주고받을 수 있습니다. 믿는 사람의 NAS만 연결하세요.','Both administrators have to connect the other NAS. Connect only a NAS of someone you trust.'),
 label:text('상대 NAS 주소','Address of the other NAS'),example:'nas.example.com',submit:text('연결','Connect'),
 action:async domain=>{await post(peers,{domain});toast(text('연결했습니다.','Connected.'));await load();}});

/** Shares a file or folder with someone on another NAS. */
async function shareWith(item){
 const space=scope,data=await json(outgoing);
 const known=[...new Set(rows(data.shares).map(share=>share.share_with))];
 ask({title:text(`"${item.name}" 다른 NAS에 공유`,`Share "${item.name}" with another NAS`),hint:text('받는 사람은 보고 내려받을 수 있지만 고칠 수는 없습니다. 언제든 다른 NAS 화면에서 끝낼 수 있습니다.','They can look and download, not change. You can stop it any time on the Other NAS page.'),
  label:text('받는 사람','Share with'),example:'name@nas.example.com',submit:text('공유','Share'),options:known,
  action:async address=>{await post(outgoing,{share_with:address,scope:space,path:item.path});toast(text('공유했습니다. 상대가 수락하면 볼 수 있습니다.','Shared. They see it once they accept.'));}});
}

async function load(){
 const mine=++turn,body=$('#nasBody'),session={sessionGeneration};
 if(!body.childElementCount)body.append(el('p','muted',text('불러오는 중입니다.','Loading.')));
 try{
  const [came,went,known]=await Promise.all([json(incoming,session),json(outgoing,session),me?.role==='admin'?json(peers,session):null]);
  if(mine!==turn)return;
  const parts=[];
  if(came.address)parts.push(row(came.address,text('내 주소입니다. 다른 NAS의 사람이 이 주소로 공유합니다.','Your address. People on another NAS share with it.'),button(text('복사','Copy'),async()=>{await navigator.clipboard.writeText(came.address);toast(text('복사했습니다.','Copied.'));})));
  else parts.push(el('p','notice',t('error.federation-local-domain-unset')));
  parts.push(block(text('받은 공유','Shared with me'),text('받은 공유가 없습니다.','Nothing yet.'),rows(came.shares).map(received)),
   block(text('보낸 공유','Shared by me'),text('보관함에서 파일이나 폴더의 메뉴를 열고 "다른 NAS에 공유"를 누르세요.','Open the menu of a file or folder and choose "Share with another NAS".'),rows(went.shares).map(sent)));
  if(known)parts.push(block(text('연결한 NAS','Connected NAS'),text('공유를 주고받을 NAS를 먼저 연결하세요.','Connect a NAS first.'),rows(known.peers).map(trusted),button(text('NAS 연결','Connect a NAS'),connect,'lime')));
  body.replaceChildren(...parts);badge(came);
 }catch(error){if(mine===turn&&error.name!=='AbortError')body.replaceChildren(el('p','error',error.message));}
}

/** One folder of a received share, in place of the lists. */
async function open(share,path){
 const mine=++turn,data=await json(inside(share,'list',path),{sessionGeneration});
 if(mine!==turn)return;
 const crumbs=el('nav','nas-crumbs'),names=path?path.split('/'):[];crumbs.setAttribute('aria-label',text('폴더 위치','Folder path'));
 crumbs.append(button(text('다른 NAS','Other NAS'),load),button(share.name,()=>open(share,'')),...names.map((name,index)=>button(name,()=>open(share,names.slice(0,index+1).join('/')))));
 crumbs.lastElementChild.setAttribute('aria-current','page');
 const list=el('div','lifecycle-list');
 list.append(...rows(data.entries).map(entry=>{
  const full=path?path+'/'+entry.name:entry.name,when=entry.modified?dateTime(entry.modified):'';
  return row(entry.name,[entry.directory?text('폴더','Folder'):entry.size===null?'':fmt(entry.size),when].filter(Boolean).join(' · '),
   entry.directory?button(text('열기','Open'),()=>open(share,full)):button(text('다운로드','Download'),()=>save(share,full,entry.name)));
 }));
 if(!list.childElementCount)list.append(el('p','muted',text('빈 폴더입니다.','This folder is empty.')));
 $('#nasBody').replaceChildren(crumbs,list);crumbs.lastElementChild.focus();
}

/** How many shares wait for an answer, on the button of the page. */
async function badge(data){
 data??=await json(incoming,{sessionGeneration});
 const waiting=rows(data.shares).filter(share=>share.state==='pending').length,nav=$('#nasNav');
 let mark=nav.querySelector('.nas-waiting');
 if(!waiting){mark?.remove();return;}
 if(!mark){mark=el('span','nas-waiting');nav.append(mark);}
 mark.textContent=String(waiting);mark.setAttribute('aria-label',text(`수락을 기다리는 공유 ${waiting}개`,`${waiting} waiting`));
}
$('#nasRefresh').addEventListener('click',()=>void load());
window.ShNASOtherNas=Object.freeze({load,shareWith,badge:()=>badge().catch(()=>{})});
})();
