"use strict";
// Calendar and contacts. Loaded by app-ui (loadUIFeature('pim')) when one of the two pages is
// first opened, so the file list does not pay for them. app-ui keeps the navigation rule and
// the texts that index.html shows before this file arrives.
(()=>{
Object.assign(STRINGS.ko,{
  'googleCalendar.working':'처리 중…',
  'calendar.editEvent':'일정 수정', 'calendar.loading':'일정을 불러오는 중입니다.', 'calendar.saved':'일정을 저장했습니다.', 'calendar.deleted':'일정을 삭제했습니다.',
  'calendar.confirmDelete':'이 일정을 삭제할까요?', 'calendar.allDay':'하루 종일', 'calendar.invalidRange':'종료 시간은 시작 시간 이후여야 합니다.', 'contacts.editContact':'연락처 수정',
  'contacts.loading':'연락처를 불러오는 중입니다.', 'contacts.saved':'연락처를 저장했습니다.', 'contacts.deleted':'연락처를 삭제했습니다.', 'contacts.confirmDelete':'이 연락처를 삭제할까요?',
  'calendar.count':n=>`이번 달 ${n}개`, 'contacts.count':n=>`연락처 ${n}개`, 'calendar.more':n=>`외 ${n}개`,
  'calendar.addOnDate':date=>`${date}에 일정 추가`, 'calendar.selectDate':(date,count)=>`${date} 선택 · 일정 ${count}개`, 'calendar.dayCount':n=>`${n}개`,
  'calendar.localProvider':'shNAS', 'contacts.view':'상세', 'contacts.details':'연락처 상세', 
  'contacts.noResultsTitle':'검색 결과가 없습니다.', 'contacts.noResultsBody':'다른 이름, 이메일 또는 전화번호로 검색해 보세요.', 'googleCalendar.title':'Google Calendar',
  'googleCalendar.notInstalled':'관리 > 앱·연동에서 Google Calendar를 연결하면 이 달력과 동기화할 수 있습니다.', 'googleCalendar.disabled':'관리자가 Google Calendar 앱을 중지했습니다.',
  'googleCalendar.adminSetup':'Google OAuth 설정이 필요합니다. 관리자가 Client ID와 Client Secret을 서버에 설정해야 합니다.',
  'googleCalendar.notConnected':'Google 계정을 연결하면 Google 달력이 여기에 나타납니다.', 'googleCalendar.connect':'Google 계정 연결', 'googleCalendar.disconnect':'연결 해제',
  'googleCalendar.sync':'지금 동기화', 'googleCalendar.syncing':'동기화 중…', 'googleCalendar.connected':'Google 계정이 연결되었습니다.',
  'googleCalendar.disconnected':'Google Calendar 연결을 해제했습니다.', 'googleCalendar.calendars':n=>`Google 달력 ${n}개`,
  'googleCalendar.pending':n=>`동기화 대기 ${n}개`, 'googleCalendar.synced':'Google Calendar 동기화를 실행했습니다.', 'googleCalendar.lastSync':value=>`마지막 동기화 ${value}`,
  'googleCalendar.readOnly':'Google에서 읽기 전용으로 공유된 달력입니다.', 'googleCalendar.provider':'Google', 'googleCalendar.oauthDenied':'Google 계정 연결이 취소되었습니다.',
  'googleCalendar.oauthError':'Google 계정 연결을 완료하지 못했습니다.', 'googleCalendar.adminRedirect':value=>`OAuth 리디렉션 URI: ${value}`,
  'googleCalendar.confirmDisconnect':'Google Calendar 연결을 해제할까요? shNAS에 미러링된 Google 일정도 제거됩니다.', 'googleCalendar.details':'일정 상세',
});
Object.assign(STRINGS.en,{
  'googleCalendar.working':'Working…',
  'calendar.editEvent':'Edit event', 'calendar.loading':'Loading events.', 'calendar.saved':'Event saved.', 'calendar.deleted':'Event deleted.',
  'calendar.confirmDelete':'Delete this event?', 'calendar.allDay':'All day', 'calendar.invalidRange':'End time must not precede the start time.',
  'contacts.editContact':'Edit contact', 'contacts.loading':'Loading contacts.', 'contacts.saved':'Contact saved.', 'contacts.deleted':'Contact deleted.',
  'contacts.confirmDelete':'Delete this contact?', 'calendar.count':n=>`${n} this month`,
  'contacts.count':n=>`${n} contacts`, 'calendar.more':n=>`+${n} more`, 'calendar.addOnDate':date=>`Add an event on ${date}`,
  'calendar.selectDate':(date,count)=>`Select ${date} · ${count} event${count===1?'':'s'}`, 'calendar.dayCount':n=>`${n} event${n===1?'':'s'}`,
  'calendar.localProvider':'shNAS', 'contacts.view':'Details', 'contacts.details':'Contact details', 
  'contacts.noResultsTitle':'No matching contacts.',
  'contacts.noResultsBody':'Try another name, email address, or phone number.', 'googleCalendar.title':'Google Calendar',
  'googleCalendar.notInstalled':'Connect Google Calendar under Admin > Apps & integrations to sync this calendar.',
  'googleCalendar.disabled':'An administrator has disabled the Google Calendar app.',
  'googleCalendar.adminSetup':'Google OAuth setup is required. An administrator must configure the Client ID and Client Secret on the server.',
  'googleCalendar.notConnected':'Connect a Google account to show its calendars here.', 'googleCalendar.connect':'Connect Google account',
  'googleCalendar.disconnect':'Disconnect', 'googleCalendar.sync':'Sync now', 'googleCalendar.syncing':'Syncing…',
  'googleCalendar.connected':'Google account connected.', 'googleCalendar.disconnected':'Google Calendar disconnected.',
  'googleCalendar.calendars':n=>`${n} Google calendars`, 'googleCalendar.pending':n=>`${n} pending sync`,
  'googleCalendar.synced':'Google Calendar sync completed.', 'googleCalendar.lastSync':value=>`Last sync ${value}`,
  'googleCalendar.readOnly':'This calendar is shared as read-only by Google.', 'googleCalendar.provider':'Google',
  'googleCalendar.oauthDenied':'Google account connection was cancelled.',
  'googleCalendar.oauthError':'Could not complete the Google account connection.', 'googleCalendar.adminRedirect':value=>`OAuth redirect URI: ${value}`,
  'googleCalendar.confirmDisconnect':'Disconnect Google Calendar? Google events mirrored into shNAS will also be removed.',
  'googleCalendar.details':'Event details',
});
let pimCalendars=[],pimAddressBooks=[],pimEvents=[],pimContacts=[],calendarLoadGeneration=0,calendarAbort=null,contactsLoadGeneration=0,contactsAbort=null;
let calendarCollectionId='',contactsCollectionId='',contactQuery='',contactSearchTimer=null;
let calendarAnchor=startOfMonth(new Date()),calendarSelectedDateKey=localDateKey(new Date());
function startOfMonth(date){return new Date(date.getFullYear(),date.getMonth(),1,0,0,0,0)}
function addMonths(date,delta){return new Date(date.getFullYear(),date.getMonth()+delta,1,0,0,0,0)}
function addDays(date,delta){const next=new Date(date);next.setDate(next.getDate()+delta);return next}
function localDateKey(date){const pad=value=>String(value).padStart(2,'0');return date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())}
function utcDateKey(seconds){if(seconds===null||seconds===undefined)return '';const date=new Date(seconds*1000),pad=value=>String(value).padStart(2,'0');return date.getUTCFullYear()+'-'+pad(date.getUTCMonth()+1)+'-'+pad(date.getUTCDate())}
function dateFromKey(key){const parts=String(key||'').split('-').map(Number);return parts.length===3&&parts.every(Number.isFinite)?new Date(parts[0],parts[1]-1,parts[2],0,0,0,0):null}
function utcDateEpoch(key){const parts=String(key||'').split('-').map(Number);if(parts.length!==3||!parts.every(Number.isFinite))return null;const value=Date.UTC(parts[0],parts[1]-1,parts[2],0,0,0,0);return Number.isFinite(value)?Math.floor(value/1000):null}
function pimLocale(){return document.documentElement.lang==='en'?'en-US':'ko-KR'}
function pimRangeLabel(anchor){try{return new Intl.DateTimeFormat(pimLocale(),{year:'numeric',month:'long'}).format(anchor)}catch{return anchor.getFullYear()+'-'+String(anchor.getMonth()+1).padStart(2,'0')}}
function pimDateLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{year:'numeric',month:'long',day:'numeric'}).format(date)}catch{return localDateKey(date)}}
function pimAllDayLabel(event){
 const start=utcDateKey(event.start),rawEnd=utcDateKey(event.end);if(!start)return t('label.unknown');
 let end=start;if(rawEnd&&event.end>event.start){const final=new Date((event.end-86400)*1000);end=utcDateKey(Math.floor(final.getTime()/1000))||start}
 const format=key=>{const parts=key.split('-').map(Number),date=new Date(Date.UTC(parts[0],parts[1]-1,parts[2]));try{return new Intl.DateTimeFormat(pimLocale(),{month:'short',day:'numeric',timeZone:'UTC'}).format(date)}catch{return key}};
 return start===end?`${format(start)} · ${t('calendar.allDay')}`:`${format(start)} - ${format(end)} · ${t('calendar.allDay')}`;
}
function pimEventTime(event){
 if(event.all_day)return pimAllDayLabel(event);
 if(event.start===null||event.start===undefined)return t('label.unknown');
 const start=new Date(event.start*1000),startText=start.toLocaleString(pimLocale(),{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'});
 if(event.end===null||event.end===undefined)return startText;
 const end=new Date(event.end*1000),sameDay=start.toDateString()===end.toDateString();
 const endText=end.toLocaleString(pimLocale(),sameDay?{hour:'2-digit',minute:'2-digit'}:{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'});
 return startText+' - '+endText;
}
function pimLocalInput(seconds){
 const date=seconds===null||seconds===undefined?new Date():new Date(seconds*1000),pad=value=>String(value).padStart(2,'0');
 return date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())+'T'+pad(date.getHours())+':'+pad(date.getMinutes());
}
function pimAllDayInput(seconds,inclusiveEnd=false,startSeconds=null){
 if(seconds===null||seconds===undefined)return localDateKey(new Date());
 let value=seconds;if(inclusiveEnd&&startSeconds!==null&&seconds>startSeconds)value-=86400;
 return utcDateKey(value);
}
function pimEpoch(value){const parsed=Date.parse(value);return Number.isFinite(parsed)?Math.floor(parsed/1000):null}
// The two that every account starts with are named in English in the database.
function pimName(item){const own={Personal:'pim.personal',Contacts:'pim.contacts'}[item.display_name];return own&&item.slug===item.display_name.toLowerCase()&&item.source!=='google'?t(own):item.display_name||item.slug}
function pimSelect(node,collections,selectedId){
 if(!node)return selectedId;const target=collections.some(item=>item.id===selectedId)?selectedId:(collections[0]?.id||'');
 node.replaceChildren(...collections.map(item=>{const option=document.createElement('option');option.value=item.id;const google=item.source==='google',readOnly=google&&item.writable===false;option.textContent=pimName(item)+(google?' · '+t('googleCalendar.provider'):'')+(readOnly?' · '+t('googleCalendar.readOnlyShort'):'');option.selected=item.id===target;if(google)option.dataset.source='google';return option}));
 node.disabled=collections.length<2;return target;
}
function selectedCalendar(){return pimCalendars.find(item=>item.id===calendarCollectionId)||null}
function calendarWritable(){return selectedCalendar()?.writable!==false}
function calendarGoogle(){return selectedCalendar()?.source==='google'}
async function pimCollections(kind,signal){const data=await json('/api/v2/pim/collections?kind='+encodeURIComponent(kind),signal?{signal}:{});return Array.isArray(data.collections)?data.collections.filter(item=>item&&typeof item.id==='string'):[]}
function pimFail(errorNode,statusNode,message){if(statusNode)statusNode.textContent='';if(!errorNode)return;errorNode.textContent=message;errorNode.classList.remove('hidden')}
function pimClearError(errorNode){errorNode?.classList.add('hidden')}
function calendarGridWindow(anchor){const first=startOfMonth(anchor),start=addDays(first,-first.getDay()),end=addDays(start,42);return{start,end}}
function calendarMonthWindow(anchor){return{start:startOfMonth(anchor),end:addMonths(anchor,1)}}
function calendarEventOnDate(event,date){
 const key=localDateKey(date);
 if(event.all_day){const start=utcDateKey(event.start),end=utcDateKey(event.end);return !!start&&key>=start&&(!end||key<end||(end===start&&key===start))}
 if(event.start===null||event.start===undefined)return false;
 const dayStart=Math.floor(new Date(date.getFullYear(),date.getMonth(),date.getDate()).getTime()/1000),dayEnd=Math.floor(addDays(new Date(date.getFullYear(),date.getMonth(),date.getDate()),1).getTime()/1000);
 const start=Number(event.start),end=event.end===null||event.end===undefined?start:Number(event.end);
 return end===start?(start>=dayStart&&start<dayEnd):(start<dayEnd&&end>dayStart);
}
function calendarEventInMonth(event){const range=calendarMonthWindow(calendarAnchor);return calendarEventOnDate(event,range.start)||calendarEventOnDate(event,addDays(range.end,-1))||(event.start!==null&&event.start!==undefined&&event.start>=Math.floor(range.start.getTime()/1000)&&event.start<Math.floor(range.end.getTime()/1000))}
function calendarEventClock(event){if(event.all_day)return t('calendar.allDay');if(event.start===null||event.start===undefined)return '';return new Date(event.start*1000).toLocaleTimeString(pimLocale(),{hour:'2-digit',minute:'2-digit'})}
function calendarEventSort(a,b){return(Number(a.start??0)-Number(b.start??0))||String(a.title||'').localeCompare(String(b.title||''),pimLocale())}
function calendarEventBuckets(range){
 const indexByKey=new Map();for(let index=0;index<42;index++)indexByKey.set(localDateKey(addDays(range.start,index)),index);
 const buckets=new Map();
 for(const event of pimEvents){
  let startKey,endKey;
  if(event.all_day){startKey=utcDateKey(event.start);endKey=utcDateKey(event.end??event.start);if(endKey&&endKey!==startKey){const endDate=new Date((Number(event.end)-86400)*1000);endKey=utcDateKey(Math.floor(endDate.getTime()/1000))||startKey}}
  else if(event.start!==null&&event.start!==undefined){startKey=localDateKey(new Date(Number(event.start)*1000));const endSeconds=event.end===null||event.end===undefined?Number(event.start):Number(event.end);endKey=localDateKey(new Date(Math.max(Number(event.start),endSeconds-1)*1000))}
  if(!startKey)continue;
  const startDate=dateFromKey(startKey),endDate=dateFromKey(endKey||startKey);if(!startDate||!endDate)continue;
  const firstDate=startDate<range.start?range.start:startDate,lastDate=endDate>addDays(range.start,41)?addDays(range.start,41):endDate;
  for(let date=new Date(firstDate);date<=lastDate&&date-firstDate<370*86400000;date=addDays(date,1)){const index=indexByKey.get(localDateKey(date));if(index===undefined)continue;const key=localDateKey(date);if(!buckets.has(key))buckets.set(key,[]);buckets.get(key).push(event)}
 }
 for(const events of buckets.values())events.sort(calendarEventSort);return buckets;
}
function calendarMonthDayLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{month:'long',day:'numeric'}).format(date)}catch{return localDateKey(date)}}
function calendarWeekdayLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{weekday:'long'}).format(date)}catch{return ''}}
function calendarEnsureSelection(){
 const selected=dateFromKey(calendarSelectedDateKey),sameMonth=selected&&selected.getFullYear()===calendarAnchor.getFullYear()&&selected.getMonth()===calendarAnchor.getMonth();
 if(sameMonth)return selected;
 const today=new Date(),target=today.getFullYear()===calendarAnchor.getFullYear()&&today.getMonth()===calendarAnchor.getMonth()?today:calendarAnchor;
 calendarSelectedDateKey=localDateKey(target);return target;
}
function calendarFocusSelected(){requestAnimationFrame(()=>document.querySelector('#calendarGrid [data-calendar-select="'+calendarSelectedDateKey+'"]')?.focus())}
function selectCalendarDate(key,focus=false){
 const date=dateFromKey(key);if(!date)return;calendarSelectedDateKey=key;
 if(date.getFullYear()!==calendarAnchor.getFullYear()||date.getMonth()!==calendarAnchor.getMonth()){calendarAnchor=startOfMonth(date);loadCalendar().then(()=>{if(focus)calendarFocusSelected()});return}
 renderCalendar();if(focus)calendarFocusSelected();
}
function calendarDateKeydown(event,key){
 let delta=null;if(event.key==='ArrowLeft')delta=-1;else if(event.key==='ArrowRight')delta=1;else if(event.key==='ArrowUp')delta=-7;else if(event.key==='ArrowDown')delta=7;else if(event.key==='Home')delta=-(dateFromKey(key)?.getDay()||0);else if(event.key==='End')delta=6-(dateFromKey(key)?.getDay()||0);else return;
 event.preventDefault();const date=dateFromKey(key);if(date)selectCalendarDate(localDateKey(addDays(date,delta)),true);
}
function renderCalendarWeekdays(){
 const host=$('#calendarWeekdays');if(!host)return;const base=new Date(2026,7,30),fmt=new Intl.DateTimeFormat(pimLocale(),{weekday:'short'});
 host.innerHTML=Array.from({length:7},(_,index)=>'<div class="calendar-weekday">'+esc(fmt.format(addDays(base,index)))+'</div>').join('');
}
function googleCalendarBusy(button,busy,label=''){
 if(!button)return;button.disabled=!!busy;button.setAttribute('aria-busy',String(!!busy));if(label)button.textContent=label;
}
function googleCalendarOauthResult(){
 const params=new URLSearchParams(location.search),result=params.get('google_calendar');if(!result)return;
 if(result==='connected')toast(t('googleCalendar.connected'));else if(result==='denied')toast(t('googleCalendar.oauthDenied'),true);else if(result==='error')toast(t('googleCalendar.oauthError'),true);
 params.delete('google_calendar');const query=params.toString();history.replaceState(history.state,'',location.pathname+(query?'?'+query:''));
}
async function loadGoogleCalendarStatus(){
 const card=$('#googleCalendarCard'),status=$('#googleCalendarStatus'),meta=$('#googleCalendarMeta'),connect=$('#googleCalendarConnect'),sync=$('#googleCalendarSync'),disconnect=$('#googleCalendarDisconnect');if(!card||!status)return;
 [connect,sync,disconnect].forEach(button=>button?.classList.add('hidden'));meta.replaceChildren();status.textContent=t('calendar.loading');
 try{
  const data=await json('/api/v2/integrations/google-calendar/status');
  if(data?.v!==1)throw Error(t('error.badResponse',t('googleCalendar.title')));
  if(!data.app_installed){status.textContent=t(data.app_state==='disabled'?'googleCalendar.disabled':'googleCalendar.notInstalled');return}
  if(!data.configured){status.textContent=t('googleCalendar.adminSetup');if(data.redirect_uri){const note=document.createElement('span');note.className='pim-integration-badge';note.textContent=t('googleCalendar.adminRedirect',data.redirect_uri);note.title=note.textContent;meta.append(note)}return}
  if(!data.connected){status.textContent=t('googleCalendar.notConnected');connect.textContent=t('googleCalendar.connect');connect.classList.remove('hidden');return}
  status.textContent=data.account?.label||t('googleCalendar.connected');const badge=document.createElement('span');badge.className='pim-integration-badge';badge.textContent=t('googleCalendar.calendars',Array.isArray(data.calendars)?data.calendars.length:0);meta.append(badge);
  if(Number(data.account?.last_sync)>0){const last=document.createElement('span');last.className='pim-integration-badge';last.textContent=t('googleCalendar.lastSync',dateTime(data.account.last_sync));meta.append(last)}
  if(Number(data.outbox?.pending)>0){const pending=document.createElement('span');pending.className='pim-integration-badge';pending.textContent=t('googleCalendar.pending',Number(data.outbox.pending));meta.append(pending)}
  if(data.account?.last_error||data.outbox?.last_error){const error=document.createElement('span');error.className='pim-integration-badge error';error.textContent=data.account?.last_error||data.outbox?.last_error;meta.append(error)}
  sync.textContent=t('googleCalendar.sync');disconnect.textContent=t('googleCalendar.disconnect');sync.classList.remove('hidden');disconnect.classList.remove('hidden');
 }catch(failure){status.textContent=failure.message}
}
async function connectGoogleCalendar(){const button=$('#googleCalendarConnect');googleCalendarBusy(button,true,t('googleCalendar.working'));try{const data=await post('/api/v2/integrations/google-calendar/connect',{v:1});if(!data?.authorization_url)throw Error(t('googleCalendar.oauthError'));location.assign(data.authorization_url)}catch(failure){toast(failure.message,true);googleCalendarBusy(button,false,t('googleCalendar.connect'))}}
async function syncGoogleCalendar(){const button=$('#googleCalendarSync');googleCalendarBusy(button,true,t('googleCalendar.syncing'));try{await post('/api/v2/integrations/google-calendar/sync',{v:1});await Promise.all([loadGoogleCalendarStatus(),loadCalendar()]);toast(t('googleCalendar.synced'))}catch(failure){toast(failure.message,true)}finally{googleCalendarBusy(button,false,t('googleCalendar.sync'))}}
async function disconnectGoogleCalendar(){if(!await confirmAction(t('googleCalendar.confirmDisconnect')))return;const button=$('#googleCalendarDisconnect');googleCalendarBusy(button,true,t('googleCalendar.working'));try{await post('/api/v2/integrations/google-calendar/disconnect',{v:1});calendarCollectionId='';toast(t('googleCalendar.disconnected'));await Promise.all([loadGoogleCalendarStatus(),loadCalendar()])}catch(failure){toast(failure.message,true)}finally{googleCalendarBusy(button,false,t('googleCalendar.disconnect'))}}

async function loadCalendar(){
 if(!capabilities.calendar||pimGuest())return;const list=$('#eventList'),status=$('#calendarStatus'),error=$('#calendarError');if(!list)return;const generation=++calendarLoadGeneration;calendarAbort?.abort();calendarAbort=new AbortController();const signal=calendarAbort.signal;void loadGoogleCalendarStatus();
 calendarEnsureSelection();pimClearError(error);status.textContent=t('calendar.loading');$('#calendarPage')?.setAttribute('aria-busy','true');$('#calendarRange').textContent=pimRangeLabel(calendarAnchor);renderCalendarWeekdays();
 try{
  pimCalendars=await pimCollections('calendar',signal);if(generation!==calendarLoadGeneration)return;calendarCollectionId=pimSelect($('#calendarCollection'),pimCalendars,calendarCollectionId);
  if(!calendarCollectionId){pimEvents=[];renderCalendar();return}
  const range=calendarGridWindow(calendarAnchor),from=Math.floor(range.start.getTime()/1000),to=Math.floor(range.end.getTime()/1000)-1;
  const data=await json('/api/v2/pim/objects?collection_id='+encodeURIComponent(calendarCollectionId)+'&from='+from+'&to='+to,{signal});
  if(generation!==calendarLoadGeneration)return;pimEvents=Array.isArray(data.objects)?data.objects:[];renderCalendar();
 }catch(failure){if(failure?.name!=='AbortError'&&generation===calendarLoadGeneration)pimFail(error,status,failure.message)}finally{if(generation===calendarLoadGeneration){calendarAbort=null;$('#calendarPage')?.removeAttribute('aria-busy')}}
}
function renderCalendar(){
 const grid=$('#calendarGrid'),list=$('#eventList'),status=$('#calendarStatus'),empty=$('#calendarEmpty');if(!grid||!list)return;
 const selected=selectedCalendar(),writable=!!selected&&calendarWritable(),accent=/^#[0-9a-f]{6,8}$/i.test(selected?.color||'')?selected.color:'#4f7dff',page=$('#calendarPage');
 page?.style.setProperty('--calendar-accent',accent);grid.style.setProperty('--calendar-accent',accent);grid.classList.toggle('calendar-readonly',!writable);if($('#newEvent'))$('#newEvent').disabled=!writable;if($('#calendarDayAdd'))$('#calendarDayAdd').disabled=!writable;
 const swatch=$('#calendarSourceSwatch'),kind=$('#calendarSourceKind'),readOnly=$('#calendarSourceReadOnly');if(swatch)swatch.style.background=accent;if(kind)kind.textContent=selected?(calendarGoogle()?t('googleCalendar.provider'):t('calendar.localProvider')):'';readOnly?.classList.toggle('hidden',writable||!selected);
 const chosen=calendarEnsureSelection(),chosenKey=localDateKey(chosen),range=calendarGridWindow(calendarAnchor),today=localDateKey(new Date()),days=[],eventsByDay=calendarEventBuckets(range);
 for(let index=0;index<42;index++){
  const date=addDays(range.start,index),key=localDateKey(date),outside=date.getMonth()!==calendarAnchor.getMonth(),isSelected=key===chosenKey,events=eventsByDay.get(key)||[],visible=events.slice(0,3),more=Math.max(0,events.length-visible.length);
  const chips=visible.map(event=>{const time=calendarEventClock(event),title=event.title||t('label.noName');return '<button class="calendar-event'+(event.all_day?' is-all-day':'')+'" type="button" data-event-edit="'+esc(event.id)+'" title="'+esc(pimEventTime(event)+' · '+title)+'"><span class="calendar-event-time">'+esc(time)+'</span><span class="calendar-event-title">'+esc(title)+'</span></button>'}).join('');
  const dots=events.slice(0,3).map(event=>'<i class="calendar-mobile-dot'+(event.all_day?' is-all-day':'')+'"></i>').join('')+(events.length>3?'<span class="calendar-mobile-more">+'+(events.length-3)+'</span>':'');
  const add=writable?'<button class="calendar-day-add" type="button" data-calendar-add="'+key+'" aria-label="'+esc(t('calendar.addOnDate',pimDateLabel(date)))+'"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-plus"/></svg></button>':'';
  days.push('<div class="calendar-day'+(outside?' is-outside':'')+(key===today?' is-today':'')+(isSelected?' is-selected':'')+'" data-calendar-day="'+key+'"><div class="calendar-day-top"><button class="calendar-day-select" type="button" data-calendar-select="'+key+'" aria-pressed="'+String(isSelected)+'" tabindex="'+(isSelected?'0':'-1')+'" aria-label="'+esc(t('calendar.selectDate',pimDateLabel(date),events.length))+'"><span class="calendar-day-number">'+date.getDate()+'</span><span class="calendar-mobile-dots" aria-hidden="true">'+dots+'</span></button>'+add+'</div><div class="calendar-events">'+chips+(more?'<button class="calendar-more" type="button" data-calendar-select="'+key+'">'+esc(t('calendar.more',more))+'</button>':'')+'</div></div>');
 }
 grid.innerHTML=days.join('');
 for(const button of $$('#calendarGrid [data-calendar-add]'))button.onclick=()=>eventDialog(null,button.dataset.calendarAdd);
 for(const button of $$('#calendarGrid .calendar-day-select')){button.onclick=()=>selectCalendarDate(button.dataset.calendarSelect);button.onkeydown=event=>calendarDateKeydown(event,button.dataset.calendarSelect)}
 for(const button of $$('#calendarGrid .calendar-more'))button.onclick=()=>selectCalendarDate(button.dataset.calendarSelect,true);
 for(const button of $$('#calendarGrid [data-event-edit]'))button.onclick=()=>eventDialog(pimEvents.find(item=>item.id===button.dataset.eventEdit));
 const monthEvents=pimEvents.filter(calendarEventInMonth).sort(calendarEventSort),dayEvents=pimEvents.filter(event=>calendarEventOnDate(event,chosen)).sort(calendarEventSort),modernPanel=!!$('#calendarDayPanel'),agendaEvents=modernPanel?dayEvents:monthEvents;
 status.textContent=selected?t('calendar.count',monthEvents.length):'';if($('#calendarSelectedWeekday'))$('#calendarSelectedWeekday').textContent=calendarWeekdayLabel(chosen);if($('#calendarAgendaHeading'))$('#calendarAgendaHeading').textContent=calendarMonthDayLabel(chosen);if($('#calendarSelectedCount'))$('#calendarSelectedCount').textContent=t('calendar.dayCount',dayEvents.length);empty.classList.toggle('hidden',agendaEvents.length>0);
 list.innerHTML=agendaEvents.map(event=>{const title=event.title||t('label.noName'),time=event.all_day?t('calendar.allDay'):calendarEventClock(event);return '<article class="calendar-agenda-item pim-agenda-row"><button class="calendar-agenda-open" type="button" data-event-edit="'+esc(event.id)+'"><span class="calendar-agenda-time">'+esc(time)+'</span><span class="calendar-agenda-copy"><b>'+esc(title)+'</b><small>'+esc(pimEventTime(event))+'</small>'+(event.location?'<span class="calendar-agenda-location">'+esc(event.location)+'</span>':'')+'</span></button>'+(writable?'<button class="icon-button danger calendar-agenda-delete" type="button" data-event-delete="'+esc(event.id)+'" aria-label="'+esc(t('trash.purge')+' · '+title)+'"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-trash"/></svg></button>':'')+'</article>'}).join('');
 for(const button of $$('#eventList [data-event-edit]'))button.onclick=()=>eventDialog(pimEvents.find(item=>item.id===button.dataset.eventEdit));
 for(const button of $$('#eventList [data-event-delete]'))button.onclick=()=>deleteEvent(button.dataset.eventDelete);
}
function eventDialog(existing,presetDate=''){
 if(!calendarCollectionId)return;if(!calendarWritable()){if(!existing){toast(t('googleCalendar.readOnly'),true);return}modal('<h2 id="modalTitle">'+esc(t('googleCalendar.details'))+'</h2><div class="contact-detail"><dl class="detail-list"><div><dt>'+esc(t('field.title'))+'</dt><dd>'+esc(existing.title||t('label.noName'))+'</dd></div><div><dt>'+esc(t('field.start'))+'</dt><dd>'+esc(pimEventTime(existing))+'</dd></div>'+(existing.location?'<div><dt>'+esc(t('field.location'))+'</dt><dd>'+esc(existing.location)+'</dd></div>':'')+(existing.description?'<div><dt>'+esc(t('field.description'))+'</dt><dd>'+esc(existing.description)+'</dd></div>':'')+'</dl><p class="calendar-readonly-note">'+esc(t('googleCalendar.readOnly'))+'</p></div>');return}const editing=!!existing,allDay=!!existing?.all_day,preset=dateFromKey(presetDate);
 const presetStart=preset?new Date(preset.getFullYear(),preset.getMonth(),preset.getDate(),9,0,0,0):new Date(),presetEnd=new Date(presetStart.getTime()+3600000);
 const startValue=allDay?pimAllDayInput(existing?.start):pimLocalInput(existing?.start??Math.floor(presetStart.getTime()/1000));
 const endValue=allDay?pimAllDayInput(existing?.end,true,existing?.start??null):pimLocalInput(existing?.end??Math.floor(presetEnd.getTime()/1000));
 modal('<h2 id="modalTitle">'+esc(t(editing?'calendar.editEvent':'calendar.newEvent'))+'</h2><form id="eventForm" class="panel pim-form"><label><span>'+esc(t('field.title'))+'</span><input name="title" maxlength="256" required value="'+esc(existing?.title||'')+'"></label><label class="pim-check"><input name="all_day" type="checkbox"'+(allDay?' checked':'')+'><span>'+esc(t('calendar.allDay'))+'</span></label><div class="pim-form-grid"><label><span>'+esc(t('field.start'))+'</span><input name="start" type="'+(allDay?'date':'datetime-local')+'" required value="'+esc(startValue)+'"></label><label><span>'+esc(t('field.end'))+'</span><input name="end" type="'+(allDay?'date':'datetime-local')+'" required value="'+esc(endValue)+'"></label></div><label><span>'+esc(t('field.location'))+'</span><input name="location" maxlength="512" value="'+esc(existing?.location||'')+'"></label><label><span>'+esc(t('field.description'))+'</span><textarea name="description" maxlength="4096" rows="3">'+esc(existing?.description||'')+'</textarea></label><p id="eventFormError" class="notice hidden" role="alert"></p><button class="lime" type="submit">'+esc(t('action.save'))+'</button></form>');
 const form=$('#eventForm'),allDayInput=form.elements.all_day,startInput=form.elements.start,endInput=form.elements.end;
 const syncTypes=()=>{const checked=allDayInput.checked,startRaw=startInput.value,endRaw=endInput.value;if(checked&&startInput.type!=='date'){startInput.type='date';endInput.type='date';startInput.value=(startRaw||'').slice(0,10);endInput.value=(endRaw||startRaw||'').slice(0,10)}else if(!checked&&startInput.type!=='datetime-local'){startInput.type='datetime-local';endInput.type='datetime-local';const startDate=(startRaw||localDateKey(new Date())).slice(0,10),endDate=(endRaw||startDate).slice(0,10);startInput.value=startDate+'T09:00';endInput.value=endDate+'T10:00'}};
 allDayInput.onchange=syncTypes;
 form.onsubmit=async submitEvent=>{
  submitEvent.preventDefault();const fields=new FormData(form),isAllDay=allDayInput.checked,problem=$('#eventFormError');let start,end;
  if(isAllDay){start=utcDateEpoch(fields.get('start'));const inclusiveEnd=utcDateEpoch(fields.get('end'));end=inclusiveEnd===null?null:inclusiveEnd+86400;if(start===null||inclusiveEnd===null||inclusiveEnd<start){problem.textContent=t('calendar.invalidRange');problem.classList.remove('hidden');return}}
  else{start=pimEpoch(fields.get('start'));end=pimEpoch(fields.get('end'));if(start===null||end===null||end<start){problem.textContent=t('calendar.invalidRange');problem.classList.remove('hidden');return}}
  problem.classList.add('hidden');const button=form.querySelector('button[type="submit"]');button.disabled=true;
  try{await post('/api/v2/pim/events',{v:1,collection_id:calendarCollectionId,id:existing?.id,title:String(fields.get('title')||''),start,end,all_day:isAllDay,location:String(fields.get('location')||''),description:String(fields.get('description')||'')});$('#modal').close();toast(t('calendar.saved'));loadCalendar()}
  catch(failure){problem.textContent=failure.message;problem.classList.remove('hidden')}finally{button.disabled=false}
 };
}
async function deleteEvent(id){if(!calendarWritable()){toast(t('googleCalendar.readOnly'),true);return}if(!id||!await confirmAction(t('calendar.confirmDelete')))return;try{await request('/api/v2/pim/objects/'+encodeURIComponent(id),{method:'DELETE'});toast(t('calendar.deleted'));loadCalendar()}catch(failure){toast(failure.message,true)}}
async function loadContacts(){
 if(!capabilities.contacts||pimGuest())return;const list=$('#contactList'),status=$('#contactsStatus'),error=$('#contactsError');if(!list)return;const generation=++contactsLoadGeneration;contactsAbort?.abort();contactsAbort=new AbortController();const signal=contactsAbort.signal;pimClearError(error);status.textContent=t('contacts.loading');$('#contactsPage')?.setAttribute('aria-busy','true');
 try{pimAddressBooks=await pimCollections('addressbook',signal);if(generation!==contactsLoadGeneration)return;contactsCollectionId=pimSelect($('#contactsCollection'),pimAddressBooks,contactsCollectionId);if(!contactsCollectionId){pimContacts=[];renderContacts();return}const search=contactQuery?'&q='+encodeURIComponent(contactQuery):'';const data=await json('/api/v2/pim/objects?collection_id='+encodeURIComponent(contactsCollectionId)+search,{signal});if(generation!==contactsLoadGeneration)return;pimContacts=Array.isArray(data.objects)?data.objects:[];renderContacts()}catch(failure){if(failure?.name!=='AbortError'&&generation===contactsLoadGeneration)pimFail(error,status,failure.message)}finally{if(generation===contactsLoadGeneration){contactsAbort=null;$('#contactsPage')?.removeAttribute('aria-busy')}}
}
function contactInitials(name){const clean=String(name||'').trim();if(!clean)return '?';const parts=clean.split(/\s+/).filter(Boolean);if(parts.length>1)return(parts[0][0]+parts[parts.length-1][0]).toUpperCase();return Array.from(clean).slice(0,2).join('').toUpperCase()}
function contactHref(scheme,value){return scheme+encodeURIComponent(String(value||'').trim())}
function contactDetailRow(label,value,scheme=''){if(!value)return '';const content=scheme?'<a href="'+esc(contactHref(scheme,value))+'">'+esc(value)+'</a>':esc(value);return '<div><dt>'+esc(label)+'</dt><dd>'+content+'</dd></div>'}
function renderContacts(){
 const list=$('#contactList'),status=$('#contactsStatus'),empty=$('#contactsEmpty');if(!list)return;const title=$('#contactsEmptyTitle'),body=$('#contactsEmptyBody'),collator=new Intl.Collator(pimLocale(),{sensitivity:'base',numeric:true}),contacts=[...pimContacts].sort((a,b)=>collator.compare(a.full_name||'',b.full_name||''));
 empty.classList.toggle('hidden',contacts.length>0);if(title)title.textContent=t(contactQuery?'contacts.noResultsTitle':'contacts.emptyTitle');if(body)body.textContent=t(contactQuery?'contacts.noResultsBody':'contacts.emptyBody');status.textContent=contacts.length?t('contacts.count',contacts.length):'';
 list.innerHTML=contacts.map(contact=>'<article class="contact-card"><div class="contact-card-head"><span class="contact-avatar" aria-hidden="true">'+esc(contactInitials(contact.full_name))+'</span><div class="contact-identity"><b>'+esc(contact.full_name||t('label.noName'))+'</b>'+(contact.organization?'<small>'+esc(contact.organization)+'</small>':'')+'</div></div><dl class="contact-meta">'+contactDetailRow(t('field.email'),contact.email,'mailto:')+contactDetailRow(t('field.phone'),contact.phone,'tel:')+'</dl>'+(contact.note?'<p class="contact-note muted">'+esc(contact.note)+'</p>':'')+'<div class="card-actions contact-actions"><button data-contact-view="'+esc(contact.id)+'">'+esc(t('contacts.view'))+'</button><button data-contact-edit="'+esc(contact.id)+'">'+esc(t('menu.edit'))+'</button><button class="danger" data-contact-delete="'+esc(contact.id)+'">'+esc(t('trash.purge'))+'</button></div></article>').join('');
 for(const button of $$('#contactList [data-contact-view]'))button.onclick=()=>contactDetailDialog(pimContacts.find(item=>item.id===button.dataset.contactView));
 for(const button of $$('#contactList [data-contact-edit]'))button.onclick=()=>contactDialog(pimContacts.find(item=>item.id===button.dataset.contactEdit));
 for(const button of $$('#contactList [data-contact-delete]'))button.onclick=()=>deleteContact(button.dataset.contactDelete);
}
function contactDetailDialog(contact){
 if(!contact)return;modal('<h2 id="modalTitle">'+esc(t('contacts.details'))+'</h2><div class="contact-detail"><div class="contact-detail-head"><span class="contact-avatar" aria-hidden="true">'+esc(contactInitials(contact.full_name))+'</span><div><b>'+esc(contact.full_name||t('label.noName'))+'</b>'+(contact.organization?'<small>'+esc(contact.organization)+'</small>':'')+'</div></div><dl class="detail-list">'+contactDetailRow(t('field.email'),contact.email,'mailto:')+contactDetailRow(t('field.phone'),contact.phone,'tel:')+contactDetailRow(t('field.organization'),contact.organization)+contactDetailRow(t('field.note'),contact.note)+'</dl><div class="card-actions"><button id="contactDetailEdit" class="lime">'+esc(t('menu.edit'))+'</button></div></div>');
 $('#contactDetailEdit').onclick=()=>contactDialog(contact);
}
function contactDialog(existing){
 if(!contactsCollectionId)return;const editing=!!existing;
 modal('<h2 id="modalTitle">'+esc(t(editing?'contacts.editContact':'contacts.newContact'))+'</h2><form id="contactForm" class="panel pim-form"><label><span>'+esc(t('field.fullName'))+'</span><input name="full_name" maxlength="256" required value="'+esc(existing?.full_name||'')+'" autocomplete="name"></label><div class="pim-form-grid"><label><span>'+esc(t('field.email'))+'</span><input name="email" type="email" maxlength="254" value="'+esc(existing?.email||'')+'" autocomplete="email"></label><label><span>'+esc(t('field.phone'))+'</span><input name="phone" type="tel" maxlength="128" value="'+esc(existing?.phone||'')+'" autocomplete="tel"></label></div><label><span>'+esc(t('field.organization'))+'</span><input name="organization" maxlength="256" value="'+esc(existing?.organization||'')+'" autocomplete="organization"></label><label><span>'+esc(t('field.note'))+'</span><textarea name="note" maxlength="4096" rows="3">'+esc(existing?.note||'')+'</textarea></label><p id="contactFormError" class="notice hidden" role="alert"></p><button class="lime" type="submit">'+esc(t('action.save'))+'</button></form>');
 const form=$('#contactForm');form.onsubmit=async submitEvent=>{submitEvent.preventDefault();const fields=new FormData(form),problem=$('#contactFormError'),button=form.querySelector('button[type="submit"]');button.disabled=true;try{await post('/api/v2/pim/contacts',{v:1,collection_id:contactsCollectionId,id:existing?.id,full_name:String(fields.get('full_name')||''),email:String(fields.get('email')||''),phone:String(fields.get('phone')||''),organization:String(fields.get('organization')||''),note:String(fields.get('note')||'')});$('#modal').close();toast(t('contacts.saved'));loadContacts()}catch(failure){problem.textContent=failure.message;problem.classList.remove('hidden')}finally{button.disabled=false}};
}
async function deleteContact(id){if(!id||!await confirmAction(t('contacts.confirmDelete')))return;try{await request('/api/v2/pim/objects/'+encodeURIComponent(id),{method:'DELETE'});toast(t('contacts.deleted'));loadContacts()}catch(failure){toast(failure.message,true)}}
$('#googleCalendarConnect')?.addEventListener('click',connectGoogleCalendar);
$('#googleCalendarSync')?.addEventListener('click',syncGoogleCalendar);
$('#googleCalendarDisconnect')?.addEventListener('click',disconnectGoogleCalendar);
googleCalendarOauthResult();
$('#calendarCollection')?.addEventListener('change',event=>{calendarCollectionId=event.target.value;loadCalendar()});
$('#calendarPrev')?.addEventListener('click',()=>{calendarAnchor=addMonths(calendarAnchor,-1);calendarSelectedDateKey=localDateKey(calendarAnchor);loadCalendar()});
$('#calendarNext')?.addEventListener('click',()=>{calendarAnchor=addMonths(calendarAnchor,1);calendarSelectedDateKey=localDateKey(calendarAnchor);loadCalendar()});
$('#calendarToday')?.addEventListener('click',()=>{const today=new Date();calendarAnchor=startOfMonth(today);calendarSelectedDateKey=localDateKey(today);loadCalendar()});
for(const id of ['connectCalendar','connectContacts'])document.getElementById(id).addEventListener('click',()=>loadTools().then(()=>window.shnasInternetDrive.connectCalendars()).catch(error=>toast(error.message,true)));
$('#refreshCalendar')?.addEventListener('click',()=>loadCalendar());
$('#newEvent')?.addEventListener('click',()=>eventDialog(null,calendarSelectedDateKey));
$('#calendarDayAdd')?.addEventListener('click',()=>eventDialog(null,calendarSelectedDateKey));
$('#contactsCollection')?.addEventListener('change',event=>{contactsCollectionId=event.target.value;loadContacts()});
$('#refreshContacts')?.addEventListener('click',()=>loadContacts());
$('#newContact')?.addEventListener('click',()=>contactDialog(null));
$('#contactSearch')?.addEventListener('input',event=>{clearTimeout(contactSearchTimer);const value=event.target.value.trim();contactSearchTimer=setTimeout(()=>{contactQuery=value;loadContacts()},280)});
window.ShNASPim=Object.freeze({loadCalendar,loadContacts});
})();
