// Search, menu on phones, and small helps while reading. Every page works without it.
(()=>{
const $=(selector,from=document)=>from.querySelector(selector);

// Menu
const button=$('#menuButton');
const show=open=>{document.body.classList.toggle('menu-open',open);button.setAttribute('aria-expanded',open)};
button.addEventListener('click',()=>show(!document.body.classList.contains('menu-open')));
$('#menu [aria-current]')?.scrollIntoView({block:'center'});
scrollTo(0,scrollY);

// Search: every word has to be in a part of a document. Titles count more than text.
const query=$('#query'),results=$('#results');
let data,chosen=-1;
const load=()=>data||=fetch('search.json').then(answer=>answer.json());
const marked=(text,words)=>{
 const out=document.createDocumentFragment(),low=text.toLowerCase();
 let at=0;
 while(at<text.length){
  let next=-1,size=0;
  for(const word of words){const found=low.indexOf(word,at);if(found>=0&&(next<0||found<next)){next=found;size=word.length}}
  if(next<0)break;
  out.append(text.slice(at,next),Object.assign(document.createElement('mark'),{textContent:text.slice(next,next+size)}));
  at=next+size;
 }
 out.append(text.slice(at));
 return out;
};
const find=(all,words)=>{
 const found=[];
 for(const [page,title,anchor,text] of all.parts){
  const [address,name]=all.pages[page],head=title.toLowerCase(),low=text.toLowerCase(),whole=name.toLowerCase();
  let score=0;
  for(const word of words){
   const value=(whole.includes(word)?6:0)+(head.includes(word)?8:0)+(low.includes(word)?2:0);
   if(!value){score=0;break}
   score+=value;
  }
  if(!score||!words.some(word=>head.includes(word)||low.includes(word)))continue;
  found.push({score,address:address+'#'+anchor,title:title===name?name:name+' › '+title,text,low});
 }
 return found.sort((a,b)=>b.score-a.score).slice(0,12);
};
async function search(){
 const words=query.value.toLowerCase().split(/\s+/).filter(Boolean);
 chosen=-1;
 if(!words.length){results.hidden=true;return}
 let all;
 try{all=await load()}catch{data=undefined;results.replaceChildren(Object.assign(document.createElement('p'),{textContent:'검색 목록을 불러오지 못했습니다. 다시 시도하세요.'}));results.hidden=false;return}
 const found=find(all,words);
 results.replaceChildren(...found.map(hit=>{
  const link=Object.assign(document.createElement('a'),{href:hit.address}),first=Math.min(...words.map(word=>hit.low.indexOf(word)).filter(at=>at>=0),hit.text.length);
  const from=first===hit.text.length?0:Math.max(0,first-30);
  const title=document.createElement('b'),part=document.createElement('small');
  title.append(marked(hit.title,words));
  part.append(marked((from?'…':'')+hit.text.slice(from,from+120),words));
  link.append(title,part);
  return link;
 }));
 if(!found.length)results.append(Object.assign(document.createElement('p'),{textContent:'찾은 내용이 없습니다. 다른 낱말로 찾아보세요.'}));
 results.hidden=false;
}
query.addEventListener('focus',()=>{load().catch(()=>{data=undefined});if(query.value)search()});
query.addEventListener('input',search);
$('#search').addEventListener('submit',event=>{event.preventDefault();(results.children[Math.max(chosen,0)])?.click?.()});
$('#search').addEventListener('keydown',event=>{
 const links=[...results.querySelectorAll('a')];
 if(event.key==='Escape'){results.hidden=true;query.blur()}
 if(!links.length||!['ArrowDown','ArrowUp'].includes(event.key))return;
 event.preventDefault();
 chosen=(chosen+(event.key==='ArrowDown'?1:-1)+links.length)%links.length;
 links.forEach((link,at)=>link.classList.toggle('on',at===chosen));
 links[chosen].scrollIntoView({block:'nearest'});
});
document.addEventListener('click',event=>{if(!event.target.closest('#search')||event.target.closest('#results a'))results.hidden=true});
document.addEventListener('keydown',event=>{
 if(event.key!=='/'||event.ctrlKey||event.metaKey||event.target.closest('input,textarea'))return;
 event.preventDefault();
 query.focus();
});

// A button to copy a command
for(const block of document.querySelectorAll('pre')){
 const copy=Object.assign(document.createElement('button'),{className:'copy',type:'button',textContent:'복사'});
 copy.addEventListener('click',async()=>{
  try{await navigator.clipboard.writeText($('code',block).textContent);copy.textContent='복사함'}catch{copy.textContent='복사 못 함'}
  setTimeout(()=>{copy.textContent='복사'},1500);
 });
 block.append(copy);
}

// Where the reader is
const links=new Map([...document.querySelectorAll('aside a')].map(link=>[decodeURIComponent(link.hash.slice(1)),link]));
if(links.size){
 const heads=[...links.keys()].map(id=>document.getElementById(id)).filter(Boolean);
 let waiting=false;
 const follow=()=>{
  waiting=false;
  let now=heads[0];
  for(const head of heads)if(head.getBoundingClientRect().top<140)now=head;
  for(const [id,link] of links)link.classList.toggle('on',id===now?.id);
 };
 addEventListener('scroll',()=>{if(!waiting){waiting=true;requestAnimationFrame(follow)}},{passive:true});
 follow();
}
})();
