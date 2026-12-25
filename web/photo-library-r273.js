/* r273: "Photos" in the menu: the photos and videos of all folders of a space, by the day they
   were taken. gallery-r215.js draws the list; this file opens and leaves it and jumps to a month. */
(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
let opened=false; // the library switched the picture view on, so leaving switches it off again
const key=()=>me?me.id+'\u0000'+scope:'';
const active=()=>!!galleryLibrary&&galleryLibrary===key()&&gallery&&currentPage==='files';
const mark=(button,on)=>{button.classList.toggle('active',on);button.setAttribute('aria-current',on?'page':'false');};
/** The menu shows where one is: Photos, or Files. */
function sync(){
 const on=active();
 for(const button of $$('[data-photos]')){button.classList.toggle('hidden',!me||me.guest||!capabilities.media||privacyMode);mark(button,on);}
 document.body.classList.toggle('photo-library',on);
 if(currentPage!=='files')return;
 for(const button of $$('[data-page="files"]'))mark(button,!on);
 const title=on?'page.photos':'page.files';$('#title').dataset.i18n=title;$('#title').textContent=t(title);syncDocumentTitle();
}
function open({restoring=false}={}){
 if(!me||me.guest||!capabilities.media||privacyMode)return false;
 window.ShNASGallery?.showAll();setPage('files');if(vaultKey)lockVault(false);path='';selected.clear();galleryLibrary=key();
 if(!gallery){opened=true;setGallery(true);}else void loadFiles();
 sync();if(!restoring)syncRoute(true);return true;
}
/** Back to the folders. True when the library was open. */
function leave(load=true){
 if(!galleryLibrary)return false;
 galleryLibrary='';if(opened&&gallery)setGallery(false,load);else if(load)void loadFiles();
 opened=false;sync();if(load)syncRoute(true);return true;
}
/** Where a photo is kept: its folder, with everything else in it. */
function folderOf(file){leave(false);path=file.split('/').slice(0,-1).join('/');syncRoute(true);void loadFiles();}
/** Another space was chosen: its library, not its folders. */
function follow(){if(galleryLibrary)galleryLibrary=key();}
const day=seconds=>new Date(seconds*1000).toDateString();
function dayTitle(seconds){
 const at=new Date(seconds*1000),year=at.getFullYear()===new Date().getFullYear()?{}:{year:'numeric'};
 return new Intl.DateTimeFormat(document.documentElement.lang,{...year,month:'long',day:'numeric',weekday:'short'}).format(at);
}
/** What the server is asked for: the photos of an album, of a city or of a part of the map, or all. */
const only=(album,place)=>album?{album}:place?.area?{area:place.area}:place?{place:String(place.id)}:{};
/** The bar above the photos: how many there are, and a month to jump to. */
function bar(month,jump){
 const node=document.createElement('div'),count=document.createElement('strong'),select=document.createElement('select');
 node.className='gallery-bar';select.id='galleryMonth';select.setAttribute('aria-label',text('월로 이동','Go to a month'));select.hidden=true;
 count.textContent=text('모든 폴더의 사진','Photos from all folders');
 select.addEventListener('change',()=>jump(select.value));node.append(count);node.append(select);
 async function fill(options,{album='',place=null}={}){
  const query=new URLSearchParams({scope,...only(album,place),offset:String(-new Date().getTimezoneOffset())}),data=await json('/api/v2/media/months?'+query,options);
  const months=(Array.isArray(data?.months)?data.months:[]).filter(x=>/^\d{4}-\d{2}$/.test(x?.month)&&Number.isSafeInteger(x.count));
  if(!months.length)return;
  const total=months.reduce((sum,x)=>sum+x.count,0).toLocaleString(),format=new Intl.DateTimeFormat(document.documentElement.lang,{year:'numeric',month:'long'});
  count.textContent=text('사진·동영상 '+total+'개',total+' photos and videos');
  const option=(value,label)=>Object.assign(document.createElement('option'),{value,textContent:label});
  select.replaceChildren(option('',text('최신순','Newest first')),...months.map(x=>{const [year,at]=x.month.split('-').map(Number);return option(x.month,format.format(new Date(year,at-1,1))+' ('+x.count.toLocaleString()+')');}));
  select.value=month;select.hidden=false;
 }
 return {node,fill};
}
/** The first second after a month. */
function endOf(month){const [year,at]=month.split('-').map(Number);return Math.floor(new Date(year,at,1).getTime()/1000);}
for(const button of document.querySelectorAll('[data-photos]'))button.addEventListener('click',()=>{open();setDrawer(false);});
window.ShNASPhotoLibrary=Object.freeze({open,leave,folderOf,follow,active,sync,bar,only,endOf,day,dayTitle});
})();
