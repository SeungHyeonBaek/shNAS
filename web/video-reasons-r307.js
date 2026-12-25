/* r307: why a film does not play, or plays without sound. The server says what the film is made of,
   the browser what it can play. Loaded only when one of the two has happened. */
window.ShNASVideoReasons=(()=>{'use strict';
const mp4=codec=>`video/mp4; codecs="${codec}"`,webm=codec=>`video/webm; codecs="${codec}"`,sound=codec=>`audio/mp4; codecs="${codec}"`;
// The name people know, and what the browser is asked for. No question: no browser plays it.
const PICTURE={h264:['H.264',mp4('avc1.640028')],hevc:['HEVC (H.265)',mp4('hvc1.1.6.L120.90')],av1:['AV1',mp4('av01.0.05M.08')],vp9:['VP9',webm('vp9')],vp8:['VP8',webm('vp8')],
 prores:['ProRes','video/quicktime; codecs="apcn"'],mpeg4:['MPEG-4 (DivX, Xvid)'],msmpeg4v3:['DivX 3'],msmpeg4v2:['MS MPEG-4'],mpeg2video:['MPEG-2'],mpeg1video:['MPEG-1'],mjpeg:['Motion JPEG'],h263:['H.263'],vc1:['VC-1'],wmv3:['WMV 9'],wmv2:['WMV 8']};
const SOUND={aac:['AAC',sound('mp4a.40.2')],mp3:['MP3','audio/mpeg'],opus:['Opus','audio/webm; codecs="opus"'],vorbis:['Vorbis','audio/webm; codecs="vorbis"'],flac:['FLAC','audio/flac'],alac:['ALAC',sound('alac')],
 ac3:['Dolby Digital (AC-3)',sound('ac-3')],eac3:['Dolby Digital Plus (E-AC-3)',sound('ec-3')],dts:['DTS'],truehd:['Dolby TrueHD'],wmav2:['WMA'],mp2:['MP2'],amr_nb:['AMR']};
const probe=document.createElement('video');
/** The name of a kind the browser cannot play, or nothing. */
function unknown(list,codec,profile=''){
 let [name,question]=list[codec]||[];
 if(!name)return '';
 if(codec==='h264'&&/^High (10|4)/.test(profile)){name+=' '+profile;question=mp4(/^High 10/.test(profile)?'avc1.6e0028':'avc1.7a0028')}
 if(codec==='hevc'&&/^Main 10/.test(profile)){name+=' 10-bit';question=mp4('hvc1.2.4.L120.90')}
 return question&&probe.canPlayType(question)?'':name;
}
const answers=new Map();
function ask(entry){
 const url=previewUrl(entry,'video-info');
 if(!answers.has(url)){const answer=json(url);answers.set(url,answer);answer.catch(()=>answers.delete(url));if(answers.size>50)answers.delete(answers.keys().next().value)}
 return answers.get(url);
}
const asks=entry=>!entry.container&&!entry.encrypted_vault_item&&/\.(mp4|mov|m4v|3gpp?|webm|mkv|avi)$/i.test(entry.name);
async function reason(entry){
 const container=(/\.([a-z0-9]{1,5})$/i.exec(entry.name)?.[1]||'').toUpperCase();
 const foreign=['MKV','AVI','FLV','WMV','WMA','APE','TS','MTS','M2TS'].includes(container);
 if(asks(entry))try{
  const info=await ask(entry),picture=info.video&&unknown(PICTURE,info.video.codec,info.video.profile);
  if(picture)return t('videoReason.codec',picture);
  const heard=info.audio?.length?unknown(SOUND,info.audio[0]):'';
  if(heard&&!foreign)return t('videoReason.codec',heard);
 }catch(error){
  if(error.code==='media-unreadable')return t('videoReason.damaged');
  // The question did not reach the server, or the file is no longer there: that says nothing about the film.
  if(error.networkFailure||[404,502,504].includes(error.status))throw error;
 }
 return foreign?t('videoReason.container',container):t('videoReason.unclear');
}
/** Says it on the picture, with what can be done about it. */
async function failed(player,entry){
 const media=player.media,at=media.currentTime||0,lost=media.error?.code===2||!navigator.onLine,current=()=>viewerPlayer===player&&!!media.error;
 const again=[t('action.retry'),()=>{
  media.addEventListener('loadedmetadata',()=>{if(at>0&&at<media.duration)media.currentTime=at},{once:true});
  player.recover();$('#viewerBody').classList.remove('viewer-media-error');media.load();media.play().catch(()=>player.showChrome());
 }],download=[t('videoReason.download'),()=>$('#viewerDownload').click()];
 if(lost)return player.fail(t('videoReason.network'),'',[again,download]);
 let why;
 try{why=await reason(entry)}
 catch(error){if(current())player.fail(error.status===404?error.message:t('videoReason.network'),'',[again,download]);return}
 if(current())player.fail(why,t('videoReason.elsewhere'),[download,again]);
}
/** A browser plays a film whose sound it does not know, and says nothing. */
async function silent(player,entry){
 if(!asks(entry))return;
 try{const info=await ask(entry),name=info.audio?.length?unknown(SOUND,info.audio[0]):'';if(name&&viewerPlayer===player)toast(t('videoReason.silent',name),true)}catch{}
}
return {failed,silent};
})();
