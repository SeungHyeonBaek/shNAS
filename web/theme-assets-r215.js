/* Load the optional theme only when selected. Its immutable source and cascade position are preserved. */
(()=>{'use strict';const root=document.documentElement;let link=null,task=null;
function selected(){const explicit=root.dataset.customTheme;if(explicit)return explicit==='persona4';try{return new URLSearchParams(location.search).get('theme')==='persona4'||localStorage.getItem('shnas-custom-theme')==='persona4';}catch{return false;}}
function sync(){
 if(!selected()){if(link&&!link.disabled)link.disabled=true;return Promise.resolve();}
 if(link&&link.dataset.state!=='error'){if(link.disabled)link.disabled=false;return task||Promise.resolve();}
 link?.remove();link=document.createElement('link');link.rel='stylesheet';link.href='/assets/persona4-theme.css?v=20260905-r201-vault-gallery-shared-1';link.id='shnasOptionalTheme';link.dataset.state='loading';
 task=new Promise((resolve,reject)=>{link.onload=()=>{link.dataset.state='ready';root.removeAttribute('data-theme-load-error');resolve();};link.onerror=()=>{link.dataset.state='error';root.dataset.themeLoadError='true';reject(Error('theme-stylesheet-unavailable'));};});task.catch(()=>{});
 const anchor=document.getElementById('shnasThemeAnchor');if(anchor)anchor.after(link);else document.head.append(link);return task;
}
new MutationObserver(()=>{void sync();}).observe(root,{attributes:true,attributeFilter:['data-custom-theme']});
window.ShNASThemeAssets={sync,ready:()=>task||Promise.resolve()};void sync();
})();
