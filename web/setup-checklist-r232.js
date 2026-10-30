/* r232 first-run checklist. Status comes from the same admin APIs the panels use;
   every action opens the existing wizard, so permissions and step-up stay unchanged. */
(()=>{
  'use strict';
  const root=document.documentElement,app=document.getElementById('app');
  if(!app)return;
  const ko=()=>root.lang.startsWith('ko');
  const L=(k,e)=>ko()?k:e;
  const get=url=>fetch(url,{credentials:'same-origin',cache:'no-store'}).then(async r=>{const d=await r.json().catch(()=>null);if(!r.ok){const e=Error(d?.error?.code||d?.code||('http-'+r.status));e.code=e.message;throw e;}return d;});
  const dialog=document.createElement('dialog');dialog.id='setupChecklist';dialog.className='design-command setup-checklist';dialog.setAttribute('aria-labelledby','setupChecklistTitle');
  dialog.innerHTML='<div class="design-command-head"><div><p class="setup-kicker"></p><h2 id="setupChecklistTitle"></h2></div><button type="button" class="design-command-close">Esc</button></div><div class="setup-progress" role="progressbar" aria-valuemin="0"><span></span></div><p class="setup-lead"></p><ol class="setup-steps"></ol><footer><label class="setup-mute"><input type="checkbox"><span></span></label><button type="button" class="setup-later"></button></footer>';
  document.body.append(dialog);
  const list=dialog.querySelector('.setup-steps'),bar=dialog.querySelector('.setup-progress'),mute=dialog.querySelector('.setup-mute input');
  let user=null,opener=null,loading=null;
  const muteKey=()=>'shnas.setup.muted.'+(user?.id||'');
  function steps(s){
    return [
      {id:'password',done:true,title:L('관리자 비밀번호','Admin password'),detail:L('첫 로그인에서 기본 비밀번호를 바꿨습니다.','Changed from the default at first sign-in.')},
      {id:'mfa',done:s.mfa===true,unknown:s.mfa==null,title:L('2단계 인증','Two-step sign-in'),detail:s.mfa?L('인증 앱으로 보호되고 있습니다.','Protected by an authenticator app.'):L('비밀번호가 새도 계정을 지킵니다. 관리자에게 가장 먼저 권합니다.','Keeps the account safe if the password leaks.'),action:L('설정','Set up'),run:()=>open2('#securityHeading','#totpEnroll')},
      {id:'storage',done:s.pools>0,unknown:s.pools==null,title:L('저장소 풀','Storage pool'),detail:s.pools>0?L('풀 '+s.pools+'개가 구성되어 있습니다.',s.pools+' pool(s) configured.'):L('디스크를 묶어 고장에 대비합니다. 디스크가 하나면 건너뛰어도 됩니다.','Group disks to survive a failure. Skip with a single disk.'),action:L('풀 만들기','Create pool'),run:()=>open2('#poolHeading','#createPool')},
      {id:'backup',done:s.backups>0,unknown:s.backups==null,title:L('백업 예약','Backup schedule'),detail:s.backups>0?L('예약 '+s.backups+'개가 실행 중입니다.',s.backups+' schedule(s) active.'):L('다른 디스크나 원격 대상으로 주기적으로 복사합니다.','Copy to another disk or remote target on a schedule.'),action:L('예약 추가','Add schedule'),run:()=>open2('#backupHeading','#createBackup')},
      {id:'notify',done:s.notify===true,unknown:s.notify==null,title:L('알림','Notifications'),detail:s.notify?L('디스크·백업 문제를 바로 받습니다.','You will hear about disk and backup problems.'):L('디스크 고장이나 백업 실패를 놓치지 않습니다.','Get told when a disk or backup fails.'),action:L('알림 설정','Configure'),run:()=>open2('#securityHeading','#notificationSettings')},
    ];
  }
  function open2(heading,button){
    dialog.close('action');
    window.shnasGoToSection?.(heading);
    setTimeout(()=>{const b=document.querySelector(button);if(b&&!b.disabled)b.click();},420);
  }
  async function status(){
    const s={mfa:null,pools:null,backups:null,notify:null,gated:false};
    const [sec,pools,backups,notify]=await Promise.allSettled([get('/api/v2/security/status'),get('/api/v2/admin/storage/pools'),get('/api/v2/admin/backups'),get('/api/v2/notifications/config')]);
    if(sec.status==='fulfilled')s.mfa=!!sec.value.totp_enabled;
    if(pools.status==='fulfilled')s.pools=Array.isArray(pools.value.pools)?pools.value.pools.length:0;
    if(backups.status==='fulfilled')s.backups=Array.isArray(backups.value.schedules)?backups.value.schedules.length:0;
    if(notify.status==='fulfilled')s.notify=!!notify.value.enabled;
    s.gated=[pools,backups].some(x=>x.status==='rejected'&&x.reason?.code==='admin-mfa-required');
    return s;
  }
  function render(s){
    const rows=steps(s),done=rows.filter(r=>r.done).length;
    dialog.querySelector('.setup-kicker').textContent=L('처음 설정','FIRST RUN');
    dialog.querySelector('h2').textContent=done===rows.length?L('준비가 끝났습니다','You are all set'):L('shNAS 준비하기','Get shNAS ready');
    dialog.querySelector('.setup-lead').textContent=s.gated?L('관리자 2단계 인증 정책이 켜져 있어, 인증을 먼저 설정해야 나머지를 확인할 수 있습니다.','Admin two-step policy is on. Set it up first to check the rest.'):L('5분이면 끝납니다. 각 단계는 기존 설정 화면을 그대로 엽니다.','About five minutes. Each step opens the regular settings screen.');
    dialog.querySelector('.design-command-close').setAttribute('aria-label',L('닫기','Close'));
    dialog.querySelector('.setup-mute span').textContent=L('다시 자동으로 열지 않기','Do not open automatically');
    dialog.querySelector('.setup-later').textContent=done===rows.length?L('닫기','Close'):L('나중에','Later');
    bar.setAttribute('aria-valuemax',rows.length);bar.setAttribute('aria-valuenow',done);bar.setAttribute('aria-label',L(rows.length+'단계 중 '+done+'단계 완료',done+' of '+rows.length+' done'));
    bar.style.setProperty('--setup-done',(done/rows.length).toFixed(3));
    list.replaceChildren();
    rows.forEach((r,i)=>{
      const li=document.createElement('li');li.className='setup-step';li.dataset.step=r.id;li.dataset.state=r.done?'done':r.unknown?'unknown':'todo';
      const mark=document.createElement('span');mark.className='setup-mark';mark.setAttribute('aria-hidden','true');mark.textContent=r.done?'':String(i+1);
      const body=document.createElement('div');body.className='setup-body';
      const b=document.createElement('b');b.textContent=r.title;
      const small=document.createElement('small');small.textContent=r.unknown?L('상태를 확인할 수 없습니다.','Status unavailable.'):r.detail;
      const sr=document.createElement('span');sr.className='sr-only';sr.textContent=r.done?L(' (완료)',' (done)'):'';
      b.append(sr);body.append(b,small);li.append(mark,body);
      if(!r.done&&r.run){const go=document.createElement('button');go.type='button';go.className='setup-go';go.textContent=r.action;go.addEventListener('click',r.run);li.append(go);}
      list.append(li);
    });
    return done===rows.length;
  }
  async function show(auto){
    if(loading)return loading;
    loading=(async()=>{
      try{
        const me=await get('/api/v2/me');user=me.user;
        if(user?.role!=='admin'||app.classList.contains('hidden'))return;
        if(auto&&(localStorage.getItem(muteKey())==='1'||sessionStorage.getItem(muteKey())==='1'))return;
        const s=await status();
        const complete=render(s);
        if(auto&&complete)return;
        mute.checked=localStorage.getItem(muteKey())==='1';
        if(document.querySelector('dialog[open]')&&!dialog.open)return;
        opener=document.activeElement;dialog.returnValue='';
        if(!dialog.open)dialog.showModal();
        (list.querySelector('.setup-go')||dialog.querySelector('.setup-later')).focus();
      }catch{}finally{loading=null;}
    })();
    return loading;
  }
  function remember(){if(!user)return;sessionStorage.setItem(muteKey(),'1');if(mute.checked)localStorage.setItem(muteKey(),'1');else localStorage.removeItem(muteKey());}
  dialog.querySelector('.design-command-close').addEventListener('click',()=>dialog.close());
  dialog.querySelector('.setup-later').addEventListener('click',()=>dialog.close());
  dialog.addEventListener('click',e=>{if(e.target!==dialog)return;const r=dialog.getBoundingClientRect();if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)dialog.close();});
  dialog.addEventListener('close',()=>{remember();if(dialog.returnValue!=='action'&&opener?.isConnected)opener.focus({preventScroll:true});});
  // Reopen from the admin header and from the Ctrl+K palette.
  const reopen=document.createElement('button');reopen.type='button';reopen.id='setupChecklistOpen';reopen.className='setup-open';
  const label=()=>{reopen.textContent=L('초기 설정 점검','Setup checklist');};label();
  reopen.addEventListener('click',()=>show(false));
  document.getElementById('createUser')?.before(reopen);
  new MutationObserver(()=>{label();if(dialog.open)show(false);}).observe(root,{attributes:true,attributeFilter:['lang']});
  let wasHidden=app.classList.contains('hidden');
  const watch=()=>{const hidden=app.classList.contains('hidden');if(hidden&&dialog.open)dialog.close();if(wasHidden&&!hidden)setTimeout(()=>show(true),600);wasHidden=hidden;};
  new MutationObserver(watch).observe(app,{attributes:true,attributeFilter:['class']});
  if(!wasHidden)setTimeout(()=>show(true),600);
  window.shnasOpenSetupChecklist=()=>show(false);
})();

