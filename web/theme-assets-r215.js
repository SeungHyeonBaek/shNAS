/* Load the optional Persona4 theme only when selected. The theme was drawn on top of the pre-r236
   stylesheets, so it ships as one bundle (persona4.css) that replaces shnas.css while active. */
(()=>{'use strict';const root=document.documentElement;let link=null,task=null;
const THEME_HREF='/assets/persona4.css?v=20261210-r236-redesign';
function base(){return document.querySelector('link[rel="stylesheet"][href^="/assets/shnas.css"]');}
function selected(){const explicit=root.dataset.customTheme;if(explicit)return explicit==='persona4';try{return new URLSearchParams(location.search).get('theme')==='persona4'||localStorage.getItem('shnas-custom-theme')==='persona4';}catch{return false;}}
function sync(){
 if(!selected()){if(link&&!link.disabled)link.disabled=true;const b=base();if(b)b.disabled=false;return Promise.resolve();}
 if(link&&link.dataset.state!=='error'){if(link.disabled)link.disabled=false;const b=base();if(b&&link.dataset.state==='ready')b.disabled=true;return task||Promise.resolve();}
 link?.remove();link=document.createElement('link');link.rel='stylesheet';link.href=THEME_HREF;link.id='shnasOptionalTheme';link.dataset.state='loading';
 task=new Promise((resolve,reject)=>{link.onload=()=>{link.dataset.state='ready';root.removeAttribute('data-theme-load-error');if(selected()){const b=base();if(b)b.disabled=true;}resolve();};link.onerror=()=>{link.dataset.state='error';root.dataset.themeLoadError='true';reject(Error('theme-stylesheet-unavailable'));};});task.catch(()=>{});
 const anchor=document.getElementById('shnasThemeAnchor');if(anchor)anchor.after(link);else document.head.append(link);return task;
}
new MutationObserver(()=>{void sync();}).observe(root,{attributes:true,attributeFilter:['data-custom-theme']});
window.ShNASThemeAssets={sync,ready:()=>task||Promise.resolve()};void sync();
})();
