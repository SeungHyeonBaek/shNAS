/* What the sections "Network drive" (SMB), "Internet drive" (WebDAV) and "SFTP" have in common:
   a status line, buttons, the folders, and a page that explains how to connect. */
(function(root){
'use strict';
const SYSTEMS=['windows','mac','linux','mobile'];
function guess(agent){return /android|iphone|ipad/i.test(agent)||/macintosh/i.test(agent)&&root.navigator?.maxTouchPoints>1?'mobile':/windows/i.test(agent)?'windows':/mac os/i.test(agent)?'mac':/linux|cros/i.test(agent)?'linux':'windows'}
if(typeof module==='object'&&module.exports){module.exports={guess,SYSTEMS};return}

const page=root.document,$=selector=>page.querySelector(selector);
const L=(ko,en)=>page.documentElement.lang.startsWith('ko')?ko:en;
const NAMES={windows:()=>'Windows',mac:()=>'Mac',linux:()=>'Linux',mobile:()=>L('휴대폰·TV','Phone, TV')};
function element(tag,properties={},...children){const node=Object.assign(page.createElement(tag),properties);node.append(...children);return node}
/** One value to type on the other device, with a button that copies it. */
function row(label,text,secret){
 const code=element('code',{textContent:text,className:secret?'drive-secret':''}),copy=element('button',{type:'button',textContent:L('복사','Copy')});
 copy.setAttribute('aria-label',`${label} ${L('복사','copy')}`);
 copy.addEventListener('click',async()=>{try{await root.navigator.clipboard.writeText(text);toast(L('복사했습니다.','Copied.'))}catch{const range=page.createRange();range.selectNodeContents(code);const chosen=root.getSelection();chosen.removeAllRanges();chosen.addRange(range)}});
 return element('div',{className:'drive-value'},element('span',{textContent:label}),code,copy);
}
/** Keeps one section of the settings page up to date. `id` is the start of its element ids. */
function section(id,{api,title,lead,view,text,actions,folderName=folder=>folder.name}){
 const kit={last:null,refresh,draw};
 async function refresh(){try{kit.last=await json(api)}catch(error){kit.last={error:error.message}}draw()}
 function draw(){
  $(`#${id}Heading`).textContent=title();$(`#${id}Lead`).textContent=lead();
  const d=kit.last,status=$(`#${id}Status`),buttons=$(`#${id}Actions`),folders=$(`#${id}Folders`);
  buttons.replaceChildren();folders.replaceChildren();
  if(!d){status.textContent=L('상태를 불러오는 중입니다.','Loading.');return}
  if(d.error){status.textContent=d.error;return}
  const shown=view(d,me?.role==='admin');
  status.textContent=text[shown.text](d);
  for(const name of shown.actions){
   const action=actions[name],button=element('button',{type:'button',textContent:action.label(d)});
   if(typeof action.primary==='function'?action.primary(d):action.primary)button.className='lime';
   if(action.danger)button.className='danger';
   button.addEventListener('click',async()=>{button.disabled=true;try{await action.run(kit.last)}catch(error){if(error.name!=='AbortError')toast(error.message,true)}finally{button.disabled=false}});
   buttons.append(button);
  }
  if(d.enabled&&(d.issued||shown.actions.includes('how')))for(const folder of d.folders)folders.append(element('li',{},element('b',{textContent:folderName(folder)}),element('small',{textContent:folder.write?L('읽기·쓰기','Read and write'):L('읽기 전용','Read only')})));
 }
 new MutationObserver(draw).observe(page.documentElement,{attributes:true,attributeFilter:['lang']});
 draw();
 return kit;
}
/** The steps for each system, or for each of other `tabs`: pairs of an id and a name. `steps(system)` are
    sentences, `rows(system)` the values for them, `action` a button below. */
function guide({title,note,reach,steps,rows,action=null,tabs=SYSTEMS.map(name=>[name,NAMES[name]()]),own=guess(root.navigator.userAgent)}){
 let system=(tabs.find(([id])=>id===own)||tabs[0])[0];
 modal('<h2 id="modalTitle"></h2><p class="muted" id="driveNote"></p><div class="choice drive-systems" role="group"></div><ol class="drive-steps"></ol><div class="drive-values"></div><p class="muted" id="driveReach"></p>');
 const body=$('#modalBody');
 $('#modalTitle').textContent=title;$('#driveNote').textContent=note;$('#driveReach').textContent=reach;
 const show=()=>{
  body.querySelector('.drive-systems').replaceChildren(...tabs.map(([name,label])=>{const tab=element('button',{type:'button',textContent:label});tab.setAttribute('aria-pressed',String(name===system));tab.classList.toggle('active',name===system);tab.addEventListener('click',()=>{system=name;show();body.querySelector('.drive-systems [aria-pressed="true"]').focus()});return tab}));
  body.querySelector('.drive-steps').replaceChildren(...steps(system).map(text=>element('li',{textContent:text})));
  body.querySelector('.drive-values').replaceChildren(...rows(system));
 };
 show();
 if(action){
  const button=element('button',{type:'button',textContent:action.label});
  button.addEventListener('click',async()=>{button.disabled=true;try{await action.run()}catch(error){if(error.name!=='AbortError')toast(error.message,true)}finally{button.disabled=false}});
  body.querySelector('.drive-values').after(element('div',{className:'card-actions'},button));
 }
}
root.shnasConnectKit={L,element,row,section,guide};
})(typeof window==='object'?window:globalThis);
