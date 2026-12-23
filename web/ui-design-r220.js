/* Presentation only: reuse every existing file action and permission check. */
(()=>{
  'use strict';
  const root=document.documentElement;
  const density=document.querySelector('.design-density');
  const summary=density?.querySelector('summary');
  const crumbs=document.getElementById('crumbs');
  function labels(){
    const ko=root.lang.startsWith('ko');
    const copy={quick:['빠른 실행','Quick actions']};
    for(const node of document.querySelectorAll('[data-design-copy]')){const value=copy[node.dataset.designCopy]?.[ko?0:1];if(value&&node.textContent!==value)node.textContent=value;}
    for(const [id,value] of [['scope-home',ko?'내 파일':'My files'],['scope-shared',ko?'공유 파일':'Shared files']]){
      const node=document.getElementById(id);if(node&&node.textContent!==value)node.textContent=value;
    }
    // Only built-in roots are translated. Team folders and user filenames remain exact.
    const first=crumbs?.querySelector('button:first-child');
    if(!first)return;
    const active=document.querySelector('#scopeTabs [aria-selected="true"]')?.dataset.scope;
    if(!['home','shared'].includes(active)&&first.dataset.vaultPath!=='__home')return;
    const original=first.dataset.designRoot||first.textContent;
    if(!['Home','Shared'].includes(original))return;
    first.dataset.designRoot=original;
    const value=original==='Home'?(ko?'내 파일':'My files'):(ko?'공유 파일':'Shared files');
    if(first.textContent!==value)first.textContent=value;
  }
  const observer=new MutationObserver(labels);
  observer.observe(root,{attributes:true,attributeFilter:['lang']});
  if(crumbs)observer.observe(crumbs,{childList:true,subtree:true});
  document.addEventListener('click',event=>{
    if(!density?.open)return;
    if(!density.contains(event.target))density.open=false;
    else if(event.target.closest('[data-density]')){density.open=false;summary.focus({preventScroll:true});}
  });
  document.addEventListener('keydown',event=>{
    if(event.key==='Escape'&&density?.open){event.preventDefault();density.open=false;summary.focus({preventScroll:true});}
  });
  labels();
  // Accessibility repairs for static markup. The calendar is a CSS grid of day
  // buttons with no row elements, so it is exposed as a labelled group; each day
  // button already names its date and event count. Scrollable lists take focus.
  for(const [selector,attrs,drop] of [['#calendarWeekdays',{'aria-hidden':'true'},'role'],['#calendarGrid',{role:'group'}],['#auditList',{tabindex:'0','aria-labelledby':'auditHeading'}]]){
    const node=document.querySelector(selector);if(!node)continue;if(drop)node.removeAttribute(drop);for(const [k,v] of Object.entries(attrs))node.setAttribute(k,v);
  }

  // A local command menu dispatches the real controls, including their existing
  // capability and session checks. No file contents or account data are indexed.
  const shortcut=document.querySelector('#designQuickStart kbd');
  if(shortcut&&/Mac|iPhone|iPad/.test(navigator.platform))shortcut.textContent='⌘ K';
  const app=document.getElementById('app');
  const trigger=document.createElement('button');
  trigger.id='designCommandButton';trigger.className='icon-button';trigger.type='button';
  trigger.textContent='⌘';trigger.setAttribute('aria-haspopup','dialog');trigger.setAttribute('aria-keyshortcuts','Control+k Meta+k');
  document.getElementById('accountMenu')?.before(trigger);
  const dialog=document.createElement('dialog');dialog.id='designCommand';dialog.className='design-command';
  dialog.setAttribute('aria-labelledby','designCommandTitle');
  dialog.innerHTML='<div class="design-command-head"><h2 id="designCommandTitle"></h2><button type="button" class="design-command-close">Esc</button></div><input id="designCommandQuery" type="search" autocomplete="off" maxlength="100" aria-controls="designCommandList"><div id="designCommandList" class="design-command-list"></div><p class="design-command-empty" role="status" hidden></p><footer><span class="design-command-hint"></span><kbd>↑ ↓</kbd><kbd>↵</kbd></footer>';
  document.body.append(dialog);
  const input=dialog.querySelector('input'),list=dialog.querySelector('#designCommandList'),empty=dialog.querySelector('.design-command-empty');
  const actions=[
    ['#search','파일 검색','Search files','i-search','검색 search find'],
    ['#newFolder','새 폴더 만들기','New folder','i-folder-plus','create folder 만들기'],
    ['#viewToggle','목록 / 그리드 전환','Toggle list / grid','i-grid','view 보기'],
    ['#galleryToggle','갤러리 보기','Open gallery','i-gallery','사진 photo image'],
    ['#rail [data-page="files"]','내 파일로 이동','Go to files','i-home','home 보관함'],
    ['#rail [data-page="appcenter"]','앱 센터 열기','Open App Center','i-grid','app install 앱 설치'],
    ['#rail [data-page="settings"]','설정 열기','Open settings','i-settings','settings 설정'],
    ['#rail [data-page="trash"]','휴지통 열기','Open trash','i-trash','trash 휴지통'],
    ['#rail [data-page="calendar"]','캘린더 열기','Open calendar','i-calendar','calendar 일정'],
    ['#rail [data-page="contacts"]','주소록 열기','Open contacts','i-contacts','contacts 연락처'],
  ];
  // Jump to a settings or admin section: switch page, scroll, focus the heading and
  // pulse the card. Warnings use the same path as the palette so a fix is one click.
  // The sections above fill in after the page opens and push the heading away. Follow it
  // until they are done, or until the reader takes over.
  let leave=()=>{};
  function stayAt(heading,page){
    leave();
    const moves=['wheel','touchstart','pointerdown','keydown'],watch=new ResizeObserver(()=>{if(performance.now()-begun>50)heading.scrollIntoView({block:'start'});});
    const begun=performance.now(),timer=setTimeout(()=>leave(),6000);
    leave=()=>{watch.disconnect();clearTimeout(timer);for(const move of moves)removeEventListener(move,leave,true);leave=()=>{};};
    for(const move of moves)addEventListener(move,leave,{capture:true,passive:true});
    watch.observe(page);
  }
  function goToSection(target){
    const heading=typeof target==='string'?document.querySelector(target):target;if(!heading)return false;
    const page=heading.closest('#settingsPage,#adminPage');if(!page)return false;
    const railButton=available('#rail [data-page="'+(page.id==='settingsPage'?'settings':'admin')+'"]');if(!railButton)return false;
    const holder=heading.closest('.setting-card,.admin-section')||heading,name=heading.textContent.trim();
    if(page.classList.contains('hidden'))railButton.click();
    requestAnimationFrame(()=>requestAnimationFrame(()=>{
      const filter=page.querySelector('.ui-settings-search input');if(filter&&filter.value&&!name.toLocaleLowerCase().includes(filter.value.trim().toLocaleLowerCase())){filter.value='';filter.dispatchEvent(new Event('input',{bubbles:true}));}
      heading.setAttribute('tabindex','-1');heading.scrollIntoView({block:'start',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'auto':'smooth'});heading.focus({preventScroll:true});stayAt(heading,page);
      holder.classList.remove('design-command-target');void holder.offsetWidth;holder.classList.add('design-command-target');setTimeout(()=>holder.classList.remove('design-command-target'),1600);
    }));
    return true;
  }
  window.shnasGoToSection=goToSection;
  let opener=null;
  function available(selector){const node=document.querySelector(selector);return node&&!node.disabled&&!node.closest('.hidden,[hidden]')?node:null;}
  function render(){
    const ko=root.lang.startsWith('ko'),query=input.value.trim().toLocaleLowerCase();list.replaceChildren();
    for(const [selector,kor,en,icon,keywords] of actions){
      const node=available(selector);if(!node||!`${kor} ${en} ${keywords}`.toLocaleLowerCase().includes(query))continue;
      const button=document.createElement('button');button.type='button';button.className='design-command-action';
      const svg=document.createElementNS('http://www.w3.org/2000/svg','svg');svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('aria-hidden','true');const use=document.createElementNS(svg.namespaceURI,'use');use.setAttribute('href','#'+icon);svg.append(use);
      const name=document.createElement('span');name.textContent=ko?kor:en;button.append(svg,name);
      button.addEventListener('click',()=>{if(!available(selector))return;dialog.close('action');if(selector==='#search')requestAnimationFrame(()=>node.focus());else node.click();});list.append(button);
    }
    // Settings and admin sections are found from their live headings, so new
    // panels appear here without a second list. Hidden role/feature panels stay out.
    if(query){
      const term=input.value.trim();
      const run=document.createElement('button');run.type='button';run.className='design-command-action';
      const rs=document.createElementNS('http://www.w3.org/2000/svg','svg');rs.setAttribute('viewBox','0 0 24 24');rs.setAttribute('aria-hidden','true');const ru=document.createElementNS(rs.namespaceURI,'use');ru.setAttribute('href','#i-search');rs.append(ru);
      const rn=document.createElement('span');rn.textContent=(ko?'파일에서 검색: ':'Search files: ')+term;run.append(rs,rn);
      run.addEventListener('click',()=>{dialog.close('action');const files=available('#rail [data-page="files"]');if(files&&document.getElementById('filesPage')?.classList.contains('hidden'))files.click();requestAnimationFrame(()=>{const box=document.getElementById('search');if(!box)return;box.value=term;box.dispatchEvent(new Event('input',{bubbles:true}));box.focus({preventScroll:true});});});
      if(available('#search')||available('#rail [data-page="files"]'))list.prepend(run);
      let count=0;
      for(const pageId of ['settingsPage','adminPage']){
        const page=document.getElementById(pageId),railButton=available('#rail [data-page="'+(pageId==='settingsPage'?'settings':'admin')+'"]');
        if(!page||!railButton)continue;
        for(const heading of page.querySelectorAll('h3')){
          if(count>=8)break;
          const holder=heading.closest('.setting-card,.admin-section');const name=heading.textContent.trim();
          if(!holder||!name||holder.closest('.hidden,[hidden]')!==null&&holder.closest('.hidden,[hidden]')!==page)continue;
          if(!(name+' '+(holder.textContent||'').slice(0,240)).toLocaleLowerCase().includes(query))continue;
          count++;
          const b=document.createElement('button');b.type='button';b.className='design-command-action';
          const bs=document.createElementNS('http://www.w3.org/2000/svg','svg');bs.setAttribute('viewBox','0 0 24 24');bs.setAttribute('aria-hidden','true');const bu=document.createElementNS(bs.namespaceURI,'use');bu.setAttribute('href','#'+(pageId==='settingsPage'?'i-settings':'i-shield'));bs.append(bu);
          const bn=document.createElement('span');bn.textContent=name;const where=document.createElement('small');where.textContent=pageId==='settingsPage'?(ko?'설정':'Settings'):(ko?'관리':'Admin');b.append(bs,bn,where);
          b.addEventListener('click',()=>{dialog.close('action');goToSection(heading);});
          list.append(b);
        }
      }
    }
    empty.hidden=!!list.children.length;empty.textContent=ko?'일치하는 작업이 없습니다.':'No matching actions.';
  }
  function localizeCommand(){const ko=root.lang.startsWith('ko');trigger.setAttribute('aria-label',ko?'빠른 실행 (Ctrl+K)':'Quick actions (Ctrl+K)');trigger.title=trigger.getAttribute('aria-label');document.getElementById('designQuickStart')?.setAttribute('aria-label',trigger.title);dialog.querySelector('h2').textContent=ko?'무엇을 할까요?':'What would you like to do?';input.placeholder=ko?'파일, 설정, 작업 검색…':'Search files, settings, actions…';input.setAttribute('aria-label',ko?'빠른 실행 검색':'Search quick actions');dialog.querySelector('.design-command-close').setAttribute('aria-label',ko?'닫기':'Close');dialog.querySelector('.design-command-hint').textContent=ko?'키보드로 선택하고 실행':'Navigate and run with your keyboard';}
  function open(){if(app.classList.contains('hidden'))return;opener=document.activeElement;dialog.returnValue='';localizeCommand();input.value='';render();if(!dialog.open)dialog.showModal();input.focus();}
  trigger.addEventListener('click',open);document.getElementById('designQuickStart')?.addEventListener('click',open);
  input.addEventListener('input',render);
  dialog.querySelector('.design-command-close').addEventListener('click',()=>dialog.close());
  dialog.addEventListener('click',event=>{if(event.target===dialog){const r=dialog.getBoundingClientRect();if(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom)dialog.close();}});
  dialog.addEventListener('close',()=>{if(dialog.open)return;if(dialog.returnValue!=='action'&&opener?.isConnected)opener.focus({preventScroll:true});input.value='';list.replaceChildren();});
  dialog.addEventListener('keydown',event=>{if(event.key==='Escape'){event.preventDefault();event.stopPropagation();dialog.close();return;}const buttons=[...list.querySelectorAll('button')];if(!buttons.length)return;if(event.key==='ArrowDown'||event.key==='ArrowUp'){event.preventDefault();const i=buttons.indexOf(document.activeElement),step=event.key==='ArrowDown'?1:-1;buttons[i<0?(step>0?0:buttons.length-1):(i+step+buttons.length)%buttons.length].focus();}else if(event.key==='Enter'&&event.target===input){event.preventDefault();buttons[0].click();}});
  document.addEventListener('keydown',event=>{if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='k'&&!event.altKey&&!event.isComposing&&!app.classList.contains('hidden')){if((document.querySelector('dialog[open]')&&!dialog.open)||!document.querySelector('#viewer')?.classList.contains('hidden'))return;event.preventDefault();event.stopImmediatePropagation();if(dialog.open)dialog.close();else open();}},true);
  const previousBack=window.shnasHandleMediaBack;
  window.shnasHandleMediaBack=function(...args){if(dialog.open){dialog.close();return true;}return typeof previousBack==='function'?previousBack.apply(this,args):false;};
  const search=document.getElementById('search');if(search)search.setAttribute('aria-keyshortcuts','/');
  const sessionObserver=new MutationObserver(()=>{if(app.classList.contains('hidden')&&dialog.open)dialog.close();});sessionObserver.observe(app,{attributes:true,attributeFilter:['class']});
  new MutationObserver(localizeCommand).observe(root,{attributes:true,attributeFilter:['lang']});localizeCommand();

})();
