#!/usr/bin/env node
'use strict';
// Every class the pages use has a rule in shnas.css or is looked up by a script. A class with
// neither is usually a rule that was lost: once, the settings tabs marked what to hide and
// nothing hid it, and the button to undo a deletion was drawn below the page.
const fs=require('fs'),path=require('path'),web=path.join(__dirname,'..','web');
// Names for people who read the page's source, and shapes inside icons.
const PLAIN=new Set(`android-main-scroll-root backup-alert-later backup-bundle-progress backup-restore-head
calendar-integration-card calendar-mobile-more calendar-nav-arrow calendar-readonly calendar-selected-weekday calendar-shell calendar-source-kind calendar-source-picker
design-command-action file-list-virtual guest-session hwp-editor-body icon-code icon-detail icon-dot icon-fold icon-folder-back icon-image-land icon-note icon-play icon-text icon-zip
mf-more pdf-canvas pim-empty pim-page-head polish-files-active polish-has-selection polish-inspector-open polish-keyboard-open polish-row-in polish-selection pool-attach
scope-upload-hidden search-icon security-section-status setup-open text-editor-body sp-audio-track sp-caption-encoding sp-caption-offset sp-caption-position sp-caption-size sp-caption-track
sp-fit sp-fullscreen sp-pip-on sp-repeat-list sp-subtitle-file ui-action-label upload-action-spacer upload-state viewer-comments-stage viewer-fullscreen-active`.split(/\s+/));
const css=fs.readFileSync(path.join(web,'shnas.css'),'utf8').replace(/\/\*[\s\S]*?\*\//g,'');
const styled=new Set([...css.matchAll(/\.([A-Za-z_][\w-]*)/g)].map(m=>m[1]));
// The Hangul editor (rhwp-studio) comes from another project with its own stylesheet.
const files=fs.readdirSync(web).filter(name=>/\.(js|html)$/.test(name)&&name!=='sw.js'&&!name.startsWith('rhwp-studio'));
const sources=new Map(files.map(name=>[name,fs.readFileSync(path.join(web,name),'utf8')])),everything=[...sources.values()].join('\n');
const used=new Map(),note=(name,file)=>{if(/^[A-Za-z_][\w-]*[\w]$/.test(name))used.set(name,file)};
for(const [file,source] of sources){
 for(const m of source.matchAll(/class(?:Name)?\s*[=:]\s*\\?(["'`])(.*?)\\?\1/g))for(const name of m[2].replace(/\$\{.*?\}|'\+.*?\+'/g,'\u0000').split(/\s+/))note(name,file);
 for(const m of source.matchAll(/classList\.(?:add|toggle)\(([^)]*)\)/g))for(const name of m[1].matchAll(/['"]([\w-]+)['"]/g))note(name[1],file);
}
const looked=name=>new RegExp(`[.]${name}(?![\\w-])|classList\\.contains\\(['"]${name}['"]`).test(everything);
const problems=[...used].filter(([name])=>!styled.has(name)&&!PLAIN.has(name)&&!looked(name)).map(([name,file])=>`${file}: .${name} has no rule in shnas.css`);
// The same for the marks that hide something.
if(!/\[data-ui-filtered=true\]\{display:none\}/.test(css))problems.push('ui-details-r215.js: nothing hides [data-ui-filtered=true]');
const unneeded=[...PLAIN].filter(name=>styled.has(name)||!used.has(name)).map(name=>`${name} is no longer needed in PLAIN`);
console.log(JSON.stringify({passed:!problems.length&&!unneeded.length,classes:used.size,problems,unneeded},null,2));
process.exit(problems.length||unneeded.length?1:0);
