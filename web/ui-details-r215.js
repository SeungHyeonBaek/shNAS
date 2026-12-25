/* r214 shell details. No new API calls, local storage or copies of user content.
 * Existing controls own permissions/actions; this file only improves presentation.
 */
(()=>{
'use strict';
if(window.ShNASUIDetails)return;
const root=document.documentElement,app=document.getElementById('app'),main=document.getElementById('mainContent');
if(!app||!main)return;
const ko=()=>root.lang.startsWith('ko'),text=(a,b)=>ko()?a:b;
const visible=e=>!!e&&!e.hidden&&!e.classList.contains('hidden')&&e.getClientRects().length>0;
const label=(node,a,b)=>{const value=text(a,b);node.setAttribute('aria-label',value);node.title=value;};
let raf=0,lastPage='',navigationRequested=false,dead=false;
const abort=new AbortController(),on=(e,type,fn,options={})=>e?.addEventListener(type,fn,{...options,signal:abort.signal});
const observers=[],passwords=[],sectionNavigators=new Map();
function queue(){if(!dead&&!raf)raf=requestAnimationFrame(()=>{raf=0;sync();});}
function observer(target,options,callback=queue){if(!target)return;const o=new MutationObserver(callback);o.observe(target,options);observers.push(o);}
function makeIcon(path){const svg=document.createElementNS('http://www.w3.org/2000/svg','svg');svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('aria-hidden','true');const p=document.createElementNS(svg.namespaceURI,'path');p.setAttribute('d',path);p.setAttribute('fill','none');p.setAttribute('stroke','currentColor');p.setAttribute('stroke-width','1.7');p.setAttribute('stroke-linecap','round');p.setAttribute('stroke-linejoin','round');svg.append(p);return svg;}
// Reveal only by explicit request. Never preserve revealed passwords across
// hiding the page, app backgrounding or closing a login/password-change surface.
for(const input of document.querySelectorAll('#login input[type="password"],#changePassword input[type="password"]')){
 const wrap=document.createElement('span');wrap.className='ui-password-wrap';input.before(wrap);wrap.append(input);
 const button=document.createElement('button');button.type='button';button.className='ui-password-toggle';button.setAttribute('aria-pressed','false');
 button.append(makeIcon('M2 12s3.8-7 10-7 10 7 10 7-3.8 7-10 7S2 12 2 12Z M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0'));
 if(input.id)button.setAttribute('aria-controls',input.id);wrap.append(button);
 const hide=()=>{input.type='password';button.setAttribute('aria-pressed','false');label(button,'비밀번호 표시','Show password');};
 on(button,'click',event=>{event.preventDefault();const reveal=input.type==='password';input.type=reveal?'text':'password';button.setAttribute('aria-pressed',String(reveal));label(button,reveal?'비밀번호 숨기기':'비밀번호 표시',reveal?'Hide password':'Show password');input.focus({preventScroll:true});});
 passwords.push({input,button,hide,gate:input.closest('.gate')});hide();
}
// The search clear button uses the original input event, including its debounce,
// query validation, session fencing and protected-folder behavior.
const search=document.getElementById('search'),searchLabel=search?.closest('.search');
let searchClear=null;
if(searchLabel){searchClear=document.createElement('button');searchClear.type='button';searchClear.className='ui-search-clear';searchClear.textContent='×';searchClear.hidden=true;searchLabel.append(searchClear);
 on(search,'input',()=>{searchClear.hidden=!search.value;});
 on(searchClear,'click',event=>{event.preventDefault();search.value='';search.dispatchEvent(new Event('input',{bubbles:true}));search.focus({preventScroll:true});});
}
// Label the primary upload on pointer-sized displays without replacing the real
// file input. Capability/readonly visibility remains owned by applyScopeAccess.
const upload=document.getElementById('fileInput')?.closest('label');
let uploadLabel=null;
if(upload){uploadLabel=document.createElement('span');uploadLabel.className='ui-action-label';uploadLabel.setAttribute('aria-hidden','true');upload.append(uploadLabel);}
const navigatorStates=new Map();
// The tabs of the settings and admin pages, and the sections in each, by the id or text key of
// the first heading. A section nobody listed appears under "Advanced & activity" and in the search.
const categories={
 settingsPage:[['general','계정·화면','Account & appearance',/settings\.(language|theme|account)|profile|notification/],['security','보안','Security',/security|totp|recovery|session|device|passkey|privacy/],
  ['connect','기기 연결','Connect devices',/sync|drive|sftp/],['storage','저장소','Storage',/snapshot|storage/],['sharing','공유','Sharing',/folder|group/]],
 adminPage:[['overview','한눈에 보기','Overview',/dashboard|advisor|monitor|update/],['people','사용자·공유','People & sharing',/users|group|folderheading|nfs|tvheading|linksheading|signup|reset|guest|oidc|ldap/],
  ['storage','저장소','Storage',/pool|storage|disk|quota|retention/],['backup','백업','Backup',/backup/],['security','보안','Security',/mfa|rgheading|avheading|audit/],['apps','기능·앱','Features & apps',/feature|apps/]],
};
const lastCategories=[['advanced','고급·활동','Advanced & activity'],['all','전체','All']];
function sectionsFor(page){return [...page.children].filter(e=>e.matches('.settings-grid,.admin-section,.dashboard')&&!e.hidden&&!e.classList.contains('hidden'));}
function categoryFor(node,page){
 const key=node.matches('.dashboard')?'dashboard':(title=>title?((title.id||'')+' '+(title.dataset.i18n||'')).toLowerCase():'')(node.querySelector('h2,h3'));
 return categories[page.id].find(([,,,names])=>names.test(key))?.[0]||'advanced';
}
const SOON=2500;
function filterSections(page,model,entries){
 // A tab whose sections are not there shows everything instead of an empty page. When the page has just been
 // opened they are still on their way, and everything would only flash by.
 const there=entries.some(x=>x.category===model.category),early=!there&&performance.now()-model.began<SOON;
 const chosen=there||early?model.category:'all';
 const query=model.query.trim().toLocaleLowerCase(root.lang.startsWith('ko')?'ko-KR':'en-US');let matches=0;
 for(const {node,category,terms}of entries){const show=query?terms.toLocaleLowerCase(root.lang.startsWith('ko')?'ko-KR':'en-US').includes(query):chosen==='all'||chosen===category;node.dataset.uiFiltered=String(!show);if(show)matches++;}
 for(const section of sectionsFor(page).filter(e=>e.matches('.settings-grid'))){const nodes=entries.filter(x=>x.node.parentElement===section);section.dataset.uiFiltered=String(nodes.length>0&&nodes.every(x=>x.node.dataset.uiFiltered==='true'));}
 for(const link of model.nav.querySelectorAll('[data-category]'))link.setAttribute('aria-current',String(!query&&link.dataset.category===chosen));
 const message=matches||early?'':text('일치하는 설정이 없습니다. 다른 검색어나 분류를 선택하세요.','No matching settings. Try another search or category.');if(model.status.textContent!==message)model.status.textContent=message;if(model.status.hidden!==!message)model.status.hidden=!message;
}
/** Opens the tab that holds this section, unless it is on the screen already. */
function reveal(section){
 const page=section.closest('#settingsPage,#adminPage'),model=navigatorStates.get(page);
 if(!model||!section.closest('[data-ui-filtered="true"]'))return;
 model.query='';model.input.value='';model.category=categoryFor(section,page);filterSections(page,model,model.entries);
}
function refreshSections(page){
 const sections=sectionsFor(page);if(sections.length<2){for(const node of [...sections,...page.querySelectorAll('.setting-card')])node.dataset.uiFiltered='false';return;}let model=navigatorStates.get(page);
 if(!model){
  const box=document.createElement('div');box.className='ui-settings-browser';box.dataset.uiOwned='true';
  const searchLabel=document.createElement('label');searchLabel.className='ui-settings-search';const title=document.createElement('span');title.className='sr-only';const input=document.createElement('input');input.type='search';input.autocomplete='off';input.maxLength=128;input.className='ui-settings-query';searchLabel.append(title,input);
  const nav=document.createElement('nav');nav.className='ui-section-nav';const status=document.createElement('p');status.className='ui-settings-empty muted';status.setAttribute('role','status');status.hidden=true;box.append(searchLabel,nav,status);
  const top=page.querySelector(':scope>.admin-top');if(top)top.after(box);else page.prepend(box);
  model={box,nav,status,input,title,category:categories[page.id][0][0],query:'',signature:'',entries:[],began:performance.now()};navigatorStates.set(page,model);setTimeout(()=>filterSections(page,model,model.entries),SOON+50);sectionNavigators.set(page,box);
  on(input,'input',()=>{model.query=input.value;filterSections(page,model,model.entries);});
 }
 label(model.nav,'설정 분류','Settings categories');label(model.input,'설정 검색','Search settings');model.input.placeholder=text('설정 이름이나 기능 검색','Search settings and features');const title=text('설정 검색','Search settings');if(model.title.textContent!==title)model.title.textContent=title;
 const entries=[];for(const section of sections){const nodes=section.matches('.settings-grid')?[...section.children].filter(e=>e.matches('.setting-card')&&!e.hidden&&!e.classList.contains('hidden')):[section];for(const node of nodes){const category=categoryFor(node,page),terms=[...node.querySelectorAll('h2,h3,label>span,button,[data-i18n$="subtitle"],[data-i18n$="hint"]')].map(x=>x.textContent).join(' ');entries.push({node,category,terms});}}
 model.entries=entries;const available=new Set(entries.map(x=>x.category));
 const signature=root.lang+' '+[...available].sort().join('|');if(model.signature!==signature){model.signature=signature;const fragment=document.createDocumentFragment();for(const [key,ko,en]of [...categories[page.id],...lastCategories]){if(key!=='all'&&!available.has(key))continue;const link=document.createElement('a');link.href='#'+page.id;link.dataset.category=key;link.textContent=text(ko,en);link.setAttribute('aria-controls',page.id);
  on(link,'click',event=>{event.preventDefault();if(!visible(page))return;model.category=key;model.query='';model.input.value='';filterSections(page,model,model.entries);const first=model.entries.find(x=>x.node.dataset.uiFiltered!=='true')?.node;const heading=first?.querySelector('h2,h3');if(heading){heading.tabIndex=-1;heading.focus({preventScroll:true});}model.box.scrollIntoView({block:'nearest',behavior:'auto'});});fragment.append(link);}
  model.nav.replaceChildren(fragment);
 }
 filterSections(page,model,entries);
}
function viewport(){const v=window.visualViewport;root.style.setProperty('--ui-viewport-height',Math.round(v?.height||innerHeight)+'px');root.style.setProperty('--ui-viewport-top',Math.round(v?.offsetTop||0)+'px');}
function sync(){
 if(dead)return;
 const enabled=true;if(!visible(app))for(const model of navigatorStates.values()){model.query='';model.input.value='';}for(const p of passwords){p.button.hidden=!enabled;if(!enabled||!visible(p.input))p.hide();else label(p.button,p.input.type==='password'?'비밀번호 표시':'비밀번호 숨기기',p.input.type==='password'?'Show password':'Hide password');}
 if(searchClear){label(searchClear,'검색어 지우기','Clear search');searchClear.hidden=!enabled||!search.value;}
 if(uploadLabel)uploadLabel.textContent=text('업로드','Upload');
 for(const id of ['settingsPage','adminPage']){const page=document.getElementById(id);if(page&&(navigatorStates.has(page)||!page.classList.contains('hidden'))){refreshSections(page);const nav=sectionNavigators.get(page);if(nav&&nav.hidden!==!enabled)nav.hidden=!enabled;if(!enabled)for(const node of page.querySelectorAll('[data-ui-filtered]'))node.removeAttribute('data-ui-filtered');}}
 const active=[...main.querySelectorAll(':scope>.workspace')].find(e=>!e.classList.contains('hidden'));const page=active?.id||'';
 if(page!==lastPage){lastPage=page;if(navigationRequested){main.scrollTop=0;window.scrollTo({top:0,left:0,behavior:'instant'});const title=document.getElementById('title');title?.setAttribute('tabindex','-1');title?.focus({preventScroll:true});}navigationRequested=false;}
}
on(document,'click',event=>{if(event.target.closest?.('#app [data-page]')){navigationRequested=true;queue();}},{capture:true,passive:true});
on(document,'keydown',event=>{
 if(event.key!=='/'||event.ctrlKey||event.altKey||event.metaKey||event.defaultPrevented||!visible(app)||!visible(search)||document.querySelector('dialog[open]')||visible(document.getElementById('viewer')))return;
 if(event.target.closest?.('input,textarea,select,[contenteditable="true"]'))return;
 event.preventDefault();search.focus();
});
on(document,'visibilitychange',()=>{if(document.hidden)passwords.forEach(p=>p.hide());});
on(window,'pagehide',()=>passwords.forEach(p=>p.hide()));
on(window,'resize',viewport,{passive:true});on(window.visualViewport,'resize',viewport,{passive:true});on(window.visualViewport,'scroll',viewport,{passive:true});
for(const id of ['settingsPage','adminPage'])observer(document.getElementById(id),{childList:true,subtree:true,attributes:true,attributeFilter:['class','hidden']});
for(const page of main.querySelectorAll(':scope>.workspace'))observer(page,{attributes:true,attributeFilter:['class']});
for(const form of document.querySelectorAll('#login form,#changePassword form'))observer(form,{attributes:true,attributeFilter:['class','hidden']});
for(const id of ['login','changePassword'])observer(document.getElementById(id),{attributes:true,attributeFilter:['class']});
observer(root,{attributes:true,attributeFilter:['lang']});
window.ShNASUIDetails={sync,viewport,reveal,destroy(){if(dead)return;dead=true;abort.abort();observers.forEach(o=>o.disconnect());if(raf)cancelAnimationFrame(raf);passwords.forEach(p=>p.hide());}};
// Without a keyboard on the screen the style sheet knows the height itself, and asking here lays the page out once more.
(window.requestIdleCallback||setTimeout)(viewport);sync();
})();
