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
  let user=null,opener=null,loading=null,returnTo='';
  const muteKey=()=>'shnas.setup.muted.'+(user?.id||'');
  // Opened over plain http, passwords and files cross the network unencrypted.
  const secure=()=>location.protocol==='https:';
  function steps(s){
    const rows=[
      {id:'password',done:true,title:L('관리자 계정','Administrator account'),detail:L('관리자로 로그인했습니다.','You are signed in as an administrator.')},
      {id:'mfa',done:s.mfa===true,unknown:s.mfa==null,title:L('2단계 인증','Two-step sign-in'),detail:s.mfa?L('비밀번호 말고도 한 번 더 확인합니다.','A second check protects the account.'):L('비밀번호가 새도 계정을 지킵니다. 관리자 기능을 쓰려면 꼭 필요합니다.','Keeps the account safe if the password leaks. Required for admin features.'),action:L('설정','Set up'),run:()=>open2('#securityHeading','#totpEnroll')},
      {id:'address',done:secure(),title:L('안전한 접속 주소','Secure address'),detail:secure()?L('암호화된 주소로 접속하고 있습니다.','You are connected over HTTPS.'):L('지금은 암호화되지 않은 주소입니다. 다른 기기에서 쓰기 전에 HTTPS 주소를 만드세요.','This address is not encrypted. Set up HTTPS before using other devices.'),action:L('방법 보기','See how'),run:()=>window.open('https://github.com/SeungHyeonBaek/shNAS/blob/master/docs/wiki/Configuration.md#접속-주소와-https','_blank','noopener')},
      {id:'backup',done:s.backups>0,unknown:s.backups==null,title:L('백업 예약','Backup schedule'),detail:s.backups>0?L('예약 '+s.backups+'개가 실행 중입니다.',s.backups+' schedule(s) active.'):L('다른 디스크나 원격 대상으로 주기적으로 복사합니다.','Copy to another disk or remote target on a schedule.'),action:L('예약 추가','Add schedule'),run:()=>open2('#backupHeading','#createBackup')},
      {id:'notify',done:s.notify===true,unknown:s.notify==null,title:L('알림','Notifications'),detail:s.notify?L('디스크·백업 문제를 바로 받습니다.','You will hear about disk and backup problems.'):L('디스크 고장이나 백업 실패를 놓치지 않습니다.','Get told when a disk or backup fails.'),action:L('알림 설정','Configure'),run:()=>open2('#securityHeading','#notificationSettings')},
    ];
    // Without the kit nobody can open the backups once this server is gone. It is asked for when there is a backup to open.
    if(s.kit)rows.splice(rows.findIndex(row=>row.id==='backup')+1,0,
      {id:'kit',done:s.kit==='ready',title:L('복구 파일','Recovery kit'),detail:s.kit==='ready'?L('서버가 고장 나도 백업으로 되살릴 수 있습니다.','The backups can be opened even if this server is lost.'):s.kit==='outdated'?L('파일을 만든 뒤 백업 위치나 비밀 키가 바뀌었습니다. 새로 만드세요.','A backup location or key changed after it was made. Make a new one.'):L('이 파일이 없으면 서버가 고장 났을 때 백업을 열 수 없습니다.','Without it nobody can open the backups if this server breaks.'),action:L('방법 보기','See how'),run:()=>{dialog.close('action');window.shnasGoToSection?.('#advisorHeading');}}
    );
    // Pools need at least two free disks; most first installs have one, so it is only offered when it can work.
    if(s.pools>0||s.disks>=2)rows.push(
      {id:'storage',done:s.pools>0,unknown:s.pools==null,title:L('저장소 풀','Storage pool'),detail:s.pools>0?L('풀 '+s.pools+'개가 구성되어 있습니다.',s.pools+' pool(s) configured.'):L('비어 있는 디스크를 묶어 고장에 대비합니다.','Group the free disks to survive a failure.'),action:L('풀 만들기','Create pool'),run:()=>open2('#poolHeading','#createPool')}
    );
    // Admin settings open only after two-step sign-in, so their buttons would lead to an error.
    for(const row of rows)if(s.gated&&['backup','storage'].includes(row.id))row.locked=true;
    return rows;
  }
  function open2(heading,button){
    dialog.close('action');
    window.shnasGoToSection?.(heading);
    // The section loads its own data first; press the button once it is really usable.
    const until=Date.now()+8000;
    const press=()=>{
      if(app.classList.contains('hidden')||document.querySelector('dialog[open]'))return;
      const b=document.querySelector(button);
      if(b&&!b.disabled&&b.offsetParent){b.scrollIntoView({block:'center'});b.click();return;}
      if(Date.now()<until)setTimeout(press,150);
    };
    setTimeout(press,420);
  }
  async function status(){
    const s={mfa:null,pools:null,disks:0,backups:null,notify:null,kit:'',gated:false};
    const [sec,keys,pools,backups,notify,advisor]=await Promise.allSettled([get('/api/v2/security/status'),get('/api/v2/passkeys'),get('/api/v2/admin/storage/pools'),get('/api/v2/admin/backups'),get('/api/v2/notifications/config'),get('/api/v2/admin/security-advisor')]);
    if(sec.status==='fulfilled')s.mfa=!!sec.value.totp_enabled||keys.status==='fulfilled'&&keys.value.passkeys?.length>0;
    if(pools.status==='fulfilled'){s.pools=Array.isArray(pools.value.pools)?pools.value.pools.length:0;s.disks=Number(pools.value.eligible_devices)||0;}
    if(backups.status==='fulfilled')s.backups=Array.isArray(backups.value.schedules)?backups.value.schedules.length:0;
    if(s.backups&&advisor.status==='fulfilled'&&backups.value.schedules.some(x=>x.scope==='system'&&x.enabled)){
      const kit=(advisor.value.findings||[]).find(x=>x.code.startsWith('recovery-kit-'));
      s.kit=!kit?'ready':kit.code==='recovery-kit-outdated'?'outdated':'missing';
    }
    if(notify.status==='fulfilled')s.notify=!!notify.value.enabled;
    s.gated=[pools,backups].some(x=>x.status==='rejected'&&x.reason?.code==='admin-mfa-required');
    return s;
  }
  function render(s){
    const rows=steps(s),done=rows.filter(r=>r.done).length;
    dialog.querySelector('.setup-kicker').textContent=L('처음 설정','FIRST RUN');
    dialog.querySelector('h2').textContent=done===rows.length?L('준비가 끝났습니다','You are all set'):L('shNAS 준비하기','Get shNAS ready');
    dialog.querySelector('.setup-lead').textContent=s.gated?L('2단계 인증부터 시작하세요. 끝나면 나머지 단계가 열립니다.','Start with two-step sign-in. It unlocks the other steps.'):L('차례대로 하지 않아도 됩니다. 언제든 관리 화면에서 다시 열 수 있습니다.','Do them in any order. You can reopen this from the admin page.');
    dialog.querySelector('.design-command-close').setAttribute('aria-label',L('닫기','Close'));
    dialog.querySelector('.setup-mute span').textContent=L('다시 자동으로 열지 않기','Do not open automatically');
    dialog.querySelector('.setup-later').textContent=done===rows.length?L('닫기','Close'):L('나중에','Later');
    bar.setAttribute('aria-valuemax',rows.length);bar.setAttribute('aria-valuenow',done);bar.setAttribute('aria-label',L(rows.length+'단계 중 '+done+'단계 완료',done+' of '+rows.length+' done'));
    bar.style.setProperty('--setup-done',(done/rows.length).toFixed(3));
    list.replaceChildren();
    rows.forEach((r,i)=>{
      const li=document.createElement('li');li.className='setup-step';li.dataset.step=r.id;li.dataset.state=r.done?'done':r.locked?'locked':r.unknown?'unknown':'todo';
      const mark=document.createElement('span');mark.className='setup-mark';mark.setAttribute('aria-hidden','true');if(r.done)mark.innerHTML='<svg viewBox="0 0 24 24"><use href="#i-check"></use></svg>';else mark.textContent=String(i+1);
      const body=document.createElement('div');body.className='setup-body';
      const b=document.createElement('b');b.textContent=r.title;
      const small=document.createElement('small');small.textContent=r.locked?L('2단계 인증을 마치면 할 수 있습니다.','Available after two-step sign-in.'):r.unknown?L('상태를 확인할 수 없습니다.','Status unavailable.'):r.detail;
      const sr=document.createElement('span');sr.className='sr-only';sr.textContent=r.done?L(' (완료)',' (done)'):'';
      b.append(sr);body.append(b,small);li.append(mark,body);
      if(!r.done&&!r.locked&&r.run){const go=document.createElement('button');go.type='button';go.className='setup-go';go.textContent=r.action;go.addEventListener('click',()=>{returnTo=r.id;r.run();});li.append(go);}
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
  // Come back to the guide once the step it opened is finished, so nobody has to find it again.
  document.addEventListener('close',event=>{
    if(!returnTo||event.target===dialog)return;
    setTimeout(async()=>{
      if(!returnTo||dialog.open||document.querySelector('dialog[open]')||app.classList.contains('hidden'))return;
      const row=steps(await status()).find(item=>item.id===returnTo);if(!row?.done)return;
      returnTo='';show(false);
    },700);
  },true);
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

