/* r215: lazy player extras. Bounded subtitles, native track choice and opt-in resume.
 * Playback history stores only hashed principal/content identities; never URLs or names.
 */
(function(global){'use strict';
function parseSubtitles(raw){
 if(typeof raw!=='string'||raw.length>4*1024*1024)throw Error('subtitle-too-large');
 const lines=raw.replace(/^\uFEFF/,'').replace(/\r\n?/g,'\n').split('\n'),cues=[];
 const time=value=>{const m=/^(?:(\d{1,4}):)?([0-5]?\d):([0-5]\d)[.,](\d{3})$/.exec(value);return m?Number(m[1]||0)*3600+Number(m[2])*60+Number(m[3])+Number(m[4])/1000:null;};
 for(let i=0;i<lines.length;i++){
  const m=/^\s*([\d:.,]+)\s+-->\s+([\d:.,]+)(?:\s+.*)?$/.exec(lines[i]);if(!m)continue;
  const start=time(m[1]),end=time(m[2]);if(start===null||end===null||end<=start||end>36000000)throw Error('invalid-subtitle-time');
  const text=[];while(i+1<lines.length&&lines[i+1].trim()){text.push(lines[++i]);if(text.join('\n').length>8192)throw Error('subtitle-line-too-large');}
  // Plain text only. Native cue rendering never receives arbitrary HTML or CSS.
  cues.push({start,end,text:text.join('\n').replace(/<[^>]*>/g,'')});if(cues.length>20000)throw Error('too-many-subtitle-cues');
 }
 if(!cues.length)throw Error('no-subtitle-cues');return cues;
}
function cleanHistory(raw,now=Date.now()){
 let list;try{list=typeof raw==='string'&&raw.length<65536?JSON.parse(raw):raw;}catch{}if(!Array.isArray(list))return [];
 return list.filter(x=>x&&/^[a-f0-9]{64}$/.test(x.id)&&Number.isFinite(x.t)&&Number.isFinite(x.d)&&x.t>=5&&x.d>x.t+3&&Number.isFinite(x.saved)&&x.saved<=now+60000&&now-x.saved<30*86400000).sort((a,b)=>b.saved-a.saved).slice(0,100).map(x=>({id:x.id,t:x.t,d:x.d,saved:x.saved}));
}
if(typeof module==='object'&&module.exports)module.exports={parseSubtitles,cleanHistory};
if(typeof document==='undefined')return;if(global.ShNASMediaExperience)return;
const mounts=new Set();
const text=(a,b)=>document.documentElement.lang.startsWith('ko')?a:b;
const digest=async value=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(value))),x=>x.toString(16).padStart(2,'0')).join('');
function attach(player,entry,owner){
 if(player.root.dataset.extrasMounted)return;player.root.dataset.extrasMounted='true';
 const root=player.root,media=player.media,settings=root.querySelector('.sp-settings'),stage=root.querySelector('.sp-stage');if(!settings)return;
 const controller=new AbortController(),on=(node,event,fn)=>node?.addEventListener(event,fn,{signal:controller.signal});let dead=false,key='',contentId='',historyReady=false,historySuppressed=false,lastSave=0,offered=false,prompt=null,loadedFile=null,localTrack=null,localCues=[],fileEpoch=0,slowTimer=0;
 const current=()=>!dead&&root.isConnected&&owner.generation===sessionGeneration&&owner.owner===me?.id&&owner.scope===scope&&viewerPlayer===player;
 const permitted=()=>current()&&!privacyMode&&!me?.guest&&!!owner.owner&&!entry?.encrypted_vault_item&&!entry?.encrypted_vault&&!entry?.container;
 const prefs=()=>global.ShNASPlaybackPreferences.read();
 const extra=document.createElement('section');extra.className='sp-extras';settings.append(extra);
 const status=document.createElement('p');status.className='sp-extra-status';status.setAttribute('role','status');extra.append(status);
 function say(message){if(current())status.textContent=message;}
 function field(a,b,node){const label=document.createElement('label');label.className='sp-setting';const span=document.createElement('span');span.textContent=text(a,b);label.append(span,node);extra.insertBefore(label,status);return label;}
 function button(a,b,cls,fn){const e=document.createElement('button');e.type='button';e.className=cls;e.textContent=text(a,b);on(e,'click',fn);return e;}
 const resume=document.createElement('input');resume.type='checkbox';resume.dataset.resumePreference='true';resume.checked=prefs().resume;resume.disabled=!permitted();field('이 기기에 이어보기 기록 저장','Remember playback on this device',resume);
 const privacy=document.createElement('p');privacy.className='sp-extra-hint';privacy.textContent=permitted()?text('선택해서 켤 수 있습니다. 계정별 최대 100개, 30일.','Optional. Up to 100 items per account for 30 days.'):text('보안 폴더·게스트·프라이버시 모드에서는 기록하지 않습니다.','History is not stored for secure folders, guests or privacy mode.');extra.insertBefore(privacy,status);
 function read(){try{return cleanHistory(localStorage.getItem(key));}catch{return [];}}
 function clearPrompt(){prompt?.remove();prompt=null;}
 function persist(force=false){
  if(!permitted()||!historyReady||!prefs().resume||historySuppressed)return;if(!force&&performance.now()-lastSave<10000)return;lastSave=performance.now();
  const t=Number(media.currentTime),d=Number(media.duration);if(!Number.isFinite(t)||!Number.isFinite(d)||d<=0)return;
  let records=read().filter(x=>x.id!==contentId);if(t>=5&&t<d-Math.min(8,d*.05))records.unshift({id:contentId,t,d,saved:Date.now()});
  try{localStorage.setItem(key,JSON.stringify(cleanHistory(records)));}catch{say(text('기기 저장소를 사용할 수 없어 기록을 저장하지 못했습니다.','Device storage is unavailable; history was not saved.'));}
 }
 function offer(){
  if(!permitted()||!historyReady||!prefs().resume||offered||media.currentTime>1||!media.paused)return;
  const record=read().find(x=>x.id===contentId);if(!record||!Number.isFinite(media.duration)||Math.abs(record.d-media.duration)>2)return;offered=true;
  prompt=document.createElement('div');prompt.className='sp-resume-prompt';prompt.setAttribute('role','group');prompt.setAttribute('aria-label',text('이어보기','Resume playback'));
  const label=document.createElement('span');label.textContent=text(global.ShnasPlayer.clock(record.t)+'부터 이어볼까요?','Resume at '+global.ShnasPlayer.clock(record.t)+'?');prompt.append(label);
  prompt.append(button('이어보기','Resume','sp-resume-accept',()=>{if(!current())return;media.currentTime=Math.max(0,Math.min(record.t,media.duration-1));clearPrompt();media.play().catch(()=>player.showChrome());}),button('처음부터','Start over','sp-resume-restart',()=>{if(!current())return;clearPrompt();media.currentTime=0;media.play().catch(()=>player.showChrome());}));stage.append(prompt);
 }
 async function initHistory(){
  if(!permitted()||!crypto?.subtle)return;const [a,b]=await Promise.all([digest(location.origin+'\u0000'+owner.owner),digest([owner.scope,entry?.id||entry?.path,entry?.revision||entry?.modified||0,entry?.size||0].join('\u0000'))]);
  if(!permitted())return;key='shnas-resume-v1:'+a;contentId=b;historyReady=true;offer();
 }
 on(resume,'change',()=>{if(!permitted()){resume.checked=false;return;}const saved=global.ShNASPlaybackPreferences.save({resume:resume.checked});if(!resume.checked){clearPrompt();try{if(key)localStorage.removeItem(key);}catch{}}else{void initHistory();}say(saved?text('재생 설정을 저장했습니다.','Playback preference saved.'):text('이 창에서만 적용됩니다.','Applied for this window only.'));});
 extra.insertBefore(button('이 계정의 재생 기록 지우기','Clear playback history for this account','sp-clear-history',()=>{if(!permitted()||!historyReady)return;try{localStorage.removeItem(key);historySuppressed=true;clearPrompt();say(text('재생 기록을 지웠습니다.','Playback history cleared.'));}catch{say(text('저장소를 사용할 수 없습니다.','Storage is unavailable.'));}}),status);
 void initHistory().catch(()=>{});on(media,'loadedmetadata',offer);on(media,'timeupdate',()=>persist());on(media,'pause',()=>persist(true));on(media,'ended',()=>persist(true));on(media,'play',()=>{historySuppressed=false;clearPrompt();});on(document,'visibilitychange',()=>{if(document.hidden)persist(true);});on(window,'pagehide',()=>persist(true));
 // Text track selector includes native tracks, plus one replaceable local VTT/SRT track.
 if(media.tagName==='VIDEO'){
  const trackSelect=document.createElement('select');trackSelect.className='sp-caption-track';field('자막','Subtitles',trackSelect);
  const subtitleInput=document.createElement('input');subtitleInput.type='file';subtitleInput.accept='.vtt,.srt,text/vtt,application/x-subrip';subtitleInput.className='sp-subtitle-file';field('자막 파일 열기 · VTT / SRT','Open subtitle file · VTT / SRT',subtitleInput);
  const encoding=document.createElement('select');encoding.className='sp-caption-encoding';for(const [value,label] of [['utf-8','UTF-8'],['euc-kr','한국어 EUC-KR / CP949']]){const o=document.createElement('option');o.value=value;o.textContent=label;encoding.append(o);}field('자막 인코딩','Subtitle encoding',encoding);
  const size=document.createElement('select');size.className='sp-caption-size';for(const n of [75,100,125,150,200]){const o=document.createElement('option');o.value=n;o.textContent=n+'%';size.append(o);}size.value='100';field('자막 크기','Subtitle size',size);
  const offset=document.createElement('input');offset.type='number';offset.min='-60';offset.max='60';offset.step='0.1';offset.value='0';offset.className='sp-caption-offset';field('자막 시간 보정 · 초','Subtitle timing · seconds',offset);
  const position=document.createElement('select');position.className='sp-caption-position';for(const [n,a,b] of [[92,'아래','Bottom'],[80,'조금 위','Raised'],[15,'위','Top']]){const o=document.createElement('option');o.value=n;o.textContent=text(a,b);position.append(o);}field('자막 위치','Subtitle position',position);offset.disabled=true;position.disabled=true;offset.title=position.title=text('직접 연 VTT/SRT 자막에 적용됩니다.','Applies to an imported VTT/SRT subtitle file.');
  function tracks(){return Array.from(media.textTracks||[]).filter(x=>['subtitles','captions'].includes(x.kind));}
  function refreshTracks(){const list=tracks(),selected=String(list.findIndex(x=>x.mode==='showing'));trackSelect.replaceChildren();const off=document.createElement('option');off.value='-1';off.textContent=text('끄기','Off');trackSelect.append(off);for(let i=0;i<list.length;i++){const o=document.createElement('option');o.value=i;o.textContent=list[i].label||list[i].language||text('자막 '+(i+1),'Track '+(i+1));trackSelect.append(o);}trackSelect.value=selected;}
  function adjust(){
   const delta=Number(offset.value);if(!Number.isFinite(delta)||delta< -60||delta>60){offset.setAttribute('aria-invalid','true');return;}offset.removeAttribute('aria-invalid');
   if(localTrack)for(let i=0;i<localCues.length;i++){const {native,source}=localCues[i];const end=Math.max(.01,source.end+delta),start=Math.max(0,Math.min(end-.001,source.start+delta));native.startTime=start;native.endTime=end;native.snapToLines=false;native.line=Number(position.value);}
   root.style.setProperty('--subtitle-size',String(Number(size.value)/100));
  }
  async function loadSubtitles(file){
   const seq=++fileEpoch;if(!file)return;if(file.size>4*1024*1024){say(text('자막 파일은 4MB 이하로 선택하세요.','Choose a subtitle file up to 4MB.'));return;}
   try{const bytes=await file.arrayBuffer();if(!current()||seq!==fileEpoch)return;const cues=parseSubtitles(new TextDecoder(encoding.value,{fatal:true}).decode(bytes));if(!current()||seq!==fileEpoch)return;
    if(!localTrack)localTrack=media.addTextTrack('subtitles',text('직접 연 자막','Local subtitles'),'');for(const c of Array.from(localTrack.cues||[]))localTrack.removeCue(c);localCues=[];
    for(const source of cues){const native=new VTTCue(source.start,source.end,source.text);native.size=90;localTrack.addCue(native);localCues.push({native,source});}
    loadedFile=file;offset.disabled=false;position.disabled=false;for(const t of tracks())t.mode=t===localTrack?'showing':'disabled';adjust();refreshTracks();say(text(cues.length+'개 자막을 열었습니다. 서버에는 업로드하지 않습니다.',cues.length+' cues loaded locally. Nothing was uploaded.'));
   }catch{if(current())say(text('자막 형식이나 인코딩을 확인하세요. VTT / SRT를 지원합니다.','Check subtitle format or encoding. VTT and SRT are supported.'));}
  }
  on(subtitleInput,'change',()=>void loadSubtitles(subtitleInput.files?.[0]));on(encoding,'change',()=>void loadSubtitles(loadedFile));on(trackSelect,'change',()=>{tracks().forEach((t,i)=>{t.mode=i===Number(trackSelect.value)?'showing':'disabled';});});
  on(size,'change',adjust);on(offset,'change',adjust);on(position,'change',adjust);on(media.textTracks,'addtrack',refreshTracks);on(media.textTracks,'removetrack',refreshTracks);on(media.textTracks,'change',refreshTracks);refreshTracks();
  const audio=document.createElement('select');audio.className='sp-audio-track';field('오디오 트랙','Audio track',audio);
  function refreshAudio(){audio.replaceChildren();const list=Array.from(media.audioTracks||[]);if(!list.length){const o=document.createElement('option');o.textContent=text('기본 오디오 · 브라우저가 트랙 전환을 제공하지 않음','Default audio · Track switching not exposed by browser');audio.append(o);audio.disabled=true;return;}audio.disabled=false;for(let i=0;i<list.length;i++){const o=document.createElement('option');o.value=i;o.textContent=list[i].label||list[i].language||text('오디오 '+(i+1),'Audio '+(i+1));o.selected=list[i].enabled;audio.append(o);}}
  on(audio,'change',()=>{if(!current())return;try{Array.from(media.audioTracks||[]).forEach((track,i)=>{track.enabled=i===Number(audio.value);});}catch{say(text('이 브라우저에서는 트랙을 전환할 수 없습니다.','This browser cannot switch this audio track.'));}});on(media.audioTracks,'addtrack',refreshAudio);on(media.audioTracks,'removetrack',refreshAudio);on(media,'loadedmetadata',refreshAudio);refreshAudio();
 }
 const retry=button('다시 재생 시도','Retry playback','sp-retry',()=>{if(!current())return;const t=Number(media.currentTime)||0;media.addEventListener('loadedmetadata',()=>{if(current()&&t>0&&t<media.duration)media.currentTime=t;},{once:true,signal:controller.signal});media.load();media.play().catch(()=>player.showChrome());});retry.hidden=true;extra.insertBefore(retry,status);
 on(media,'error',()=>{if(!current())return;retry.hidden=false;const code=media.error?.code;say(code===2?text('네트워크 연결을 확인하고 다시 시도하세요.','Check the network and retry.'):code===3||code===4?text('이 브라우저가 영상 코덱을 지원하지 않거나 파일이 손상되었습니다.','The codec is unsupported or the file is damaged.'):text('재생이 중단되었습니다. 다시 시도할 수 있습니다.','Playback was interrupted. You can retry.'));});
 on(media,'playing',()=>{retry.hidden=true;clearTimeout(slowTimer);});on(media,'waiting',()=>{clearTimeout(slowTimer);slowTimer=setTimeout(()=>say(text('영상 데이터를 기다리는 중입니다. 연결 상태를 확인하세요.','Waiting for video data. Check your connection.')),10000);});
 function dispose(save=true){if(dead)return;if(save)persist(true);dead=true;fileEpoch++;clearTimeout(slowTimer);controller.abort();clearPrompt();loadedFile=null;localCues=[];if(localTrack){localTrack.mode='disabled';for(const cue of Array.from(localTrack.cues||[]))localTrack.removeCue(cue);}extra.remove();mounts.delete(dispose);}
 player.addCleanup(()=>dispose(true));mounts.add(dispose);
}
global.ShNASMediaExperience={attach,parseSubtitles,cleanHistory,reset(){for(const fn of [...mounts])fn(false);}};
})(typeof window==='undefined'?globalThis:window);
