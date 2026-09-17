const params=new URLSearchParams(location.search);
const scope=params.get('scope')||'home';
const path=params.get('path')||'';
const revision=params.get('rev')||params.get('v')||'';
const host=document.querySelector('#hwpPreviewHost');
let documentInstance=null;
const objectUrls=new Set();
function status(message,error=false){
 const node=document.createElement('p');
 node.className='hwp-preview-status'+(error?' error':'');
 node.textContent=message; host.replaceChildren(node);
}
async function renderPage(state,index){
 const holder=state.pages[index];
 if(!holder||holder.dataset.rendered||holder.dataset.rendering)return;
 holder.dataset.rendering='1';
 try{
  const svg=state.document.renderPageSvg(index);
  const url=URL.createObjectURL(new Blob([svg],{type:'image/svg+xml'}));
  objectUrls.add(url);
  const image=new Image(); image.alt=`${state.name} ${index+1}`; image.src=url;
  image.onload=()=>{holder.dataset.rendered='1';delete holder.dataset.rendering};
  image.onerror=()=>{holder.textContent='페이지를 표시할 수 없습니다.';delete holder.dataset.rendering};
  holder.replaceChildren(image);
 }catch(error){
  holder.textContent=error?.message||'페이지를 표시할 수 없습니다.';
  delete holder.dataset.rendering;
 }
}
async function start(){
 if(!path)return status('열 파일을 찾을 수 없습니다.',true);
 try{
  const url='/api/v2/files/preview?scope='+encodeURIComponent(scope)+'&path='+encodeURIComponent(path)+'&v='+encodeURIComponent(revision);
  const response=await fetch(url,{credentials:'same-origin',cache:'no-store'});
  if(!response.ok)throw new Error(response.status===401?'로그인이 필요합니다.':'파일을 읽을 수 없습니다.');
  const bytes=new Uint8Array(await response.arrayBuffer());
  const core=await import('/assets/vendor/rhwp/rhwp.js');
  globalThis.measureTextWidth=(font,text)=>{
   const canvas=document.createElement('canvas'),context=canvas.getContext('2d');
   if(!context)return 0; context.font=font; return context.measureText(text).width;
  };
  await core.default({module_or_path:'/assets/vendor/rhwp/rhwp_bg.wasm'});
  documentInstance=new core.HwpDocument(bytes);
  const count=documentInstance.pageCount();
  host.innerHTML=`<div class="hwp-preview-status muted">${count}쪽 · 읽기 전용 미리보기</div><div class="hwp-pages" tabindex="0"></div>`;
  const scroller=host.querySelector('.hwp-pages');
  const state={document:documentInstance,name:path.split('/').pop(),pages:[]};
  const fragment=document.createDocumentFragment();
  for(let index=0;index<count;index++){
   const holder=document.createElement('div');
   holder.className='hwp-page'; holder.dataset.page=String(index);
   holder.setAttribute('aria-label',`${state.name} ${index+1}`);
   state.pages.push(holder); fragment.append(holder);
  }
  scroller.append(fragment);
  const observer=new IntersectionObserver(entries=>{
   for(const entry of entries)if(entry.isIntersecting)renderPage(state,Number(entry.target.dataset.page));
  },{root:scroller,rootMargin:'900px'});
  for(const holder of state.pages)observer.observe(holder);
  for(let index=0;index<Math.min(2,count);index++)await renderPage(state,index);
 }catch(error){status(error?.message||'HWP 미리보기를 불러오지 못했습니다.',true)}
}
addEventListener('beforeunload',()=>{
 documentInstance?.free?.();
 for(const url of objectUrls)URL.revokeObjectURL(url);
});
start();
