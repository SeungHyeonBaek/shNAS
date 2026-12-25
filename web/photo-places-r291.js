/* r291: the cities photos were taken in. The server knows them without asking a map service; this
   shows them with a picture each or on a map, and hands the chosen one back to the gallery. */
(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,name='',content='')=>{const node=document.createElement(tag);if(name)node.className=name;if(content)node.textContent=content;if(tag==='button')node.type='button';return node;};
const countries=()=>{try{return new Intl.DisplayNames([document.documentElement.lang],{type:'region'});}catch{return null;}};
let onMap=false; // what was chosen last time
/** All cities, most photos first. `show(place)` gets the one that was chosen, or a part of the map. */
function choose(places,current,show){
 modal('<h2 id="modalTitle"></h2><div class="place-views" role="group"><button type="button" id="placesList"></button><button type="button" id="placesMap"></button></div><div id="placeCities"><input id="placeSearch" type="search" autocomplete="off"><div id="placeList" class="place-list"></div><p id="placeNone" class="muted" role="status"></p></div><div id="placeMap" hidden></div>');
 $('#modalTitle').textContent=text('장소','Places');$('#placesList').textContent=text('도시','Cities');$('#placesMap').textContent=text('지도','Map');
 const done=place=>{$('#modal').close();show(place);};let away=null;
 const view=map=>{
  onMap=map;$('#placesList').setAttribute('aria-pressed',String(!map));$('#placesMap').setAttribute('aria-pressed',String(map));$('#placeCities').hidden=map;$('#placeMap').hidden=!map;
  if(map&&!away){away=()=>{};const host=$('#placeMap');void loadUIFeature('map').then(()=>{if(host.isConnected&&$('#modal').open)away=ShNASPhotoMap.open(host,{start:current?.area||'',show:done});}).catch(error=>{host.textContent=error.message;away=null;});}
 };
 $('#placesList').addEventListener('click',()=>view(false));$('#placesMap').addEventListener('click',()=>view(true));
 $('#modal').addEventListener('close',()=>away?.(),{once:true});
 const named=countries(),search=$('#placeSearch'),host=$('#placeList'),cards=[];
 search.placeholder=text('도시나 나라','City or country');search.setAttribute('aria-label',search.placeholder);search.hidden=places.length<9;
 for(const place of places){
  let country=place.country;try{country=named?.of(place.country)||country;}catch{/* a code the browser does not know */}
  const card=el('button','place-card'),picture=el('span','place-picture'),image=new Image(),about=el('span','place-about');
  image.alt='';image.loading='lazy';image.decoding='async';
  // A busy server makes the picture a moment later.
  let tries=0;image.addEventListener('error',()=>{if(++tries>3||!image.isConnected){image.remove();return;}setTimeout(()=>{image.src=source+'&try='+tries;},tries*1500);});
  const source='/api/v2/files/thumbnail?'+new URLSearchParams({scope,path:place.cover,v:String(place.newest)});image.src=source;
  picture.append(image);about.append(el('strong','',ShNASPhotoAlbums.placeName(place)),el('span','',`${country} · ${text(place.count.toLocaleString()+'개',place.count.toLocaleString())}`));
  card.append(picture,about);card.setAttribute('aria-pressed',String(place.id===current?.id));
  card.addEventListener('click',()=>done(place));
  cards.push([card,`${place.name} ${place.name_ko} ${country}`.toLowerCase()]);host.append(card);
 }
 search.addEventListener('input',()=>{
  const wanted=search.value.normalize('NFC').trim().toLowerCase();let found=0;
  for(const [card,words] of cards)if(!(card.hidden=!words.includes(wanted)))found++;
  $('#placeNone').textContent=found?'':text('그런 장소에서 찍은 사진이 없습니다.','No photos were taken there.');
 });
 view(onMap||!!current?.area);
}
window.ShNASPhotoPlaces=Object.freeze({choose});
})();
