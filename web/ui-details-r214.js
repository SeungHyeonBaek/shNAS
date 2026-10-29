/* r214 shell details. No new API calls, local storage or copies of user content.
 * Existing controls own permissions/actions; this file only improves presentation.
 */
(()=>{
'use strict';
if(window.ShNASUIDetails)return;
const root=document.documentElement,app=document.getElementById('app'),main=document.getElementById('mainContent');
if(!app||!main)return;
const ko=()=>root.lang.startsWith('ko'),text=(a,b)=>ko()?a:b;
const clean=()=>root.dataset.customTheme!=='persona4';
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
function sectionsFor(page){return [...page.children].filter(e=>e.matches('.settings-grid,.admin-section,.dashboard')&&!e.hidden&&!e.classList.contains('hidden'));}
function refreshSections(page){
 const sections=sectionsFor(page);if(sections.length<2)return;
 let nav=sectionNavigators.get(page);
 if(!nav){nav=document.createElement('nav');nav.className='ui-section-nav';nav.dataset.uiOwned='true';const top=page.querySelector(':scope>.admin-top');if(top)top.after(nav);else page.prepend(nav);sectionNavigators.set(page,nav);}
 label(nav,'이 화면의 섹션 바로가기','Jump to a section on this page');
 const items=sections.map((section,index)=>{
  if(!section.id)section.id='ui214-'+page.id+'-'+index;
  section.dataset.uiSection='true';
  const heading=section.matches('.settings-grid')?null:section.querySelector('h2,h3');
  return {section,title:heading?.textContent?.trim()||text(page.id==='settingsPage'?'기본 설정':'시스템 요약',page.id==='settingsPage'?'Preferences':'Overview')};
 });
 const signature=JSON.stringify(items.map(x=>[x.section.id,x.title]));
 if(nav.dataset.signature===signature)return;nav.dataset.signature=signature;
 const fragment=document.createDocumentFragment();for(const item of items){const link=document.createElement('a');link.href='#'+item.section.id;link.textContent=item.title;
  on(link,'click',event=>{event.preventDefault();if(!visible(page)||!item.section.isConnected)return;const reduced=matchMedia('(prefers-reduced-motion:reduce)').matches;item.section.scrollIntoView({block:'start',behavior:reduced?'auto':'smooth'});for(const other of nav.children)other.removeAttribute('aria-current');link.setAttribute('aria-current','true');});fragment.append(link);}
 nav.replaceChildren(fragment);
}
function viewport(){const v=window.visualViewport;root.style.setProperty('--ui-viewport-height',Math.round(v?.height||innerHeight)+'px');root.style.setProperty('--ui-viewport-top',Math.round(v?.offsetTop||0)+'px');}
function sync(){
 if(dead)return;
 const enabled=clean();for(const p of passwords){p.button.hidden=!enabled;if(!visible(p.input))p.hide();else label(p.button,p.input.type==='password'?'비밀번호 표시':'비밀번호 숨기기',p.input.type==='password'?'Show password':'Hide password');}
 if(searchClear){label(searchClear,'검색어 지우기','Clear search');searchClear.hidden=!enabled||!search.value;}
 if(uploadLabel)uploadLabel.textContent=text('업로드','Upload');
 for(const id of ['settingsPage','adminPage']){const page=document.getElementById(id);if(page){refreshSections(page);const nav=sectionNavigators.get(page);if(nav)nav.hidden=!enabled;}}
 const active=[...main.querySelectorAll(':scope>.workspace')].find(e=>!e.classList.contains('hidden'));const page=active?.id||'';
 if(page!==lastPage){lastPage=page;if(navigationRequested){main.scrollTop=0;window.scrollTo({top:0,left:0,behavior:'instant'});const title=document.getElementById('title');title?.setAttribute('tabindex','-1');title?.focus({preventScroll:true});}navigationRequested=false;}
}
on(document,'click',event=>{if(event.target.closest?.('#app [data-page]'))navigationRequested=true;},{capture:true,passive:true});
on(document,'keydown',event=>{
 if(event.key!=='/'||event.ctrlKey||event.altKey||event.metaKey||event.defaultPrevented||!visible(app)||!visible(search)||document.querySelector('dialog[open]')||visible(document.getElementById('viewer')))return;
 if(event.target.closest?.('input,textarea,select,[contenteditable="true"]'))return;
 event.preventDefault();search.focus();
});
on(document,'visibilitychange',()=>{if(document.hidden)passwords.forEach(p=>p.hide());});
on(window,'pagehide',()=>passwords.forEach(p=>p.hide()));
on(window,'resize',viewport,{passive:true});on(window.visualViewport,'resize',viewport,{passive:true});
for(const id of ['settingsPage','adminPage'])observer(document.getElementById(id),{childList:true});
for(const page of main.querySelectorAll(':scope>.workspace'))observer(page,{attributes:true,attributeFilter:['class']});
for(const form of document.querySelectorAll('#login form,#changePassword form'))observer(form,{attributes:true,attributeFilter:['class','hidden']});
for(const id of ['login','changePassword'])observer(document.getElementById(id),{attributes:true,attributeFilter:['class']});
observer(root,{attributes:true,attributeFilter:['lang','data-custom-theme']});
window.ShNASUIDetails={sync,viewport,destroy(){if(dead)return;dead=true;abort.abort();observers.forEach(o=>o.disconnect());if(raf)cancelAnimationFrame(raf);passwords.forEach(p=>p.hide());}};
viewport();sync();
})();
