/* r292: folders for televisions and players at home (DLNA), on the admin page. A television asks nobody
   to sign in, so showing a folder needs the administrator to prove who is asking. */
(root=>{'use strict';
/** What the section says. */
function view(d){
 if(d.installed===false)return'missing';
 if(!d.enabled)return'off';
 const shown=d.folders.filter(folder=>folder.shown);
 if(!shown.length)return'nothing';
 if(!shown.some(folder=>folder.available))return'gone';
 if(!d.running)return'notRunning';
 if(d.problem)return({'port-in-use':'portInUse','calls-port-in-use':'callsPortInUse'})[d.problem]||'portUnavailable';
 return!d.listening?'starting':d.addresses.length?'on':'noAddress';
}
if(typeof module==='object'&&module.exports){module.exports={view};return}

const {L,element}=root.shnasConnectKit,api='/api/v2/admin/dlna';
STRINGS.ko['error.invalid-dlna-folder']='공유 폴더와 팀 폴더만 TV에 보일 수 있습니다. 새로고침한 뒤 다시 시도하세요.';
STRINGS.en['error.invalid-dlna-folder']='Only Shared and team folders can be shown on a TV. Refresh the page, then try again.';
const TEXT={
 missing:()=>L('이 기능은 아직 설치되지 않았습니다. 앱 센터에서 설치한 뒤 켤 수 있습니다.','This feature is not installed yet. Install it in the App Center, then turn it on here.'),
 off:()=>L('꺼져 있습니다. TV에 보일 폴더를 고르면 켜집니다.','It is off. Choose a folder to show on the TV to turn it on.'),
 nothing:()=>L('TV에 보이는 폴더가 없습니다.','No folder is shown on the TV.'),
 gone:()=>L('TV에 보일 폴더를 서버에서 찾을 수 없습니다. 저장소가 연결되어 있는지 확인하세요.','The folders for the TV cannot be found on the server. Check that the storage is connected.'),
 callsPortInUse:()=>L('켜져 있지만, 다른 미디어 서버가 UDP 1900 포트를 혼자 쓰고 있어 TV에 늦게 나타날 수 있습니다. 그 프로그램을 끄세요.','It is on, but another media server keeps UDP port 1900 to itself, so the TV may take longer to find it. Turn that program off.'),
 notRunning:()=>L('TV 서비스가 응답하지 않습니다. 켠 직후라면 잠시 뒤 새로고침하세요. 계속되면 서버에서 docker compose up -d를 실행하세요.','The TV service is not answering. If it was just turned on, refresh in a moment. If it keeps happening, run docker compose up -d on the server.'),
 portInUse:()=>L('이 서버의 다른 프로그램이 8200 포트를 쓰고 있습니다. minidlna 같은 다른 미디어 서버를 끄세요.','Another program on this server uses port 8200. Turn off other media servers such as minidlna.'),
 portUnavailable:()=>L('TV 서비스를 열 수 없습니다. 서버에서 docker logs shnas-dlna로 이유를 확인하세요.','The TV service cannot be opened. Run docker logs shnas-dlna on the server to see why.'),
 starting:()=>L('여는 중입니다. 몇 초 뒤 TV에 나타납니다.','Starting. It appears on the TV in a few seconds.'),
 on:()=>L('켜져 있습니다. TV의 입력(소스) 목록이나 미디어 플레이어 앱에서 "shNAS"를 고르세요.','It is on. Choose "shNAS" in the list of sources or the media player app of the TV.'),
 noAddress:()=>L('이 서버에서 집 안 네트워크 주소를 찾지 못했습니다. TV와 같은 공유기에 연결된 서버에서만 쓸 수 있습니다.','This server has no home network address. It works only on a server connected to the same router as the TV.'),
};
// The common folder has a fixed name in the file system; people know it by another.
const called=folder=>folder.scope==='shared'?L('공유 파일','Shared files'):folder.name;
let last=null;

function button(text,action,primary=false){
 const node=element('button',{type:'button',textContent:text,className:primary?'lime':''});
 node.addEventListener('click',()=>{node.disabled=true;Promise.resolve(action()).catch(error=>{if(error.name!=='AbortError')toast(error.message,true)}).finally(()=>{node.disabled=false})});
 return node;
}
function draw(){
 if(!last)return;
 const missing=last.installed===false,chosen=!last.error&&last.folders.some(folder=>folder.shown);
 $('#tvStatus').textContent=last.error||TEXT[view(last)]();
 $('#tvActions').replaceChildren(...(last.error?[]:missing?[button(L('설치하러 가기','Go to install'),()=>root.shnasComponents.offer('tv'),true)]:last.enabled?[button(L('끄기','Turn off'),()=>turn(false))]:chosen?[button(L('켜기','Turn on'),()=>turn(true),true)]:[]));
 $('#tvList').replaceChildren(...(last.error||missing?[]:last.folders).map(folder=>element('article',{className:'lifecycle-row'},
  element('div',{},element('b',{textContent:called(folder)}),element('small',{textContent:!folder.shown?L('보이지 않음','Not shown'):!folder.available?L('폴더를 찾을 수 없습니다','The folder is missing'):last.enabled?L('TV에 보임 · 읽기 전용','Shown on the TV · Read only'):L('켜면 TV에 보입니다','Shown on the TV once turned on')})),
  folder.shown?button(L('숨기기','Hide'),()=>hide(folder)):button(L('보이기','Show'),()=>show(folder),!chosen))));
}
async function load(){
 try{last=await json(api,{sessionGeneration})}catch(error){if(error.name==='AbortError')return;last={error:error.message}}
 draw();
}
/** The server reads new settings within a few seconds. */
async function settle(){for(let turn=0;turn<7&&['starting','notRunning'].includes(view(last));turn++){await new Promise(done=>setTimeout(done,2000));if(currentPage!=='admin')return;await load();if(last.error)return}}
async function turn(enabled){
 // Folders that were shown before are open again at once.
 const proof=enabled?await requestStepUp('dlna-folder','',{closeOnSuccess:true}):null;
 await post('/api/v2/admin/features',{v:1,name:'dlna',enabled,...(proof?{step_up_token:proof}:{})});
 await load();loadFeatures();
 if(enabled)await settle();
}
async function show(folder){
 if(!await confirmAction(L(`"${called(folder)}"의 사진, 동영상, 음악을 TV에 보일까요? TV에는 로그인이 없어서, 같은 공유기나 VPN(Tailscale 등)에 연결된 사람은 누구나 볼 수 있습니다.`,`Show the photos, videos and music of "${called(folder)}" on the TV? A TV has no sign-in, so everybody connected to the same router or VPN (such as Tailscale) can see them.`)))return;
 const proof=await requestStepUp('dlna-folder','',{closeOnSuccess:true});
 last=await post(api,{v:1,scope:folder.scope,show:true,step_up_token:proof});draw();loadFeatures();
 toast(L('TV에 보입니다.','Shown on the TV.'));await settle();
}
async function hide(folder){last=await post(api,{v:1,scope:folder.scope,show:false});draw();toast(L('TV에서 숨겼습니다.','Hidden from the TV.'))}
new MutationObserver(draw).observe(document.documentElement,{attributes:true,attributeFilter:['lang']});
root.ShNASTv=Object.freeze({load});
})(typeof window==='object'?window:globalThis);
