/* The dialog of the PDF tools. Which files they fit is decided in app-ui-r217.js. */
function pdfToolFieldHtml(operation){
 const label=(key,name,type='text',extra='')=>`<label><span>${esc(t(key))}</span><input name="${name}" type="${type}" ${extra}></label>`;
 const pages=()=>label('pdf.pages','pages','text',`value="all" maxlength="512" pattern="(?:all|[0-9,-]+)" placeholder="${esc(t('pdf.pagesHint'))}"`);
 const checkbox=(key,name,checked=false)=>`<label class="pdf-check"><input name="${name}" type="checkbox" ${checked?'checked':''}><span>${esc(t(key))}</span></label>`;
 if(['split','remove_pages','pdf_to_excel'].includes(operation))return pages();
 if(operation==='organize')return pages()+`<label><span>${esc(t('pdf.mode'))}</span><select name="mode"><option value="CUSTOM">Custom</option><option value="REVERSE_ORDER">Reverse</option><option value="DUPLEX_SORT">Duplex</option><option value="BOOKLET_SORT">Booklet</option><option value="ODD_EVEN_SPLIT">Odd / even</option><option value="DUPLICATE">Duplicate</option></select></label>`;
 if(operation==='rotate')return `<label><span>${esc(t('pdf.rotation'))}</span><select name="angle"><option value="90">90°</option><option value="180">180°</option><option value="270">270°</option></select></label>`;
 if(operation==='compress')return `<label><span>${esc(t('pdf.quality'))}</span><select name="level"><option value="2">${esc(t('pdf.level.light'))}</option><option value="5" selected>${esc(t('pdf.level.balanced'))}</option><option value="8">${esc(t('pdf.level.strong'))}</option></select></label>`+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='ocr')return `<fieldset class="pdf-language"><legend>${esc(t('pdf.languages'))}</legend>${checkbox('pdf.lang.ko','lang_kor',true)}${checkbox('pdf.lang.en','lang_eng',true)}${checkbox('pdf.lang.ja','lang_jpn')}${checkbox('pdf.lang.zh','lang_chi')}</fieldset>`+checkbox('pdf.option.deskew','deskew',true)+checkbox('pdf.option.force','force');
 if(operation==='page_numbers')return pages()+label('pdf.text','text','text','value="{n}" maxlength="80"')+`<div class="pdf-field-pair">${label('pdf.position','position','number','value="8" min="1" max="9"')}${label('pdf.start','start','number','value="1" min="0" max="1000000"')}</div>`;
 if(operation==='watermark')return label('pdf.text','text','text','required maxlength="200"')+`<div class="pdf-field-pair">${label('pdf.opacity','opacity','number','value="0.35" min="0.05" max="1" step="0.05"')}${label('pdf.rotation','rotation','number','value="45" min="-360" max="360"')}</div>`+label('pdf.fontSize','size','number','value="30" min="6" max="144"');
 if(['protect','unlock'].includes(operation))return label('pdf.password','password','password','required maxlength="256" autocomplete="new-password"');
 if(operation==='sanitize')return checkbox('pdf.option.metadata','metadata',true)+checkbox('pdf.option.links','links');
 if(operation==='flatten')return checkbox('pdf.option.formsOnly','forms_only',true);
 if(operation==='remove_blanks')return label('pdf.whitePercent','white_percent','number','value="99.8" min="90" max="100" step="0.1"');
 if(operation==='redact_text')return label('pdf.text','text','text','required maxlength="1000"')+checkbox('pdf.option.regex','regex')+checkbox('pdf.option.wholeWord','whole_word',true);
 if(operation==='merge')return checkbox('pdf.option.toc','toc');
 if(operation==='images_to_pdf')return checkbox('pdf.option.autoRotate','auto_rotate',true)+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='pdf_to_images')return pages()+`<div class="pdf-field-pair"><label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="jpeg">JPEG</option><option value="png">PNG</option><option value="webp">WebP</option></select></label>${label('pdf.dpi','dpi','number','value="150" min="72" max="600"')}</div>`+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='pdf_to_word')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="docx">DOCX</option><option value="odt">ODT</option></select></label>`;
 if(operation==='pdf_to_presentation')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="pptx">PPTX</option><option value="odp">ODP</option></select></label>`;
 if(operation==='pdf_to_pdfa')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="pdfa-2b">PDF/A-2b</option><option value="pdfa-1">PDF/A-1</option><option value="pdfa-3b">PDF/A-3b</option></select></label>`+checkbox('pdf.option.strict','strict');
 if(operation==='extract_images')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="png">PNG</option><option value="jpeg">JPEG</option></select></label>`;
 return '';
}
function pdfToolOptions(form,operation){
 const value=name=>form.elements[name]?.value,checked=name=>!!form.elements[name]?.checked;
 if(['split','remove_pages','organize','pdf_to_images','pdf_to_excel','page_numbers'].includes(operation))var options={pages:value('pages')||'all'};else var options={};
 if(operation==='organize')options.mode=value('mode');
 if(operation==='rotate')options.angle=Number(value('angle'));
 if(operation==='compress'){options.level=Number(value('level'));options.grayscale=checked('grayscale')}
 if(operation==='ocr'){options.languages=[['lang_kor','kor'],['lang_eng','eng'],['lang_jpn','jpn'],['lang_chi','chi_sim']].filter(([name])=>checked(name)).map(([,code])=>code);options.deskew=checked('deskew');options.force=checked('force');options.clean=false}
 if(operation==='page_numbers'){options.text=value('text');options.position=Number(value('position'));options.start=Number(value('start'));options.size=12}
 if(operation==='watermark'){options.text=value('text');options.opacity=Number(value('opacity'));options.rotation=Number(value('rotation'));options.size=Number(value('size'));options.color='#707070'}
 if(['protect','unlock'].includes(operation))options.password=value('password');
 if(operation==='sanitize'){options.metadata=checked('metadata');options.links=checked('links')}
 if(operation==='flatten')options.forms_only=checked('forms_only');
 if(operation==='remove_blanks')options.white_percent=Number(value('white_percent'));
 if(operation==='redact_text'){options.text=value('text');options.regex=checked('regex');options.whole_word=checked('whole_word')}
 if(operation==='merge')options.toc=checked('toc');
 if(operation==='images_to_pdf'){options.fit='maintainAspectRatio';options.auto_rotate=checked('auto_rotate');options.grayscale=checked('grayscale')}
 if(operation==='pdf_to_images'){options.format=value('format');options.dpi=Number(value('dpi'));options.grayscale=checked('grayscale')}
 if(['pdf_to_word','pdf_to_presentation','pdf_to_pdfa','extract_images'].includes(operation))options.format=value('format');
 if(operation==='pdf_to_pdfa')options.strict=checked('strict');
 return options;
}
function pdfToolDefaultName(entries,operation){const stem=entries.length===1?entries[0].name.replace(/\.[^.]+$/,''):'merged';return `${stem}-${operation.replace(/_/g,'-')}`}
function openPdfTools(entries){
 const operations=availablePdfTools(entries);if(!operations.length)return;
 closeRowMenu();
 modal(`<section class="pdf-tool"><header class="pdf-tool-head"><p class="kicker">DOCUMENT LAB</p><h2 id="modalTitle">${esc(t('pdf.title'))}</h2><p class="muted">${esc(t('pdf.subtitle',entries.length))}</p></header><div class="pdf-source-list"><b>${esc(t('pdf.sourceList'))}</b>${entries.map(entry=>`<span>${esc(entry.name)}</span>`).join('')}</div><form id="pdfToolForm" class="form"><label><span>${esc(t('pdf.operation'))}</span><select name="operation">${operations.map(operation=>`<option value="${operation}">${esc(t('pdf.op.'+operation))}</option>`).join('')}</select></label><div id="pdfToolFields" class="pdf-tool-fields"></div><label><span>${esc(t('pdf.outputName'))}</span><input name="name" maxlength="255" required></label><p id="pdfToolStatus" class="muted" role="status"></p><div class="modal-actions"><button class="lime" id="pdfToolSubmit">${esc(t('pdf.run'))}</button></div></form></section>`);
 const form=$('#pdfToolForm'),fields=$('#pdfToolFields'),status=$('#pdfToolStatus'),submit=$('#pdfToolSubmit');
 const refresh=()=>{fields.innerHTML=pdfToolFieldHtml(form.operation.value);form.name.value=pdfToolDefaultName(entries,form.operation.value)};
 form.operation.onchange=refresh;refresh();
 form.onsubmit=async event=>{event.preventDefault();submit.disabled=true;form.operation.disabled=true;status.textContent=t('pdf.running');try{const operation=form.operation.value;const result=await post('/api/v2/files/pdf-tool',{v:1,scope,paths:entries.map(entry=>entry.path),operation,options:pdfToolOptions(form,operation),destination:path,name:form.name.value.trim()});$('#modal').close();selected.clear();toast(t('pdf.done',result.name));await loadFiles();loadQuota()}catch(error){status.textContent=error.message;status.classList.add('error');submit.disabled=false;form.operation.disabled=false}};
}
window.ShNASPdfTools=Object.freeze({open:openPdfTools});
