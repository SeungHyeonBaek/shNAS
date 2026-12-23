/* r276: which language the page speaks, and the texts of that one only. Loaded before app-ui, which
   shows the texts. A new language is a file strings-xx-r276.js and a line in STRING_FILES. */
<<<<<<< HEAD
const STRING_FILES={ko:'/assets/strings-ko-r276.js?v=20261224-r279-security',en:'/assets/strings-en-r276.js?v=20261224-r279-security'};
=======
const STRING_FILES={ko:'/assets/strings-ko-r276.js?v=20261224-r278-pools',en:'/assets/strings-en-r276.js?v=20261224-r278-pools'};
>>>>>>> origin/feat/r278-encrypted-pools
const LOCALES=Object.keys(STRING_FILES),STRINGS=Object.fromEntries(LOCALES.map(name=>[name,{}]));
function systemLocale(){
 for(const tag of navigator.languages?.length?navigator.languages:[navigator.language||'en']){
  const base=String(tag).toLowerCase().split('-')[0];
  if(LOCALES.includes(base))return base;
 }
 return 'en';
}
let localePreference='';
try{localePreference=localStorage.getItem('shnas-locale')||''}catch{}
if(!LOCALES.includes(localePreference))localePreference='';
let locale=localePreference||systemLocale();
// The texts have to be there before the next script runs, and only a script the parser meets waits.
const localeFiles=new Map([[locale,Promise.resolve()]]);
document.write(`<script src="${STRING_FILES[locale]}"></script>`);
function t(key,...args){
 const entry=STRINGS[locale][key]??STRINGS.en[key];
 if(typeof entry==='function')return entry(...args);
 return entry??key;
}
/** Another language: its texts first, then the page. The last one asked for wins. */
let localeWanted=locale;
async function useLocale(next){
 localeWanted=next;
 if(!localeFiles.has(next))localeFiles.set(next,new Promise((resolve,reject)=>{
  const script=document.createElement('script');script.src=STRING_FILES[next];script.onload=resolve;
  script.onerror=()=>{localeFiles.delete(next);script.remove();reject(Error(t('upload.err.network')))};document.head.append(script);
 }));
 await localeFiles.get(next);
 if(localeWanted!==next)return;
 locale=next;applyLocale();document.dispatchEvent(new CustomEvent('shnas:locale'));
}
