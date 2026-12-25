/* r274: albums in Photos, and choosing several photos at once. The server keeps an album as a list of
   photos of one space; nothing here moves or copies a file. gallery-r215.js draws the pictures. */
(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,name='',content='')=>{const node=document.createElement(tag);if(name)node.className=name;if(content)node.textContent=content;if(tag==='button')node.type='button';return node;};
const button=(content,action,name='')=>{const node=el('button',name,content);node.addEventListener('click',()=>{node.disabled=true;Promise.resolve(action()).catch(error=>{if(error.name!=='AbortError')toast(error.message,true);}).finally(()=>{node.disabled=false;});});return node;};
const call=(url,method,body)=>json(url,{method,sessionGeneration,...(body?{headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,...body})}:{})});
const one=id=>'/api/v2/albums/'+encodeURIComponent(id);
let listed=[],places=[],shownFor='';
async function load(options={}){
 const data=await json('/api/v2/albums?'+new URLSearchParams({scope}),options);
 listed=(Array.isArray(data?.albums)?data.albums:[]).filter(x=>typeof x?.id==='string'&&typeof x.name==='string'&&Number.isSafeInteger(x.count));
 return listed;
}
const mayWrite=()=>scopeAccess()!=='read';
const placeName=place=>text(place.name_ko,place.name);
/** The cities the photos of this space were taken in. */
async function loadPlaces(options){
 const data=await json('/api/v2/media/places?'+new URLSearchParams({scope}),options);
 places=(Array.isArray(data?.places)?data.places:[]).filter(x=>Number.isSafeInteger(x?.id)&&Number.isSafeInteger(x.count)&&['name','name_ko','country','cover'].every(key=>typeof x[key]==='string'));
}

/** The row under the photo bar: all photos, places, each album, a new one. `show(id)` opens an album,
    `show('',place)` the photos of a city or of a part of the map. */
function row(current,place,show,options){
 const node=el('div','album-row');node.setAttribute('role','group');node.setAttribute('aria-label',text('앨범','Albums'));
 const chip=(id,label)=>{const item=el('button','album-chip',label);item.dataset.album=id;item.setAttribute('aria-pressed',String(id===current&&!place));item.addEventListener('click',()=>{if(id!==current||place)show(id);});return item;};
 const where=()=>{const item=el('button','album-chip',place?placeName(place):text('장소','Places'));item.id='photoPlaces';item.setAttribute('aria-pressed',String(!!place));item.setAttribute('aria-haspopup','dialog');item.addEventListener('click',()=>void dispatchUI('places','ShNASPhotoPlaces','choose',[places,place,next=>show('',next)]));return item;};
 const draw=()=>{
  node.replaceChildren(chip('',text('전체','All')),...(places.length||place?[where()]:[]),...listed.map(x=>chip(x.id,`${x.name} ${x.count.toLocaleString()}`)));
  if(mayWrite()){const add=el('button','album-chip album-new','+ '+text('새 앨범','New album'));add.addEventListener('click',()=>name(text('새 앨범','New album'),'',async value=>{const made=await call('/api/v2/albums','POST',{scope,name:value});show(made.id);}));node.append(add);}
  const album=listed.find(x=>x.id===current);
  if(album?.mine&&mayWrite())node.append(manage(album,show));
  node.querySelector('[aria-pressed=true]')?.scrollIntoView({block:'nearest',inline:'nearest'});
 };
 // What was there stays until the new answers are, and both come together, so that nothing jumps aside.
 const whose=`${me?.id} ${scope}`;if(whose!==shownFor){places=[];listed=[];shownFor=whose;}
 draw();void Promise.allSettled([load(options),loadPlaces(options)]).then(()=>{if(node.isConnected)draw();});
 return node;
}
/** Rename and delete, for who made the album. */
function manage(album,show){
 const node=el('span','album-manage');
 node.append(button(text('이름 변경','Rename'),()=>name(text('앨범 이름 변경','Rename album'),album.name,async value=>{await call(one(album.id),'PATCH',{name:value});show(album.id);}),'quiet'),
  button(text('앨범 삭제','Delete album'),async()=>{
   if(!await confirmAction(text(`"${album.name}" 앨범을 삭제할까요? 사진은 그대로 남습니다.`,`Delete the album "${album.name}"? Its photos stay where they are.`)))return;
   await call(one(album.id),'DELETE');show('');
  },'quiet'));
 return node;
}
/** Asks for a name; what the server refuses is said in the form. */
function name(title,value,action){
 modal('<h2 id="modalTitle"></h2><form class="form" id="albumName"><label><span></span><input maxlength="80" required autofocus autocomplete="off"></label><p class="error" role="alert"></p><div class="modal-actions"><button class="lime" type="submit"></button></div></form>');
 $('#modalTitle').textContent=title;const form=$('#albumName'),input=form.querySelector('input'),submit=form.querySelector('button');
 form.querySelector('label span').textContent=text('앨범 이름','Album name');submit.textContent=text('저장','Save');input.value=value;input.focus();input.select();
 form.addEventListener('submit',async event=>{event.preventDefault();submit.disabled=true;try{await action(input.value);$('#modal').close();}catch(error){form.querySelector('.error').textContent=error.message;submit.disabled=false;}});
}
/** Puts photos into an album: one that exists, or a new one. */
async function addTo(paths,done){
 await load({sessionGeneration});
 const put=async album=>{await call(one(album.id),'PATCH',{add:paths});$('#modal').close();toast(text(`"${album.name}" 앨범에 ${paths.length}장을 넣었습니다.`,`${paths.length} added to "${album.name}".`));done();};
 modal('<h2 id="modalTitle"></h2><div id="albumChoices" class="album-choices"></div>');
 $('#modalTitle').textContent=text(`사진 ${paths.length}장을 앨범에 넣기`,`Add ${paths.length} to an album`);
 $('#albumChoices').append(...listed.map(x=>button(`${x.name} (${x.count.toLocaleString()})`,()=>put(x))),
  button('+ '+text('새 앨범','New album'),()=>name(text('새 앨범','New album'),'',async value=>{const made=await call('/api/v2/albums','POST',{scope,name:value});await put({id:made.id,name:value.trim()});}),'lime'));
}

/** Choosing photos: a click on a picture marks it instead of opening it. `gallery` gives the cards. */
function picker({bar,entries,album,refresh}){
 const picked=new Set(),tools=el('div','picker-tools'),count=el('strong');let on=false;
 count.setAttribute('role','status');
 const paths=()=>[...picked].map(entry=>entry.path);
 const draw=()=>{
  count.textContent=picked.size?text(`${picked.size}장 선택`,`${picked.size} selected`):text('사진을 누르세요','Tap photos');
  for(const node of tools.querySelectorAll('[data-needs]'))node.disabled=!picked.size;
  for(const [card,entry] of entries())if(on)card.setAttribute('aria-pressed',String(picked.has(entry)));else card.removeAttribute('aria-pressed');
 };
 const set=value=>{on=value;picked.clear();bar.classList.toggle('picking',on);draw();};
 const tool=(label,action,name='')=>{const node=button(label,action,name);node.dataset.needs='1';return node;};
 tools.append(count);
 if(mayWrite()){
  tools.append(tool(text('앨범에 넣기','Add to album'),()=>addTo(paths(),()=>{set(false);refresh();})));
  if(album)tools.append(tool(text('앨범에서 빼기','Take out of album'),async()=>{await call(one(album),'PATCH',{remove:paths()});set(false);refresh();}));
 }
 tools.append(tool(text('다운로드','Download'),()=>ShNASTransferDownload.archive(paths(),text('사진','photos'))));
 if(mayWrite())tools.append(tool(text('삭제','Delete'),async()=>{const chosen=[...picked];await loadUIFeature('actions');if(await window.ShNASFileActions.deleteFiles(chosen)&&!picked.size)set(false);},'danger'));
 tools.append(button(text('취소','Cancel'),()=>set(false)));
 const start=button(text('선택','Select'),()=>set(true));start.id='pickPhotos';bar.append(start,tools);
 return {get on(){return on;},toggle(entry){picked.has(entry)?picked.delete(entry):picked.add(entry);draw();},
  forget(entry){if(picked.delete(entry))draw();},added(){if(on)draw();}};
}
window.ShNASPhotoAlbums=Object.freeze({row,picker,addTo,placeName});
})();
