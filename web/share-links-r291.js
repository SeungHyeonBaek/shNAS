/* r291: public links. The form of a file or folder, and for administrators the rules and every open link. */
(()=>{'use strict';
const {element}=window.shnasConnectKit,text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
Object.assign(STRINGS.ko,{
 'error.links-not-allowed':'이 폴더의 공개 링크를 만들 수 없습니다. 관리자가 정한 규칙입니다.','error.link-password-required':'링크에 비밀번호를 정하세요. 관리자가 정한 규칙입니다.',
 'error.link-expiry-required':'만료 시각을 관리자가 정한 기간 안으로 정하세요.','error.invalid-link-rules':'링크 규칙을 확인하세요.',
});
Object.assign(STRINGS.en,{
 'error.links-not-allowed':'You cannot make public links here. The administrator set this rule.','error.link-password-required':'Set a password for the link. The administrator requires one.',
 'error.link-expiry-required':'Choose an expiry within the time the administrator allows.','error.invalid-link-rules':'Check the rules for links.',
});
function button(label,action,name=''){
 const node=element('button',{type:'button',textContent:label,className:name});
 node.addEventListener('click',()=>{node.disabled=true;Promise.resolve(action()).catch(error=>{if(error.name!=='AbortError')toast(error.message,true);}).finally(()=>{node.disabled=false;});});
 return node;
}
/** The value of a date field: local time, to the minute. */
function local(at){return new Date(at-new Date(at).getTimezoneOffset()*60000).toISOString().slice(0,16);}
const addressOf=link=>{const path=routeUrl(link.url||`${link.upload_only?'/r/':'/s/'}${link.id}`,/^\/[sr]\/[A-Za-z0-9_-]+$/);return path&&location.origin+path;};
/** What there is to know about a link, in one line. */
function facts(link){
 return [link.expires?t('security.expires',dateTime(link.expires)):t('share.noExpiry'),link.password_protected?t('share.protected'):'',link.max_downloads&&!link.upload_only?t('share.downloadsUsed',link.download_count||0,link.max_downloads):''].filter(Boolean).join(' · ');
}

/** The links of one file, or with `uploadOnly` the requests for files of a folder. */
function form(entry,uploadOnly=false){
 const where=scope,title=uploadOnly?t('request.title'):t('menu.share');
 modal('<h2 id="modalTitle"></h2><form id="shareForm" class="form"></form><p id="shareStatus" class="muted" role="status"></p><div id="shareItems" class="lifecycle-list"></div>');
 $('#modalTitle').textContent=`${entry.name} · ${title}`;
 const node=$('#shareForm'),status=$('#shareStatus'),host=$('#shareItems');
 const field=(label,input)=>element('label',{},`${label} `,input);
 const expires=element('input',{name:'expires',type:'datetime-local'}),password=element('input',{name:'password',type:'password',autocomplete:'new-password',maxLength:1024});
 const most=uploadOnly?null:element('input',{name:'maxDownloads',type:'number',min:'0',max:'100000',value:'0'});
 const hint=element('p',{className:'muted',textContent:uploadOnly?t('request.subtitle'):t('share.hint')});
 node.append(field(t('share.expires'),expires),field(uploadOnly?t('request.password'):t('share.password'),password));
 if(most)node.append(field(t('share.maxDownloads'),most));
 node.append(hint,element('button',{className:'lime',textContent:uploadOnly?t('menu.fileRequest'):t('share.create')}));
 const copy=async link=>{
  const address=addressOf(link);if(!address){status.textContent=t('error.badResponse',title);return;}
  try{await navigator.clipboard.writeText(address);status.textContent=t('share.copied');}catch{status.textContent=t('share.linkIs',address);}
 };
 const draw=links=>host.replaceChildren(...links.filter(link=>!!link.upload_only===uploadOnly).map(link=>{
  const actions=link.revoked?[]:[...(navigator.share&&!window.ShNASAndroid&&addressOf(link)?[button(text('보내기','Send'),()=>loadUIFeature('send').then(()=>window.ShNASSend.link(addressOf(link),entry.name)))]:[]),button(t('share.copy'),()=>copy(link)),button(t('security.revokeAction'),async()=>{await request('/api/v2/shares/'+encodeURIComponent(link.id),{method:'DELETE'});toast(t('share.revoked'));await load();})];
  return element('article',{className:'lifecycle-row'},element('div',{},element('b',{textContent:t(link.revoked?'share.stateRevoked':link.upload_only?'share.stateUpload':'share.stateActive')}),element('small',{textContent:facts(link)})),...actions);
 }));
 const rules=policy=>{
  if(!policy)return;
  node.hidden=!policy.allowed;
  if(!policy.allowed){status.textContent=t('error.links-not-allowed');return;}
  if(policy.scanner===false&&!$('#shareScanner')){
   const admin=me?.role==='admin',note=element('p',{id:'shareScanner',className:'notice',textContent:(uploadOnly?text('이 NAS에는 백신이 없어 링크를 받은 사람이 파일을 보낼 수 없습니다. ','This NAS has no virus scanner, so people with the link cannot send files. '):text('이 NAS에는 백신이 없어 링크를 받은 사람이 파일을 열 수 없습니다. 검사하지 않은 파일은 밖으로 내보내지 않습니다. ','This NAS has no virus scanner, so people with the link cannot open the file. Unscanned files are never handed out. '))+(admin?'':text('관리자에게 백신 설치를 요청하세요.','Ask the administrator to install it.'))});
   if(admin)note.append(button(text('백신 설치하러 가기','Install the scanner'),()=>loadTools().then(()=>window.shnasComponents.offer('antivirus'))));
   node.before(note);
  }
  password.required=!!policy.password;expires.required=policy.days>0;
  if(policy.days>0){expires.max=local(Date.now()+policy.days*86400000);if(!expires.value)expires.value=expires.max;}
  const said=[policy.password?text('비밀번호가 필요합니다.','A password is required.'):'',policy.days?text(`${policy.days}일까지 쓸 수 있습니다.`,`It may last up to ${policy.days} days.`):''].filter(Boolean).join(' ');
  if(said)hint.textContent=`${uploadOnly?t('request.subtitle'):t('share.hint')} ${said}`;
 };
 async function load(){
  try{const data=await json('/api/v2/shares?'+new URLSearchParams({scope:where,path:entry.path}));if(!node.isConnected)return;draw(data.shares||[]);rules(data.policy);}
  catch(error){status.textContent=t('share.loadFailed',error.message);}
 }
 node.addEventListener('submit',async event=>{
  event.preventDefault();
  try{
   const made=await post('/api/v2/shares',{scope:where,path:entry.path,expires:expires.value?Math.floor(new Date(expires.value).getTime()/1000):0,password:password.value,upload_only:uploadOnly,max_downloads:Number(most?.value)||0});
   if(!addressOf(made))throw Error(t('error.badResponse',title));
   status.textContent=t(uploadOnly?'request.created':'share.created');await load();
  }catch(error){status.textContent=t('share.createFailed',error.message);}
 });
 void load();
}

const api='/api/v2/admin/links';
const WHO=()=>[['everyone',text('파일을 볼 수 있는 모두','Everyone who can see the file')],['writers',text('폴더에 쓸 수 있는 사람','Who may change the folder')],['admins',text('관리자만','Administrators only')],['nobody',text('아무도 (모든 링크 멈춤)','Nobody (all links stop)')]];
const space=link=>link.space==='home'?text('내 파일','Own files'):link.space==='shared'?text('공유 파일','Shared files'):link.folder||text('팀 폴더','Team folder');
/** The section on the admin page. */
async function load(){
 const host=$('#linksBody');if(!host)return;
 let data;
 try{data=await json(api);}catch(error){if(error.name!=='AbortError')host.replaceChildren(element('p',{className:'muted',textContent:error.message}));return;}
 const who=element('select',{name:'who'},...WHO().map(([value,label])=>element('option',{value,textContent:label}))),password=element('input',{name:'password',type:'checkbox'}),days=element('input',{name:'days',type:'number',min:'0',max:'3650'});
 who.value=data.rules.who;password.checked=data.rules.password;days.value=data.rules.days;
 const rules=element('form',{id:'linkRules',className:'filter-bar'},
  element('label',{},element('span',{textContent:text('링크를 만들 수 있는 사람','Who may make links')}),who),
  element('label',{},element('span',{textContent:text('가장 긴 유효 기간 (일, 0은 무제한)','Longest life (days, 0 for no limit)')}),days),
  element('label',{className:'check'},password,element('span',{textContent:text('비밀번호 필수','Require a password')})),
  element('button',{className:'lime',textContent:t('action.save')}));
 rules.addEventListener('submit',async event=>{
  event.preventDefault();
  try{await post(api,{v:1,who:who.value,password:password.checked,days:Number(days.value)||0});toast(t('settings.saved'));await load();}catch(error){toast(error.message,true);}
 });
 const links=data.links,list=element('div',{id:'linkList',className:'lifecycle-list'},...links.map(link=>{
  const name=link.path??(link.space==='home'?text('개인 파일 (이름은 보이지 않음)','A private file (its name is hidden)'):text('팀 파일 (이름은 보이지 않음)','A team file (its name is hidden)'));
  const about=[link.owner,space(link),link.upload_only?text('업로드 요청','Request for files'):'',link.expires?t('security.expires',dateTime(link.expires)):t('share.noExpiry'),link.password?t('share.protected'):text('비밀번호 없음','No password'),link.works?'':text('지금은 열리지 않음','Does not open now')].filter(Boolean).join(' · ');
  return element('article',{className:'lifecycle-row'},element('div',{},element('b',{textContent:name}),element('small',{textContent:about})),
   button(t('security.revokeAction'),async()=>{if(!await confirmAction(text(`${link.owner}의 링크를 끝낼까요? 받은 사람은 더 이상 열 수 없습니다.`,`End this link of ${link.owner}? Whoever has it can no longer open it.`)))return;await post(api,{v:1,end:link.handle});toast(t('share.revoked'));await load();}));
 }));
 const count=element('p',{className:'muted',role:'status',textContent:links.length?text(`열려 있는 링크 ${links.length}개. 비밀번호와 기간 규칙은 새 링크부터 적용됩니다.`,`${links.length} open links. The rules about passwords and time apply to new links.`):text('열려 있는 링크가 없습니다.','There are no open links.')});
 host.replaceChildren(rules,count,list);
}
window.ShNASLinks=Object.freeze({form,load});
})();
