/* Native Android Back follows the current topmost UI; cancellation never authorizes a write. */
(()=>{'use strict';if(window.ShNASInteractionBack)return;
const prior=window.shnasHandleMediaBack;
function handle(){
 const confirmation=document.querySelector('.ui-confirm-dialog[open]');
 if(confirmation){confirmation.dispatchEvent(new Event('cancel',{cancelable:true}));if(confirmation.open)confirmation.close();return true;}
 const dialog=document.querySelector('#modal[open]');if(dialog){dialog.close();return true;}
 const viewer=document.getElementById('viewer');
 if(viewer&&!viewer.classList.contains('hidden'))return typeof prior==='function'?prior():false;
 if(document.getElementById('rowMenu')){if(typeof closeRowMenu==='function'){closeRowMenu();return true;}}
 if(document.getElementById('rail')?.classList.contains('open')&&typeof setDrawer==='function'){setDrawer(false);return true;}
 return typeof prior==='function'?prior():false;
}
window.ShNASInteractionBack={handle};window.shnasHandleMediaBack=handle;
})();
