const $=s=>document.querySelector(s),$$=s=>[...document.querySelectorAll(s)];
const SHELL_ASSET_VERSION='20260905-r201-vault-gallery-shared-1';
for(const link of document.querySelectorAll('link[rel="stylesheet"]')){const href=link.getAttribute('href')||'';if(/\/assets\/(?:app|persona4-theme|shnas-polish)\.css\?/.test(href))link.setAttribute('href',href.replace(/\?v=[^&]+/,`?v=${SHELL_ASSET_VERSION}`))}
let twoFactorRecovery=false;
function setTwoFactorMode(recovery=false,focus=true){
 const wrap=$('#challengeWrap'),totp=$('#totpCode'),recoveryInput=$('#recoveryCode');
 if(!wrap||!totp||!recoveryInput)return;
 twoFactorRecovery=recovery;
 const totpLabel=totp.closest('label'),recoveryLabel=recoveryInput.closest('label');
 if(totpLabel)totpLabel.classList.toggle('hidden',recovery);
 if(recoveryLabel){recoveryLabel.id='recoveryFieldWrap';recoveryLabel.classList.toggle('hidden',!recovery)}
 let hint=wrap.querySelector('.twofa-hint');
 if(!hint){hint=wrap.querySelector('.muted');if(hint)hint.classList.add('twofa-hint')}
 if(hint){hint.dataset.i18n=recovery?'twofa.recoveryPrompt':'twofa.authenticatorPrompt';hint.textContent=t(hint.dataset.i18n)}
 let toggle=wrap.querySelector('#toggleRecovery');
 if(!toggle){toggle=document.createElement('button');toggle.id='toggleRecovery';toggle.type='button';toggle.className='link twofa-toggle';wrap.append(toggle)}
 toggle.dataset.i18n=recovery?'twofa.useAuthenticator':'twofa.useRecovery';toggle.textContent=t(toggle.dataset.i18n);
 toggle.onclick=()=>setTwoFactorMode(!twoFactorRecovery);
 if(focus){if(recovery)recoveryInput.focus();else totp.focus()}
}
window.addEventListener('load',()=>{
 const baseUserActions=userActions;
 userActions=function(u){
  baseUserActions(u);
  if(!u||u.id===me?.id||me?.role!=='admin')return;
  const button=document.createElement('button');
  button.id='resetTotp';button.className='danger';button.textContent=t('admin.totpReset');
  $('#modalBody')?.append(button);
  button.onclick=async()=>{if(!confirm(t('admin.confirmTotpReset',u.username)))return;button.disabled=true;try{const proof=await requestStepUp('admin-totp-reset',u.id);await post(`/api/v2/admin/users/${encodeURIComponent(u.id)}/totp/reset`,{step_up_token:proof});$('#modal').close();loadUsers();toast(t('admin.totpResetDone'))}catch(error){button.disabled=false;toast(error.message,true)}};
 };
});
window.addEventListener('load',()=>{
 const wrap=$('#challengeWrap'),error=$('#loginError');
 if(!wrap||!error)return;
 const sync=()=>{
  if(wrap.classList.contains('hidden')){if(twoFactorRecovery)setTwoFactorMode(false,false);return}
  if(!twoFactorRecovery)setTwoFactorMode(false,false);
  const required=t('error.two-factor-required');
  const message=error.textContent.trim();
  if(message==='two-factor-required'||message===required||message.startsWith(required+' (')||message.startsWith('two-factor-required (')){
   const supplied=Boolean($('#totpCode').value.trim()||$('#recoveryCode').value.trim());
   error.textContent=supplied?t('twofa.invalid'):'';
  }
 };
 setTwoFactorMode(false,false);sync();
 new MutationObserver(sync).observe(wrap,{attributes:true,attributeFilter:['class']});
 new MutationObserver(sync).observe(error,{childList:true,characterData:true,subtree:true});
});
const STRINGS={
 ko:{
  "search.indexTitle":"이 저장 영역의 본문 검색 상태",
  "search.ocrSettings":"스캔 문서 검색 설정",
  "search.ocrLabel":"이미지와 스캔 PDF의 문자 인식 사용",
  "search.ocrHint":"이 저장 영역의 기존 파일과 새 파일을 NAS 안에서 처리합니다. 외부 AI로 전송하지 않습니다. 끄면 기존 OCR 본문과 위치 정보가 검색에서 바로 제외되고, PDF의 기존 텍스트는 다시 추출합니다.",
  "search.ocrLanguage":"인식 언어",
  "search.ocrSaved":"문자 인식 설정을 저장했습니다. 본문 검색 상태에 진행 상황이 표시됩니다.",
  "search.ocrScopeChanged":"저장 영역이 바뀌었습니다. 설정을 닫고 다시 열어 주세요.",
  "search.ocrPolicyChanged":"다른 설정 변경이 먼저 저장되었습니다. 설정을 다시 열어 확인해 주세요.",
  "search.ocrKorean":"한국어",
  "search.ocrEnglish":"영어",
  "search.ocrKoreanEnglish":"한국어 + 영어",
  "search.ocrEnglishKorean":"영어 + 한국어",
  "search.extractorUnavailable":"문서 추출 서비스를 사용할 수 없습니다.",
  "search.exclusions":"미처리·일부 처리 파일",
  "search.exclusionsLimit":"최근 50개까지 표시합니다.",
  "search.reason.failed":"본문 추출 실패",
  "search.reason.ocr-extract-failed":"문자 인식 실패",
  "search.reason.ocr-disabled":"문자 인식 꺼짐",
  "search.reason.document-encrypted":"암호화 문서",
  "search.reason.document-format-unsupported":"본문 추출 미지원",
  "search.reason.document-invalid":"문서 형식 또는 본문 손상",
  "search.reason.extract-timeout":"본문 처리 시간 초과",
  "search.reason.extractor-unavailable":"문서 추출 서비스 사용 불가",
  "search.reason.budget":"처리 한도에 도달함",
  "search.reason.partial":"일부 본문만 처리됨",
  "search.state.ready":"검색 가능",
  "search.state.queued":"추출 대기",
  "search.state.pending":"변경 반영 대기",
  "search.state.empty":"추출된 본문 없음",
  "search.state.failed":"추출 실패",
  "search.state.too_large":"파일 크기 초과",
  "search.state.encrypted":"암호화됨",
  "search.state.unsupported":"본문 추출 미지원",
  "search.state.ocr_disabled":"문자 인식 꺼짐",
  "search.pageLabel":"페이지",
  "search.renderedPageLabel":"변환 문서 페이지",
  "search.imageFrameLabel":"이미지 프레임",
  "search.sectionLabel":"절",
  "search.paragraphLabel":"문단",
  "search.indexUpdated":"본문 상태 새로고침",
  'advisor.title':'보안 점검','advisor.subtitle':'계정, 공유, 정책에서 위험한 설정을 찾아냅니다.','advisor.clean':'위험한 설정을 찾지 못했습니다.','advisor.score':(score,critical,warning)=>`점수 ${score}/100 · 심각 ${critical} · 주의 ${warning}`,'advisor.severity.critical':'심각','advisor.severity.warning':'주의','advisor.severity.notice':'참고','advisor.accountCount':n=>`계정 ${n}개`,'advisor.itemCount':n=>`${n}건`,'advisor.days':n=>`${n}일 이상`,'advisor.code.default-password':'비밀번호 변경이 필요한 계정','advisor.fix.default-password':'사용자와 할당량에서 해당 계정의 비밀번호를 재설정하세요.','advisor.code.admin-without-2fa':'2단계 인증이 없는 관리자','advisor.fix.admin-without-2fa':'설정 · 계정 보안에서 인증 앱을 등록하세요.','advisor.code.idle-admin':'오랫동안 접속하지 않은 관리자','advisor.fix.idle-admin':'쓰지 않는 관리자 계정은 사용자 등급으로 낮추거나 정지하세요.','advisor.code.too-many-admins':'관리자 비율이 높습니다','advisor.fix.too-many-admins':'관리 권한이 꼭 필요한 계정만 관리자로 두세요.','advisor.code.guest-enabled':'게스트 접근이 켜져 있습니다','advisor.fix.guest-enabled':'필요할 때만 켜고, Shared 보관 시간을 짧게 두세요.','advisor.code.default-secret':'서버 서명 키가 기본값입니다','advisor.fix.default-secret':'NAS_SECRET 환경 변수를 임의의 긴 값으로 바꾸고 재시작하세요.','advisor.code.weak-password-policy':'비밀번호 정책이 약합니다','advisor.fix.weak-password-policy':'NAS_PASSWORD_MIN_LENGTH를 8자 이상으로 두세요.','advisor.code.no-password-expiry':'비밀번호 만료가 없습니다','advisor.fix.no-password-expiry':'NAS_PASSWORD_MAX_AGE로 주기적 변경을 강제할 수 있습니다.','advisor.code.trash-never-purged':'휴지통이 자동으로 비워지지 않습니다','advisor.fix.trash-never-purged':'보관 정책에서 휴지통 보관 일수를 지정하세요.','advisor.code.shares-without-expiry':'만료가 없는 공유 링크','advisor.fix.shares-without-expiry':'공유 링크에 만료 시간을 지정하거나 해지하세요.','advisor.code.shares-without-password':'비밀번호가 없는 공유 링크','advisor.fix.shares-without-password':'중요한 파일은 공유 링크에 비밀번호를 지정하세요.','advisor.code.webdav-without-credentials':'WebDAV가 켜져 있으나 사용 기록이 없습니다','advisor.fix.webdav-without-credentials':'쓰지 않으면 기능에서 WebDAV를 끄세요.','advisor.code.storage-pool-degraded':'저장소 풀이 축소 운영 중입니다 — 디스크를 교체하세요','advisor.code.storage-pool-failed':'저장소 풀이 고장났습니다','advisor.code.storage-pool-agent-not-running':'호스트 저장소 에이전트가 요청을 처리하지 않습니다','advisor.code.backup-schedules-failing':'백업 예약이 실패하고 있습니다','advisor.fix.backup-schedules-failing':'백업 화면에서 실패 사유를 확인하세요. 원격 대상이라면 인증이 만료됐을 수 있습니다.','advisor.code.no-successful-backup':'성공한 백업이 없습니다','advisor.fix.no-successful-backup':'백업 대상 연결을 점검하고 즉시 실행으로 한 번 성공시키세요. 스냅샷은 같은 디스크에 있어 디스크 고장을 대비하지 못합니다.','advisor.code.backup-stale':'최근 백업이 오래되었습니다','advisor.fix.backup-stale':'마지막 성공 이후 시간이 지났습니다. 예약과 대상 상태를 확인하세요.','retention.title':'보관 정책','retention.subtitle':'휴지통과 이전 버전은 여기 정한 기준에 따라 자동 정리됩니다.','retention.trashDays':'휴지통 보관 (일)','retention.versionKeep':'버전 보관 개수','retention.versionDays':'버전 보관 (일)','retention.runNow':'지금 정리','retention.confirmRun':'정책에 따라 오래된 휴지통 항목과 버전을 지금 삭제할까요? 되돌릴 수 없습니다.','retention.swept':(t2,v)=>`휴지통 ${t2}건, 버전 ${v}건을 정리했습니다.`,'retention.usage':(te,tb,ve,vb)=>`휴지통 ${te} · ${tb} / 버전 ${ve} · ${vb} (0은 정리하지 않음)`,
  'error.appliance-quota-exceeded':'NAS 전체 저장 공간이 가득 찼습니다. 파일을 정리한 뒤 다시 시도하세요.','error.shared-quota-exceeded':'Shared 전체 용량 상한을 초과했습니다. 파일을 정리하거나 관리자에게 용량 상한을 늘려달라고 요청하세요.',
  'col.kind':'유형','kind.folder':'폴더','kind.image':'이미지','kind.video':'동영상','kind.audio':'오디오','kind.document':'문서','kind.text':'텍스트','kind.code':'코드','kind.archive':'압축','kind.other':'기타','expiry.in':v=>`${v} 후 삭제`,'expiry.at':v=>`${v}에 자동 삭제됩니다.`,'expiry.listAt':v=>`삭제 예정: ${v}`,'expiry.none':'자동 삭제 없음',
  'shared.retainLabel':'보관 기간','shared.retainHint':v=>`올린 파일은 ${v} 후 자동 삭제됩니다.`,
  'folder.limit':'용량 상한','folder.limitGb':'상한 (GB, 0이면 무제한)','folder.limitHint':'이 폴더에 저장할 수 있는 총 용량입니다. 0으로 두면 디스크가 찰 때까지 제한이 없습니다.','folder.currentUsage':used=>`현재 사용 ${used}`,'folder.unlimitedUsage':used=>`${used} 사용 · 무제한`,
  'guest.cta':'공유 저장소','guest.title':'공유 저장소','guest.subtitle':'로그인 없이 Shared 보관함만 사용하며, 올린 파일은 지정한 시간 뒤 삭제됩니다.','guest.confirmEnable':'공유 저장소 공개 접근을 켤까요? 비밀번호 없이 누구나 Shared를 사용할 수 있게 됩니다.','guest.enabled':'공유 저장소 공개 접근을 켰습니다.','guest.disabled':'공유 저장소 공개 접근을 껐습니다.','error.guest-access-disabled':'공유 저장소 공개 접근이 꺼져 있습니다.','error.guest-scope-forbidden':'공유 저장소에서는 Shared만 사용할 수 있습니다.','duration.minutes':n=>`${n}분`,'duration.hours':n=>`${n}시간`,'error.invalid-shared-ttl':'보관 시간이 허용 범위를 벗어났습니다.','error.folder-quota-exceeded':'이 공유 폴더의 용량 상한을 초과했습니다.','error.invalid-folder-quota':'폴더 용량 상한이 올바르지 않습니다.',
  'upload.action.cancel':'취소',
  'download.starting':n=>`${n}개 파일을 내려받습니다. 브라우저가 여러 개 저장을 허용해야 합니다.`,'download.preparingFolder':'폴더를 ZIP 파일로 준비 중입니다.','tip.downloadSelected':'선택 항목 내려받기',
  'density.label':'행 크기','density.compact':'좁게','density.cozy':'보통','density.roomy':'크게','viewer.tabs':'보기 탭','viewer.preview':'미리보기','viewer.details':'상세정보','viewer.previous':'이전 항목','viewer.next':'다음 항목','viewer.position':(n,total)=>`${n} / ${total}`,'detail.name':'이름','detail.location':'위치','detail.type':'종류','detail.size':'크기','detail.modified':'수정한 날짜','detail.expires':'자동 삭제','detail.uploader':'올린 사람','detail.guestUploader':'게스트','detail.unknownUploader':'알 수 없음 (기존 파일)','detail.favorite':'즐겨찾기','detail.yes':'예',
  'upload.queue':'전송 목록','upload.collapse':'접기','upload.expand':'펼치기','upload.resumeAll':'전체 재개','upload.clearFailed':'실패 삭제','upload.failedShortcut':n=>`실패한 업로드 ${n}개 관리`,'upload.clearFailedConfirm':n=>`실패한 업로드 ${n}개를 큐에서 삭제할까요? 진행 중인 업로드는 유지됩니다.`,'upload.failedCleared':n=>`실패한 업로드 ${n}개를 삭제했습니다.`,'upload.duplicateTitle':'중복 파일 확인','upload.duplicateSummary':n=>`업로드 대상에 이미 같은 이름의 항목 ${n}개가 있습니다.`,'upload.duplicateHint':'전체 파일에 같은 작업을 적용할 수 있습니다.','upload.overwriteAll':'전체 덮어쓰기','upload.skipAll':'전체 건너뛰기','upload.duplicateCancel':'업로드 취소','upload.duplicateMore':n=>`외 ${n}개`,'upload.duplicateChecking':'중복 파일을 확인하는 중입니다…','upload.duplicateFailed':'중복 파일을 확인하지 못했습니다.','upload.overwriteFailed':'기존 파일을 처리하지 못해 업로드를 취소했습니다.','upload.skipped':n=>`중복 파일 ${n}개를 건너뛰었습니다.`,'upload.summaryProgress':(done,total)=>`${total}개 업로드 중 · ${done}개 완료`,'upload.summaryDone':n=>`${n}개 업로드 완료`,'upload.summaryFailed':(done,total,failed)=>`업로드 ${done}/${total} · ${failed}개 실패`,'upload.mobileProgress':(remaining,total,pct)=>`${remaining}개 남음 · ${pct}%`,'upload.mobileDone':n=>`업로드 완료 · ${n}개 · 100%`,
  'upload.speed':value=>`${value}/초`,'upload.speedWaiting':'속도 계산 중','upload.waiting':'전송 대기 중','upload.overallProgress':(percent,remaining)=>`전체 ${percent}% · 남은 파일 ${remaining}개`,'upload.overallEta':value=>`전체 약 ${value} 남음`,'upload.eta':value=>`약 ${value} 남음`,'upload.transferred':(sent,total)=>`${sent} / ${total}`,'upload.timeSeconds':n=>`${n}초`,'upload.timeMinutes':n=>`${n}분`,'upload.timeHours':(hours,minutes)=>minutes?`${hours}시간 ${minutes}분`:`${hours}시간`,'upload.details':'개별 파일 보기','upload.hideDetails':'개별 파일 접기',
  'upload.err.interrupted':'전송이 중단되었습니다. 다시 시도를 누르면 서버에 남은 만큼부터 확인합니다.','upload.err.vaultLocked':'같은 보안파일을 다시 선택하면 이어서 업로드합니다.',
  'upload.action.retry':'다시 시도','upload.err.noHandle':'브라우저가 이 파일을 더 이상 읽을 수 없습니다. 목록에서 다시 올려 주세요.','upload.err.cleanupPending':'서버의 임시 업로드 정리에 실패했습니다. 잠시 후 ‘실패 삭제’를 다시 눌러 주세요.','upload.state.needsFile':'다시 시도 필요','upload.state.cleanup':'서버 정리 중',
  'error.upload-destination-busy':'같은 이름의 업로드가 아직 진행 중입니다. 잠시 후 다시 시도하세요.','error.idempotency-conflict':'같은 업로드 키로 다른 파일을 보냈습니다. 다시 선택해 주세요.',
  'trash.emptyAll':'휴지통 비우기','trash.confirmEmpty':'휴지통의 모든 항목을 영구 삭제할까요? 이 작업은 되돌릴 수 없습니다.','trash.emptied':n=>`${n}개 항목을 영구 삭제했습니다.`,'trash.emptiedPartly':(ok,bad)=>`${ok}개 삭제, ${bad}개 실패`,

  'col.name':'이름','col.size':'크기','col.modified':'수정일','files.selectAll':'전체 선택','files.selectedCount':n=>`${n}개 선택`,'files.entryCount':n=>`${n}개 항목`,
  'upload.state.retrying':'재시도 중','upload.state.fetching':'iCloud에서 받는 중','upload.err.icloud':'iCloud에서 원본을 내려받는 중입니다. 잠시 기다려 주세요.','upload.err.icloudTimeout':'iCloud 원본을 받지 못했습니다. Wi-Fi 연결을 확인하고 다시 시도하세요.','upload.err.retrying':n=>`서버가 이 조각을 아직 처리 중입니다. 다시 시도합니다 (${n}회).`,
  'search.advanced':'상세 검색','search.clear':'초기화','search.contentMatch':'본문',
  'feature.title':'기능','feature.subtitle':'서비스 기능을 켜고 끕니다. 워커가 필요한 기능은 해당 컨테이너가 떠 있어야 동작합니다.','feature.loading':'기능 상태를 불러오는 중입니다.','feature.on':'켜짐','feature.off':'꺼짐','feature.needsWorker':'워커 컨테이너 필요','feature.enabled':name=>`${name}을 켰습니다.`,'feature.disabled':name=>`${name}을 껐습니다.`,'feature.name.resumable_upload':'파일 업로드','feature.name.media':'사진·동영상 갤러리','feature.name.webdav':'WebDAV','feature.name.backup':'백업','feature.name.restore':'복구','feature.name.dedupe':'중복 제거','feature.name.smart_ingest':'디스크 SMART 수집','feature.detail.resumable_upload':'끄면 업로드 버튼과 드래그 업로드가 사라집니다.','feature.detail.media':'사진·동영상 미리보기와 갤러리 보기','feature.detail.webdav':'윈도우·맥에서 네트워크 드라이브로 연결','feature.detail.backup':'예약 백업 실행','feature.detail.restore':'백업에서 복구','feature.detail.dedupe':'보관 파일 중복 정리','feature.detail.smart_ingest':'디스크 상태 경고 수집',
  'access.legend':'상위 권한은 아래 권한을 포함합니다. 쓰기는 읽기까지, 관리는 쓰기와 초대까지 허용합니다.','access.hint.none':'접근할 수 없습니다.','access.hint.read':'열기와 내려받기만 됩니다.','access.hint.write':'읽기 + 올리기, 이름 변경, 삭제까지 됩니다.','access.hint.manage':'쓰기 + 다른 사람 초대와 권한 변경까지 됩니다.',
  'smart.smart-health':v=>`디스크 자체 진단 결과: ${v}`,'smart.smart-reallocated':v=>`재할당 섹터 ${v}개`,'smart.smart-pending':v=>`대기 섹터 ${v}개`,'smart.smart-temperature':v=>`온도 ${v}도`,'smart.smart-stale':v=>`관측이 오래되었습니다 (${new Date(v*1000).toLocaleString('ko-KR')})`,
  'trash.restore':'복원','trash.purge':'영구 삭제','trash.restored':'항목을 복원했습니다.','trash.purged':'항목을 영구 삭제했습니다.','trash.confirmPurge':'이 항목을 영구적으로 삭제할까요? 이 작업은 되돌릴 수 없습니다.','trash.loading':'휴지통을 불러오는 중입니다.','search.running':'검색 중입니다.','label.noName':'이름 없음','label.noPath':'경로 정보 없음','label.unknown':'알 수 없음','label.unlimited':'제한 없음','action.open':'열기','action.retry':'다시 시도','share.expires':'만료일시','share.hint':'비워 두면 만료되지 않습니다. 링크를 아는 사람은 파일을 다운로드할 수 있습니다.','share.password':'비밀번호 (선택)','share.maxDownloads':'다운로드 횟수 제한 (0은 무제한)','share.protected':'비밀번호 보호','share.downloadsUsed':(used,total)=>`${used}/${total}회 사용`,'share.create':'공유 링크 만들기','share.stateRevoked':'해지된 링크','share.stateUpload':'업로드 수신 중','share.stateActive':'공유 중','share.noExpiry':'만료 없음','share.copy':'링크 복사','share.copied':'링크를 클립보드에 복사했습니다.','share.revoked':'공유 링크를 해지했습니다.','share.created':'공유 링크를 만들었습니다.','gallery.loading':'갤러리를 불러오는 중','gallery.preparing':'미리보기 준비 중','gallery.previewFailed':'이 미디어의 미리보기를 만들 수 없습니다.','preview.loadingText':'파일을 읽는 중입니다.','preview.converting':'문서를 변환하는 중입니다. 처음 열 때만 시간이 걸립니다.','preview.readingArchive':'압축 파일 목록을 읽는 중입니다.','preview.archiveEmpty':'압축 파일이 비어 있습니다.','preview.archiveCount':n=>`항목 ${n}개`,'viewer.fullscreen':'전체 화면','viewer.exitFullscreen':'전체 화면 끝내기','preview.disabled':'문서 미리보기가 꺼져 있습니다.','preview.backendDown':'변환 서비스에 연결하지 못했습니다. 내려받아 확인하세요.','preview.timeout':'변환에 시간이 너무 오래 걸렸습니다. 내려받아 확인하세요.','preview.unsupported':'이 형식은 미리보기를 지원하지 않습니다.','preview.tooLarge':'파일이 너무 커서 변환하지 않습니다. 내려받아 확인하세요.','preview.cannotRender':'이 파일을 미리보기할 수 없습니다.','preview.pdfUnavailable':'PDF 표시 기능을 불러오지 못했습니다. 내려받아 확인하세요.','preview.pdfFailed':'PDF를 읽지 못했습니다. 파일이 손상되었을 수 있습니다.','preview.pdfLocked':'비밀번호로 보호된 PDF는 미리보기할 수 없습니다.','preview.pdfPage':(n,total)=>`${total}쪽 중 ${n}쪽`,'viewer.zoomIn':'확대','viewer.zoomOut':'축소','viewer.zoomFit':'화면에 맞추기','preview.tooLargeText':size=>`${size}보다 큰 파일은 미리보기하지 않습니다. 내려받아 확인하세요.`,'preview.badResponse':'미리보기 응답을 처리할 수 없습니다.','preview.badFailure':'미리보기 실패 응답을 처리할 수 없습니다.','preview.badUrl':'미리보기 URL을 처리할 수 없습니다.','preview.badCreate':'미리보기 생성 응답을 처리할 수 없습니다.','preview.badPoll':'미리보기 상태 URL을 처리할 수 없습니다.','preview.cancelled':'미리보기 생성이 취소되었습니다.','preview.timeout':'미리보기 생성 시간이 초과되었습니다. 다시 시도하세요.','upload.err.badStatus':'업로드 상태 응답이 올바르지 않습니다.','upload.err.badCreate':'업로드 생성 응답을 처리할 수 없습니다.','upload.err.badComplete':'업로드 완료 응답을 처리할 수 없습니다.','upload.err.badOffset':'서버 업로드 오프셋이 올바르지 않습니다.','upload.err.notComplete':'서버 업로드 상태가 완료되지 않았습니다.','upload.err.conflict':'서버 오프셋 충돌이 계속됩니다. 잠시 후 재개하세요.','upload.err.noUrl':'업로드 URL이 없어 이 세션을 재개할 수 없습니다. 새 파일로 다시 업로드하세요.','security.recoveryOnce':'이 창을 닫으면 코드를 다시 볼 수 없습니다.','totp.setupTitle':'인증 앱 설정','totp.setupHint':'아래 링크를 인증 앱으로 열거나 일회성 비밀값을 직접 입력하세요. 이 창을 닫으면 다시 표시되지 않습니다.','totp.openApp':'인증 앱에서 열기','totp.secret':'일회성 비밀값','totp.copySecret':'비밀값 복사','totp.code':'6자리 코드','totp.verify':'확인 및 활성화','totp.secretCopied':'비밀값을 복사했습니다.','totp.secretCopyFailed':'비밀값을 복사하지 못했습니다.','totp.activated':'인증 앱을 활성화했습니다.','notify.enable':'Webhook 알림 사용','notify.destinationEnv':'대상 URL 환경 변수 이름','notify.hint':'URL이나 비밀값이 아니라 서버에 설정된 환경 변수 이름만 저장합니다.','notify.saved':'알림 설정을 저장했습니다.','notify.badEnv':'올바른 환경 변수 이름을 입력하세요.','notify.channel':'알림 방법','notify.channelWebhook':'Webhook','notify.channelPush':'브라우저 알림','notify.pushHint':'이 브라우저에 알림을 보냅니다. shNAS 탭을 닫아도 받을 수 있습니다.','notify.pushSubscribe':'이 브라우저 등록','notify.pushUnsubscribe':'등록 해제','notify.pushSubscribed':'이 브라우저를 등록했습니다.','notify.pushRemoved':'등록을 해제했습니다.','notify.pushDenied':'브라우저에서 알림 권한이 거부되었습니다. 사이트 설정에서 허용해 주세요.','notify.pushUnsupported':'이 브라우저는 알림을 지원하지 않습니다.','notify.pushNotConfigured':'서버에 알림 키가 설정되지 않았습니다. 관리자에게 문의하세요.','notify.pushDevices':n=>`등록된 브라우저 ${n}개`,'notify.pushNone':'등록된 브라우저가 없습니다.','notify.pushTest':'테스트 보내기','notify.pushTestQueued':'테스트 알림을 큐에 넣었습니다.','notify.usingPush':'브라우저 알림','notify.channelEmail':'이메일','notify.emailTo':'받는 사람 이메일','notify.smtpHost':'SMTP 서버 주소','notify.smtpPort':'포트','notify.smtpSecurity':'암호화','notify.securityStarttls':'STARTTLS (보통 587)','notify.securityImplicit':'TLS (보통 465)','notify.smtpFrom':'보내는 사람 이메일','notify.smtpUsernameEnv':'사용자 이름 환경 변수','notify.smtpPasswordEnv':'비밀번호 환경 변수','notify.emailHint':'메일 계정 정보는 저장하지 않습니다. 서버에 설정한 환경 변수 이름만 저장합니다. 연결은 항상 TLS로 인증서를 검증합니다.','notify.badEmail':'올바른 이메일 주소를 입력하세요.','notify.badHost':'SMTP 서버 주소를 입력하세요.','notify.usingEmail':address=>`이메일 ${address} 로 알림`,'admin.manage':'관리','admin.noUsers':'사용자가 없습니다.','admin.tempPassword':'임시 비밀번호','admin.role':'역할','admin.quotaBytes':'할당량 bytes','admin.create':'생성','admin.userCreated':'사용자를 생성했습니다.','admin.saveQuota':'할당량 저장','admin.quotaSaved':'할당량을 업데이트했습니다.','admin.state':'상태','admin.changeState':'상태 변경','admin.stateChanged':'상태를 변경했습니다.','admin.retire':'계정 퇴역','admin.confirmRetire':'이 계정을 퇴역시키고 모든 세션을 종료할까요?','audit.loading':'감사 로그를 불러오는 중입니다.','audit.unknownAction':'행위 정보 없음','view.dashboardRecent':'대시보드 최근 항목','trash.loadFailed':m=>`휴지통을 불러오지 못했습니다: ${m}`,'search.resultCount':n=>`${n}개 결과`,'search.loadFailed':m=>`검색을 불러오지 못했습니다: ${m}`,'share.loadFailed':m=>`공유 링크를 불러오지 못했습니다: ${m}`,'share.createFailed':m=>`공유 링크를 만들지 못했습니다: ${m}`,'share.linkIs':link=>`링크: ${link}`,'gallery.count':n=>`${n}개 미디어`,'gallery.loadFailed':m=>`갤러리를 불러오지 못했습니다: ${m}`,'preview.of':name=>`${name} 미리보기`,'preview.loadFailed':m=>`미리보기를 불러오지 못했습니다: ${m}`,'files.loadFailed':m=>`목록을 불러오지 못했습니다: ${m}`,'view.recentCount':n=>`최근 ${n}개`,'audit.count':n=>`${n}개 이벤트`,'audit.loadFailed':m=>`감사 로그를 불러오지 못했습니다: ${m}`,'monitor.loadFailed':m=>`시스템 현황을 불러오지 못했습니다: ${m}`,
  'audit.login':'로그인','audit.file.mkdir':'폴더 생성','audit.file.move':'파일 이동','audit.file.copy':'파일 복사','audit.file.rename':'이름 변경','audit.file.metadata':'태그·즐겨찾기 변경','audit.trash.move':'휴지통으로 이동','audit.trash.restore':'휴지통에서 복원','audit.trash.purged':'영구 삭제','audit.share.created':'공유 링크 생성','audit.share.revoked':'공유 링크 해지','audit.snapshot.created':'스냅샷 생성','audit.snapshot.restored':'스냅샷 복원','audit.snapshot.deleted':'스냅샷 삭제','audit.folder.created':'공유 폴더 생성','audit.folder.deleted':'공유 폴더 삭제','audit.folder.grant':'폴더 권한 변경','audit.group.created':'그룹 생성','audit.group.deleted':'그룹 삭제','audit.security.recovery.used':'복구 코드 사용','audit.signup.requested':'계정 신청',
  'activity.title':'최근 활동','activity.subtitle':'이 계정으로 수행한 작업을 확인합니다.','activity.empty':'기록이 없습니다.','activity.loading':'활동을 불러오는 중입니다.','audit.security.password.changed':'비밀번호 변경','audit.account.profile.updated':'프로필 수정','audit.account.sessions.revoked':'모든 세션 해제','audit.sessions.revoke':'세션 해제','audit.devices.revoke':'기기 해제','audit.security.totp.enabled':'인증 앱 활성화','audit.security.recovery.regenerated':'복구 코드 재발급',
  'tip.account':'내 계정','tip.accountOf':name=>`내 계정: ${name}`,'account.settings':'계정 설정',
  'security.unnamed':'식별자 없음','security.expires':v=>`만료 ${v}`,'security.revoked':'해제됨','security.revokeAction':'해제','security.confirmRevokeSession':'이 세션을 해제할까요? 해당 기기는 다시 로그인해야 합니다.','security.confirmRevokeDevice':'이 기기를 해제할까요? 이 기기의 세션도 함께 끊깁니다.','error.badResponse':label=>`${label} 응답을 처리할 수 없습니다.`,'security.sessionsFailed':m=>`세션을 불러오지 못했습니다: ${m}`,'security.devicesFailed':m=>`기기를 불러오지 못했습니다: ${m}`,'security.totpFailed':m=>`인증 앱 정보를 불러오지 못했습니다: ${m}`,
  'profile.title':'내 프로필','profile.subtitle':'표시 이름과 연락처는 이 계정에 저장됩니다.','profile.displayName':'표시 이름','profile.email':'이메일','profile.timezone':'시간대','settings.memberSince':'가입','settings.passwordAge':'비밀번호 변경','settings.signOutAll':'모든 기기에서 로그아웃','confirm.signOutAll':'모든 기기의 세션을 해제할까요? 이 브라우저도 다시 로그인해야 합니다.','toast.signedOutAll':'모든 세션을 해제했습니다.','error.invalid-profile':'입력에 사용할 수 없는 문자가 있습니다.','error.profile-too-long':'입력이 너무 깁니다.','error.invalid-email':'이메일 형식을 확인하세요.','error.invalid-timezone':'시간대를 목록에서 선택하세요.',
  'select.needed':'먼저 항목을 선택하세요.','confirm.trashMany':n=>`${n}개 항목을 휴지통으로 이동할까요?`,'toast.partial':(ok,bad)=>`${ok}개 처리, ${bad}개 실패`,'toast.deleting':'삭제 중입니다…','toast.trashedMany':'선택 항목을 휴지통으로 이동했습니다.','tip.moveSelected':'선택 항목 이동',
  'picker.moveTitle':'이동할 위치 선택','picker.copyTitle':'복사할 위치 선택','picker.subtitle':n=>`${n}개 항목의 대상 폴더를 고르세요.`,'picker.breadcrumb':'폴더 경로','picker.folders':'폴더 목록','picker.loading':'폴더를 불러오는 중입니다.','picker.empty':'하위 폴더가 없습니다. 여기로 옮길 수 있습니다.','picker.here':(root,path)=>`대상: ${root}${path?'/'+path:''}`,'picker.confirm':'여기로',
  'menu.rename':'이름 변경','menu.move':'이동','menu.copy':'복사','menu.favoriteOff':'즐겨찾기 해제','menu.favoriteOn':'즐겨찾기','menu.tags':'태그','menu.versions':'버전 기록','menu.share':'공유 링크','menu.download':'다운로드','menu.edit':'편집','menu.extract':'압축 풀기','extract.running':'압축을 푸는 중입니다.','extract.done':n=>`${n}개 항목의 압축을 풀었습니다.`,'error.invalid-archive':'ZIP 파일을 읽을 수 없습니다.','error.unsupported-archive':'ZIP 파일만 압축을 풀 수 있습니다.','error.invalid-archive-member':'압축 파일에 안전하지 않은 경로가 있습니다.','error.archive-encrypted':'비밀번호가 걸린 압축 파일은 풀 수 없습니다.','error.archive-too-large':'압축을 풀면 용량이 너무 커집니다.','error.archive-ratio-suspicious':'비정상적으로 압축된 파일입니다.','error.archive-too-many-entries':'압축 파일의 항목이 너무 많습니다.','error.invalid-extract-dto':'압축 풀기 요청을 확인하세요.','error.office-disabled':'문서 편집이 꺼져 있습니다.','error.invalid-office-dto':'편집 요청을 확인하세요.','error.office-unreachable':'편집 서버에 연결하지 못했습니다.','error.office-store-failed':'편집한 문서를 저장하지 못했습니다.','error.office-result-too-large':'편집한 문서가 너무 큽니다.','menu.trash':'휴지통으로 이동','prompt.moveTo':'이동할 폴더','prompt.copyTo':'복사할 폴더','prompt.tags':'태그 (쉼표로 구분)','prompt.newFolder':'새 폴더','prompt.value':'값','action.confirm':'확인','toast.done':'완료했습니다.','toast.metadataSaved':'메타데이터를 저장했습니다.','toast.trashed':'휴지통으로 이동했습니다.','confirm.trash':'이 항목을 휴지통으로 이동할까요? 휴지통에서 복원하거나 영구 삭제할 수 있습니다.','version.retained':'동기화가 보존한 원본입니다. 이전에 파일을 열어 둔 프로그램의 추가 저장이 반영될 수 있으며 자동으로 삭제되지 않습니다.','version.retainedSize':'보관 당시 크기','version.title':'버전 기록','version.loading':'버전을 불러오는 중입니다.','version.none':'저장된 이전 버전이 없습니다.','version.restore':'이 버전 복원','version.confirm':'현재 파일을 선택한 버전으로 복원할까요?','version.restored':'이전 버전을 복원했습니다.','version.count':n=>`${n}개 버전`,'version.loadFailed':m=>`버전 기록을 불러오지 못했습니다: ${m}`,
  'upload.state.queued':'대기','upload.state.uploading':'업로드 중','upload.state.paused':'일시정지','upload.state.offline':'연결 대기','upload.state.failed':'실패','upload.state.done':'완료','upload.state.pending':'완료 확인 필요','upload.state.verifying':'완료 확인 중','upload.state.resumable':'재개 대기','upload.state.mismatch':'충돌','upload.state.expired':'만료됨','upload.state.revoked':'취소됨','upload.action.pause':'일시정지','upload.action.check':'상태 확인','upload.action.resume':'재개','upload.err.offline':'네트워크 연결 후 재개하세요.','upload.err.network':'네트워크 오류입니다. 연결 후 재개하세요.','upload.err.incomplete':'서버에 아직 파일 전체가 도착하지 않았습니다.','upload.err.expired':'업로드 세션이 만료되었습니다. 새 파일로 다시 업로드하세요.','upload.err.revoked':'업로드 세션이 취소되었습니다. 새 파일로 다시 업로드하세요.','upload.err.publishing':'서버에서 파일을 게시하고 있습니다. 상태 확인을 눌러 다시 확인하세요.','upload.err.checkResult':'서버의 게시 결과를 확인하세요.','upload.err.finalizeTimeout':'완료 처리 대기 시간이 초과되었습니다. 상태 확인을 눌러 게시 결과를 확인하세요.','upload.err.mismatch':'선택한 파일이 재개할 업로드와 다릅니다.','upload.progress':name=>`${name} 업로드 진행률`,
  'page.calendar':'캘린더','page.contacts':'주소록','calendar.subtitle':'일정을 관리하고 CalDAV 클라이언트와 동기화합니다.','calendar.collection':'달력','calendar.today':'오늘','calendar.previous':'지난 달','calendar.next':'다음 달','calendar.newEvent':'새 일정','calendar.editEvent':'일정 수정','calendar.loading':'일정을 불러오는 중입니다.','calendar.emptyTitle':'이 기간에 일정이 없습니다.','calendar.emptyBody':'새 일정을 만들거나 다른 기간을 선택해 보세요.','calendar.saved':'일정을 저장했습니다.','calendar.deleted':'일정을 삭제했습니다.','calendar.confirmDelete':'이 일정을 삭제할까요?','calendar.allDay':'하루 종일','calendar.invalidRange':'종료 시간은 시작 시간 이후여야 합니다.','contacts.subtitle':'연락처를 관리하고 CardDAV 클라이언트와 동기화합니다.','contacts.collection':'주소록','contacts.search':'연락처 검색','contacts.searchPlaceholder':'이름, 이메일, 전화','contacts.newContact':'새 연락처','contacts.editContact':'연락처 수정','contacts.loading':'연락처를 불러오는 중입니다.','contacts.emptyTitle':'연락처가 없습니다.','contacts.emptyBody':'새 연락처를 추가해 주소록을 시작하세요.','contacts.saved':'연락처를 저장했습니다.','contacts.deleted':'연락처를 삭제했습니다.','contacts.confirmDelete':'이 연락처를 삭제할까요?','calendar.agenda':'일정 목록','field.title':'제목','field.start':'시작','field.end':'종료','field.location':'장소','field.description':'설명','field.fullName':'이름','field.email':'이메일','field.phone':'전화','field.organization':'소속','field.note':'메모','calendar.count':n=>`일정 ${n}개`,
  'contacts.count':n=>`연락처 ${n}개`,
  'page.files':'보관함','page.search':'검색','page.trash':'휴지통','page.security':'보안','page.admin':'관리',
  'nav.main':'주 메뉴','nav.mobile':'모바일 메뉴',
  'search.inFolder':'현재 폴더 검색','search.files':'파일 검색',
  'tip.menu':'메뉴 열기','tip.menuClose':'메뉴 닫기','tip.gallery':'갤러리 보기','tip.gridView':'격자 보기','tip.listView':'목록 보기','tip.settings':'설정',
  'tip.dashboard':'대시보드','tip.recent':'최근 항목','tip.favorites':'즐겨찾기','tip.duplicates':'중복 파일 찾기','tip.moreTools':'더 보기','nav.home':'shNAS 홈','nav.breadcrumb':'경로','tip.newFolder':'새 폴더','dup.title':'중복 파일','dup.scanning':'중복을 찾는 중입니다.','dup.none':'중복 파일이 없습니다.','dup.summary':(groups,bytes)=>`${groups}개 그룹 · ${bytes} 정리 가능`,'dup.copies':n=>`사본 ${n}개`,'dup.reclaim':bytes=>`${bytes} 절약`,'dup.keepOldest':'가장 오래된 것만 남기기','dup.confirm':n=>`${n}개 사본을 휴지통으로 옮길까요? 가장 오래된 파일은 남습니다.`,'dup.removed':n=>`${n}개를 휴지통으로 옮겼습니다.`,
  'tip.upload':'파일 업로드','tip.uploadMedia':'사진/동영상 업로드','tip.uploadFolder':'폴더 업로드','tip.sortAsc':'이름 오름차순','tip.sortDesc':'이름 내림차순',
  'tip.deleteSelected':'선택 항목 삭제','tip.theme':'색상 모드','tip.refresh':'새로고침','tip.capacity':'저장 용량','scope.label':'저장소 범위','scope.readOnly':'읽기 전용','tip.more':'추가 작업',
  'action.upload':'업로드','action.logout':'로그아웃','action.save':'저장','action.cancel':'취소','action.close':'닫기',
  'theme.system':'시스템','theme.light':'라이트','theme.dark':'다크',
  'quota.calculating':'사용량을 계산 중입니다.','quota.used':v=>`${v} 사용`,'quota.free':v=>`${v} 남음`,'quota.sharedPolicy':'Shared: 전체 용량 제한','quota.sharedUnlimitedPolicy':'Shared: 전체 용량 제한 없음','quota.homePolicy':'Home: 개인 할당량','quota.homeUnlimitedPolicy':'Home: 할당량 없음','quota.teamPolicy':'공유 폴더: 폴더별 할당량','quota.teamUnlimitedPolicy':'공유 폴더: 할당량 없음',
  'stat.items':'항목','stat.folders':'폴더','stat.selected':'선택',
  'nav.skipToContent':'본문으로 건너뛰기','settings.title':'설정','settings.language':'언어','settings.theme':'색상 모드','settings.customTheme':'커스텀 테마','settings.customThemeHint':'기존 색상 모드와 별도로 화면 구성과 분위기를 바꿉니다.','customTheme.default':'shNAS 기본','customTheme.persona4':'Persona 4 / TV World','customTheme.saved':'커스텀 테마를 적용했습니다.','settings.system':'시스템 설정 사용',
  'settings.saved':'설정을 저장했습니다.',
  'toast.signedOut':'로그아웃했습니다.','toast.passwordChanged':'비밀번호가 변경되었습니다. 다시 로그인하세요.','password.requirement':(n,c)=>`${n}자 이상, 대문자·소문자·숫자·기호 중 ${c}종류 이상을 섞어 주세요.`,'error.password-too-short':'비밀번호가 너무 짧습니다. 8자 이상 사용하세요.','error.password-too-simple':'영문자와 숫자를 함께 쓰는 등 두 종류 이상을 섞어 주세요.','error.password-too-common':'너무 흔한 비밀번호입니다.','error.password-contains-username':'사용자 이름을 포함할 수 없습니다.','toast.uploadDisabled':'이 서버에서는 업로드를 사용할 수 없습니다.',
  'item.open':name=>`${name} 열기`,'item.select':name=>`${name} 선택`,'item.menu':name=>`${name} 추가 작업`,
  'item.folder':'폴더',
  'login.title':'파일 보관함','login.subtitle':'개인 파일을 안전하게 관리합니다.','login.remember':'이 브라우저에서 계속 로그인','login.rememberHint':'브라우저를 닫았다 열어도 현재 세션 만료 전까지 유지합니다.',
  'field.username':'사용자 이름','field.password':'비밀번호','field.currentPassword':'현재 비밀번호','field.newPassword':'새 비밀번호',
  'field.totp':'인증 앱 코드','field.recovery':'또는 복구 코드','field.query':'검색어','field.tags':'태그','field.scope':'범위',
  'twofa.legend':'2단계 인증','twofa.hint':'인증 앱 코드 또는 사용하지 않은 복구 코드 하나를 입력하세요.','twofa.authenticatorPrompt':'인증 앱의 6자리 코드를 입력하세요.','twofa.recoveryPrompt':'복구 코드 하나를 입력하세요. 사용한 복구 코드는 다시 사용할 수 없습니다.','twofa.useRecovery':'인증 앱을 사용할 수 없나요? 복구 코드 사용','twofa.useAuthenticator':'인증 앱 코드로 돌아가기','twofa.invalid':'입력한 인증 정보가 올바르지 않습니다. 다시 확인하세요.',
  'bootstrap.hint':'(초기 admin 설정 시 필요)','action.login':'로그인','action.continue':'안전하게 계속',
  'password.title':'비밀번호 변경','password.subtitle':'이 계정은 사용하기 전에 새 비밀번호를 설정해야 합니다.',
  'notice.offline':'오프라인입니다. 연결을 확인한 뒤 다시 시도하세요.',
  'files.heading':'항목','files.loading':'불러오는 중','files.emptyTitle':'아직 기록이 없습니다.','files.emptyBody':'파일을 업로드하거나 새 폴더를 만들어 시작하세요.','files.emptyReadOnly':'이 폴더는 읽기 전용입니다.',
  'trash.subtitle':'삭제한 항목을 복원하거나 영구 삭제합니다.','trash.emptyTitle':'휴지통이 비어 있습니다.','trash.emptyBody':'삭제한 항목은 여기에서 복원할 수 있습니다.',
  'search.favoritesOnly':'즐겨찾기만','search.emptyTitle':'검색 결과가 없습니다.','search.emptyBody':'다른 검색어 또는 태그를 사용하세요.','action.search':'검색',
  'security.title':'계정 보안','security.subtitle':'2단계 인증, 복구 코드와 로그인 기기를 확인합니다.',
  'security.totp':'인증 앱','security.loading':'상태를 불러오는 중입니다.','security.totpSetup':'TOTP 설정','security.totpResume':'등록 다시 열기','security.totpDisable':'2단계 인증 해제',
  'security.recovery':'복구 코드','security.recoveryHint':'코드는 한 번만 표시됩니다. 안전한 곳에 보관하세요.','security.newRecovery':'새 복구 코드 만들기',
  'security.notifications':'알림','security.notificationsUnknown':'현재 설정은 서버에서 조회할 수 없습니다.','security.notificationSettings':'알림 설정',
  'security.sessions':'로그인 세션','security.sessionsHint':'활성 세션을 확인하고 필요한 세션만 해제할 수 있습니다.','security.sessionsEmpty':'세션이 없습니다.',
  'security.devices':'등록 기기','security.devicesHint':'등록된 기기를 확인하고 해제할 수 있습니다.','security.devicesEmpty':'등록 기기가 없습니다.',
  'error.quota-exceeded':'할당량이 부족합니다. 파일을 정리하거나 관리자에게 용량 증설을 요청하세요.',
  'error.last-active-admin':'마지막 활성 관리자는 비활성화하거나 퇴역할 수 없습니다.',
  'error.invalid-destination':'폴더를 자기 자신 또는 하위 폴더로 이동하거나 복사할 수 없습니다.',
  'error.invalid-credentials':'사용자 이름 또는 비밀번호를 확인하세요.',
  'error.two-factor-required':'인증 앱 코드 또는 복구 코드를 입력하세요.',
  'error.invalid-totp':'인증 앱 코드를 확인하세요.',
  'error.two-factor-unavailable':'2단계 인증을 지금 확인할 수 없습니다. 관리자에게 문의하세요.',
  'error.authentication-required':'로그인이 필요합니다.',
  'error.csrf-invalid':'보안 확인이 만료되었습니다. 다시 로그인하세요.',
  'error.generic':'요청을 완료하지 못했습니다.','error.internal-error':'서버 내부 오류가 발생했습니다. 잠시 후 다시 시도해 주세요.','error.operation-failed':'작업을 완료하지 못했습니다. 잠시 후 다시 시도해 주세요.','error.network-request-failed':'네트워크 연결을 확인한 뒤 다시 시도해 주세요.','error.inter-error':'서버 내부 오류가 발생했습니다. 잠시 후 다시 시도해 주세요.',
  'page.settings':'설정','settings.subtitle':'언어와 색상 모드는 이 브라우저에만 저장됩니다.','sync.title':'데스크톱 동기화','sync.subtitle':'Windows, macOS, Linux에서 폴더를 shNAS와 동기화합니다.','sync.download':'동기화 도구 다운로드',
  'settings.account':'계정','settings.signedInAs':'로그인 계정','settings.role':'역할','settings.quota':'할당량',
  'settings.changePassword':'비밀번호 변경','settings.storage':'저장소','settings.storageMine':'내 저장 공간','settings.storageAppliance':'저장소 (전체)','settings.diskTotal':'전체','settings.diskFree':'여유','settings.policy':'정책',
  'role.admin':'관리자','role.user':'사용자','policy.quota':'사용자별 할당량','policy.unmetered':'공유 저장소, 할당량 미적용','policy.appliance':'NAS 전체 용량',
  'signup.cta':'계정 만들기','signup.title':'계정 신청','signup.subtitle':'관리자가 승인하면 로그인할 수 있습니다.',
  'signup.submit':'신청하기','signup.backToLogin':'로그인으로 돌아가기','field.confirmPassword':'비밀번호 확인',
  'signup.mismatch':'비밀번호가 일치하지 않습니다.','signup.tooShort':'비밀번호는 8자 이상이어야 합니다.',
  'signup.submitted':'신청을 보냈습니다. 관리자 승인 후 로그인할 수 있습니다.',
  'reset.cta':'비밀번호를 잊으셨나요?','reset.title':'비밀번호 초기화 요청','reset.subtitle':'관리자가 승인하면 초기화 코드를 받게 됩니다.',
  'reset.reason':'사유 (선택)','reset.submit':'요청 보내기','reset.haveToken':'초기화 코드가 있습니다',
  'reset.submitted':'요청을 보냈습니다. 관리자가 승인하면 초기화 코드를 받게 됩니다.',
  'reset.redeemTitle':'새 비밀번호 설정','reset.redeemSubtitle':'관리자에게 받은 초기화 코드를 입력하세요.',
  'reset.token':'초기화 코드','reset.newPassword':'새 비밀번호','reset.redeemSubmit':'비밀번호 변경',
  'reset.done':'비밀번호를 변경했습니다. 새 비밀번호로 로그인하세요.',
  'admin.passwordResets':'비밀번호 초기화 요청','admin.passwordResetsEmpty':'대기 중인 초기화 요청이 없습니다.',
  'admin.resetApproved':'승인됨','admin.resetApprovedWaiting':'코드 발급됨, 만료',
  'admin.resetApprovedToast':'초기화를 승인했습니다.','admin.resetRejectedToast':'초기화 요청을 거절했습니다.',
  'admin.resetTokenTitle':'초기화 코드','admin.resetTokenHint':'{user} 에게 이 코드를 안전하게 전달하세요. 다시 볼 수 없습니다.',
  'admin.resetTokenCopy':'코드 복사','admin.resetTokenCopied':'코드를 복사했습니다.','admin.resetTokenCopyManual':'직접 복사하세요.',
  'error.invalid-reset-dto':'입력 정보를 확인하세요.','error.invalid-reset-token':'초기화 코드가 올바르지 않거나 만료되었습니다.',
  'error.reset-request-not-found':'요청을 찾을 수 없습니다.','error.reset-request-not-pending':'이미 처리된 요청입니다.',
  'error.too-many-pending-resets':'대기 중인 초기화 요청이 너무 많습니다.',
  'error.backup-rclone-binary-missing':'서버 이미지에 rclone이 없습니다. 관리자에게 이미지 업데이트를 요청하세요.',
  'error.backup-rclone-config-missing':'클라우드 백업 자격증명이 설정되지 않았습니다. 백업 위치를 다시 연결하세요.',
  'error.backup-rclone-unavailable':'rclone이 응답하지 않습니다. 백업 위치 설정을 확인하세요.',
  'error.signup-already-requested':'이미 같은 이름으로 신청이 접수되었습니다.',
  'error.invalid-signup-dto':'신청 정보를 확인하세요.','error.too-many-requests':'요청이 너무 많습니다. 잠시 후 다시 시도하세요.',
  'error.signup-not-found':'처리할 신청을 찾을 수 없습니다.','error.username-exists':'이미 사용 중인 사용자 이름입니다.',
  'admin.signups':'계정 신청','dash.used':'저장소 사용량','dash.free':'남은 저장소','dash.users':'사용자','admin.signupsEmpty':'대기 중인 신청이 없습니다.',
  'admin.approve':'승인','admin.reject':'거절','admin.signupApproved':'계정을 승인했습니다.','admin.signupRejected':'신청을 거절했습니다.',
  'admin.requestedAt':'신청 시각',
  'admin.groups':'그룹','admin.newGroup':'그룹 만들기','admin.groupsEmpty':'그룹이 없습니다.','admin.groupCreated':'그룹을 만들었습니다.','admin.groupDeleted':'그룹을 삭제했습니다.',
  'admin.folders':'팀 폴더','admin.newFolder':'폴더 만들기','admin.foldersEmpty':'팀 폴더가 없습니다.','admin.folderCreated':'팀 폴더를 만들었습니다.',
  'admin.members':'멤버','admin.access':'권한','admin.add':'추가','admin.remove':'제거','admin.delete':'삭제','admin.name':'이름',
  'admin.group':'그룹','admin.user':'사용자',
  'admin.memberCount':n=>`멤버 ${n}명`,'admin.grantCount':n=>`권한 ${n}건`,
  'access.none':'없음','access.read':'읽기','access.write':'쓰기','access.manage':'관리',
  'error.group-exists':'같은 이름의 그룹이 이미 있습니다.','error.folder-exists':'같은 이름의 폴더가 이미 있습니다.',
  'error.invalid-group-name':'이름은 영숫자로 시작하고 64자 이내여야 합니다.','error.forbidden':'권한이 없습니다.',
  'snapshot.title':'스냅샷','snapshot.subtitle':'현재 폴더 상태를 같은 NAS에 저장해 빠르게 되돌립니다. 디스크 고장 대비 백업은 아닙니다.','snapshot.healthFallback':'현재 저장소는 application-hardlink fallback을 사용합니다. 동시 쓰기 중 native point-in-time 스냅샷은 보장하지 않으며, 생성·복원 시 무결성 검증으로 이상을 차단합니다.','snapshot.healthLegacy':n=>`이전 형식 스냅샷 ${n}개는 파일 해시 또는 폴더 메타데이터가 없어 무결성 검사가 제한됩니다.`,'snapshot.healthCritical':'스냅샷 catalog 또는 manifest 이상이 감지되었습니다.','snapshot.sharedAdminOnly':'Shared 전체 스냅샷과 복원은 관리자만 사용할 수 있습니다.','snapshot.create':'스냅샷 만들기','snapshot.empty':'스냅샷이 없습니다.','snapshot.restore':'전체 복원','snapshot.verify':'무결성 검사','snapshot.partialRestore':'파일·폴더 복원','snapshot.restorePath':'복원할 경로','snapshot.restorePathHint':'스냅샷 안의 상대 경로를 입력하세요. 예: Documents/report.docx','snapshot.confirmPartialRestore':'선택한 경로의 현재 파일·폴더를 스냅샷 시점으로 교체합니다. 기존 파일은 버전 또는 롤백 스냅샷으로 보관됩니다. 계속할까요?','snapshot.created':'스냅샷을 만들었습니다.','snapshot.restored':'스냅샷으로 되돌렸습니다.','snapshot.pathRestored':'선택한 파일·폴더를 복원했습니다.','snapshot.verifiedOk':'스냅샷 무결성이 정상입니다.','snapshot.verifiedLegacy':'이전 형식 스냅샷입니다. 파일 해시 또는 폴더 메타데이터가 없어 무결성은 제한적으로 확인됩니다.','snapshot.verifiedCorrupt':'스냅샷 손상이 감지되었습니다. 복원이 차단됩니다.','snapshot.deleted':'스냅샷을 삭제했습니다.','snapshot.files':n=>`파일 ${n}개`,'snapshot.confirmRestore':'현재 내용을 스냅샷 시점으로 되돌립니다. 되돌리기 직전 상태는 새 스냅샷으로 보관됩니다. 계속할까요?','error.snapshot-limit-reached':'스냅샷 개수 한도에 도달했습니다. 오래된 스냅샷을 지우세요.','error.snapshot-not-found':'스냅샷을 찾을 수 없습니다.','error.invalid-snapshot-label':'이름은 1~80자이며 슬래시를 쓸 수 없습니다.','error.invalid-snapshot-dto':'스냅샷 요청을 확인하세요.','error.snapshot-too-large':'폴더가 너무 커서 스냅샷을 만들 수 없습니다.','error.snapshot-integrity-failed':'스냅샷 손상이 감지되어 복원을 중단했습니다.','error.snapshot-manifest-invalid':'스냅샷 무결성 정보가 없거나 손상되었습니다.','error.snapshot-path-not-found':'스냅샷에서 해당 파일·폴더를 찾을 수 없습니다.','error.invalid-snapshot-path':'복원 경로를 확인하세요.','error.snapshot-restore-conflict':'복원 중 파일 변경 충돌이 감지되었습니다. 다시 확인해 주세요.','error.snapshot-restore-in-progress':'이 보관함에서 다른 스냅샷 복원이 진행 중입니다. 완료 후 다시 시도하세요.','error.snapshot-restore-journal-invalid':'중단된 스냅샷 복구 기록이 손상되었습니다. 새 복원은 안전을 위해 차단되었습니다.','error.snapshot-restore-journal-incomplete':'중단된 복원 상태를 자동으로 이어갈 수 없습니다.','error.snapshot-restore-live-integrity-failed':'복원 후 무결성 검증에 실패했습니다.','error.snapshot-staging-integrity-failed':'복원 준비 파일 검증에 실패했습니다.','snapshot.schedule':'자동 스냅샷','snapshot.scheduleEdit':'예약 수정','snapshot.scheduleEnabled':'예약 사용','snapshot.scheduleSaved':'예약을 저장했습니다.','snapshot.scheduleDeleted':'예약을 삭제했습니다.','snapshot.nextRun':when=>`다음 실행 ${when}`,'backup.state.skipped':'건너뜀','error.invalid-snapshot-interval':'주기는 1시간 이상이어야 합니다.','error.invalid-snapshot-keep':'보관 개수는 1~20 사이여야 합니다.','error.snapshot-schedule-limit':'예약 개수 한도에 도달했습니다.','error.snapshot-schedule-not-found':'예약을 찾을 수 없습니다.',
  'totp.unavailable':'이 서버에서는 인증 앱 설정을 사용할 수 없습니다.','totp.enabled':'인증 앱이 활성화되어 있습니다.','totp.pending':'인증 앱 등록 확인이 필요합니다.','totp.disabled':'인증 앱이 설정되어 있지 않습니다.','notify.using':name=>`Webhook 환경 변수 ${name} 사용 중`,'notify.off':'알림이 꺼져 있습니다.','notify.unavailable':'알림 설정을 불러오지 못했습니다.',
  'backup.title':'백업 예약','backup.subtitle':'정해진 주기로 백업하고 지정한 개수만 보관합니다.','backup.create':'예약 추가','backup.empty':'예약이 없습니다.','backup.created':'예약을 추가했습니다.','backup.deleted':'예약을 삭제했습니다.','backup.target':'대상','backup.targetHint':'외부 디스크는 disk:/backups, HTTPS 객체 저장소는 https:// 주소를 사용하세요. 백업 컨테이너에 경로가 마운트되어 있어야 합니다.','backup.scope':'범위','backup.interval':'주기','backup.keepLabel':'보관 개수','backup.hourly':'1시간마다','backup.daily':'매일','backup.weekly':'매주','backup.monthly':'매월','backup.everyHours':n=>`${n}시간마다`,'backup.keep':n=>`${n}개 보관`,'backup.never':'실행 기록 없음','backup.last':(state,when)=>`최근 ${state} · ${when}`,'backup.pause':'일시 중지','backup.resume':'재개','backup.state.succeeded':'성공','backup.state.failed':'실패','backup.state.queued':'대기','backup.state.running':'진행 중','backup.state.source-owner-purged':'원본 계정 삭제됨','error.invalid-backup-interval':'주기는 1시간 이상이어야 합니다.','error.invalid-backup-retention':'보관 개수는 1~365 사이여야 합니다.','error.invalid-backup-target':'대상 경로를 확인하세요.','error.invalid-backup-scope':'범위를 확인하세요.','error.backup-schedule-limit':'예약 개수 한도에 도달했습니다.','error.backup-schedule-not-found':'예약을 찾을 수 없습니다.','error.backup-source-owner-unavailable':'원본 계정이 삭제되었거나 비활성화되어 이 예약을 재개할 수 없습니다.','error.invalid-backup-dto':'예약 요청을 확인하세요.',
  'drag.moved':n=>`${n}개 항목을 옮겼습니다.`,'drop.title':'여기에 놓아 업로드','drop.hint':'폴더도 그대로 올라갑니다.','error.invalid-archive-selection':'선택 항목을 확인하세요.','error.archive-entry-missing':'선택한 항목을 찾을 수 없습니다.','error.archive-too-large':'선택 항목이 너무 큽니다.','error.archive-too-many-entries':'선택 항목이 너무 많습니다.','error.invalid-archive-dto':'다운로드 요청을 확인하세요.','error.invalid-upload-destination':'업로드 위치를 확인하세요.','error.invalid-upload-conflicts-dto':'중복 확인 요청을 확인하세요.','error.upload-conflicts-too-many':'선택한 파일이 너무 많습니다.',
  'pool.title':'저장소 풀','pool.subtitle':'여러 디스크를 묶어 용량을 늘리거나 디스크 고장에 대비합니다.','pool.loading':'풀 정보를 확인합니다...','pool.create':'풀 만들기','pool.none':'아직 저장소 풀이 없습니다.','pool.noneHint':'디스크가 2개 이상이면 풀을 만들어 이중화할 수 있습니다.',
  'pool.level.raid0':'RAID 0 · 속도 우선','pool.level.raid1':'RAID 1 · 미러','pool.level.raid5':'RAID 5 · 디스크 1개 여유','pool.level.raid6':'RAID 6 · 디스크 2개 여유','pool.level.raid10':'RAID 10 · 미러 + 스트라이프','pool.level.linear':'Linear · 단순 연결',
  'pool.state.planned':'준비','pool.state.creating':'생성 중','pool.state.active':'정상','pool.state.degraded':'축소 운영','pool.state.failed':'고장','pool.state.removed':'삭제됨',
  'pool.role.active':'사용 중','pool.role.spare':'예비','pool.role.failed':'고장',
  'pool.op.create':'풀 생성','pool.op.add-spare':'디스크 추가','pool.op.fail-device':'디스크 격리','pool.op.remove-device':'디스크 제거','pool.op.scrub':'정합성 검사','pool.op.delete':'풀 삭제',
  'pool.intent.pending':'대기 중','pool.intent.running':'진행 중','pool.intent.succeeded':'완료','pool.intent.failed':'실패','pool.intent.rejected':'거부됨',
  'pool.memberCount':n=>`디스크 ${n}개`,'pool.usable':v=>`사용 가능 ${v}`,'pool.tolerates':n=>`디스크 ${n}개 고장까지 견딤`,'pool.noRedundancy':'이중화 없음','pool.failedMembers':n=>`고장 디스크 ${n}개 — 즉시 교체하세요`,'pool.spareStandby':n=>`예비 디스크 ${n}개 대기`,'pool.rebuilding':'예비 디스크로 자동 복구 진행 중 — 별도 조치 필요 없음','pool.needsDisk':'이중화가 약해진 상황입니다. 디스크를 교체하세요.','pool.syncing':(what,pct)=>pct===null?what:`${what} ${pct.toFixed(1)}%`,'pool.sync.resync':'초기 동기화 진행 중 — 끝나면 이중화가 적용됩니다','pool.sync.recovery':'데이터 복구 진행 중','pool.sync.reshape':'용량 확장 진행 중','pool.sync.check':'정합성 검사 진행 중',
  'pool.poolCount':n=>`풀 ${n}개`,'pool.eligibleCount':n=>`사용 가능한 디스크 ${n}개`,'pool.agentAge':s=>`${s}초 전 확인`,'pool.intentAge':s=>`${s}초 전 요청`,
  'pool.agentDown':'호스트 에이전트가 응답하지 않아 디스크 목록이 최신이 아닙니다.','pool.agentHint':'storage_pool_agent.py 를 실행하는 systemd 타이머를 확인하세요.','pool.intentStuck':'호스트 에이전트가 이 요청을 처리하지 않고 있습니다.','pool.alertsOff':'디스크 고장 알림이 설정되지 않았습니다.','pool.alertsOffHint':'설정 > 계정 보안 > 알림에서 webhook을 켜면 디스크가 고장나는 즉시 알림을 받습니다.',
  'pool.eligible':'사용 가능','pool.ineligible':'사용 불가','pool.reason.system':'시스템 디스크','pool.reason.claimed':'다른 풀에서 사용 중','pool.reason.inUse':'마운트되어 있음','pool.reason.free':'비어 있음',
  'pool.attach':'내 드라이브에 붙이기','pool.detach':'붙이기 해제',
  'pool.grow':'용량 확장','pool.growTitle':'디스크를 추가해 용량 늘리기',
  'pool.growHint':'디스크를 추가하면 배열을 다시 배치합니다. 몇 시간이 걸릴 수 있고 중간에 되돌릴 수 없습니다.',
  'pool.growPick':'추가할 디스크','pool.growPreview':'결과 미리보기','pool.growApply':'확장 시작',
  'pool.growBefore':'현재 용량','pool.growAfter':'확장 후','pool.growGain':'늘어나는 용량',
  'pool.growQueued':'확장을 요청했습니다. 재배치가 진행되는 동안 계속 사용할 수 있습니다.',
  'pool.growUnsupported':'이 RAID 종류는 확장할 수 없습니다.',
  'pool.growNoGain':'추가하려는 디스크가 작아서 용량이 늘지 않습니다. 더 큰 디스크를 쓰세요.',
  'pool.growDegradedWarn':'디스크가 하나 빠진 상태에서는 확장할 수 없습니다. 먼저 교체하세요.',
  'pool.spareTitle':'예비 디스크 추가','pool.spareHint':'평소에는 쉬고 있다가 디스크가 고장나면 자동으로 투입됩니다.',
  'pool.spareNotRedundant':'이 RAID 종류는 복구를 못 하므로 예비 디스크가 의미 없습니다.',
  'pool.reshaping':'재배치 중 {0}%',
  'pool.attachTitle':'풀을 데이타 저장소로 사용','pool.attachPath':'폴더 경로',
  'pool.attachPathHint':'팀 폴더가 들어갈 이름입니다. 비워두면 풀 이름을 사용합니다.',
  'pool.attachQueued':'붙이기를 요찭했습니다. 곧 반여됩니다.',
  'pool.detachQueued':'붙이기 해제를 요찭했습니다.',
  'pool.detachTitle':'풀 붙이기 해제','pool.detachWarn':'연결을 해제하면 이 풀의 파일을 더 이상 읽지 못합니다. 데이타는 삭제되지 않습니다.',
  'pool.attach.detached':'붙여지지 않음','pool.attach.attaching':'붙이는 중...',
  'pool.attach.visible':'사용 중','pool.attach.awaiting-restart':'재시작 필요','pool.attach.failed':'붙이기 실패',
  'pool.restartNeeded':'풀이 마운트됐지만 새 경로는 실행 중인 서비스에 보이지 않습니다. 아래 명령으로 재생성하세요.',
  'pool.restartCmd':'호스트에서 상태 폴더를 다시 연결하려면 아래를 실행하십시오',
  'pool.attachedFolders':'팀 폴더 {0}개','pool.detachBlocked':'팀 폴더가 남아 있어 해제할 수 없습니다.',
  'pool.storageTarget':'저장 위치','pool.storageTargetMain':'기본 디스크',
  'pool.storageTargetHint':'팀 폴더를 어떤 저장소에 만들지 선택합니다.',
  'pool.scrub':'정합성 검사','pool.replace':'디스크 교체','pool.delete':'삭제',
  'pool.wizardTitle':'저장소 풀 만들기','pool.name':'풀 이름','pool.nameHint':'영문 소문자, 숫자, - 와 _ 만 사용합니다.','pool.pickDisks':'사용할 디스크 선택','pool.levelLabel':'RAID 방식','pool.filesystem':'파일 시스템','pool.confirmCreate':'이 구성으로 만들기',
  'pool.needMore':n=>`디스크 ${n}개를 더 선택하세요`,'pool.needEven':'RAID 10은 디스크 개수가 짝수여야 합니다.','pool.needTwoDisks':'사용 가능한 디스크가 2개 이상 필요합니다.',
  'pool.usableBig':v=>`실제 사용 가능 용량 ${v}`,'pool.rawTotal':v=>`전체 디스크 용량 ${v}`,'pool.redundancyCost':v=>`이중화에 사용 ${v}`,'pool.wastedWarn':v=>`디스크 크기가 달라 ${v} 를 쓸 수 없습니다`,'pool.survives':n=>`디스크 ${n}개가 고장나도 데이터가 유지됩니다`,'pool.noRedundancyWarn':'디스크 1개만 고장나도 전체 데이터가 사라집니다.',
  'pool.createQueued':'풀 생성을 요청했습니다. 호스트 에이전트가 곧 처리합니다.','pool.scrubQueued':'정합성 검사를 요청했습니다.','pool.rebuildQueued':'디스크 교체를 요청했습니다.','pool.deleteQueued':'풀 삭제를 요청했습니다.',
  'pool.replaceTitle':n=>`${n} 디스크 교체`,'pool.failMember':'교체할 디스크','pool.markFailedFirst':'먼저 고장으로 표시하고 배열에서 제거','pool.newDisk':'새 디스크','pool.noFreeDisk':'사용 가능한 디스크가 없습니다','pool.rebuildHint':'새 디스크를 넣으면 자동으로 재구성이 시작됩니다. 재구성 중에도 계속 사용할 수 있습니다.','pool.startRebuild':'재구성 시작',
  'pool.deleteTitle':n=>`${n} 삭제`,'pool.deleteWarn':(n,v)=>`${n} 의 데이터 ${v} 가 모두 사라집니다. 되돌릴 수 없습니다.`,'pool.typeName':n=>`확인을 위해 "${n}" 을 입력하세요`,'pool.wipeMembers':'디스크의 RAID 서명까지 지우기','pool.confirmDelete':'영구 삭제',
  'pool.error.storage-pool-invalid-name':'풀 이름을 확인하세요.','pool.error.storage-pool-unknown-level':'지원하지 않는 RAID 방식입니다.','pool.error.storage-pool-too-few-devices':'이 방식에는 디스크가 더 필요합니다.','pool.error.storage-pool-odd-members':'RAID 10은 짝수 개의 디스크가 필요합니다.','pool.error.storage-pool-duplicate-device':'같은 디스크를 두 번 선택했습니다.','pool.error.storage-pool-unknown-device':'디스크 목록이 바뀌었습니다. 새로고침 후 다시 시도하세요.','pool.error.storage-pool-system-device':'시스템 디스크는 사용할 수 없습니다.','pool.error.storage-pool-device-in-use':'이미 사용 중인 디스크입니다.','pool.error.storage-pool-device-claimed':'다른 풀이 사용하는 디스크입니다.','pool.error.storage-pool-zero-size-device':'용량을 읽을 수 없는 디스크입니다.','pool.error.storage-pool-agent-unavailable':'호스트 에이전트가 아직 디스크 정보를 보고하지 않았습니다.','pool.error.storage-pool-agent-stale':'디스크 정보가 오래되었습니다. 호스트 에이전트를 확인하세요.','pool.error.storage-pool-confirmation-mismatch':'입력한 이름이 풀 이름과 다릅니다.','pool.error.storage-pool-not-ready':'풀이 아직 준비되지 않았습니다.','pool.error.storage-pool-not-found':'풀을 찾을 수 없습니다.','pool.error.storage-pool-device-required':'디스크를 선택하세요.','pool.error.storage-pool-unsupported-filesystem':'지원하지 않는 파일 시스템입니다.',
  'disk.integrityOk':'메타데이터 정상','disk.integrityFailed':'메타데이터 무결성 오류','disk.health':'저장소 상태','disk.health.ok':'정상','disk.health.warning':'경고','disk.health.critical':'위험','disk.health.unknown':'확인 필요','disk.backend':v=>`백엔드 ${v}`,'disk.healthReasons':n=>`원인 ${n}건`,'disk.inodes':v=>`inode ${v}%`,'disk.fsErrors':n=>`파일시스템 오류 ${n}건`,'smart.smart-media':v=>`미디어 오류 ${v}건`,'smart.smart-wear':v=>`수명 사용 ${v}%`,'smart.smart-unsafe':v=>`비정상 종료 ${v}회`,'monitor.storageHealth':'저장소 건강','monitor.storageHealthHint':'디스크·파일시스템 종합 판정','disk.kernelHealth':v=>`커널 관측 ${v}`,'disk.ioErrors':n=>`입출력 오류 ${n}건`,'disk.deviceState':v=>`장치 상태 ${v}`,'disk.observe':'디스크 상태 확인','disk.observed':n=>`디스크 ${n}개의 상태를 기록했습니다.`,'disk.observedNone':'기록할 디스크가 없습니다. 허용 목록(NAS_SMART_ALLOWLIST)을 확인하세요.','error.smart-device-not-allowlisted':'허용 목록에 없는 디스크입니다. NAS_SMART_ALLOWLIST를 확인하세요.','error.smart-device-unknown':'그런 디스크를 찾을 수 없습니다.','error.invalid-smart-dto':'디스크 관측 요청을 확인하세요.','error.smart-observer-source-required':'디스크 관측 출처가 올바르지 않습니다.','disk.title':'디스크','disk.subtitle':'설치된 디스크와 파일 시스템 사용량을 확인합니다.','disk.loading':'디스크 정보를 불러오는 중입니다.','disk.none':'디스크 정보를 읽을 수 없습니다.','disk.count':n=>`디스크 ${n}개`,'disk.noSmart':name=>`${name}을 켜면 디스크 건강 상태도 표시됩니다.`,'disk.spinning':'하드디스크','disk.solid':'SSD','disk.removable':'착탈식','disk.readOnly':'읽기 전용','disk.partitionCount':n=>`파티션 ${n}개`,'disk.traffic':(read,written)=>`읽기 ${read} · 쓰기 ${written}`,'disk.usageOf':(used,total)=>`${used} / ${total} 사용`,'disk.holdsData':'NAS 데이터 위치','disk.powerOn':h=>`가동 ${h}시간`,'disk.raidLevel':level=>`RAID ${String(level).replace(/^raid/,'')}`,'disk.raidMembers':(active,total)=>`디스크 ${active}/${total}`,'disk.raidResync':(action,percent)=>`${action} ${percent}%`,'disk.raidHealthy':'정상','disk.raidDegraded':'저하됨',
  'monitor.title':'시스템 상태','monitor.subtitle':'부하, 메모리, 저장소와 디스크 경고를 확인합니다.','monitor.load':'평균 부하','monitor.loadHint':n=>`코어 ${n}개`,'monitor.memory':'메모리','monitor.memoryFree':v=>`여유 ${v}`,'monitor.storage':'저장소 사용률','monitor.storageFree':v=>`여유 ${v}`,'monitor.uptime':'가동 시간','monitor.days':n=>`${n}일`,'monitor.hours':n=>`${n}시간`,'monitor.warning':'경고','monitor.healthy':'경고가 없습니다.','monitor.alertCount':n=>`경고 ${n}건`,'monitor.opsStatus':'운영 상태','monitor.ops.ok':'정상','monitor.ops.warning':'경고','monitor.ops.critical':'위험','monitor.opsHint':(age,channel)=>`최근 관측 ${age}초 전 · ${channel}`,'monitor.localJournal':'로컬 journal 알림','monitor.externalAlert':'외부 webhook 알림','monitor.activeSchedules':n=>`활성 예약 ${n}개`,'monitor.sqliteOk':'SQLite 정상','monitor.backup':'최근 백업','monitor.backupNone':'예약 없음','monitor.drill':'최근 복구 점검','monitor.drillNone':'기록 없음','monitor.services':'서비스','monitor.serviceSummary':(up,total,restarts)=>`${up}/${total} 실행 · 재시작 ${restarts}회`,'monitor.tls':'TLS 인증서','monitor.tlsDays':days=>`${days}일 남음`,'monitor.leases':'활성 작업','monitor.leaseCount':n=>`${n}건`,'monitor.opsAlert':'운영 경고','monitor.stale':'수집 지연','smart.smart-health':v=>`SMART 상태 ${v}`,'smart.smart-reallocated':v=>`재할당 섹터 ${v}`,'smart.smart-pending':v=>`대기 섹터 ${v}`,'smart.smart-temperature':v=>`온도 ${v}도`,'smart.smart-stale':()=>'보고가 오래되었습니다',
  'admin.purge':'완전 삭제','admin.purged':'계정을 완전히 삭제했습니다.','admin.purgeWarning':name=>`${name} 계정과 개인 폴더, 스냅샷이 모두 삭제됩니다. 되돌릴 수 없습니다.`,'admin.purgeConfirm':'확인을 위해 사용자 이름을 입력하세요','admin.purgeMismatch':'사용자 이름이 일치하지 않습니다.','error.self-purge-unsupported':'자신의 계정은 삭제할 수 없습니다.','error.last-active-admin':'마지막 관리자는 삭제할 수 없습니다.',
  'team.title':'공유 폴더','team.subtitle':'폴더를 만들어 그룹이나 사용자와 나눠 쓰세요.','team.newFolder':'폴더 만들기','team.empty':'공유 폴더가 없습니다.','team.folderCreated':'공유 폴더를 만들었습니다.','team.folderDeleted':'공유 폴더를 삭제했습니다.','team.share':'공유 설정','team.shareCount':n=>`공유 ${n}건`,'team.groups':'내 그룹','team.groupsSubtitle':'여러 사람에게 한 번에 권한을 주려면 그룹을 쓰세요.','team.newGroup':'그룹 만들기','team.groupsEmpty':'그룹이 없습니다.','team.confirmForce':'폴더에 파일이 남아 있습니다. 계속하면 내용까지 삭제됩니다.','team.deleteTitle':'공유 폴더 삭제','team.deleteEverything':'내용까지 삭제','team.deleteWarning':name=>`${name} 폴더를 삭제하면 공유받은 모든 사람이 접근할 수 없게 됩니다. 되돌릴 수 없습니다.`,'access.manage':'관리','error.folder-not-empty':'폴더가 비어 있지 않습니다.','error.folder-not-found':'폴더를 찾을 수 없습니다.','error.group-not-found':'그룹을 찾을 수 없습니다.','error.invalid-grant':'권한 값을 확인하세요.',
  'admin.title':'시스템 관리','admin.createUser':'사용자 생성','admin.users':'사용자와 할당량','admin.audit':'감사 로그','admin.exportCsv':'CSV 내보내기','admin.dashboard':'시스템 현황',
  'lang.ko':'한국어','lang.en':'English',
  'count.items':n=>`${n}개 항목`,'count.selected':n=>`${n}개 선택`,
 },
 en:{
  "search.indexTitle":"Content search in this storage area",
  "search.ocrSettings":"Scanned document search settings",
  "search.ocrLabel":"Recognize text in images and scanned PDFs",
  "search.ocrHint":"Processes existing and new files in this storage area on the NAS, without sending them to external AI. Turning this off immediately removes OCR text and source locations from search; embedded PDF text is extracted again.",
  "search.ocrLanguage":"Recognition language",
  "search.ocrSaved":"Recognition settings saved. Content search status shows progress.",
  "search.ocrScopeChanged":"The storage area changed. Close and reopen these settings.",
  "search.ocrPolicyChanged":"Another settings change was saved first. Reopen settings to review it.",
  "search.ocrKorean":"Korean",
  "search.ocrEnglish":"English",
  "search.ocrKoreanEnglish":"Korean + English",
  "search.ocrEnglishKorean":"English + Korean",
  "search.extractorUnavailable":"The document extraction service is unavailable.",
  "search.exclusions":"Unprocessed and partially processed files",
  "search.exclusionsLimit":"Shows up to 50 recent files.",
  "search.reason.failed":"Text extraction failed",
  "search.reason.ocr-extract-failed":"Text recognition failed",
  "search.reason.ocr-disabled":"Text recognition is off",
  "search.reason.document-encrypted":"Encrypted document",
  "search.reason.document-format-unsupported":"Text extraction is unsupported",
  "search.reason.document-invalid":"Invalid or damaged document content",
  "search.reason.extract-timeout":"Text processing timed out",
  "search.reason.extractor-unavailable":"Document extraction service unavailable",
  "search.reason.budget":"Processing limit reached",
  "search.reason.partial":"Only part of the content was processed",
  "search.state.ready":"Searchable",
  "search.state.queued":"Waiting for extraction",
  "search.state.pending":"Waiting for changes",
  "search.state.empty":"No extracted text",
  "search.state.failed":"Extraction failed",
  "search.state.too_large":"File size exceeded",
  "search.state.encrypted":"Encrypted",
  "search.state.unsupported":"Unsupported text format",
  "search.state.ocr_disabled":"Text recognition off",
  "search.pageLabel":"Page",
  "search.renderedPageLabel":"Rendered page",
  "search.imageFrameLabel":"Image frame",
  "search.sectionLabel":"Section",
  "search.paragraphLabel":"Paragraph",
  "search.indexUpdated":"Refresh content status",
  'advisor.title':'Security advisor','advisor.subtitle':'Finds risky settings across accounts, shares, and policy.','advisor.clean':'No risky settings found.','advisor.score':(score,critical,warning)=>`Score ${score}/100 · ${critical} critical · ${warning} warnings`,'advisor.severity.critical':'Critical','advisor.severity.warning':'Warning','advisor.severity.notice':'Notice','advisor.accountCount':n=>`${n} account${n===1?'':'s'}`,'advisor.itemCount':n=>`${n} item${n===1?'':'s'}`,'advisor.days':n=>`${n}+ days`,'advisor.code.default-password':'Accounts still on a forced password change','advisor.fix.default-password':'Reset those passwords under Users and quotas.','advisor.code.admin-without-2fa':'Administrators without two-factor','advisor.fix.admin-without-2fa':'Enroll an authenticator under Settings, Account security.','advisor.code.idle-admin':'Administrators that have not signed in','advisor.fix.idle-admin':'Demote or retire administrator accounts you no longer use.','advisor.code.too-many-admins':'A high share of accounts are administrators','advisor.fix.too-many-admins':'Keep the administrator role for accounts that need it.','advisor.code.guest-enabled':'Guest access is on','advisor.fix.guest-enabled':'Turn it on only when needed and keep Shared retention short.','advisor.code.default-secret':'The server signing key is the default','advisor.fix.default-secret':'Set NAS_SECRET to a long random value and restart.','advisor.code.weak-password-policy':'The password policy is weak','advisor.fix.weak-password-policy':'Keep NAS_PASSWORD_MIN_LENGTH at 8 or more.','advisor.code.no-password-expiry':'Passwords never expire','advisor.fix.no-password-expiry':'NAS_PASSWORD_MAX_AGE can force periodic changes.','advisor.code.trash-never-purged':'The trash is never emptied automatically','advisor.fix.trash-never-purged':'Set a trash retention window under Retention policy.','advisor.code.shares-without-expiry':'Share links without an expiry','advisor.fix.shares-without-expiry':'Give links an expiry or revoke the ones you finished with.','advisor.code.shares-without-password':'Share links without a password','advisor.fix.shares-without-password':'Add a password to links that carry sensitive files.','advisor.code.webdav-without-credentials':'WebDAV is on but unused','advisor.fix.webdav-without-credentials':'Turn WebDAV off under Features if you do not use it.','advisor.code.storage-pool-degraded':'A storage pool is degraded — replace the disk','advisor.code.storage-pool-failed':'A storage pool has failed','advisor.code.storage-pool-agent-not-running':'The host storage agent is not processing requests','advisor.code.backup-schedules-failing':'Backup schedules are failing','advisor.fix.backup-schedules-failing':'Open Backup and read the failure reason. For a remote target the credentials may have expired.','advisor.code.no-successful-backup':'No backup has ever succeeded','advisor.fix.no-successful-backup':'Check the target and force one successful run. Snapshots sit on the same disk and do not survive a disk failure.','advisor.code.backup-stale':'The last successful backup is old','advisor.fix.backup-stale':'Time has passed since the last success. Review the schedule and the target.','retention.title':'Retention','retention.subtitle':'Trash and older versions are cleaned up on this schedule.','retention.trashDays':'Keep trash (days)','retention.versionKeep':'Versions to keep','retention.versionDays':'Keep versions (days)','retention.runNow':'Run now','retention.confirmRun':'Delete old trash and versions now according to the policy? This cannot be undone.','retention.swept':(t2,v)=>`Cleaned ${t2} trash entries and ${v} versions.`,'retention.usage':(te,tb,ve,vb)=>`Trash ${te} · ${tb} / versions ${ve} · ${vb} (0 disables cleanup)`,
  'error.appliance-quota-exceeded':'The NAS is out of space. Remove some files and try again.','error.shared-quota-exceeded':'Shared has reached its global size limit. Remove files or ask an administrator to increase the limit.',
  'col.kind':'Kind','kind.folder':'Folder','kind.image':'Image','kind.video':'Video','kind.audio':'Audio','kind.document':'Document','kind.text':'Text','kind.code':'Code','kind.archive':'Archive','kind.other':'Other','expiry.in':v=>`deleted in ${v}`,'expiry.at':v=>`Deleted automatically at ${v}.`,'expiry.listAt':v=>`Scheduled deletion: ${v}`,'expiry.none':'No automatic deletion',
  'shared.retainLabel':'Auto-delete after','shared.retainHint':v=>`Uploads are deleted automatically after ${v}.`,
  'folder.limit':'Size limit','folder.limitGb':'Limit (GB, 0 for unlimited)','folder.limitHint':'The total this folder may hold. Zero means no limit until the disk fills.','folder.currentUsage':used=>`Currently using ${used}`,'folder.unlimitedUsage':used=>`${used} used · unlimited`,
  'guest.cta':'Shared storage','guest.title':'Shared storage','guest.subtitle':'Open the Shared archive without signing in. Uploads are deleted after the chosen time.','guest.confirmEnable':'Turn on public Shared storage? Anyone will be able to use Shared without a password.','guest.enabled':'Public Shared storage enabled.','guest.disabled':'Public Shared storage disabled.','error.guest-access-disabled':'Public Shared storage is switched off.','error.guest-scope-forbidden':'Shared storage may only use Shared.','duration.minutes':n=>`${n} min`,'duration.hours':n=>`${n} h`,'error.invalid-shared-ttl':'That retention time is outside the allowed range.','error.folder-quota-exceeded':'This shared folder is over its size limit.','error.invalid-folder-quota':'That folder size limit is not valid.',
  'upload.action.cancel':'Cancel',
  'download.starting':n=>`Downloading ${n} file${n===1?'':'s'}. Your browser must allow multiple downloads.`,'download.preparingFolder':'Preparing the folder as a ZIP file.','tip.downloadSelected':'Download selection',
  'density.label':'Row size','density.compact':'Compact','density.cozy':'Cozy','density.roomy':'Roomy','viewer.tabs':'View tabs','viewer.preview':'Preview','viewer.details':'Details','viewer.previous':'Previous item','viewer.next':'Next item','viewer.position':(n,total)=>`${n} / ${total}`,'detail.name':'Name','detail.location':'Location','detail.type':'Kind','detail.size':'Size','detail.modified':'Modified','detail.expires':'Auto-delete','detail.uploader':'Uploaded by','detail.guestUploader':'Guest','detail.unknownUploader':'Unknown (legacy file)','detail.favorite':'Favorite','detail.yes':'Yes',
  'upload.queue':'Transfers','upload.collapse':'Collapse','upload.expand':'Expand','upload.resumeAll':'Resume all','upload.clearFailed':'Delete failed','upload.failedShortcut':n=>`Manage ${n} failed upload${n===1?'':'s'}`,'upload.clearFailedConfirm':n=>`Delete ${n} failed upload${n===1?'':'s'} from the queue? Active uploads will stay.`,'upload.failedCleared':n=>`Deleted ${n} failed upload${n===1?'':'s'}.`,'upload.duplicateTitle':'Duplicate files found','upload.duplicateSummary':n=>`${n} item${n===1?'':'s'} already exist at the upload destination.`,'upload.duplicateHint':'Apply one action to all duplicate items.','upload.overwriteAll':'Overwrite all','upload.skipAll':'Skip all','upload.duplicateCancel':'Cancel upload','upload.duplicateMore':n=>`${n} more`,'upload.duplicateChecking':'Checking for duplicate files…','upload.duplicateFailed':'Could not check for duplicate files.','upload.overwriteFailed':'The existing files could not be handled, so the upload was cancelled.','upload.skipped':n=>`Skipped ${n} duplicate item${n===1?'':'s'}.`,'upload.summaryProgress':(done,total)=>`Uploading ${total} file${total===1?'':'s'} · ${done} complete`,'upload.summaryDone':n=>`${n} upload${n===1?'':'s'} complete`,'upload.summaryFailed':(done,total,failed)=>`Uploading ${done}/${total} · ${failed} failed`,'upload.mobileProgress':(remaining,total,pct)=>`${remaining} remaining · ${pct}%`,'upload.mobileDone':n=>`Uploads complete · ${n} · 100%`,
  'upload.speed':value=>`${value}/s`,'upload.speedWaiting':'Calculating speed','upload.waiting':'Waiting to transfer','upload.overallProgress':(percent,remaining)=>`Overall ${percent}% · ${remaining} file${remaining===1?'':'s'} remaining`,'upload.overallEta':value=>`About ${value} left overall`,'upload.eta':value=>`About ${value} left`,'upload.transferred':(sent,total)=>`${sent} / ${total}`,'upload.timeSeconds':n=>`${n}s`,'upload.timeMinutes':n=>`${n}m`,'upload.timeHours':(hours,minutes)=>minutes?`${hours}h ${minutes}m`:`${hours}h`,'upload.details':'Show individual files','upload.hideDetails':'Hide individual files',
  'upload.err.interrupted':'The transfer was interrupted. Retry checks what the server already holds.','upload.err.vaultLocked':'Select the same secure file again to resume this upload.',
  'upload.action.retry':'Retry','upload.err.noHandle':'The browser can no longer read this file. Add it again from the list.','upload.err.cleanupPending':'The server could not remove the temporary upload. Try Delete failed again in a moment.','upload.state.needsFile':'Needs retry','upload.state.cleanup':'Cleaning up on server',
  'error.upload-destination-busy':'An upload to the same name is still running. Try again in a moment.','error.idempotency-conflict':'That upload key was used for a different file. Pick the file again.',
  'trash.emptyAll':'Empty trash','trash.confirmEmpty':'Permanently delete everything in the trash? This cannot be undone.','trash.emptied':n=>`Permanently deleted ${n} item${n===1?'':'s'}.`,'trash.emptiedPartly':(ok,bad)=>`${ok} deleted, ${bad} failed`,

  'col.name':'Name','col.size':'Size','col.modified':'Modified','files.selectAll':'Select all','files.selectedCount':n=>`${n} selected`,'files.entryCount':n=>`${n} item${n===1?'':'s'}`,
  'upload.state.retrying':'Retrying','upload.state.fetching':'Fetching from iCloud','upload.err.icloud':'Downloading the original from iCloud. This can take a moment.','upload.err.icloudTimeout':'The iCloud original never arrived. Check Wi-Fi and try again.','upload.err.retrying':n=>`The server is still holding this chunk. Retrying (attempt ${n}).`,
  'search.advanced':'Advanced search','search.clear':'Clear','search.contentMatch':'Content',
  'feature.title':'Features','feature.subtitle':'Turn services on or off. Worker-backed features need their container running.','feature.loading':'Loading feature status.','feature.on':'On','feature.off':'Off','feature.needsWorker':'needs a worker container','feature.enabled':name=>`${name} enabled.`,'feature.disabled':name=>`${name} disabled.`,'feature.name.resumable_upload':'File upload','feature.name.media':'Photo and video gallery','feature.name.webdav':'WebDAV','feature.name.backup':'Backup','feature.name.restore':'Restore','feature.name.dedupe':'Deduplication','feature.name.smart_ingest':'Disk SMART ingest','feature.detail.resumable_upload':'Off hides the upload buttons and drag-and-drop.','feature.detail.media':'Photo and video previews plus gallery view','feature.detail.webdav':'Mount as a network drive from Windows or macOS','feature.detail.backup':'Run scheduled backups','feature.detail.restore':'Restore from a backup','feature.detail.dedupe':'Deduplicate archived files','feature.detail.smart_ingest':'Collect disk health warnings',
  'access.legend':'Each level includes the ones below it. Write covers reading; Manage covers writing and inviting.','access.hint.none':'No access.','access.hint.read':'Open and download only.','access.hint.write':'Read plus upload, rename and delete.','access.hint.manage':'Write plus inviting people and changing access.',
  'smart.smart-health':v=>`Self-test result: ${v}`,'smart.smart-reallocated':v=>`${v} reallocated sectors`,'smart.smart-pending':v=>`${v} pending sectors`,'smart.smart-temperature':v=>`${v} degrees`,'smart.smart-stale':v=>`Observation is stale (${new Date(v*1000).toLocaleString('en-US')})`,
  'trash.restore':'Restore','trash.purge':'Delete permanently','trash.restored':'Item restored.','trash.purged':'Item permanently deleted.','trash.confirmPurge':'Delete this item permanently? This cannot be undone.','trash.loading':'Loading the trash.','search.running':'Searching.','label.noName':'No name','label.noPath':'No path','label.unknown':'Unknown','label.unlimited':'Unlimited','action.open':'Open','action.retry':'Try again','share.expires':'Expires','share.hint':'Leave empty for no expiry. Anyone with the link can download the file.','share.password':'Password (optional)','share.maxDownloads':'Download limit (0 for unlimited)','share.protected':'Password protected','share.downloadsUsed':(used,total)=>`${used}/${total} downloads`,'share.create':'Create share link','share.stateRevoked':'Revoked link','share.stateUpload':'Accepting uploads','share.stateActive':'Shared','share.noExpiry':'No expiry','share.copy':'Copy link','share.copied':'Link copied to the clipboard.','share.revoked':'Share link revoked.','share.created':'Share link created.','gallery.loading':'Loading the gallery','gallery.preparing':'Preparing preview','gallery.previewFailed':'No preview can be generated for this media.','preview.loadingText':'Reading the file.','preview.converting':'Converting the document. Only the first open takes a moment.','preview.readingArchive':'Reading the archive listing.','preview.archiveEmpty':'This archive is empty.','preview.archiveCount':n=>`${n} entries`,'viewer.fullscreen':'Full screen','viewer.exitFullscreen':'Exit full screen','preview.disabled':'Document preview is turned off.','preview.backendDown':'The conversion service is unreachable. Download the file instead.','preview.timeout':'Conversion took too long. Download the file instead.','preview.unsupported':'This format cannot be previewed.','preview.tooLarge':'This file is too large to convert. Download it instead.','preview.cannotRender':'This file cannot be previewed.','preview.pdfUnavailable':'The PDF renderer failed to load. Download the file instead.','preview.pdfFailed':'This PDF could not be read. The file may be damaged.','preview.pdfLocked':'Password-protected PDFs cannot be previewed.','preview.pdfPage':(n,total)=>`Page ${n} of ${total}`,'viewer.zoomIn':'Zoom in','viewer.zoomOut':'Zoom out','viewer.zoomFit':'Fit to screen','preview.tooLargeText':size=>`Files larger than ${size} are not previewed. Download it instead.`,'preview.badResponse':'Could not read the preview response.','preview.badFailure':'Could not read the preview failure response.','preview.badUrl':'Could not read the preview URL.','preview.badCreate':'Could not read the preview creation response.','preview.badPoll':'Could not read the preview status URL.','preview.cancelled':'Preview generation was cancelled.','preview.timeout':'Preview generation timed out. Try again.','upload.err.badStatus':'The upload status response is not valid.','upload.err.badCreate':'Could not read the upload creation response.','upload.err.badComplete':'Could not read the upload completion response.','upload.err.badOffset':'The server upload offset is not valid.','upload.err.notComplete':'The server has not marked the upload complete.','upload.err.conflict':'The server offset keeps conflicting. Resume in a moment.','upload.err.noUrl':'This session has no upload URL and cannot resume. Start a new upload.','security.recoveryOnce':'Once you close this window the codes cannot be shown again.','totp.setupTitle':'Authenticator setup','totp.setupHint':'Open the link in your authenticator or enter the one-time secret. It is not shown again after you close this window.','totp.openApp':'Open in authenticator','totp.secret':'One-time secret','totp.copySecret':'Copy secret','totp.code':'Six-digit code','totp.verify':'Verify and enable','totp.secretCopied':'Secret copied.','totp.secretCopyFailed':'Could not copy the secret.','totp.activated':'Authenticator enabled.','notify.enable':'Use webhook notifications','notify.destinationEnv':'Environment variable holding the destination URL','notify.hint':'We store only the environment variable name configured on the server, never the URL or a secret.','notify.saved':'Notification settings saved.','notify.badEnv':'Enter a valid environment variable name.','notify.channel':'Delivery method','notify.channelWebhook':'Webhook','notify.channelPush':'Browser notifications','notify.pushHint':'Sends alerts to this browser, even with every shNAS tab closed.','notify.pushSubscribe':'Enable on this browser','notify.pushUnsubscribe':'Remove','notify.pushSubscribed':'This browser is registered.','notify.pushRemoved':'Registration removed.','notify.pushDenied':'The browser blocked notifications. Allow them in site settings.','notify.pushUnsupported':'This browser cannot receive push notifications.','notify.pushNotConfigured':'The server has no push key configured. Ask an administrator.','notify.pushDevices':n=>`${n} registered browser${n===1?'':'s'}`,'notify.pushNone':'No browser is registered yet.','notify.pushTest':'Send test','notify.pushTestQueued':'Test notification queued.','notify.usingPush':'browser notifications','notify.channelEmail':'Email','notify.emailTo':'Recipient address','notify.smtpHost':'SMTP server','notify.smtpPort':'Port','notify.smtpSecurity':'Encryption','notify.securityStarttls':'STARTTLS (usually 587)','notify.securityImplicit':'TLS (usually 465)','notify.smtpFrom':'Sender address','notify.smtpUsernameEnv':'Environment variable for the username','notify.smtpPasswordEnv':'Environment variable for the password','notify.emailHint':'Mail credentials are not stored. We keep only the environment variable names configured on the server, and the connection always verifies TLS certificates.','notify.badEmail':'Enter a valid email address.','notify.badHost':'Enter the SMTP server address.','notify.usingEmail':address=>`Alerting ${address} by email`,'admin.manage':'Manage','admin.noUsers':'No users.','admin.tempPassword':'Temporary password','admin.role':'Role','admin.quotaBytes':'Quota in bytes','admin.create':'Create','admin.userCreated':'User created.','admin.saveQuota':'Save quota','admin.quotaSaved':'Quota updated.','admin.state':'State','admin.changeState':'Change state','admin.stateChanged':'State changed.','admin.retire':'Retire account','admin.confirmRetire':'Retire this account and end all of its sessions?','audit.loading':'Loading the audit log.','audit.unknownAction':'No action recorded','view.dashboardRecent':'Dashboard recents','trash.loadFailed':m=>`Could not load the trash: ${m}`,'search.resultCount':n=>`${n} result${n===1?'':'s'}`,'search.loadFailed':m=>`Could not load search results: ${m}`,'share.loadFailed':m=>`Could not load share links: ${m}`,'share.createFailed':m=>`Could not create the share link: ${m}`,'share.linkIs':link=>`Link: ${link}`,'gallery.count':n=>`${n} media item${n===1?'':'s'}`,'gallery.loadFailed':m=>`Could not load the gallery: ${m}`,'preview.of':name=>`Preview of ${name}`,'preview.loadFailed':m=>`Could not load the preview: ${m}`,'files.loadFailed':m=>`Could not load the list: ${m}`,'view.recentCount':n=>`${n} recent`,'audit.count':n=>`${n} event${n===1?'':'s'}`,'audit.loadFailed':m=>`Could not load the audit log: ${m}`,'monitor.loadFailed':m=>`Could not load system status: ${m}`,
  'audit.login':'Signed in','audit.file.mkdir':'Folder created','audit.file.move':'File moved','audit.file.copy':'File copied','audit.file.rename':'Renamed','audit.file.metadata':'Tags or favorite changed','audit.trash.move':'Moved to trash','audit.trash.restore':'Restored from trash','audit.trash.purged':'Permanently deleted','audit.share.created':'Share link created','audit.share.revoked':'Share link revoked','audit.snapshot.created':'Snapshot created','audit.snapshot.restored':'Snapshot restored','audit.snapshot.deleted':'Snapshot deleted','audit.folder.created':'Shared folder created','audit.folder.deleted':'Shared folder deleted','audit.folder.grant':'Folder access changed','audit.group.created':'Group created','audit.group.deleted':'Group deleted','audit.security.recovery.used':'Recovery code used','audit.signup.requested':'Signup requested',
  'activity.title':'Recent activity','activity.subtitle':'Actions taken with this account.','activity.empty':'No activity yet.','activity.loading':'Loading activity.','audit.security.password.changed':'Password changed','audit.account.profile.updated':'Profile updated','audit.account.sessions.revoked':'All sessions revoked','audit.sessions.revoke':'Session revoked','audit.devices.revoke':'Device revoked','audit.security.totp.enabled':'Authenticator enabled','audit.security.recovery.regenerated':'Recovery codes regenerated',
  'tip.account':'My account','tip.accountOf':name=>`My account: ${name}`,'account.settings':'Account settings',
  'security.unnamed':'No identifier','security.expires':v=>`expires ${v}`,'security.revoked':'Revoked','security.revokeAction':'Revoke','security.confirmRevokeSession':'Revoke this session? That device will need to sign in again.','security.confirmRevokeDevice':'Revoke this device? Its sessions end as well.','error.badResponse':label=>`Could not read the ${label} response.`,'security.sessionsFailed':m=>`Could not load sessions: ${m}`,'security.devicesFailed':m=>`Could not load devices: ${m}`,'security.totpFailed':m=>`Could not load authenticator details: ${m}`,
  'profile.title':'My profile','profile.subtitle':'Your display name and contact details are stored on this account.','profile.displayName':'Display name','profile.email':'Email','profile.timezone':'Time zone','settings.memberSince':'Joined','settings.passwordAge':'Password changed','settings.signOutAll':'Sign out everywhere','confirm.signOutAll':'Revoke sessions on every device? This browser will need to sign in again.','toast.signedOutAll':'All sessions revoked.','error.invalid-profile':'That input contains characters we cannot store.','error.profile-too-long':'That input is too long.','error.invalid-email':'Check the email format.','error.invalid-timezone':'Pick a time zone from the list.',
  'select.needed':'Select items first.','confirm.trashMany':n=>`Move ${n} item${n===1?'':'s'} to the trash?`,'toast.partial':(ok,bad)=>`${ok} done, ${bad} failed`,'toast.deleting':'Deleting…','toast.trashedMany':'Moved the selected items to the trash.','tip.moveSelected':'Move selection',
  'picker.moveTitle':'Choose a destination','picker.copyTitle':'Choose a copy destination','picker.subtitle':n=>`Pick the destination folder for ${n} item${n===1?'':'s'}.`,'picker.breadcrumb':'Folder path','picker.folders':'Folder list','picker.loading':'Loading folders.','picker.empty':'No subfolders. You can drop items here.','picker.here':(root,path)=>`Destination: ${root}${path?'/'+path:''}`,'picker.confirm':'Put here',
  'menu.rename':'Rename','menu.move':'Move','menu.copy':'Copy','menu.favoriteOff':'Remove favorite','menu.favoriteOn':'Favorite','menu.tags':'Tags','menu.versions':'Version history','menu.share':'Share link','menu.download':'Download','menu.edit':'Edit','menu.extract':'Extract here','extract.running':'Extracting.','extract.done':n=>`Extracted ${n} item${n===1?'':'s'}.`,'error.invalid-archive':'That ZIP file cannot be read.','error.unsupported-archive':'Only ZIP files can be extracted.','error.invalid-archive-member':'The archive contains an unsafe path.','error.archive-encrypted':'Password protected archives cannot be extracted.','error.archive-too-large':'Extracting this would be too large.','error.archive-ratio-suspicious':'That archive is compressed abnormally.','error.archive-too-many-entries':'That archive holds too many entries.','error.invalid-extract-dto':'Check the extract request.','error.office-disabled':'Document editing is turned off.','error.invalid-office-dto':'Check the editing request.','error.office-unreachable':'The editing service is unreachable.','error.office-store-failed':'The edited document could not be saved.','error.office-result-too-large':'The edited document is too large.','menu.trash':'Move to trash','prompt.moveTo':'Move to folder','prompt.copyTo':'Copy to folder','prompt.tags':'Tags (comma separated)','prompt.newFolder':'New folder','prompt.value':'Value','action.confirm':'Confirm','toast.done':'Done.','toast.metadataSaved':'Metadata saved.','toast.trashed':'Moved to trash.','confirm.trash':'Move this item to the trash? You can restore it or delete it permanently later.','version.retained':'Retained from a sync replacement. Programs that already had this file open may still save changes to it. Automatic cleanup is disabled.','version.retainedSize':'Size when retained','version.title':'Version history','version.loading':'Loading versions.','version.none':'No earlier versions are stored.','version.restore':'Restore this version','version.confirm':'Restore the current file to the selected version?','version.restored':'Restored the earlier version.','version.count':n=>`${n} version${n===1?'':'s'}`,'version.loadFailed':m=>`Could not load version history: ${m}`,
  'upload.state.queued':'Queued','upload.state.uploading':'Uploading','upload.state.paused':'Paused','upload.state.offline':'Waiting for network','upload.state.failed':'Failed','upload.state.done':'Done','upload.state.pending':'Confirm result','upload.state.verifying':'Confirming','upload.state.resumable':'Ready to resume','upload.state.mismatch':'Mismatch','upload.state.expired':'Expired','upload.state.revoked':'Cancelled','upload.action.pause':'Pause','upload.action.check':'Check status','upload.action.resume':'Resume','upload.err.offline':'Reconnect, then resume.','upload.err.network':'Network error. Reconnect, then resume.','upload.err.incomplete':'The server has not received the whole file yet.','upload.err.expired':'The upload session expired. Start a new upload.','upload.err.revoked':'The upload session was cancelled. Start a new upload.','upload.err.publishing':'The server is publishing the file. Use Check status to confirm.','upload.err.checkResult':'Check the publish result on the server.','upload.err.finalizeTimeout':'Finalization timed out. Use Check status to confirm the result.','upload.err.mismatch':'The selected file differs from the upload being resumed.','upload.progress':name=>`Upload progress for ${name}`,
  'page.calendar':'Calendar','page.contacts':'Contacts','calendar.subtitle':'Manage events and sync them with any CalDAV client.','calendar.collection':'Calendar','calendar.today':'Today','calendar.previous':'Previous month','calendar.next':'Next month','calendar.newEvent':'New event','calendar.editEvent':'Edit event','calendar.loading':'Loading events.','calendar.emptyTitle':'No events in this range.','calendar.emptyBody':'Create an event or pick another range.','calendar.saved':'Event saved.','calendar.deleted':'Event deleted.','calendar.confirmDelete':'Delete this event?','calendar.allDay':'All day','calendar.invalidRange':'End time must not precede the start time.','contacts.subtitle':'Manage contacts and sync them with any CardDAV client.','contacts.collection':'Address book','contacts.search':'Search contacts','contacts.searchPlaceholder':'Name, email, phone','contacts.newContact':'New contact','contacts.editContact':'Edit contact','contacts.loading':'Loading contacts.','contacts.emptyTitle':'No contacts yet.','contacts.emptyBody':'Add a contact to start your address book.','contacts.saved':'Contact saved.','contacts.deleted':'Contact deleted.','contacts.confirmDelete':'Delete this contact?','calendar.agenda':'Event list','field.title':'Title','field.start':'Start','field.end':'End','field.location':'Location','field.description':'Description','field.fullName':'Full name','field.email':'Email','field.phone':'Phone','field.organization':'Organization','field.note':'Note','calendar.count':n=>`${n} events`,
  'contacts.count':n=>`${n} contacts`,
  'page.files':'Files','page.search':'Search','page.trash':'Trash','page.security':'Security','page.admin':'Admin',
  'nav.main':'Main menu','nav.mobile':'Mobile menu',
  'search.inFolder':'Search this folder','search.files':'Search files',
  'tip.menu':'Open menu','tip.menuClose':'Close menu','tip.gallery':'Gallery view','tip.gridView':'Grid view','tip.listView':'List view','tip.settings':'Settings',
  'tip.dashboard':'Dashboard','tip.recent':'Recent','tip.favorites':'Favorites','tip.duplicates':'Find duplicates','tip.moreTools':'More tools','nav.home':'shNAS home','nav.breadcrumb':'Breadcrumb','tip.newFolder':'New folder','dup.title':'Duplicate files','dup.scanning':'Scanning for duplicates.','dup.none':'No duplicates found.','dup.summary':(groups,bytes)=>`${groups} group${groups===1?'':'s'} · ${bytes} reclaimable`,'dup.copies':n=>`${n} copies`,'dup.reclaim':bytes=>`saves ${bytes}`,'dup.keepOldest':'Keep the oldest only','dup.confirm':n=>`Move ${n} copies to the trash? The oldest file stays.`,'dup.removed':n=>`Moved ${n} to the trash.`,
  'tip.upload':'Upload files','tip.uploadMedia':'Upload photos or video','tip.uploadFolder':'Upload a folder','tip.sortAsc':'Sort A to Z','tip.sortDesc':'Sort Z to A',
  'tip.deleteSelected':'Delete selected','tip.theme':'Color mode','tip.refresh':'Refresh','tip.capacity':'Storage capacity','scope.label':'Storage scope','scope.readOnly':'Read only','tip.more':'More actions',
  'action.upload':'Upload','action.logout':'Sign out','action.save':'Save','action.cancel':'Cancel','action.close':'Close',
 'theme.system':'System','theme.light':'Light','theme.dark':'Dark',
  'quota.calculating':'Calculating usage.','quota.used':v=>`${v} used`,'quota.free':v=>`${v} free`,'quota.sharedPolicy':'Shared: global quota','quota.sharedUnlimitedPolicy':'Shared: no global quota','quota.homePolicy':'Home: personal quota','quota.homeUnlimitedPolicy':'Home: no quota','quota.teamPolicy':'Shared folder: folder quota','quota.teamUnlimitedPolicy':'Shared folder: no quota',
  'stat.items':'Items','stat.folders':'Folders','stat.selected':'Selected',
  'nav.skipToContent':'Skip to content','settings.title':'Settings','settings.language':'Language','settings.theme':'Color mode','settings.customTheme':'Custom theme','settings.customThemeHint':'Changes the screen composition and atmosphere separately from color mode.','customTheme.default':'shNAS default','customTheme.persona4':'Persona 4 / TV World','customTheme.saved':'Custom theme applied.','settings.system':'Follow system',
  'settings.saved':'Settings saved.',
  'toast.signedOut':'Signed out.','toast.passwordChanged':'Password changed. Please sign in again.','password.requirement':(n,c)=>`Use at least ${n} characters mixing ${c} of upper case, lower case, digits, or symbols.`,'error.password-too-short':'That password is too short. Use at least 8 characters.','error.password-too-simple':'Mix at least two kinds, for example letters and digits.','error.password-too-common':'That password is too common.','error.password-contains-username':'It cannot contain your username.','toast.uploadDisabled':'Uploads are not available on this server.',
  'item.open':name=>`Open ${name}`,'item.select':name=>`Select ${name}`,'item.menu':name=>`More actions for ${name}`,
  'item.folder':'Folder',
  'login.title':'File vault','login.subtitle':'Keep your personal files safe.','login.remember':'Keep me signed in on this browser','login.rememberHint':'Keep this session after the browser closes, until the server session expires.',
  'field.username':'Username','field.password':'Password','field.currentPassword':'Current password','field.newPassword':'New password',
  'field.totp':'Authenticator code','field.recovery':'Or recovery code','field.query':'Query','field.tags':'Tags','field.scope':'Scope',
  'twofa.legend':'Two-factor authentication','twofa.hint':'Enter the six-digit code from your authenticator app.','twofa.authenticatorPrompt':'Enter the six-digit code from your authenticator app.','twofa.recoveryPrompt':'Enter one recovery code. A used code cannot be used again.','twofa.useRecovery':'Can’t use your authenticator? Use a recovery code','twofa.useAuthenticator':'Use authenticator code instead','twofa.invalid':'That authentication code is not valid. Check it and try again.',
  'bootstrap.hint':'(required for first admin setup)','action.login':'Sign in','action.continue':'Continue securely',
  'password.title':'Change password','password.subtitle':'This account needs a new password before you can continue.',
  'notice.offline':'You are offline. Check your connection and try again.',
  'files.heading':'Items','files.loading':'Loading','files.emptyTitle':'Nothing here yet.','files.emptyBody':'Upload a file or create a folder to get started.','files.emptyReadOnly':'This folder is read only.',
  'trash.subtitle':'Restore deleted items or remove them permanently.','trash.emptyTitle':'Trash is empty.','trash.emptyBody':'Deleted items can be restored from here.',
  'search.favoritesOnly':'Favorites only','search.emptyTitle':'No results.','search.emptyBody':'Try a different query or tag.','action.search':'Search',
  'security.title':'Account security','security.subtitle':'Review two-factor authentication, recovery codes, and sign-in devices.',
  'security.totp':'Authenticator app','security.loading':'Loading status.','security.totpSetup':'Set up TOTP','security.totpResume':'Open enrollment again','security.totpDisable':'Disable two-factor',
  'security.recovery':'Recovery codes','security.recoveryHint':'Codes are shown once. Store them somewhere safe.','security.newRecovery':'Generate new codes',
  'security.notifications':'Notifications','security.notificationsUnknown':'The server cannot report the current setting.','security.notificationSettings':'Notification settings',
  'security.sessions':'Sign-in sessions','security.sessionsHint':'Review active sessions and revoke the ones you no longer use.','security.sessionsEmpty':'No sessions.',
  'security.devices':'Registered devices','security.devicesHint':'Review registered devices and revoke the ones you no longer use.','security.devicesEmpty':'No registered devices.',
  'error.quota-exceeded':'Not enough quota. Remove files or ask an administrator for more space.',
  'error.last-active-admin':'The last active administrator cannot be disabled or retired.',
  'error.invalid-destination':'A folder cannot be moved or copied into itself or its own subfolder.',
  'error.invalid-credentials':'Check your username and password.',
  'error.two-factor-required':'Enter an authenticator code or a recovery code.',
  'error.invalid-totp':'Check the authenticator code.',
  'error.two-factor-unavailable':'Two-factor authentication cannot be verified right now. Contact an administrator.',
  'error.authentication-required':'Please sign in.',
  'error.csrf-invalid':'The security check expired. Sign in again.',
  'error.generic':'The request could not be completed.','error.internal-error':'A server error occurred. Please try again shortly.','error.operation-failed':'The operation could not be completed. Please try again shortly.','error.network-request-failed':'Check your network connection and try again.','error.inter-error':'A server error occurred. Please try again shortly.',
  'page.settings':'Settings','settings.subtitle':'Language and color mode are stored in this browser only.','sync.title':'Desktop sync','sync.subtitle':'Sync a folder with shNAS from Windows, macOS or Linux.','sync.download':'Download sync tool',
  'settings.account':'Account','settings.signedInAs':'Signed in as','settings.role':'Role','settings.quota':'Quota',
  'settings.changePassword':'Change password','settings.storage':'Storage','settings.storageMine':'My storage','settings.storageAppliance':'Storage (appliance)','settings.diskTotal':'Total','settings.diskFree':'Free','settings.policy':'Policy',
  'role.admin':'Administrator','role.user':'User','policy.quota':'Per-user quota','policy.unmetered':'Shared storage, no quota','policy.appliance':'NAS capacity',
  'signup.cta':'Create an account','signup.title':'Request an account','signup.subtitle':'You can sign in once an administrator approves.',
  'signup.submit':'Send request','signup.backToLogin':'Back to sign in','field.confirmPassword':'Confirm password',
  'signup.mismatch':'Passwords do not match.','signup.tooShort':'Use at least 8 characters.',
  'signup.submitted':'Request sent. You can sign in after an administrator approves it.',
  'reset.cta':'Forgot your password?','reset.title':'Request a password reset','reset.subtitle':'You will receive a reset code once an administrator approves.',
  'reset.reason':'Reason (optional)','reset.submit':'Send request','reset.haveToken':'I have a reset code',
  'reset.submitted':'Request sent. You will receive a reset code once an administrator approves.',
  'reset.redeemTitle':'Set a new password','reset.redeemSubtitle':'Enter the reset code an administrator gave you.',
  'reset.token':'Reset code','reset.newPassword':'New password','reset.redeemSubmit':'Change password',
  'reset.done':'Password changed. Sign in with the new one.',
  'admin.passwordResets':'Password reset requests','admin.passwordResetsEmpty':'No pending reset requests.',
  'admin.resetApproved':'Approved','admin.resetApprovedWaiting':'Code issued, expires',
  'admin.resetApprovedToast':'Reset approved.','admin.resetRejectedToast':'Reset request rejected.',
  'admin.resetTokenTitle':'Reset code','admin.resetTokenHint':'Give this code to {user} over a channel you trust. It is not shown again.',
  'admin.resetTokenCopy':'Copy code','admin.resetTokenCopied':'Code copied.','admin.resetTokenCopyManual':'Copy it manually.',
  'error.invalid-reset-dto':'Check the details you entered.','error.invalid-reset-token':'That reset code is not valid or has expired.',
  'error.reset-request-not-found':'That request no longer exists.','error.reset-request-not-pending':'That request was already decided.',
  'error.too-many-pending-resets':'Too many reset requests are waiting.',
  'error.backup-rclone-binary-missing':'The server image has no rclone. Ask an administrator to update the image.',
  'error.backup-rclone-config-missing':'Cloud backup credentials are not configured. Reconnect the backup target.',
  'error.backup-rclone-unavailable':'rclone did not respond. Check the backup target configuration.',
  'error.signup-already-requested':'A request with that name is already waiting.',
  'error.invalid-signup-dto':'Check the request details.','error.too-many-requests':'Too many requests. Try again later.',
  'error.signup-not-found':'That request no longer exists.','error.username-exists':'That username is already taken.',
  'admin.signups':'Account requests','dash.used':'Storage used','dash.free':'Storage free','dash.users':'Users','admin.signupsEmpty':'No pending requests.',
  'admin.approve':'Approve','admin.reject':'Reject','admin.signupApproved':'Account approved.','admin.signupRejected':'Request rejected.',
  'admin.requestedAt':'Requested',
  'admin.groups':'Groups','admin.newGroup':'New group','admin.groupsEmpty':'No groups yet.','admin.groupCreated':'Group created.','admin.groupDeleted':'Group deleted.',
  'admin.folders':'Team folders','admin.newFolder':'New folder','admin.foldersEmpty':'No team folders yet.','admin.folderCreated':'Team folder created.',
  'admin.members':'Members','admin.access':'Access','admin.add':'Add','admin.remove':'Remove','admin.delete':'Delete','admin.name':'Name',
  'admin.group':'Group','admin.user':'User',
  'admin.memberCount':n=>`${n} member${n===1?'':'s'}`,'admin.grantCount':n=>`${n} grant${n===1?'':'s'}`,
  'access.none':'None','access.read':'Read','access.write':'Write','access.manage':'Manage',
  'error.group-exists':'A group with that name already exists.','error.folder-exists':'A folder with that name already exists.',
  'error.invalid-group-name':'Use up to 64 characters starting with a letter or digit.','error.forbidden':'You do not have permission.',
  'snapshot.title':'Snapshots','snapshot.subtitle':'Capture the current folder state on the same NAS for fast rollback. This is not protection against disk failure.','snapshot.healthFallback':'This storage uses the application-hardlink fallback. Native point-in-time snapshots are not guaranteed during concurrent writes; integrity checks fail closed during snapshot and restore.','snapshot.healthLegacy':n=>`${n} legacy snapshot${n===1?'':'s'} lack file hashes or directory metadata, so integrity verification is limited.`,'snapshot.healthCritical':'A snapshot catalog or manifest problem was detected.','snapshot.sharedAdminOnly':'Full Shared snapshots and restores are available to administrators only.','snapshot.create':'New snapshot','snapshot.empty':'No snapshots yet.','snapshot.restore':'Restore all','snapshot.verify':'Verify integrity','snapshot.partialRestore':'Restore file/folder','snapshot.restorePath':'Path to restore','snapshot.restorePathHint':'Enter a path inside the snapshot, e.g. Documents/report.docx','snapshot.confirmPartialRestore':'This replaces the current file or folder at that path with the snapshot version. The current item is retained as a version or rollback snapshot. Continue?','snapshot.created':'Snapshot created.','snapshot.restored':'Restored from snapshot.','snapshot.pathRestored':'Selected file or folder restored.','snapshot.verifiedOk':'Snapshot integrity is OK.','snapshot.verifiedLegacy':'This is a legacy snapshot without complete file-hash or directory metadata, so integrity can only be checked partially.','snapshot.verifiedCorrupt':'Snapshot corruption was detected. Restore is blocked.','snapshot.deleted':'Snapshot deleted.','snapshot.files':n=>`${n} file${n===1?'':'s'}`,'snapshot.confirmRestore':'This rolls the current contents back to the snapshot. The state just before the restore is kept as a new snapshot. Continue?','error.snapshot-limit-reached':'Snapshot limit reached. Delete an older snapshot first.','error.snapshot-not-found':'That snapshot no longer exists.','error.invalid-snapshot-label':'Use 1 to 80 characters without slashes.','error.invalid-snapshot-dto':'Check the snapshot request.','error.snapshot-too-large':'That folder is too large to snapshot.','error.snapshot-integrity-failed':'Snapshot corruption was detected, so restore was stopped.','error.snapshot-manifest-invalid':'Snapshot integrity metadata is missing or invalid.','error.snapshot-path-not-found':'That file or folder was not found in the snapshot.','error.invalid-snapshot-path':'Check the restore path.','error.snapshot-restore-conflict':'A file changed during restore. Review the conflict and try again.','error.snapshot-restore-in-progress':'Another snapshot restore is already running for this vault. Try again after it completes.','error.snapshot-restore-journal-invalid':'An interrupted snapshot restore journal is damaged. New restores are blocked for safety.','error.snapshot-restore-journal-incomplete':'The interrupted restore cannot be resumed automatically.','error.snapshot-restore-live-integrity-failed':'Integrity verification failed after restore.','error.snapshot-staging-integrity-failed':'Restore staging verification failed.','snapshot.schedule':'Automatic snapshots','snapshot.scheduleEdit':'Edit schedule','snapshot.scheduleEnabled':'Schedule enabled','snapshot.scheduleSaved':'Schedule saved.','snapshot.scheduleDeleted':'Schedule deleted.','snapshot.nextRun':when=>`Next run ${when}`,'backup.state.skipped':'skipped','error.invalid-snapshot-interval':'The interval must be at least one hour.','error.invalid-snapshot-keep':'Keep between 1 and 20 snapshots.','error.snapshot-schedule-limit':'Schedule limit reached.','error.snapshot-schedule-not-found':'That schedule no longer exists.',
  'totp.unavailable':'Authenticator setup is unavailable on this server.','totp.enabled':'Authenticator app is active.','totp.pending':'Authenticator enrollment needs confirmation.','totp.disabled':'No authenticator app configured.','notify.using':name=>`Using webhook environment variable ${name}`,'notify.off':'Notifications are off.','notify.unavailable':'Could not load notification settings.',
  'backup.title':'Backup schedules','backup.subtitle':'Back up on a fixed interval and keep only the newest copies.','backup.create':'Add schedule','backup.empty':'No schedules yet.','backup.created':'Schedule added.','backup.deleted':'Schedule deleted.','backup.target':'Target','backup.targetHint':'Use disk:/backups for a mounted disk or an https:// object-storage URL. The path must be mounted in the backup container.','backup.scope':'Scope','backup.interval':'Interval','backup.keepLabel':'Copies to keep','backup.hourly':'Every hour','backup.daily':'Daily','backup.weekly':'Weekly','backup.monthly':'Monthly','backup.everyHours':n=>`Every ${n} hours`,'backup.keep':n=>`keep ${n}`,'backup.never':'Never run','backup.last':(state,when)=>`Last ${state} · ${when}`,'backup.pause':'Pause','backup.resume':'Resume','backup.state.succeeded':'succeeded','backup.state.failed':'failed','backup.state.queued':'queued','backup.state.running':'running','backup.state.source-owner-purged':'source account deleted','error.invalid-backup-interval':'The interval must be at least one hour.','error.invalid-backup-retention':'Keep between 1 and 365 copies.','error.invalid-backup-target':'Check the target path.','error.invalid-backup-scope':'Check the scope.','error.backup-schedule-limit':'Schedule limit reached.','error.backup-schedule-not-found':'That schedule no longer exists.','error.backup-source-owner-unavailable':'The source account was deleted or disabled, so this schedule cannot be resumed.','error.invalid-backup-dto':'Check the schedule request.',
  'drag.moved':n=>`Moved ${n} item${n===1?'':'s'}.`,'drop.title':'Drop to upload','drop.hint':'Folders keep their structure.','error.invalid-archive-selection':'Check the selected items.','error.archive-entry-missing':'A selected item no longer exists.','error.archive-too-large':'The selection is too large.','error.archive-too-many-entries':'Too many items selected.','error.invalid-archive-dto':'Check the download request.','error.invalid-upload-destination':'Check the upload location.','error.invalid-upload-conflicts-dto':'Check the duplicate-check request.','error.upload-conflicts-too-many':'Too many files were selected.',
  'pool.title':'Storage pools','pool.subtitle':'Combine disks for more capacity or to survive a disk failure.','pool.loading':'Checking pools...','pool.create':'Create pool','pool.none':'No storage pools yet.','pool.noneHint':'With two or more disks you can build a redundant pool.',
  'pool.level.raid0':'RAID 0 · speed','pool.level.raid1':'RAID 1 · mirror','pool.level.raid5':'RAID 5 · one disk spare','pool.level.raid6':'RAID 6 · two disks spare','pool.level.raid10':'RAID 10 · mirror + stripe','pool.level.linear':'Linear · concatenation',
  'pool.state.planned':'Planned','pool.state.creating':'Creating','pool.state.active':'Healthy','pool.state.degraded':'Degraded','pool.state.failed':'Failed','pool.state.removed':'Removed',
  'pool.role.active':'In use','pool.role.spare':'Spare','pool.role.failed':'Failed',
  'pool.op.create':'Create pool','pool.op.add-spare':'Add disk','pool.op.fail-device':'Mark failed','pool.op.remove-device':'Remove disk','pool.op.scrub':'Scrub','pool.op.delete':'Delete pool',
  'pool.intent.pending':'Queued','pool.intent.running':'Running','pool.intent.succeeded':'Done','pool.intent.failed':'Failed','pool.intent.rejected':'Rejected',
  'pool.memberCount':n=>`${n} disks`,'pool.usable':v=>`${v} usable`,'pool.tolerates':n=>`survives ${n} disk failure(s)`,'pool.noRedundancy':'No redundancy','pool.failedMembers':n=>`${n} failed disk(s) — replace now`,'pool.spareStandby':n=>`${n} spare disk(s) on standby`,'pool.rebuilding':'Rebuilding onto the hot spare — no action needed','pool.needsDisk':'Redundancy is reduced. Install a replacement disk.','pool.syncing':(what,pct)=>pct===null?what:`${what} ${pct.toFixed(1)}%`,'pool.sync.resync':'Initial sync running — redundancy applies once it finishes','pool.sync.recovery':'Rebuilding data','pool.sync.reshape':'Expanding capacity','pool.sync.check':'Consistency check running',
  'pool.poolCount':n=>`${n} pool(s)`,'pool.eligibleCount':n=>`${n} disk(s) available`,'pool.agentAge':s=>`checked ${s}s ago`,'pool.intentAge':s=>`requested ${s}s ago`,
  'pool.agentDown':'The host agent is not responding, so the disk list is out of date.','pool.agentHint':'Check the systemd timer that runs storage_pool_agent.py.','pool.intentStuck':'The host agent has not picked up this request.','pool.alertsOff':'Disk failure alerts are not configured.','pool.alertsOffHint':'Turn on a webhook under Settings > Account security > Notifications to be told the moment a disk fails.',
  'pool.eligible':'Available','pool.ineligible':'Unavailable','pool.reason.system':'System disk','pool.reason.claimed':'Used by another pool','pool.reason.inUse':'Mounted','pool.reason.free':'Empty',
  'pool.attach':'Attach to my drive','pool.detach':'Detach',
  'pool.grow':'Expand capacity','pool.growTitle':'Add disks to grow this pool',
  'pool.growHint':'Adding disks reshapes the array. This can run for hours and cannot be undone partway.',
  'pool.growPick':'Disks to add','pool.growPreview':'Preview result','pool.growApply':'Start expansion',
  'pool.growBefore':'Current capacity','pool.growAfter':'After expansion','pool.growGain':'Capacity gained',
  'pool.growQueued':'Expansion requested. The pool stays usable while it reshapes.',
  'pool.growUnsupported':'This RAID type cannot be expanded.',
  'pool.growNoGain':'The disk you picked is too small to add capacity. Use a larger one.',
  'pool.growDegradedWarn':'A pool missing a disk cannot be expanded. Replace it first.',
  'pool.spareTitle':'Add a hot spare','pool.spareHint':'It stays idle until a disk fails, then rebuilds automatically.',
  'pool.spareNotRedundant':'This RAID type cannot rebuild, so a spare would do nothing.',
  'pool.reshaping':'Reshaping {0}%',
  'pool.attachTitle':'Serve data from this pool','pool.attachPath':'Folder path',
  'pool.attachPathHint':'The name team folders will live under. Leave blank to use the pool name.',
  'pool.attachQueued':'Attach requested. This takes a moment.',
  'pool.detachQueued':'Detach requested.',
  'pool.detachTitle':'Detach pool','pool.detachWarn':'Detaching stops serving files from this pool. Nothing is deleted.',
  'pool.attach.detached':'Not attached','pool.attach.attaching':'Attaching...',
  'pool.attach.visible':'Serving data','pool.attach.awaiting-restart':'Restart required','pool.attach.failed':'Attach failed',
  'pool.restartNeeded':'The pool is mounted, but running services cannot see the new path yet. Recreate them with the command below.',
  'pool.restartCmd':'Run this on the host to pick up the mount',
  'pool.attachedFolders':'{0} team folders','pool.detachBlocked':'Team folders still live here, so it cannot be detached.',
  'pool.storageTarget':'Location','pool.storageTargetMain':'Main disk',
  'pool.storageTargetHint':'Choose which storage the team folder is created on.',
  'pool.scrub':'Scrub','pool.replace':'Replace disk','pool.delete':'Delete',
  'pool.wizardTitle':'Create a storage pool','pool.name':'Pool name','pool.nameHint':'Lowercase letters, digits, - and _ only.','pool.pickDisks':'Choose disks','pool.levelLabel':'RAID level','pool.filesystem':'Filesystem','pool.confirmCreate':'Create with this layout',
  'pool.needMore':n=>`Select ${n} more disk(s)`,'pool.needEven':'RAID 10 needs an even number of disks.','pool.needTwoDisks':'At least two available disks are required.',
  'pool.usableBig':v=>`${v} usable`,'pool.rawTotal':v=>`${v} raw across all disks`,'pool.redundancyCost':v=>`${v} spent on redundancy`,'pool.wastedWarn':v=>`${v} unreachable because the disks differ in size`,'pool.survives':n=>`Data survives ${n} disk failure(s)`,'pool.noRedundancyWarn':'A single disk failure loses everything.',
  'pool.createQueued':'Pool creation queued. The host agent will pick it up shortly.','pool.scrubQueued':'Scrub queued.','pool.rebuildQueued':'Disk replacement queued.','pool.deleteQueued':'Pool deletion queued.',
  'pool.replaceTitle':n=>`Replace a disk in ${n}`,'pool.failMember':'Disk to replace','pool.markFailedFirst':'Mark failed and remove from the array first','pool.newDisk':'New disk','pool.noFreeDisk':'No available disk','pool.rebuildHint':'Adding a disk starts the rebuild automatically. The pool stays usable while it rebuilds.','pool.startRebuild':'Start rebuild',
  'pool.deleteTitle':n=>`Delete ${n}`,'pool.deleteWarn':(n,v)=>`All ${v} of data in ${n} will be destroyed. This cannot be undone.`,'pool.typeName':n=>`Type "${n}" to confirm`,'pool.wipeMembers':'Also wipe the RAID signature from each disk','pool.confirmDelete':'Delete permanently',
  'pool.error.storage-pool-invalid-name':'Check the pool name.','pool.error.storage-pool-unknown-level':'Unsupported RAID level.','pool.error.storage-pool-too-few-devices':'This level needs more disks.','pool.error.storage-pool-odd-members':'RAID 10 needs an even number of disks.','pool.error.storage-pool-duplicate-device':'The same disk was selected twice.','pool.error.storage-pool-unknown-device':'The disk list changed. Refresh and try again.','pool.error.storage-pool-system-device':'The system disk cannot be used.','pool.error.storage-pool-device-in-use':'That disk is already in use.','pool.error.storage-pool-device-claimed':'Another pool owns that disk.','pool.error.storage-pool-zero-size-device':'That disk reports no capacity.','pool.error.storage-pool-agent-unavailable':'The host agent has not reported any disks yet.','pool.error.storage-pool-agent-stale':'The disk information is stale. Check the host agent.','pool.error.storage-pool-confirmation-mismatch':'The name you typed does not match.','pool.error.storage-pool-not-ready':'The pool is not ready yet.','pool.error.storage-pool-not-found':'Pool not found.','pool.error.storage-pool-device-required':'Select a disk.','pool.error.storage-pool-unsupported-filesystem':'Unsupported filesystem.',
  'disk.integrityOk':'Metadata healthy','disk.integrityFailed':'Metadata integrity failure','disk.health':'Storage health','disk.health.ok':'Healthy','disk.health.warning':'Warning','disk.health.critical':'Critical','disk.health.unknown':'Needs verification','disk.backend':v=>`Backend ${v}`,'disk.healthReasons':n=>`${n} reason${n===1?'':'s'}`,'disk.inodes':v=>`inodes ${v}%`,'disk.fsErrors':n=>`${n} filesystem error${n===1?'':'s'}`,'smart.smart-media':v=>`${v} media error${v===1?'':'s'}`,'smart.smart-wear':v=>`${v}% endurance used`,'smart.smart-unsafe':v=>`${v} unsafe shutdown${v===1?'':'s'}`,'monitor.storageHealth':'Storage health','monitor.storageHealthHint':'Combined disk and filesystem status','disk.kernelHealth':v=>`Kernel reading ${v}`,'disk.ioErrors':n=>`${n} I/O error${n===1?'':'s'}`,'disk.deviceState':v=>`Device state ${v}`,'disk.observe':'Check disk health','disk.observed':n=>`Recorded health for ${n} disk${n===1?'':'s'}.`,'disk.observedNone':'No disk was recorded. Check the allowlist (NAS_SMART_ALLOWLIST).','error.smart-device-not-allowlisted':'That disk is not on the allowlist. Check NAS_SMART_ALLOWLIST.','error.smart-device-unknown':'No such disk was found.','error.invalid-smart-dto':'Check the disk observation request.','error.smart-observer-source-required':'The disk observation source is not valid.','disk.title':'Disks','disk.subtitle':'Installed disks and filesystem usage.','disk.loading':'Loading disk information.','disk.none':'No disk information is readable.','disk.count':n=>`${n} disk${n===1?'':'s'}`,'disk.noSmart':name=>`Turn on ${name} to see disk health here.`,'disk.spinning':'Hard disk','disk.solid':'SSD','disk.removable':'Removable','disk.readOnly':'Read only','disk.partitionCount':n=>`${n} partition${n===1?'':'s'}`,'disk.traffic':(read,written)=>`${read} read · ${written} written`,'disk.usageOf':(used,total)=>`${used} of ${total} used`,'disk.holdsData':'Holds the NAS data','disk.powerOn':h=>`${h} h powered on`,'disk.raidLevel':level=>`RAID ${String(level).replace(/^raid/,'')}`,'disk.raidMembers':(active,total)=>`${active}/${total} disks`,'disk.raidResync':(action,percent)=>`${action} ${percent}%`,'disk.raidHealthy':'Healthy','disk.raidDegraded':'Degraded',
  'monitor.title':'System status','monitor.subtitle':'Review load, memory, storage, and disk warnings.','monitor.load':'Load average','monitor.loadHint':n=>`${n} core${n===1?'':'s'}`,'monitor.memory':'Memory','monitor.memoryFree':v=>`${v} available`,'monitor.storage':'Storage used','monitor.storageFree':v=>`${v} free`,'monitor.uptime':'Uptime','monitor.days':n=>`${n} day${n===1?'':'s'}`,'monitor.hours':n=>`${n} h`,'monitor.warning':'Warning','monitor.healthy':'No warnings.','monitor.alertCount':n=>`${n} warning${n===1?'':'s'}`,'monitor.opsStatus':'Operations','monitor.ops.ok':'Healthy','monitor.ops.warning':'Warning','monitor.ops.critical':'Critical','monitor.opsHint':(age,channel)=>`Observed ${age}s ago · ${channel}`,'monitor.localJournal':'local journal alerts','monitor.externalAlert':'external webhook alerts','monitor.activeSchedules':n=>`${n} active schedule${n===1?'':'s'}`,'monitor.sqliteOk':'SQLite OK','monitor.backup':'Latest backup','monitor.backupNone':'No active schedule','monitor.drill':'Latest restore drill','monitor.drillNone':'No record','monitor.services':'Services','monitor.serviceSummary':(up,total,restarts)=>`${up}/${total} running · ${restarts} restarts`,'monitor.tls':'TLS certificate','monitor.tlsDays':days=>`${days} days left`,'monitor.leases':'Active work','monitor.leaseCount':n=>`${n} item${n===1?'':'s'}`,'monitor.opsAlert':'Operational alert','monitor.stale':'Collector stale','smart.smart-health':v=>`SMART health ${v}`,'smart.smart-reallocated':v=>`${v} reallocated sectors`,'smart.smart-pending':v=>`${v} pending sectors`,'smart.smart-temperature':v=>`${v} degrees`,'smart.smart-stale':()=>'Reporting is stale',
  'admin.purge':'Delete permanently','admin.purged':'Account deleted permanently.','admin.purgeWarning':name=>`This deletes ${name}, their personal folder, and their snapshots. It cannot be undone.`,'admin.purgeConfirm':'Type the username to confirm','admin.purgeMismatch':'That username does not match.','error.self-purge-unsupported':'You cannot delete your own account.','error.last-active-admin':'The last administrator cannot be deleted.',
  'team.title':'Shared folders','team.subtitle':'Create a folder and share it with a group or a person.','team.newFolder':'New folder','team.empty':'No shared folders yet.','team.folderCreated':'Shared folder created.','team.folderDeleted':'Shared folder deleted.','team.share':'Sharing','team.shareCount':n=>`${n} shared`,'team.groups':'My groups','team.groupsSubtitle':'Use a group to grant several people at once.','team.newGroup':'New group','team.groupsEmpty':'No groups yet.','team.confirmForce':'This folder still has files. Continuing deletes them too.','team.deleteTitle':'Delete shared folder','team.deleteEverything':'Delete contents too','team.deleteWarning':name=>`Deleting ${name} removes access for everyone it was shared with. This cannot be undone.`,'access.manage':'Manage','error.folder-not-empty':'That folder is not empty.','error.folder-not-found':'That folder no longer exists.','error.group-not-found':'That group no longer exists.','error.invalid-grant':'Check the access value.',
  'admin.title':'System administration','admin.createUser':'Create user','admin.users':'Users and quotas','admin.audit':'Audit log','admin.exportCsv':'Export CSV','admin.dashboard':'System status',
  'lang.ko':'한국어','lang.en':'English',
  'count.items':n=>`${n} item${n===1?'':'s'}`,'count.selected':n=>`${n} selected`,
 }};
Object.assign(STRINGS.ko,{'upload.vault':'보안'});
Object.assign(STRINGS.en,{'upload.vault':'Secure'});
Object.assign(STRINGS.ko,{
 'viewer.comments':'댓글','comments.loading':'댓글을 불러오는 중입니다.','comments.empty':'아직 댓글이 없습니다.','comments.placeholder':'댓글을 입력하세요. @사용자이름으로 멘션할 수 있습니다.','comments.send':'등록','comments.reply':'답글','comments.edit':'수정','comments.delete':'삭제','comments.deleted':'삭제된 댓글입니다.','comments.edited':'수정됨','comments.editPrompt':'댓글을 수정하세요.','comments.deleteConfirm':'이 댓글을 삭제할까요? 답글 흐름은 유지됩니다.','comments.failed':'댓글을 처리하지 못했습니다.','mentions.title':'내 멘션','mentions.empty':'새 멘션이 없습니다.','mentions.markAll':'모두 읽음','mentions.open':'파일 위치 열기','mentions.account':n=>n?`읽지 않은 멘션 ${n}개`:'내 멘션'
});
Object.assign(STRINGS.en,{
 'viewer.comments':'Comments','comments.loading':'Loading comments.','comments.empty':'No comments yet.','comments.placeholder':'Write a comment. Use @username to mention someone.','comments.send':'Post','comments.reply':'Reply','comments.edit':'Edit','comments.delete':'Delete','comments.deleted':'Comment deleted.','comments.edited':'Edited','comments.editPrompt':'Edit comment','comments.deleteConfirm':'Delete this comment? Replies will remain in the thread.','comments.failed':'The comment could not be processed.','mentions.title':'My mentions','mentions.empty':'No new mentions.','mentions.markAll':'Mark all read','mentions.open':'Open file location','mentions.account':n=>n?`${n} unread mention${n===1?'':'s'}`:'My mentions'
});
Object.assign(STRINGS.ko,{'admin.quotaBytes':'할당량 (GB)','admin.quotaGbHint':'10, 20처럼 GB 단위로 입력하세요.','admin.quotaInvalid':'0보다 큰 GB 값을 입력하세요.'});
Object.assign(STRINGS.en,{'admin.quotaBytes':'Quota (GB)','admin.quotaGbHint':'Enter the quota in GB, for example 10 or 20.','admin.quotaInvalid':'Enter a GB value greater than 0.'});
Object.assign(STRINGS.ko,{'sharedQuota.title':'Shared 전체 용량 제한','sharedQuota.subtitle':'Shared 전체가 사용할 수 있는 용량을 제한합니다. 0 GB는 무제한이며 기존 파일은 삭제하지 않습니다.','sharedQuota.limitGb':'용량 상한 (GB)','sharedQuota.status':(used,limit,free,reserved)=>`사용 ${used} / 제한 ${limit} · 남음 ${free}${reserved?` · 업로드 예약 ${reserved}`:''}`,'sharedQuota.unlimitedStatus':(used,reserved)=>`무제한 · 현재 ${used} 사용${reserved?` · 업로드 예약 ${reserved}`:''}`,'sharedQuota.saved':'Shared 전체 용량 제한을 저장했습니다.','sharedQuota.invalid':'0 이상의 GB 값을 입력하세요.'});
Object.assign(STRINGS.en,{'sharedQuota.title':'Shared global quota','sharedQuota.subtitle':'Limit the total user-visible data stored in Shared. 0 GB means unlimited and existing files are never deleted.','sharedQuota.limitGb':'Size limit (GB)','sharedQuota.status':(used,limit,free,reserved)=>`Used ${used} / limit ${limit} · ${free} free${reserved?` · ${reserved} upload reserved`:''}`,'sharedQuota.unlimitedStatus':(used,reserved)=>`Unlimited · ${used} used${reserved?` · ${reserved} upload reserved`:''}`,'sharedQuota.saved':'Shared global quota saved.','sharedQuota.invalid':'Enter a GB value of 0 or more.'});
Object.assign(STRINGS.ko,{
 'trash.scopeLabel':'보관 위치','trash.expiryAt':v=>`자동 삭제 예정: ${v}`,'trash.expiryIn':v=>`${v} 후 자동 삭제`,'trash.expiryPast':'정리 대기 중','menu.trash':()=>scope==='shared'?'영구 삭제':'휴지통으로 이동','confirm.trash':()=>scope==='shared'?'이 항목을 영구 삭제할까요? 이 작업은 되돌릴 수 없습니다.':'이 항목을 휴지통으로 이동할까요? 휴지통에서 복원하거나 영구 삭제할 수 있습니다.','confirm.trashMany':n=>scope==='shared'?`${n}개 항목을 영구 삭제할까요? 이 작업은 되돌릴 수 없습니다.`:`${n}개 항목을 휴지통으로 이동할까요?`,'toast.trashed':()=>scope==='shared'?'공유 파일을 영구 삭제했습니다.':'휴지통으로 이동했습니다.','toast.trashedMany':()=>scope==='shared'?'선택 항목을 영구 삭제했습니다.':'선택 항목을 휴지통으로 이동했습니다.'
});
Object.assign(STRINGS.ko,{'error.vault-name-conflict':'같은 이름의 보안폴더가 이미 있습니다.','error.vault-not-found':'보안폴더를 찾을 수 없습니다.','error.invalid-vault-name':'보안폴더 이름을 확인하세요.','error.vault-id-required':'보안폴더를 지정하세요.','error.invalid-vault-item-name':'보안파일 이름을 확인하세요.','error.invalid-vault-item-metadata':'보안파일 메타데이터를 확인하세요.','error.invalid-vault-metadata-batch':'보안파일 이동 정보를 확인하세요.','error.invalid-tags':'태그를 확인하세요.'});
Object.assign(STRINGS.ko,{'vault.downloadFolderUnavailable':'보안폴더 전체를 ZIP으로 내려받을 수 없습니다. 폴더를 열어 파일을 내려받으세요.','vault.downloadFolderTooLarge':'보안폴더 ZIP은 브라우저 메모리 한도 때문에 1GB까지만 만들 수 있습니다. 파일을 나누어 내려받으세요.','vault.itemRenamed':'보안파일 이름을 바꿨습니다.','vault.sameFolder':'선택한 보안파일이 이미 그 위치에 있습니다.','vault.copyTitle':'보안파일 복사','vault.moveTitle':'보안파일 이동','vault.targetHint':n=>`${n}개 보안파일을 암호화 상태를 유지한 채 이동하거나 복사합니다.`,'vault.targetFolder':'대상 보안폴더','vault.targetPath':'대상 하위 폴더','vault.targetPathHint':'비워 두면 보안폴더 최상위로 이동합니다. 예: 문서/2026','vault.copied':n=>`${n}개 보안파일을 복사했습니다.`,'vault.moved':n=>`${n}개 보안파일을 이동했습니다.`});
Object.assign(STRINGS.ko,{'vault.moveUnavailable':'보안파일은 암호화 상태로 이동합니다. 대상 보안폴더의 암호가 필요합니다.','vault.dragInvalid':'보안폴더를 자기 자신이나 하위 폴더로 이동할 수 없습니다.','vault.moveTooMany':n=>`한 번에 이동할 수 있는 보안파일은 ${n}개까지입니다. 폴더를 나누어 이동하세요.`});
Object.assign(STRINGS.ko,{'vault.uploadFolder':'폴더 추가','vault.extractUnsupported':'이 브라우저는 보안 ZIP 압축 풀기를 지원하지 않습니다. 최신 Chrome에서 다시 시도하세요.','upload.folderEmpty':'선택한 폴더에 파일이 없습니다.','upload.folderPickerUnsupported':'현재 브라우저는 폴더 선택을 지원하지 않습니다. 최신 Android Chrome에서 열어 주세요.','upload.folderPickerFailed':'폴더 선택기를 열지 못했습니다. 브라우저의 파일 접근 권한을 확인하세요.'});
Object.assign(STRINGS.ko,{'guest.folderPasswordCreateTitle':'폴더 비밀번호 설정','guest.folderPasswordCreateHint':name=>`${name} 폴더 안의 모든 파일에 같은 4자리 비밀번호를 적용합니다. 폴더 구조는 그대로 유지됩니다.`,'guest.folderPassword':'폴더 및 내부 파일 비밀번호'});
Object.assign(STRINGS.en,{
 'trash.scopeLabel':'Storage location','trash.expiryAt':v=>`Scheduled deletion: ${v}`,'trash.expiryIn':v=>`Automatically deleted in ${v}`,'trash.expiryPast':'Pending cleanup','menu.trash':()=>scope==='shared'?'Delete permanently':'Move to trash','confirm.trash':()=>scope==='shared'?'Delete this item permanently? This cannot be undone.':'Move this item to the trash? You can restore it or delete it permanently later.','confirm.trashMany':n=>scope==='shared'?`Delete ${n} item${n===1?'':'s'} permanently? This cannot be undone.`:`Move ${n} item${n===1?'':'s'} to the trash?`,'toast.trashed':()=>scope==='shared'?'Shared file permanently deleted.':'Moved to trash.','toast.trashedMany':()=>scope==='shared'?'Permanently deleted the selected items.':'Moved the selected items to the trash.'
});
const LOCALES=['ko','en'];
Object.assign(STRINGS.ko,{
 'security.totpResume':'등록 다시 열기','security.totpRestart':'새 인증 앱 등록','security.totpDisable':'2단계 인증 해제','security.recoveryRemaining':(unused,total)=>`사용 가능한 복구 코드 ${unused}/${total}개`,
 'totp.qrAlt':'인증 앱 등록 QR 코드','totp.qrHint':'인증 앱으로 QR 코드를 스캔하세요.','totp.disableHint':'해제하려면 현재 비밀번호와 인증 앱 코드 또는 복구 코드가 필요합니다.','totp.disabled2':'2단계 인증을 해제했습니다.',
 'admin.totpReset':'인증 앱 초기화','admin.totpResetDone':'인증 앱을 초기화했습니다.','admin.confirmTotpReset':name=>`${name} 계정의 인증 앱과 복구 코드를 초기화할까요? 사용자는 다시 등록해야 합니다.`,
 'error.totp-enrollment-missing':'진행 중인 인증 앱 등록이 없습니다.','error.totp-enrollment-expired':'인증 앱 등록 시간이 지났습니다. 다시 시작하세요.','error.totp-not-enabled':'인증 앱이 활성화되어 있지 않습니다.',
 'guest.filePasswordTitle':'파일 비밀번호 입력','guest.filePasswordHint':name=>`${name}을(를) 편집하거나 변경할 때 설정한 4자리 숫자 비밀번호를 입력하세요.`,'guest.filePasswordCreateTitle':'파일 비밀번호 설정','guest.filePasswordCreateHint':name=>`${name}을(를) 나중에 편집하거나 변경할 때 사용할 4자리 숫자 비밀번호를 설정하세요.`,'guest.filePassword':'4자리 숫자 비밀번호','guest.filePasswordSet':'확인','guest.filePasswordCreate':'설정','guest.filePasswordCancel':'취소','guest.filePasswordInvalid':'4자리 숫자를 입력하세요.','guest.filePasswordRequired':'이 파일의 4자리 비밀번호가 필요합니다.','guest.filePasswordWrong':'파일 비밀번호가 올바르지 않습니다.','guest.filePasswordThrottled':'시도가 너무 많습니다. 잠시 후 다시 시도하세요.','guest.folderForbidden':'게스트는 폴더를 만들거나 이동할 수 없습니다.','menu.fileRequest':'파일 요청 만들기','request.title':'파일 요청','request.subtitle':'이 폴더에 외부 사용자가 파일을 올릴 수 있는 링크를 만듭니다.','request.created':'파일 요청 링크를 만들었습니다.','request.password':'업로드 비밀번호 (선택)','request.target':'업로드 대상','request.required':'필수','error.invalid-guest-file-password':'파일 비밀번호는 4자리 숫자여야 합니다.','error.guest-file-password-invalid':'파일 비밀번호가 올바르지 않습니다.','error.guest-file-password-throttled':'시도가 너무 많습니다. 잠시 후 다시 시도하세요.','error.guest-folder-forbidden':'게스트는 폴더를 만들거나 이동할 수 없습니다.','error.shared-owner-required':'이 파일은 올린 사용자 또는 관리자만 변경할 수 있습니다.'
});
Object.assign(STRINGS.en,{
 'security.totpResume':'Open enrollment again','security.totpRestart':'Start new enrollment','security.totpDisable':'Disable two-factor','security.recoveryRemaining':(unused,total)=>`${unused}/${total} recovery codes available`,
 'totp.qrAlt':'Authenticator enrollment QR code','totp.qrHint':'Scan this QR code with your authenticator app.','totp.disableHint':'Your current password and an authenticator or recovery code are required.','totp.disabled2':'Two-factor authentication disabled.',
 'admin.totpReset':'Reset authenticator','admin.totpResetDone':'Authenticator reset.','admin.confirmTotpReset':name=>`Reset the authenticator and recovery codes for ${name}? They will need to enroll again.`,
 'error.totp-enrollment-missing':'There is no pending authenticator enrollment.','error.totp-enrollment-expired':'The authenticator enrollment expired. Start again.','error.totp-not-enabled':'The authenticator is not enabled.',
 'guest.filePasswordTitle':'Enter file password','guest.filePasswordHint':name=>`Enter the four-digit password set for editing or changing ${name}.`,'guest.filePasswordCreateTitle':'Set file password','guest.filePasswordCreateHint':name=>`Set a four-digit password for editing or changing ${name} later.`,'guest.filePassword':'Four-digit file password','guest.filePasswordSet':'Continue','guest.filePasswordCreate':'Set password','guest.filePasswordCancel':'Cancel','guest.filePasswordInvalid':'Enter exactly four digits.','guest.filePasswordRequired':'This file needs its four-digit password.','guest.filePasswordWrong':'That file password is not valid.','guest.filePasswordThrottled':'Too many attempts. Try again later.','guest.folderForbidden':'Guests cannot create or move folders.','menu.fileRequest':'Create file request','request.title':'File request','request.subtitle':'Create a link that lets external users upload files into this folder.','request.created':'File request link created.','request.password':'Upload password (optional)','request.target':'Upload target','request.required':'Required','error.invalid-guest-file-password':'The file password must be four digits.','error.guest-file-password-invalid':'That file password is not valid.','error.guest-file-password-throttled':'Too many attempts. Try again later.','error.guest-folder-forbidden':'Guests cannot create or move folders.','error.shared-owner-required':'Only the uploader or an administrator can change this file.'
});
Object.assign(STRINGS.en,{'error.vault-name-conflict':'A secure folder with that name already exists.','error.vault-not-found':'The secure folder was not found.','error.invalid-vault-name':'Check the secure folder name.','error.vault-id-required':'Choose a secure folder.','error.invalid-vault-item-name':'Check the secure file name.','error.invalid-vault-item-metadata':'Check the secure file metadata.','error.invalid-vault-metadata-batch':'Check the secure-file move metadata.','error.invalid-tags':'Check the tags.'});
// Keep API error codes readable when a proxy or an older client has not opened
// the password dialog first.  These keys intentionally mirror the server's
// public error codes instead of exposing the raw kebab-case identifier.
Object.assign(STRINGS.ko,{'error.guest-file-password-required':'이 파일의 4자리 비밀번호를 입력하세요.','error.guest-file-password-invalid':'파일 비밀번호가 올바르지 않습니다.','error.guest-file-password-throttled':'시도가 너무 많습니다. 잠시 후 다시 시도하세요.','error.invalid-guest-file-password':'파일 비밀번호는 4자리 숫자여야 합니다.'});
Object.assign(STRINGS.en,{'error.guest-file-password-required':'Enter this file\'s four-digit password.','error.guest-file-password-invalid':'That file password is not valid.','error.guest-file-password-throttled':'Too many attempts. Try again later.','error.invalid-guest-file-password':'The file password must be four digits.'});
Object.assign(STRINGS.ko,{
 'sync.createToken':'동기화 기기 등록','sync.tokenHint':'홈·공유 공간·팀 폴더 중 하나를 선택해 만료형 동기화 토큰을 발급합니다. 토큰은 한 번만 표시됩니다.','sync.tokensLoading':'등록 기기를 불러오는 중입니다.','sync.tokensEmpty':'등록된 동기화 기기가 없습니다.','sync.tokenName':'기기 이름','sync.tokenTtl':'유효 기간 (일)','sync.tokenCreate':'토큰 만들기','sync.tokenCreated':'동기화 토큰을 만들었습니다. 지금 안전한 곳에 복사하세요.','sync.tokenOnce':'이 창을 닫으면 토큰을 다시 볼 수 없습니다.','sync.tokenCopy':'토큰 복사','sync.commandCopy':'실행 명령 복사','sync.tokenCopied':'동기화 토큰을 복사했습니다.','sync.commandCopied':'실행 명령을 복사했습니다.','sync.lastUsed':v=>`최근 사용 ${v}`,'sync.neverUsed':'아직 사용하지 않음','sync.expires':v=>`만료 ${v}`,'sync.revoked':'해제됨','sync.expired':'만료됨','sync.revoke':'해제','sync.revokeConfirm':name=>`${name}의 동기화 접근을 해제할까요?`,'sync.tokenRevoked':'동기화 기기를 해제했습니다.','sync.clientBuild':'공식 shnas-sync 실행 파일은 Linux, Windows, macOS 릴리스로 빌드됩니다.','error.sync-token-capacity':'활성 동기화 기기는 최대 16개입니다. 사용하지 않는 기기를 해제하세요.','error.invalid-sync-token-name':'기기 이름을 확인하세요.','error.invalid-sync-token-ttl':'유효 기간은 1~365일이어야 합니다.'
});
Object.assign(STRINGS.en,{
 'sync.createToken':'Register sync device','sync.tokenHint':'Choose one home, shared, or team folder for an expiring sync token. The token is shown once.','sync.tokensLoading':'Loading registered sync devices.','sync.tokensEmpty':'No sync devices are registered.','sync.tokenName':'Device name','sync.tokenTtl':'Lifetime (days)','sync.tokenCreate':'Create token','sync.tokenCreated':'Sync token created. Copy it somewhere safe now.','sync.tokenOnce':'The token cannot be shown again after this dialog closes.','sync.tokenCopy':'Copy token','sync.commandCopy':'Copy launch command','sync.tokenCopied':'Sync token copied.','sync.commandCopied':'Launch command copied.','sync.lastUsed':v=>`Last used ${v}`,'sync.neverUsed':'Never used','sync.expires':v=>`Expires ${v}`,'sync.revoked':'Revoked','sync.expired':'Expired','sync.revoke':'Revoke','sync.revokeConfirm':name=>`Revoke sync access for ${name}?`,'sync.tokenRevoked':'Sync device revoked.','sync.clientBuild':'The official shnas-sync binary is built for Linux, Windows and macOS releases.','error.sync-token-capacity':'Up to 16 active sync devices are allowed. Revoke an unused device first.','error.invalid-sync-token-name':'Check the device name.','error.invalid-sync-token-ttl':'Lifetime must be between 1 and 365 days.'
});
Object.assign(STRINGS.ko,{'sync.enrollTitle':'동기화 기기 연결','sync.enrollHint':name=>`${name} 기기가 아래 공간을 동기화하도록 허용할까요?`,'sync.enrollCode':'연결 코드','sync.enrollLifetime':days=>`접근 권한은 ${days}일 동안 유효합니다.`,'sync.enrollApprove':'연결 허용','sync.enrollDeny':'거부','sync.enrollApproved':'기기 연결을 승인했습니다. 데스크톱 앱으로 돌아가세요.','sync.enrollDenied':'기기 연결을 거부했습니다.','error.sync-enrollment-not-found':'연결 코드가 없거나 만료됐습니다.','error.sync-enrollment-not-pending':'이미 처리된 연결 요청입니다.','error.sync-enrollment-expired':'연결 코드가 만료됐습니다. 데스크톱 앱에서 다시 시작하세요.','error.sync-enrollment-rate-limited':'시도가 너무 많습니다. 잠시 후 다시 시도하세요.'});
Object.assign(STRINGS.en,{'sync.enrollTitle':'Connect sync device','sync.enrollHint':name=>`Allow ${name} to synchronize the folder shown below?`,'sync.enrollCode':'Pairing code','sync.enrollLifetime':days=>`Access remains valid for ${days} days.`,'sync.enrollApprove':'Allow connection','sync.enrollDeny':'Deny','sync.enrollApproved':'Device approved. Return to the desktop app.','sync.enrollDenied':'Device connection denied.','error.sync-enrollment-not-found':'The pairing code is missing or expired.','error.sync-enrollment-not-pending':'This pairing request was already handled.','error.sync-enrollment-expired':'The pairing code expired. Start again from the desktop app.','error.sync-enrollment-rate-limited':'Too many attempts. Try again shortly.'});
Object.assign(STRINGS.ko,{'sync.target':'동기화 대상','sync.home':'홈 폴더','sync.shared':'공유 공간','sync.scopeHint':'양방향 동기화에 쓸 수 있는 공간만 표시합니다. 이 토큰은 선택한 공간 하나에만 접근합니다.','sync.createUncertain':'발급 결과를 확인하지 못했습니다. 창을 닫고 등록 기기 목록을 확인한 뒤 필요하면 해당 기기를 해제하세요.','sync.approvalUncertain':'승인 결과를 확인하지 못했습니다. 이 페이지를 새로 열어 상태를 확인하세요.'});
Object.assign(STRINGS.en,{'sync.target':'Sync target','sync.home':'Home folder','sync.shared':'Shared space','sync.scopeHint':'Only folders available for two-way sync are shown. This token can access one selected folder.','sync.createUncertain':'The issue result could not be confirmed. Close this dialog and check registered devices; revoke the device if needed.','sync.approvalUncertain':'The decision result could not be confirmed. Reopen this page to check its status.'});
Object.assign(STRINGS.en,{'vault.downloadFolderUnavailable':'The secure folder could not be packaged as a ZIP. Open it and download files separately.','vault.downloadFolderTooLarge':'Browser memory limits secure-folder ZIP downloads to 1 GB. Download the files in smaller groups.','vault.itemRenamed':'Secure file renamed.','vault.sameFolder':'The selected secure file is already in that location.','vault.copyTitle':'Copy secure files','vault.moveTitle':'Move secure files','vault.targetHint':n=>`Move or copy ${n} secure file${n===1?'':'s'} while keeping them encrypted.`,'vault.targetFolder':'Target secure folder','vault.targetPath':'Target subfolder','vault.targetPathHint':'Leave blank for the secure-folder root. Example: Documents/2026','vault.copied':n=>`Copied ${n} secure file${n===1?'':'s'}.`,'vault.moved':n=>`Moved ${n} secure file${n===1?'':'s'}.`});
Object.assign(STRINGS.en,{'vault.moveUnavailable':'Secure files are moved by re-encrypting them in the browser. The target folder passphrase is required.','vault.dragInvalid':'A secure folder cannot be moved into itself or one of its descendants.','vault.moveTooMany':n=>`A single secure move can contain up to ${n} files. Split the folder and try again.`});
Object.assign(STRINGS.en,{'vault.uploadFolder':'Add folder','vault.extractUnsupported':'This browser cannot extract secure ZIP files. Try the latest Chrome.','upload.folderEmpty':'The selected folder has no files.','upload.folderPickerUnsupported':'This browser does not support folder selection. Open shNAS in the latest Android Chrome.','upload.folderPickerFailed':'Could not open the folder picker. Check the browser file-access permission.'});
Object.assign(STRINGS.en,{'guest.folderPasswordCreateTitle':'Set folder password','guest.folderPasswordCreateHint':name=>`Apply one four-digit password to every file in ${name}. The folder structure will be preserved.`,'guest.folderPassword':'Folder and file password'});
Object.assign(STRINGS.ko,{
 'backup.runNow':'지금 실행','backup.restoreTitle':'복구와 점검','backup.restoreSubtitle':'외부 백업을 검증하거나 현재 보관함으로 복구합니다.','backup.restoreAction':'복구 요청','backup.restoreEmpty':'복구 요청이 없습니다.','backup.restoreTarget':'백업 대상','backup.restoreSnapshot':'스냅샷 ID','backup.restoreMode':'작업','backup.restoreVerify':'복구 가능성만 점검','backup.restoreCommit':'현재 보관함으로 복구','backup.restoreVerifyHint':'검증은 현재 파일을 바꾸지 않습니다.','backup.restoreConfirm':'현재 보관함을 백업 시점으로 교체합니다. 먼저 검증을 실행했는지 확인하세요. 계속할까요?','backup.restoreQueued':'복구 요청을 등록했습니다.','backup.restoreState.queued':'대기','backup.restoreState.running':'진행 중','backup.restoreState.succeeded':'완료','backup.restoreState.failed':'실패','backup.restoreState.verify':'검증','error.backup-schedule-disabled':'일시 중지된 예약은 먼저 재개하세요.','error.invalid-snapshot-id':'스냅샷 ID를 확인하세요.','error.invalid-restore-mode':'복구 작업을 확인하세요.'
});
Object.assign(STRINGS.en,{
 'backup.runNow':'Run now','backup.restoreTitle':'Restore and verify','backup.restoreSubtitle':'Verify an external backup or restore it into the current vault.','backup.restoreAction':'Request restore','backup.restoreEmpty':'No restore requests yet.','backup.restoreTarget':'Backup target','backup.restoreSnapshot':'Snapshot ID','backup.restoreMode':'Operation','backup.restoreVerify':'Verify only','backup.restoreCommit':'Restore current vault','backup.restoreVerifyHint':'Verification does not change current files.','backup.restoreConfirm':'This replaces the current vault with the backup snapshot. Run verification first when possible. Continue?','backup.restoreQueued':'Restore request queued.','backup.restoreState.queued':'queued','backup.restoreState.running':'running','backup.restoreState.succeeded':'completed','backup.restoreState.failed':'failed','backup.restoreState.verify':'verify','error.backup-schedule-disabled':'Resume the paused schedule first.','error.invalid-snapshot-id':'Check the snapshot ID.','error.invalid-restore-mode':'Check the restore operation.'
});
Object.assign(STRINGS.ko,{'backup.runQueued':'백업을 실행 대기열에 넣었습니다.','backup.drillTitle':'복구 드릴','backup.drillSubtitle':'현재 보관함을 건드리지 않고 격리 공간에 실제 복구하여 RPO/RTO를 측정합니다.','backup.drillAction':'복구 드릴 요청','backup.drillEmpty':'복구 드릴 기록이 없습니다.','backup.drillQueued':'복구 드릴을 대기열에 넣었습니다.','backup.drillRpo':v=>`RPO ${v}`,'backup.drillRto':v=>`RTO ${v}`,'backup.drillVerify':v=>`검증 ${v}`,'backup.drillRestore':v=>`복구 ${v}`});
Object.assign(STRINGS.en,{'backup.runQueued':'Backup queued.','backup.drillTitle':'Restore drill','backup.drillSubtitle':'Perform a real restore into isolated staging without changing the live vault, and measure RPO/RTO.','backup.drillAction':'Request restore drill','backup.drillEmpty':'No restore drill history yet.','backup.drillQueued':'Restore drill queued.','backup.drillRpo':v=>`RPO ${v}`,'backup.drillRto':v=>`RTO ${v}`,'backup.drillVerify':v=>`verify ${v}`,'backup.drillRestore':v=>`restore ${v}`});
Object.assign(STRINGS.ko,{
 'privacy.title':'프라이버시 모드','privacy.subtitle':'목록의 썸네일과 오프라인 기록을 숨기고 화면을 잠그면 보안 보관함도 잠급니다.','privacy.enabled':'켜짐','privacy.disabled':'꺼짐','privacy.hint':'공용 화면이나 다른 사람이 함께 보는 기기에서 사용하세요. 파일 내용은 서버 권한과 별개로 보안 폴더에서 암호화됩니다.','privacy.saved':'프라이버시 모드를 변경했습니다.','privacy.failed':'프라이버시 모드를 저장하지 못했습니다.',
 'device.current':'현재 기기','device.thisDevice':'이 기기','device.unknown':'알 수 없는 기기','device.sessions':n=>`세션 ${n}개`,'device.lastSeen':v=>`최근 사용 ${v}`,'device.created':v=>`등록 ${v}`,'device.id':v=>`식별자 ${v}`,'device.none':'등록된 기기가 없습니다.','device.session':'로그인 세션','device.revoked':'해제됨',
 'vault.title':'개인 보안 폴더','vault.subtitle':'파일명과 파일 내용은 브라우저에서 암호화됩니다. 관리자도 암호화 전 파일을 볼 수 없습니다.','vault.locked':'잠김','vault.unlocked':'잠금 해제됨','vault.folder':'보안 폴더','vault.notCreated':'아직 만들지 않았습니다.','vault.create':'보안 폴더 만들기','vault.unlock':'보안 폴더 열기','vault.lock':'잠그기','vault.folderName':'폴더 이름','vault.passphrase':'보안 폴더 암호','vault.confirmPassphrase':'암호 확인','vault.createAction':'만들기','vault.unlockAction':'열기','vault.passphraseHint':'암호를 잊으면 복구할 수 없습니다. 새 보안폴더는 10자 이상을 사용하세요.','vault.deletePasswordTitle':'보안폴더 삭제 인증','vault.deletePasswordHint':name=>`${name}을(를) 삭제하려면 보안폴더 암호를 입력하세요. 암호는 서버로 전송되지 않습니다.`,'vault.deletePasswordAction':'삭제 인증','vault.deletePasswordCancelled':'암호 확인이 취소되어 삭제하지 않았습니다.','vault.wrongPassphrase':'암호가 맞지 않거나 보관함이 손상되었습니다.','vault.created':'개인 보안 폴더를 만들었습니다.','vault.renamed':'보안폴더 이름을 바꿨습니다.','vault.deleted':'보안폴더를 삭제했습니다.','vault.itemDeleted':'보안 파일을 삭제했습니다.','vault.subfolderDeleted':n=>`보안 폴더와 파일 ${n}개를 삭제했습니다.`,'vault.deleting':'삭제 중입니다…','vault.confirmSubfolderDelete':(name,count)=>`${name} 폴더와 안의 보안 파일 ${count}개를 삭제할까요?`,'vault.folderDeleteMenu':'보안 폴더는 메뉴에서 삭제하세요.','vault.lockedToast':'개인 보안 폴더를 잠갔습니다.','vault.empty':'파일이 없습니다.','vault.itemCount':n=>`${n}개 파일`,'vault.upload':'파일 추가','vault.download':'내려받기','vault.delete':'삭제','vault.previewUnavailable':'이 파일은 브라우저 미리보기를 지원하지 않습니다. 내려받기 버튼을 눌러 주세요.','vault.uploading':'암호화하여 올리는 중입니다.','vault.uploaded':'보안 폴더에 저장했습니다.','vault.videoPreparing':'암호화된 영상을 재생할 준비 중입니다…','vault.videoBuffering':(done,total)=>`영상 버퍼링 중 · ${fmt(done)} / ${fmt(total)}`,'vault.videoReady':'재생 준비가 끝났습니다.','vault.videoFailed':'영상 스트리밍을 준비하지 못했습니다. 내려받기를 이용해 주세요.','vault.confirmDelete':name=>`${name}을(를) 보안 폴더에서 삭제할까요?`,'vault.confirmFolderDelete':name=>`${name} 보안폴더와 안의 암호화 파일을 모두 삭제할까요?`,'vault.invalidCrypto':'이 브라우저는 보안 암호화를 지원하지 않습니다.','vault.fileFailed':name=>`${name}을(를) 처리하지 못했습니다.`,'vault.noAccess':'보안 폴더는 계정 소유자만 열 수 있습니다.',
 'error.vault-already-exists':'개인 보안 폴더가 이미 있습니다.','error.invalid-vault-dto':'보안 폴더 정보를 확인하세요.','error.invalid-vault-iterations':'보안 폴더 암호 설정이 올바르지 않습니다.','error.invalid-vault-crypto-version':'지원하지 않는 보안 폴더 암호 형식입니다.','error.vault-storage-invalid':'보안 폴더 저장소를 사용할 수 없습니다.','error.invalid-vault-item-dto':'보안 파일 정보를 확인하세요.','error.vault-item-conflict':'보안 파일 작업이 충돌했습니다.','error.vault-item-not-found':'보안 파일을 찾을 수 없습니다.','error.vault-item-not-uploading':'보안 파일 업로드가 아닙니다.','error.invalid-vault-part':'보안 파일 조각을 확인하세요.','error.invalid-vault-part-size':'보안 파일 조각 크기가 올바르지 않습니다.','error.vault-part-conflict':'같은 보안 파일 조각이 이미 있습니다.','error.invalid-vault-part-hash':'보안 파일 조각 검증값이 올바르지 않습니다.','error.vault-part-hash-mismatch':'보안 파일 조각 검증에 실패했습니다.','error.vault-item-expired':'보안 파일 업로드 시간이 만료되었습니다.','error.vault-item-incomplete':'보안 파일 업로드가 완료되지 않았습니다.','error.vault-publish-failed':'보안 파일을 저장하지 못했습니다.','error.vault-file-key-invalid':'보안 파일 키가 손상되었습니다.','pwa.offlineReady':'오프라인에서도 앱 껍데기를 사용할 수 있습니다.'
});
Object.assign(STRINGS.en,{
 'privacy.title':'Privacy mode','privacy.subtitle':'Hide thumbnails and offline records, and lock the secure folder when the page is hidden.','privacy.enabled':'On','privacy.disabled':'Off','privacy.hint':'Use this on a shared screen or device. The secure folder is encrypted separately from normal server permissions.','privacy.saved':'Privacy mode updated.','privacy.failed':'Could not save privacy mode.',
 'device.current':'Current device','device.thisDevice':'This device','device.unknown':'Unknown device','device.sessions':n=>`${n} session${n===1?'':'s'}`,'device.lastSeen':v=>`Last used ${v}`,'device.created':v=>`Registered ${v}`,'device.id':v=>`Identifier ${v}`,'device.none':'No registered devices.','device.session':'Login session','device.revoked':'Revoked',
  'vault.title':'Personal secure folder','vault.subtitle':'Names and file contents are encrypted in your browser. Administrators cannot read the plaintext.','vault.locked':'Locked','vault.unlocked':'Unlocked','vault.folder':'Secure folder','vault.notCreated':'Not created yet.','vault.create':'Create secure folder','vault.unlock':'Open secure folder','vault.lock':'Lock','vault.folderName':'Folder name','vault.passphrase':'Secure folder passphrase','vault.confirmPassphrase':'Confirm passphrase','vault.createAction':'Create','vault.unlockAction':'Open','vault.passphraseHint':'A forgotten passphrase cannot be recovered. Use at least 10 characters for new secure folders.','vault.deletePasswordTitle':'Confirm secure-folder deletion','vault.deletePasswordHint':name=>`Enter the secure-folder passphrase to delete ${name}. The passphrase is not sent to the server.`,'vault.deletePasswordAction':'Verify and delete','vault.deletePasswordCancelled':'Deletion cancelled because the passphrase was not verified.','vault.wrongPassphrase':'The passphrase is wrong or the vault is damaged.','vault.created':'Personal secure folder created.','vault.itemDeleted':'Secure file deleted.','vault.subfolderDeleted':n=>`Secure folder and ${n} file${n===1?'':'s'} deleted.`,'vault.deleting':'Deleting…','vault.confirmSubfolderDelete':(name,count)=>`Delete the ${name} folder and its ${count} secure file${count===1?'':'s'}?`,'vault.folderDeleteMenu':'Use the secure-folder menu to delete this folder.','vault.renamed':'Secure folder renamed.','vault.deleted':'Secure folder deleted.','vault.lockedToast':'Personal secure folder locked.','vault.empty':'No files yet.','vault.itemCount':n=>`${n} file${n===1?'':'s'}`,'vault.upload':'Add files','vault.download':'Download','vault.delete':'Delete','vault.previewUnavailable':'This file cannot be previewed in the browser. Use the Download button.','vault.uploading':'Encrypting and uploading.','vault.uploaded':'Saved in the secure folder.','vault.videoPreparing':'Preparing the encrypted video…','vault.videoBuffering':(done,total)=>`Buffering video · ${fmt(done)} / ${fmt(total)}`,'vault.videoReady':'Playback is ready.','vault.videoFailed':'Could not prepare video streaming. Use Download instead.','vault.confirmDelete':name=>`Delete ${name} from the secure folder?`,'vault.confirmFolderDelete':name=>`Delete secure folder ${name} and all encrypted files inside?`,'vault.invalidCrypto':'This browser does not support secure encryption.','vault.fileFailed':name=>`Could not process ${name}.`,'vault.noAccess':'Only the account owner can open the secure folder.',
 'error.vault-already-exists':'The personal secure folder already exists.','error.invalid-vault-dto':'Check the secure folder details.','error.invalid-vault-iterations':'The secure folder encryption settings are invalid.','error.invalid-vault-crypto-version':'This secure-folder encryption format is not supported.','error.vault-storage-invalid':'The secure folder storage is unavailable.','error.invalid-vault-item-dto':'Check the secure file details.','error.vault-item-conflict':'The secure file operation conflicted.','error.vault-item-not-found':'The secure file was not found.','error.vault-item-not-uploading':'That secure file is not being uploaded.','error.invalid-vault-part':'Check the secure file part.','error.invalid-vault-part-size':'The secure file part has the wrong size.','error.vault-part-conflict':'That secure file part already exists.','error.invalid-vault-part-hash':'The secure file checksum is invalid.','error.vault-part-hash-mismatch':'The secure file part failed verification.','error.vault-item-expired':'The secure file upload expired.','error.vault-item-incomplete':'The secure file upload is incomplete.','error.vault-publish-failed':'Could not save the secure file.','error.vault-file-key-invalid':'The secure-file key is damaged.','pwa.offlineReady':'The app shell is available offline.'
});
Object.assign(STRINGS.ko,{'vault.unlocking':'암호를 확인하고 보안 목록을 준비하는 중입니다…'});
Object.assign(STRINGS.en,{'vault.unlocking':'Checking the passphrase and preparing the secure list…'});
Object.assign(STRINGS.ko,{
 'pdf.title':'PDF 도구','pdf.menu':'문서 변환','pdf.selectionTip':'선택 항목 변환','pdf.subtitle':n=>`${n}개 파일을 NAS 안에서 처리합니다. 원본은 변경하지 않습니다.`,'pdf.operation':'작업','pdf.outputName':'결과 파일 이름','pdf.run':'처리 시작','pdf.running':'문서를 처리하는 중입니다. 큰 파일과 OCR은 시간이 걸릴 수 있습니다.','pdf.done':name=>`${name}을(를) 저장했습니다.`,'pdf.sourceList':'선택 파일','pdf.pages':'페이지','pdf.pagesHint':'예: 1-3,5 또는 all','pdf.password':'PDF 비밀번호','pdf.text':'텍스트','pdf.quality':'압축 강도','pdf.level.light':'낮음 (화질 우선)','pdf.level.balanced':'보통','pdf.level.strong':'높음 (용량 우선)','pdf.position':'위치','pdf.start':'시작 번호','pdf.dpi':'해상도 (DPI)','pdf.format':'출력 형식','pdf.languages':'인식 언어','pdf.lang.ko':'한국어','pdf.lang.en':'영어','pdf.lang.ja':'일본어','pdf.lang.zh':'중국어 간체','pdf.option.grayscale':'흑백으로 처리','pdf.option.deskew':'기울기 보정','pdf.option.force':'기존 텍스트도 다시 OCR','pdf.option.toc':'목차 생성','pdf.option.strict':'엄격한 표준 검사','pdf.option.regex':'정규식 사용','pdf.option.wholeWord':'단어 단위로 찾기','pdf.option.metadata':'메타데이터 제거','pdf.option.links':'링크 제거','pdf.option.formsOnly':'양식만 평면화','pdf.option.autoRotate':'사진 자동 회전','pdf.whitePercent':'빈 페이지 판정 (%)','pdf.opacity':'투명도','pdf.rotation':'회전 각도','pdf.fontSize':'글자 크기','pdf.mode':'배열 방식',
 'pdf.op.merge':'PDF 병합','pdf.op.split':'PDF 분할','pdf.op.remove_pages':'페이지 제거','pdf.op.organize':'페이지 재배열','pdf.op.rotate':'페이지 회전','pdf.op.crop':'여백 자동 자르기','pdf.op.compress':'PDF 압축','pdf.op.repair':'PDF 복구','pdf.op.ocr':'검색 가능한 PDF (OCR)','pdf.op.page_numbers':'페이지 번호 추가','pdf.op.watermark':'워터마크 추가','pdf.op.protect':'비밀번호 설정','pdf.op.unlock':'비밀번호 제거','pdf.op.sanitize':'위험 요소 정리','pdf.op.flatten':'양식·주석 평면화','pdf.op.remove_blanks':'빈 페이지 제거','pdf.op.redact_text':'텍스트 영구 가림','pdf.op.images_to_pdf':'이미지를 PDF로','pdf.op.file_to_pdf':'문서를 PDF로','pdf.op.pdf_to_images':'PDF를 이미지로','pdf.op.pdf_to_word':'PDF를 Word로','pdf.op.pdf_to_presentation':'PDF를 PowerPoint로','pdf.op.pdf_to_excel':'PDF를 Excel로','pdf.op.pdf_to_markdown':'PDF를 Markdown으로','pdf.op.pdf_to_pdfa':'PDF/A 보존 형식으로','pdf.op.extract_images':'포함 이미지 추출',
 'error.invalid-pdf-tool-dto':'PDF 도구 요청을 확인하세요.','error.invalid-pdf-tool-input-count':'이 작업에 필요한 파일 수가 맞지 않습니다.','error.pdf-tool-input-unsupported':'선택한 파일 형식은 이 작업에서 지원하지 않습니다.','error.pdf-tool-source-too-large':'선택 파일이 변환 허용 크기를 초과합니다.','error.pdf-tool-invalid-pages':'페이지 범위를 확인하세요.','error.pdf-tool-invalid-option':'작업 옵션을 확인하세요.','error.pdf-tool-invalid-password':'PDF 비밀번호를 입력하세요.','error.pdf-tool-processing-failed':'문서를 처리하지 못했습니다. 파일 손상 또는 지원되지 않는 구조인지 확인하세요.','error.pdf-tool-result-too-large':'변환 결과가 허용 크기를 초과합니다.','error.pdf-tool-timeout':'문서 처리 시간이 초과되었습니다. 파일을 나누거나 다시 시도하세요.','error.pdf-tool-busy':'다른 문서 작업이 진행 중입니다. 잠시 후 다시 시도하세요.','error.pdf-tool-unavailable':'PDF 처리 엔진에 연결할 수 없습니다.','error.pdf-tool-empty-result':'PDF 처리 결과가 비어 있습니다.'
});
Object.assign(STRINGS.en,{
 'pdf.title':'PDF tools','pdf.menu':'Document tools','pdf.selectionTip':'Convert selected','pdf.subtitle':n=>`Process ${n} file${n===1?'':'s'} inside this NAS. Originals are not changed.`,'pdf.operation':'Operation','pdf.outputName':'Output file name','pdf.run':'Start processing','pdf.running':'Processing the document. Large files and OCR may take a while.','pdf.done':name=>`${name} was saved.`,'pdf.sourceList':'Selected files','pdf.pages':'Pages','pdf.pagesHint':'Example: 1-3,5 or all','pdf.password':'PDF password','pdf.text':'Text','pdf.quality':'Compression strength','pdf.level.light':'Light (quality first)','pdf.level.balanced':'Balanced','pdf.level.strong':'Strong (size first)','pdf.position':'Position','pdf.start':'Starting number','pdf.dpi':'Resolution (DPI)','pdf.format':'Output format','pdf.languages':'Recognition languages','pdf.lang.ko':'Korean','pdf.lang.en':'English','pdf.lang.ja':'Japanese','pdf.lang.zh':'Simplified Chinese','pdf.option.grayscale':'Convert to grayscale','pdf.option.deskew':'Deskew pages','pdf.option.force':'OCR pages that already contain text','pdf.option.toc':'Generate table of contents','pdf.option.strict':'Strict standards validation','pdf.option.regex':'Use regular expression','pdf.option.wholeWord':'Match whole words','pdf.option.metadata':'Remove metadata','pdf.option.links':'Remove links','pdf.option.formsOnly':'Flatten forms only','pdf.option.autoRotate':'Auto-rotate photos','pdf.whitePercent':'Blank page threshold (%)','pdf.opacity':'Opacity','pdf.rotation':'Rotation','pdf.fontSize':'Font size','pdf.mode':'Arrangement',
 'pdf.op.merge':'Merge PDFs','pdf.op.split':'Split PDF','pdf.op.remove_pages':'Remove pages','pdf.op.organize':'Organize pages','pdf.op.rotate':'Rotate pages','pdf.op.crop':'Auto-crop margins','pdf.op.compress':'Compress PDF','pdf.op.repair':'Repair PDF','pdf.op.ocr':'Searchable PDF (OCR)','pdf.op.page_numbers':'Add page numbers','pdf.op.watermark':'Add watermark','pdf.op.protect':'Protect with password','pdf.op.unlock':'Remove password','pdf.op.sanitize':'Sanitize PDF','pdf.op.flatten':'Flatten forms and annotations','pdf.op.remove_blanks':'Remove blank pages','pdf.op.redact_text':'Permanently redact text','pdf.op.images_to_pdf':'Images to PDF','pdf.op.file_to_pdf':'Document to PDF','pdf.op.pdf_to_images':'PDF to images','pdf.op.pdf_to_word':'PDF to Word','pdf.op.pdf_to_presentation':'PDF to PowerPoint','pdf.op.pdf_to_excel':'PDF to Excel','pdf.op.pdf_to_markdown':'PDF to Markdown','pdf.op.pdf_to_pdfa':'Convert to archival PDF/A','pdf.op.extract_images':'Extract embedded images',
 'error.invalid-pdf-tool-dto':'Check the PDF tool request.','error.invalid-pdf-tool-input-count':'This operation needs a different number of files.','error.pdf-tool-input-unsupported':'The selected file type is not supported by this operation.','error.pdf-tool-source-too-large':'The selected files exceed the conversion size limit.','error.pdf-tool-invalid-pages':'Check the page range.','error.pdf-tool-invalid-option':'Check the operation options.','error.pdf-tool-invalid-password':'Enter the PDF password.','error.pdf-tool-processing-failed':'The document could not be processed. Check whether it is damaged or unsupported.','error.pdf-tool-result-too-large':'The converted result exceeds the size limit.','error.pdf-tool-timeout':'Document processing timed out. Split the file or try again.','error.pdf-tool-busy':'Other document jobs are running. Try again shortly.','error.pdf-tool-unavailable':'The PDF processing engine is unavailable.','error.pdf-tool-empty-result':'The PDF tool returned an empty result.'
});
Object.assign(STRINGS.ko,{'upload.cancelAll':'전체 취소','upload.cancelAllConfirm':'진행 중인 업로드와 서버의 임시 예약을 모두 취소할까요?','upload.cancelledAll':'업로드를 모두 취소하고 서버 정리를 시작했습니다.'});
Object.assign(STRINGS.en,{'upload.cancelAll':'Cancel all','upload.cancelAllConfirm':'Cancel all active uploads and release their server reservations?','upload.cancelledAll':'All uploads were cancelled; server cleanup has started.'});
Object.assign(STRINGS.ko,{'preview.videoPreparing':'동영상 재생 준비 중…','preview.videoBuffering':'동영상 버퍼링 중…','preview.videoReady':'재생 준비가 끝났습니다.','preview.videoFailed':'동영상을 불러오지 못했습니다.'});
Object.assign(STRINGS.en,{'preview.videoPreparing':'Preparing video playback…','preview.videoBuffering':'Buffering video…','preview.videoReady':'Playback is ready.','preview.videoFailed':'Could not load the video.'});
Object.assign(STRINGS.ko,{'vault.filePreparing':'보안 파일 미리보기를 준비하는 중입니다…','vault.fileBuffering':(done,total)=>`보안 파일 준비 중 · ${fmt(done)} / ${fmt(total)}`,'vault.fileReady':'미리보기 준비가 끝났습니다.','vault.mediaFailed':'보안 파일을 읽지 못했습니다. 내려받기를 이용해 주세요.'});
Object.assign(STRINGS.en,{'vault.filePreparing':'Preparing the secure-file preview…','vault.fileBuffering':(done,total)=>`Preparing secure file · ${fmt(done)} / ${fmt(total)}`,'vault.fileReady':'Preview is ready.','vault.mediaFailed':'Could not read the secure file. Use Download instead.'});
Object.assign(STRINGS.ko,{
 'oidc.loginWith':label=>`${label}(으)로 로그인`,'oidc.separator':'또는','oidc.title':'조직 Single Sign-On','oidc.subtitle':'조직 계정을 현재 shNAS 계정과 연결해 비밀번호 없이 로그인할 수 있습니다.','oidc.connect':'조직 계정 연결','oidc.linked':'연결됨','oidc.notLinked':'연결되지 않음','oidc.lastLogin':value=>`마지막 SSO 로그인 ${value}`,'oidc.connecting':'인증 공급자로 이동합니다…','oidc.failed':'Single Sign-On 인증을 완료하지 못했습니다. 다시 시도하거나 관리자에게 문의하세요.','oidc.adminTitle':'Single Sign-On','oidc.adminSubtitle':'OIDC 공급자와 로컬 계정 연결을 관리합니다. 관리자 권한은 claim에서 자동 부여하지 않습니다.','oidc.autoProvision':'자동 계정 생성','oidc.requiredGroup':'필수 그룹','oidc.manualLink':'계정 직접 연결','oidc.subject':'공급자 subject','oidc.unlink':'연결 해제','oidc.unlinkConfirm':name=>`${name}의 SSO 연결을 해제하고 활성 세션을 모두 종료할까요?`,'oidc.saved':'SSO 계정을 연결했습니다.','oidc.unlinked':'SSO 연결을 해제하고 해당 사용자의 세션을 종료했습니다.','oidc.disabled':'OIDC가 서버에 설정되지 않았습니다.'
});
Object.assign(STRINGS.en,{
 'oidc.loginWith':label=>`Continue with ${label}`,'oidc.separator':'or','oidc.title':'Organization single sign-on','oidc.subtitle':'Link your organization identity to this shNAS account for passwordless sign-in.','oidc.connect':'Link organization account','oidc.linked':'Linked','oidc.notLinked':'Not linked','oidc.lastLogin':value=>`Last SSO sign-in ${value}`,'oidc.connecting':'Redirecting to the identity provider…','oidc.failed':'Single sign-on could not be completed. Try again or contact an administrator.','oidc.adminTitle':'Single sign-on','oidc.adminSubtitle':'Manage the OIDC provider and local account bindings. Claims never grant administrator privileges automatically.','oidc.autoProvision':'Automatic account creation','oidc.requiredGroup':'Required group','oidc.manualLink':'Link account manually','oidc.subject':'Provider subject','oidc.unlink':'Unlink','oidc.unlinkConfirm':name=>`Unlink SSO for ${name} and revoke all active sessions?`,'oidc.saved':'The SSO identity was linked.','oidc.unlinked':'The SSO identity was unlinked and that user’s sessions were revoked.','oidc.disabled':'OIDC is not configured on this server.'
});
Object.assign(STRINGS.ko,{
 'ldap.loginWith':label=>`${label} 계정으로 로그인`,'ldap.title':'LDAP / Active Directory','ldap.subtitle':'조직 디렉터리 계정을 현재 shNAS 계정과 안전하게 연결합니다.','ldap.connect':'디렉터리 계정 연결','ldap.linked':'연결됨','ldap.notLinked':'연결되지 않음','ldap.lastLogin':value=>`마지막 디렉터리 로그인 ${value}`,'ldap.directoryUsername':'디렉터리 사용자 이름','ldap.directoryPassword':'디렉터리 비밀번호','ldap.login':'디렉터리 로그인','ldap.linkModalTitle':'디렉터리 계정 연결','ldap.linkHint':'디렉터리 비밀번호는 계정 확인에만 사용하며 shNAS에 저장하지 않습니다.','ldap.adminTitle':'LDAP / Active Directory','ldap.adminSubtitle':'안정적인 디렉터리 식별자와 로컬 계정의 연결을 관리합니다. 디렉터리 계정에 관리자 권한을 자동 부여하지 않습니다.','ldap.autoProvision':'자동 계정 생성','ldap.requiredGroup':'필수 그룹','ldap.manualLink':'계정 직접 연결','ldap.unlink':'연결 해제','ldap.unlinkConfirm':name=>`${name}의 디렉터리 연결을 해제하고 활성 세션을 모두 종료할까요?`,'ldap.saved':'디렉터리 계정을 연결했습니다.','ldap.unlinked':'디렉터리 연결을 해제하고 해당 사용자의 세션을 종료했습니다.','ldap.disabled':'LDAP가 서버에 설정되지 않았습니다.','error.ldap-unavailable':'조직 디렉터리에 연결할 수 없습니다. 잠시 후 다시 시도하세요.','error.ldap-disabled':'LDAP 로그인이 설정되지 않았습니다.','error.ldap-required-group-missing':'이 디렉터리 계정은 허용된 그룹에 속하지 않습니다.'
});
Object.assign(STRINGS.en,{
 'ldap.loginWith':label=>`Sign in with ${label}`,'ldap.title':'LDAP / Active Directory','ldap.subtitle':'Securely link your organization directory identity to this shNAS account.','ldap.connect':'Link directory account','ldap.linked':'Linked','ldap.notLinked':'Not linked','ldap.lastLogin':value=>`Last directory sign-in ${value}`,'ldap.directoryUsername':'Directory username','ldap.directoryPassword':'Directory password','ldap.login':'Directory sign-in','ldap.linkModalTitle':'Link directory account','ldap.linkHint':'Your directory password is used only to verify the account and is never stored by shNAS.','ldap.adminTitle':'LDAP / Active Directory','ldap.adminSubtitle':'Manage stable directory identities and local account bindings. Directory identities never receive administrator privileges automatically.','ldap.autoProvision':'Automatic account creation','ldap.requiredGroup':'Required group','ldap.manualLink':'Link account manually','ldap.unlink':'Unlink','ldap.unlinkConfirm':name=>`Unlink the directory identity for ${name} and revoke all active sessions?`,'ldap.saved':'The directory identity was linked.','ldap.unlinked':'The directory identity was unlinked and that user’s sessions were revoked.','ldap.disabled':'LDAP is not configured on this server.','error.ldap-unavailable':'The organization directory is unavailable. Try again shortly.','error.ldap-disabled':'LDAP sign-in is not configured.','error.ldap-required-group-missing':'This directory account is not in an allowed group.'
});
Object.assign(STRINGS.ko,{'ldap.lastLogin':value=>`마지막 디렉터리 자격 증명 확인 ${value}`});
Object.assign(STRINGS.en,{'ldap.lastLogin':value=>`Last directory credential verification ${value}`});
Object.assign(STRINGS.ko,{
 'stepup.title':'계정 보안 확인','stepup.hint':'이 변경에 사용할 기존 인증수단을 확인합니다. 확인은 현재 세션과 이 작업에만 적용됩니다.','stepup.password':'현재 비밀번호','stepup.totp':'등록된 인증 앱','stepup.passkey':'등록된 패스키로 확인','stepup.confirm':'확인하고 계속','stepup.working':'인증수단을 확인하는 중입니다…','stepup.replaceTotp':'인증 앱 교체','stepup.federated':'SSO만 사용하는 계정은 등록된 인증 앱이나 패스키를 사용하세요. 사용할 수단이 없으면 관리자에게 계정 복구를 요청하세요.','stepup.impact':'인증수단을 변경하면 다른 세션과 앱 비밀번호·동기화 토큰이 해제됩니다. 연결한 앱에서 다시 인증해야 합니다.',
 'error.step-up-required':'이 작업을 위해 인증수단을 다시 확인하세요.','error.step-up-session-invalid':'로그인 또는 인증수단이 변경되었습니다. 다시 로그인하고 시도하세요.','error.step-up-existing-factor-required':'등록된 인증 앱의 새 코드 또는 기존 패스키로 확인하세요.','error.step-up-forbidden':'현재 계정 상태에서는 보안 설정을 변경할 수 없습니다.','error.step-up-method-unavailable':'등록된 인증 앱·패스키를 사용하거나 관리자에게 계정 복구를 요청하세요.','error.step-up-throttled':'보안 확인 요청이 많습니다. 잠시 후 다시 시도하세요.','error.step-up-capacity':'보안 확인 요청이 많습니다. 잠시 후 다시 시도하세요.','error.passkey-login-throttled':'패스키 요청이 많습니다. 잠시 후 다시 시도하세요.','error.passkey-verification-failed':'패스키를 확인하지 못했습니다. 다시 시도하세요.','error.passkey-challenge-invalid':'패스키 요청이 만료되거나 로그인 상태가 바뀌었습니다. 다시 시도하세요.','error.passkey-limit':'등록 가능한 패스키 수에 도달했습니다. 기존 항목을 확인하세요.','error.two-factor-replayed':'이미 사용한 인증 코드입니다. 새 코드가 표시되면 다시 시도하세요.','error.totp-enrollment-conflict':'인증 앱 등록 상태가 바뀌었습니다. 설정에서 다시 시작하세요.','error.totp-enrollment-missing':'이 로그인 세션에서 시작한 인증 앱 등록이 없습니다.','error.totp-enrollment-expired':'인증 앱 등록 시간이 만료되었습니다. 다시 시작하세요.','error.invalid-step-up-dto':'보안 확인 요청을 처리할 수 없습니다. 앱을 새로고침하세요.','error.invalid-step-up-purpose':'보안 확인 대상 작업이 올바르지 않습니다.','error.invalid-step-up-target':'보안 확인 대상이 바뀌었습니다. 새로고침하고 다시 시도하세요.'
});
Object.assign(STRINGS.en,{
 'stepup.title':'Verify account security','stepup.hint':'Verify an existing authentication method for this change. Verification applies only to this session and action.','stepup.password':'Current password','stepup.totp':'Enrolled authenticator','stepup.passkey':'Verify with an enrolled passkey','stepup.confirm':'Verify and continue','stepup.working':'Verifying your authentication method…','stepup.replaceTotp':'Replace authenticator','stepup.federated':'SSO-only accounts must use an enrolled authenticator or passkey. If none is available, ask an administrator for account recovery.','stepup.impact':'Changing an authentication method revokes other sessions, app passwords and sync tokens. Connected apps must sign in again.',
 'error.step-up-required':'Verify your authentication method again for this action.','error.step-up-session-invalid':'Your login or authentication methods changed. Sign in and try again.','error.step-up-existing-factor-required':'Use a fresh code from the enrolled authenticator or an existing passkey.','error.step-up-forbidden':'The current account state does not allow security changes.','error.step-up-method-unavailable':'Use an enrolled authenticator or passkey, or contact an administrator for account recovery.','error.step-up-throttled':'Too many security checks. Please try again shortly.','error.step-up-capacity':'Too many security checks. Please try again shortly.','error.passkey-login-throttled':'Too many passkey requests. Please try again shortly.','error.passkey-verification-failed':'The passkey could not be verified. Please try again.','error.passkey-challenge-invalid':'The passkey request expired or your login changed. Please try again.','error.passkey-limit':'The passkey limit has been reached. Review existing entries.','error.two-factor-replayed':'That code was already used. Wait for the next code and try again.','error.totp-enrollment-conflict':'Authenticator setup changed. Restart setup in settings.','error.totp-enrollment-missing':'No authenticator setup belongs to this login session.','error.totp-enrollment-expired':'Authenticator setup expired. Please start again.','error.invalid-step-up-dto':'The verification request could not be processed. Refresh the app.','error.invalid-step-up-purpose':'The verification action is invalid.','error.invalid-step-up-target':'The verification target changed. Refresh and try again.'
});
function systemLocale(){
 for(const tag of (navigator.languages&&navigator.languages.length?navigator.languages:[navigator.language||'en'])){
  const base=String(tag).toLowerCase().split('-')[0];
  if(LOCALES.includes(base))return base;
 }
 return 'en';
}
let localePreference=localStorage.getItem('shnas-locale')||'';
if(!LOCALES.includes(localePreference))localePreference='';
let locale=localePreference||systemLocale();
function t(key,...args){
 const entry=STRINGS[locale]?.[key]??STRINGS.en[key];
 if(typeof entry==='function')return entry(...args);
 return entry??key;
}
function applyLocale(){
 document.documentElement.lang=locale;
 for(const el of $$('[data-i18n]'))el.textContent=t(el.dataset.i18n);
 for(const el of $$('[data-i18n-placeholder]'))el.placeholder=t(el.dataset.i18nPlaceholder);
 for(const el of $$('[data-i18n-label]'))el.setAttribute('aria-label',t(el.dataset.i18nLabel));
 applyTips(document);
 syncDocumentTitle();
}
// Nodes built after the initial locale pass need their own tooltip labels.
function applyTips(root){
 for(const el of (root||document).querySelectorAll('[data-tip-key]')){
  const label=t(el.dataset.tipKey);
  el.setAttribute('aria-label',label);
  el.dataset.tip=label;
 }
}
function setLocalePreference(value){
 localePreference=LOCALES.includes(value)?value:'';
 locale=localePreference||systemLocale();
 if(localePreference)localStorage.setItem('shnas-locale',localePreference);
 else localStorage.removeItem('shnas-locale');
 applyLocale();
 document.dispatchEvent(new CustomEvent('shnas:locale'));
 // Remember the choice on the account so other devices open in the same language.
 if(me&&!me.guest&&csrf&&me.profile&&me.profile.locale!==localePreference){
  const next={...me.profile,locale:localePreference};
  post('/api/v2/me/profile',{v:1,...next}).then(()=>{me.profile=next}).catch(()=>{});
 }
}
window.addEventListener('languagechange',()=>{if(!localePreference){locale=systemLocale();applyLocale();document.dispatchEvent(new CustomEvent('shnas:locale'))}});
// Accepts a selector or an element, so nodes built at runtime can use it too.
function setIcon(target,id){const el=typeof target==='string'?$(target):target;const use=el?.querySelector('use');if(use)use.setAttribute('href','#'+id)}
function segmented(name,options,current){
 return `<div class="segmented" role="radiogroup" aria-label="${esc(name)}">`+options.map(o=>
  `<button type="button" role="radio" aria-checked="${o.value===current}" data-value="${esc(o.value)}">${esc(o.label)}</button>`
 ).join('')+'</div>';
}
function openPasswordChange(){
 modal(`<h2 id="modalTitle">${esc(t('settings.changePassword'))}</h2>
  <form id="passwordChangeForm" class="form">
   <input class="sr-only" name="username" autocomplete="username" tabindex="-1" value="${esc(me?.username||'')}">
   <label>${esc(t('field.currentPassword'))}<input name="current" type="password" autocomplete="current-password" required></label>
   <label>${esc(t('field.newPassword'))}<input name="next" type="password" minlength="8" autocomplete="new-password" required></label>
   <p class="muted" id="policyHint"></p>
   <button class="lime" type="submit">${esc(t('action.save'))}</button>
   <p id="passwordChangeError" class="error" role="alert"></p>
  </form>`);
 renderPolicyHint('#policyHint');
 $('#passwordChangeForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget,generation=sessionGeneration;
  try{
   await post('/api/v2/me/password',{current_password:form.current.value,new_password:form.next.value},{sessionGeneration:generation});
   if(generation!==sessionGeneration)return;
   $('#modal').close();
   toast(t('toast.passwordChanged'));
   showLogin();
  }catch(error){$('#passwordChangeError').textContent=error.message}
 };
}
// Sync credentials bind exactly one namespace. Legacy credentials remain home-only.
function syncScopeValid(value){return typeof value==='string'&&(value==='home'||value==='shared'||/^team:[A-Za-z0-9_-]{1,64}$/.test(value))}
function syncProtocolScope(version,selected){return version===1?selected==='home':version===2&&syncScopeValid(selected)}
function syncNameValid(value){return typeof value==='string'&&[...value].length>0&&[...value].length<=64&&!/[\u0000-\u001f\u007f-\u009f]/.test(value)}
function syncTokenDto(value){
 if(!value||!syncProtocolScope(value.v,value.scope)||!syncNameValid(value.name)||!Number.isSafeInteger(value.created)||!Number.isSafeInteger(value.expires)||value.created<0||value.expires<=value.created||typeof value.token!=='string')return false;
 const match=/^st([12])\.([A-Za-z0-9_-]{20,64})\.([A-Za-z0-9_-]{40,64})$/.exec(value.token);
 return !!match&&Number(match[1])===value.v&&match[2]===value.id;
}
function syncTokenListDto(value){return !!value&&[1,2].includes(value.v)&&Array.isArray(value.items)&&value.items.every(item=>!!item&&typeof item.id==='string'&&/^[A-Za-z0-9_-]{20,64}$/.test(item.id)&&syncNameValid(item.name)&&syncProtocolScope(item.protocol_version??1,item.scope)&&Number.isSafeInteger(item.expires)&&typeof item.active==='boolean'&&typeof item.revoked==='boolean')}
function syncScopeLabel(selected,name=''){const label=selected==='home'?t('sync.home'):selected==='shared'?t('sync.shared'):name||selected;return label===selected?selected:`${label} (${selected})`}
function syncWritableScopes(value){
 if(value?.v!==1||!Array.isArray(value.folders)||value.folders.some(folder=>!folder||!syncScopeValid('team:'+folder.id)||typeof folder.name!=='string'||!['read','write','manage'].includes(folder.access)))throw Error(t('error.badResponse',t('sync.title')));
 const seen=new Set(['home','shared']),result=[{scope:'home',name:''},{scope:'shared',name:''}];
 for(const folder of value.folders)if(['write','manage'].includes(folder.access)&&!seen.has('team:'+folder.id)){seen.add('team:'+folder.id);result.push({scope:'team:'+folder.id,name:folder.name})}
 return result;
}
function syncEnrollmentDto(value,code){return !!value&&[1,2].includes(value.v)&&syncNameValid(value.name)&&Number.isSafeInteger(value.ttl_days)&&value.ttl_days>=1&&value.ttl_days<=365&&typeof value.user_code==='string'&&value.user_code===code.toUpperCase()&&['pending','approved','denied','delivered','acknowledged','expired'].includes(value.state)&&(value.v===1?(value.scope===undefined||value.scope==='home'):syncScopeValid(value.scope)&&typeof value.scope_name==='string')}
function syncEnrollmentDecision(value){return Object.freeze(value.v===1?{v:1,user_code:value.user_code}:{v:2,user_code:value.user_code,scope:value.scope})}
function syncDecisionDto(value,decision,approve){return !!value&&value.v===decision.v&&value.user_code===decision.user_code&&value.state===(approve?'approved':'denied')&&value.approved===approve&&(decision.v===1?(value.scope===undefined||value.scope==='home'):value.scope===decision.scope)}
function syncShellArgument(value){return "'"+String(value).replaceAll("'","'\\''")+"'"}
function syncLaunchCommand(value){if(!syncTokenDto(value))throw Error(t('error.badResponse',t('sync.title')));return `SHNAS_SYNC_TOKEN=${syncShellArgument(value.token)} shnas-sync --server ${syncShellArgument(location.origin)} --local FOLDER --scope ${syncShellArgument(value.scope)} --direction two-way --once`}
// A late response must never populate or close a dialog belonging to another
// account or action. Closing/replacing an owned dialog cancels its requests.
function syncDialogLease(anchor,onCancel=()=>{}){
 const generation=sessionGeneration,owner=me?.id,dialog=$('#modal'),body=$('#modalBody'),controller=new AbortController();let finished=false;
 const current=()=>!finished&&!controller.signal.aborted&&generation===sessionGeneration&&owner===me?.id&&!!owner&&dialog.open&&anchor.isConnected&&body.contains(anchor);
 const finish=()=>{if(finished)return;finished=true;observer.disconnect();dialog.removeEventListener('close',cancel);window.removeEventListener('pagehide',cancel)};
 const cancel=()=>{if(finished)return;controller.abort();onCancel();finish()};
 const observer=new MutationObserver(()=>{if(!current())cancel()});observer.observe(body,{childList:true,subtree:true});dialog.addEventListener('close',cancel);window.addEventListener('pagehide',cancel);
 return {current,finish,cancel,options:{signal:controller.signal,sessionGeneration:generation},check(){if(!current())throw new DOMException('Sync dialog closed','AbortError')}};
}
async function copySyncText(value,message){try{await navigator.clipboard.writeText(value);toast(t(message))}catch{const input=$('#syncTokenValue');if(input){input.focus();input.select()}toast(t('totp.secretCopyFailed'),true)}}
function showSyncToken(value){
 if(!syncTokenDto(value))throw Error(t('error.badResponse',t('sync.title')));
 let command=syncLaunchCommand(value),token=value.token;
 modal(`<section id="syncIssuedToken"><h2 id="modalTitle">${esc(t('sync.tokenCreated'))}</h2><p class="muted">${esc(t('sync.tokenOnce'))}</p><dl class="detail-list"><div><dt>${esc(t('sync.target'))}</dt><dd>${esc(syncScopeLabel(value.scope))}</dd></div></dl><label>${esc(t('sync.tokenName'))}<input value="${esc(value.name)}" readonly></label><label>SHNAS_SYNC_TOKEN<input id="syncTokenValue" value="${esc(token)}" readonly autocomplete="off" spellcheck="false"></label><div class="button-row"><button id="copySyncToken" class="lime" type="button">${esc(t('sync.tokenCopy'))}</button><button id="copySyncCommand" type="button">${esc(t('sync.commandCopy'))}</button></div><pre class="code-block"><code>${esc(command)}</code></pre></section>`);
 const anchor=$('#syncIssuedToken'),tokenButton=$('#copySyncToken'),commandButton=$('#copySyncCommand');
 const lease=syncDialogLease(anchor,()=>{token='';command='';anchor.querySelectorAll('input').forEach(input=>{input.value='';input.removeAttribute('value')});anchor.querySelector('code').textContent='';tokenButton.onclick=commandButton.onclick=null});
 tokenButton.onclick=()=>{if(lease.current())void copySyncText(token,'sync.tokenCopied')};commandButton.onclick=()=>{if(lease.current())void copySyncText(command,'sync.commandCopied')};
}
let syncTokenLoadGeneration=0;
async function loadSyncTokens(){
 const card=$('#desktopSyncCard'),list=$('#syncTokenList'),status=$('#syncTokenStatus');if(!card||!list||!status)return;card.classList.toggle('hidden',!capabilities.sync_tokens||!!me?.guest);if(!capabilities.sync_tokens||me?.guest)return;
 const generation=sessionGeneration,owner=me?.id,load=++syncTokenLoadGeneration,current=()=>generation===sessionGeneration&&owner===me?.id&&load===syncTokenLoadGeneration&&$('#syncTokenList')===list;status.textContent=t('sync.tokensLoading');
 try{
  const data=await json('/api/v2/sync/tokens',{sessionGeneration:generation});if(!current())return;if(!syncTokenListDto(data))throw Error(t('error.badResponse',t('sync.title')));
  status.textContent=data.items.length?'':t('sync.tokensEmpty');
  list.innerHTML=data.items.map(item=>{const state=item.revoked?t('sync.revoked'):item.active?'':t('sync.expired'),used=item.last_used?t('sync.lastUsed',dateTime(item.last_used)):t('sync.neverUsed');return `<article class="lifecycle-row"><div><b>${esc(item.name)}</b><small>${esc(syncScopeLabel(item.scope))} · ${esc(used)} · ${esc(t('sync.expires',dateTime(item.expires)))}${state?` · ${esc(state)}`:''}</small></div>${item.active?`<button class="danger" data-sync-revoke="${esc(item.id)}" data-sync-name="${esc(item.name)}">${esc(t('sync.revoke'))}</button>`:''}</article>`}).join('');
  for(const button of list.querySelectorAll('[data-sync-revoke]'))button.onclick=async()=>{if(!current()||!confirm(t('sync.revokeConfirm',button.dataset.syncName)))return;button.disabled=true;try{await request(`/api/v2/sync/tokens/${encodeURIComponent(button.dataset.syncRevoke)}`,{method:'DELETE',sessionGeneration:generation});if(current()){toast(t('sync.tokenRevoked'));void loadSyncTokens()}}catch(error){if(current()){status.textContent=error.message;button.disabled=false}}};
 }catch(error){if(current())status.textContent=error.message}
}
async function createSyncToken(){
 modal(`<h2 id="modalTitle">${esc(t('sync.createToken'))}</h2><p class="muted">${esc(t('sync.tokenHint'))}</p><form id="syncTokenForm" class="form"><label>${esc(t('sync.tokenName'))}<input name="name" maxlength="64" autocomplete="off" required autofocus></label><label>${esc(t('sync.target'))}<select name="scope" required disabled></select></label><p class="muted">${esc(t('sync.scopeHint'))}</p><label>${esc(t('sync.tokenTtl'))}<input name="ttl" type="number" min="1" max="365" value="90" required></label><button class="lime" disabled>${esc(t('sync.tokenCreate'))}</button><p id="syncTokenCreateStatus" class="error" role="alert"></p></form>`);
 const form=$('#syncTokenForm'),status=$('#syncTokenCreateStatus'),button=form.querySelector('button'),lease=syncDialogLease(form);let choices=[],submitted=false;
 form.onsubmit=async event=>{
  event.preventDefault();if(submitted||!lease.current())return;const requestedScope=form.elements.scope.value,name=form.elements.name.value.trim(),ttl=Number(form.elements.ttl.value);
  if(!choices.some(choice=>choice.scope===requestedScope)||!syncNameValid(name)||!Number.isInteger(ttl)||ttl<1||ttl>365){status.textContent=t('error.badResponse',t('sync.title'));return}
  submitted=true;button.disabled=true;form.elements.scope.disabled=true;status.textContent='';
  try{
   const value=await post('/api/v2/sync/tokens',{v:2,name,ttl_days:ttl,scope:requestedScope},lease.options);lease.check();
   if(!syncTokenDto(value)||value.v!==2||value.scope!==requestedScope||value.name!==name)throw Error(t('error.badResponse',t('sync.title')));
   lease.finish();showSyncToken(value);void loadSyncTokens();
  }catch(error){if(lease.current()){const rejected=Number.isInteger(error.status)&&error.status>=400&&error.status<500;status.textContent=rejected?error.message:t('sync.createUncertain');if(rejected){submitted=false;button.disabled=false;form.elements.scope.disabled=false}}}
 };
 try{const value=await json('/api/v2/folders',lease.options);lease.check();choices=syncWritableScopes(value);form.elements.scope.innerHTML=choices.map(choice=>`<option value="${esc(choice.scope)}">${esc(syncScopeLabel(choice.scope,choice.name))}</option>`).join('');form.elements.scope.disabled=false;button.disabled=false;}catch(error){if(lease.current())status.textContent=error.message}
}
let syncEnrollmentShown='';
function clearSyncEnrollmentQuery(expected){const url=new URL(location.href);if(expected&&url.searchParams.get('sync_enroll')?.toUpperCase()!==expected.toUpperCase())return;url.searchParams.delete('sync_enroll');history.replaceState(history.state,'',url.pathname+url.search+url.hash)}
async function openSyncEnrollmentFromQuery(){
 const code=(new URLSearchParams(location.search).get('sync_enroll')||'').toUpperCase(),generation=sessionGeneration,owner=me?.id,key=`${generation}:${owner}:${code}`;
 if(!/^[A-Z2-7]{4}-[A-Z2-7]{4}$/.test(code)||syncEnrollmentShown===key||!me||me.guest)return;syncEnrollmentShown=key;
 const body=$('#modalBody'),previous=body.firstChild,wasOpen=$('#modal').open,current=()=>generation===sessionGeneration&&owner===me?.id&&syncEnrollmentShown===key;
 try{
  const value=await json(`/api/v2/sync/enroll/status?code=${encodeURIComponent(code)}`,{sessionGeneration:generation});if(!current())return;if(!syncEnrollmentDto(value,code))throw Error(t('error.badResponse',t('sync.title')));
  if(value.state!=='pending'){clearSyncEnrollmentQuery(code);toast(t(['approved','delivered','acknowledged'].includes(value.state)?'sync.enrollApproved':'sync.enrollDenied'));return}
  if(body.firstChild!==previous||$('#modal').open!==wasOpen){syncEnrollmentShown='';return}
  const decision=syncEnrollmentDecision(value),selected=value.v===1?'home':value.scope;
  modal(`<section id="syncEnrollmentReview"><h2 id="modalTitle">${esc(t('sync.enrollTitle'))}</h2><p>${esc(t('sync.enrollHint',value.name))}</p><dl class="detail-list"><div><dt>${esc(t('sync.enrollCode'))}</dt><dd><strong>${esc(value.user_code)}</strong></dd></div><div><dt>${esc(t('sync.tokenName'))}</dt><dd>${esc(value.name)}</dd></div><div><dt>${esc(t('sync.target'))}</dt><dd>${esc(syncScopeLabel(selected,value.scope_name))}</dd></div></dl><p class="muted">${esc(t('sync.enrollLifetime',value.ttl_days))}</p><div class="modal-actions"><button id="syncEnrollApprove" class="lime" type="button">${esc(t('sync.enrollApprove'))}</button><button id="syncEnrollDeny" class="danger" type="button">${esc(t('sync.enrollDeny'))}</button></div><p id="syncEnrollStatus" class="error" role="alert"></p></section>`);
  const anchor=$('#syncEnrollmentReview'),allow=$('#syncEnrollApprove'),deny=$('#syncEnrollDeny'),status=$('#syncEnrollStatus'),lease=syncDialogLease(anchor);let submitted=false;
  const decide=async approve=>{
   if(submitted||!lease.current())return;submitted=true;allow.disabled=deny.disabled=true;
   try{const result=await post(`/api/v2/sync/enroll/${approve?'approve':'deny'}`,decision,lease.options);lease.check();if(!syncDecisionDto(result,decision,approve))throw Error(t('error.badResponse',t('sync.title')));clearSyncEnrollmentQuery(code);lease.finish();$('#modal').close();toast(t(approve?'sync.enrollApproved':'sync.enrollDenied'));void loadSyncTokens();}
   catch(error){if(lease.current()){const rejected=Number.isInteger(error.status)&&error.status>=400&&error.status<500;status.textContent=rejected?error.message:t('sync.approvalUncertain');if(rejected){submitted=false;allow.disabled=deny.disabled=false}}}
  };allow.onclick=()=>decide(true);deny.onclick=()=>decide(false);
 }catch(error){if(current()){clearSyncEnrollmentQuery(code);toast(error.message,true)}}
}
function loadSettings(){
 const settingsGrid=$('#settingsPage .settings-grid');
 if(settingsGrid&&!$('#desktopSyncCard')){
  settingsGrid.insertAdjacentHTML('beforeend',`<article id="desktopSyncCard" class="setting-card hidden"><h3 data-i18n="sync.title"></h3><p class="muted" data-i18n="sync.subtitle"></p><p class="muted" data-i18n="sync.tokenHint"></p><button id="syncTokenCreate" class="lime" type="button" data-i18n="sync.createToken"></button><p class="muted" data-i18n="sync.clientBuild"></p><p id="syncTokenStatus" class="muted" role="status"></p><div id="syncTokenList" class="lifecycle-list"></div></article>`);
 }
 if(settingsGrid&&!$('#privacyModeCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="privacyModeCard" class="setting-card"><h3 data-i18n="privacy.title"></h3><p class="muted" data-i18n="privacy.subtitle"></p><button id="privacyModeToggle" type="button" aria-pressed="false"></button><p class="muted" data-i18n="privacy.hint"></p></article>`);
 if(settingsGrid&&!me?.guest&&!$('#oidcAccountCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="oidcAccountCard" class="setting-card hidden"><h3 data-i18n="oidc.title"></h3><p class="muted" data-i18n="oidc.subtitle"></p><p id="oidcAccountState" class="muted"></p><button id="oidcAccountConnect" class="lime" type="button" data-i18n="oidc.connect"></button><p id="oidcAccountStatus" class="muted" role="status"></p></article>`);
 if(settingsGrid&&!me?.guest&&!$('#ldapAccountCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="ldapAccountCard" class="setting-card hidden"><h3 data-i18n="ldap.title"></h3><p class="muted" data-i18n="ldap.subtitle"></p><p id="ldapAccountState" class="muted"></p><button id="ldapAccountConnect" class="lime" type="button" data-i18n="ldap.connect"></button><p id="ldapAccountStatus" class="muted" role="status"></p></article>`);
 const themeCard=$('#themeChoice')?.closest('.setting-card');
 if(settingsGrid&&themeCard&&!$('#customThemeCard'))themeCard.insertAdjacentHTML('afterend',`<article id="customThemeCard" class="setting-card"><h3 data-i18n="settings.customTheme"></h3><p class="muted" data-i18n="settings.customThemeHint"></p><label class="custom-theme-select"><span class="sr-only" data-i18n="settings.customTheme"></span><select id="customThemeChoice" aria-label="Custom theme"></select></label></article>`);
 applyLocale();
 const render=()=>{
  // Only two languages ship, so an explicit choice is clearer than a system option.
  $('#localeChoice').innerHTML=segmented(t('settings.language'),[
   {value:'ko',label:t('lang.ko')},{value:'en',label:t('lang.en')}],locale);
  $('#themeChoice').innerHTML=segmented(t('settings.theme'),THEMES.map(v=>({value:v,label:t('theme.'+v)})),preferredTheme());
  const customChoice=$('#customThemeChoice');
  if(customChoice){
   customChoice.innerHTML=CUSTOM_THEMES.map(v=>`<option value="${esc(v)}">${esc(t('customTheme.'+v))}</option>`).join('');
   customChoice.value=preferredCustomTheme();
   customChoice.onchange=()=>{setCustomTheme(customChoice.value);toast(t('customTheme.saved'))};
  }
  const bind=(host,apply)=>$$(`${host} button`).forEach(button=>button.onclick=()=>{
   $$(`${host} button`).forEach(other=>other.setAttribute('aria-checked',String(other===button)));
   apply(button.dataset.value);
  });
  bind('#localeChoice',value=>{setLocalePreference(value);render();toast(t('settings.saved'))});
  bind('#themeChoice',value=>{setTheme(value);toast(t('settings.saved'))});
 };
 render();
 if(me){
  $('#settingsUser').textContent=me.username;
  $('#settingsRole').textContent=t('role.'+(me.role==='admin'?'admin':'user'));
  $('#settingsQuota').textContent=me.quota_bytes?`${fmt(me.usage_bytes)} / ${fmt(me.quota_bytes)}`:'—';
 }
 // applyLocale() rewrites every [data-i18n] node, so the key has to move with the
 // heading rather than being assigned as text.
 const setStorageHeading=key=>{
  const node=$('#storageHeading');
  if(!node)return;
  node.dataset.i18n=key;
  node.textContent=t(key);
 };
 // The storage card answers "how much room do I have", so a plain user sees their
 // own quota. Appliance-wide figures belong to the admin dashboard, and only an
 // administrator can act on them.
 if(me?.role==='admin'){
  setStorageHeading('settings.storageAppliance');
  json('/api/v2/storage?scope=home').then(d=>{
   const storage=d.appliance||d;
   $('#settingsDiskTotal').textContent=fmt(storage.total);
   $('#settingsDiskFree').textContent=fmt(storage.free);
   $('#settingsPolicy').textContent=t('policy.appliance');
  }).catch(()=>{
   ['#settingsDiskTotal','#settingsDiskFree','#settingsPolicy'].forEach(id=>{if($(id))$(id).textContent='—'});
  });
 }else if(me){
  setStorageHeading('settings.storageMine');
  const quota=me.quota_bytes||0,used=me.usage_bytes||0;
  $('#settingsDiskTotal').textContent=quota?fmt(quota):t('label.unlimited');
  $('#settingsDiskFree').textContent=quota?fmt(Math.max(0,quota-used)):'—';
  $('#settingsPolicy').textContent=t('policy.quota');
 }
 applyGuestSettings();
 if(me?.guest)return;
 loadProfile();
 syncPrivacyControls();
 loadOidcStatus();
 loadLdapStatus();
 loadSyncTokens();
 $('#syncTokenCreate').onclick=createSyncToken;
 $('#privacyModeToggle').onclick=async()=>{
  const next=!privacyMode;const button=$('#privacyModeToggle');button.disabled=true;
  try{const saved=await post('/api/v2/me/privacy',{v:1,enabled:next});privacyMode=!!saved.enabled;if(me)me.privacy_mode=privacyMode;applyPrivacyShell();syncPrivacyControls();toast(t('privacy.saved'))}
  catch(error){toast(t('privacy.failed'),true)}finally{button.disabled=false}
 };
}
function syncPrivacyControls(){
 const button=$('#privacyModeToggle');if(!button)return;
 button.setAttribute('aria-pressed',String(privacyMode));button.textContent=t(privacyMode?'privacy.enabled':'privacy.disabled');button.classList.toggle('lime',privacyMode);
}
const VAULT_CLIENT_CHUNK=8*1024*1024,VAULT_DESKTOP_CHUNK=16*1024*1024,VAULT_VIDEO_CHUNK=4*1024*1024,VAULT_VIDEO_MOBILE_CHUNK=2*1024*1024,VAULT_MAX_CHUNK=32*1024*1024,VAULT_DEFAULT_ITERATIONS=600000,VAULT_MIN_PASSPHRASE=10,VAULT_CHECK_TEXT='shNAS-vault-check-v1',VAULT_HOME_PATH='__shnas_secure_folder__';
const vaultEncoder=new TextEncoder(),vaultDecoder=new TextDecoder();
let vaultDialogSession=false,vaultSessionId='',vaultFolders=[];
let vaultBrowseProgress={active:false,done:0,total:0,folderId:'',subpath:''};
let vaultUploadProgress={active:false,total:0,completed:0,current:0,currentName:''};
// Fetch a small first page so the first screen can paint quickly. Once the
// folder is open, background scans use larger pages to avoid turning a
// 500-file folder into dozens of network round trips. The ciphertext still
// gets checked as needed for nested-folder discovery; only visible rows and
// their nearby thumbnails are put into the DOM.
const VAULT_PAGE_LIMIT=128,VAULT_INITIAL_PAGE_LIMIT_MOBILE=24,VAULT_INITIAL_PAGE_LIMIT_DESKTOP=32,VAULT_METADATA_CACHE_VERSION=3,VAULT_METADATA_BATCH_MAX=1024,VAULT_EAGER_RENDER_LIMIT=2000;
function vaultInitialPageLimit(){return matchMedia('(max-width:768px)').matches?VAULT_INITIAL_PAGE_LIMIT_MOBILE:VAULT_INITIAL_PAGE_LIMIT_DESKTOP}
let vaultPageStates=new Map(),vaultMetadataCacheRecords=new Map(),vaultBrowseDemand=null,vaultBrowseCompletion=null,vaultMetadataRestoreGeneration=0,vaultMetadataRestorePending=null,vaultMetadataRestoreStarted=false;
function cancelVaultBrowse(){const demand=vaultBrowseDemand;vaultBrowseDemand=null;vaultBrowseCompletion=null;demand?.cancel?.()}
function requestVaultBrowseMore(){const demand=vaultBrowseDemand;if(!demand?.paused)return false;return demand.requestMore?.()===true}
function completeVaultBrowse(){const demand=vaultBrowseDemand;if(!demand)return false;return demand.complete?.()===true}
function secureBrowseScanPending(){const demand=vaultBrowseDemand;return !!(demand?.paused&&path===vaultFolderPath(demand.activeVaultId,demand.subpath))}
let vaultMetadataCacheSaveTimers=new Map();
function cancelVaultMetadataCacheSaves(vaultId=''){
 for(const [id,timer] of vaultMetadataCacheSaveTimers){if(vaultId&&id!==vaultId)continue;clearTimeout(timer);vaultMetadataCacheSaveTimers.delete(id)}
}
function clearVaultMetadataMemory(){cancelVaultMetadataCacheSaves();vaultNames.clear();vaultMetadataCacheRecords.clear();vaultMetadataRestoreGeneration++;vaultMetadataRestorePending=null;vaultMetadataRestoreStarted=false}
function vaultMetadataCacheKey(vaultId){return `shnas:vault-meta:${vaultId}`}
function vaultMetadataItemFingerprint(item){return [item?.id||'',item?.plaintext_size||0,item?.chunk_count||0,item?.name_nonce||'',item?.name_ciphertext||''].join('|')}
async function vaultMetadataRevision(folder){
 // Thumbnail generation updates the server's `modified` timestamp but does
 // not change encrypted name/type/path metadata. Keep that unrelated update
 // out of the cache fingerprint so a thumbnail refresh does not force every
 // name to be decrypted again.
 const source=(folder?.items||[]).map(vaultMetadataItemFingerprint).join('\n');
 const digest=await crypto.subtle.digest('SHA-256',vaultEncoder.encode(source));
 return bytesHex(new Uint8Array(digest));
}
function safeVaultMetadataCacheRead(vaultId){
 try{const raw=localStorage.getItem(vaultMetadataCacheKey(vaultId));return raw?JSON.parse(raw):null}catch{return null}
}
function safeVaultMetadataCacheWrite(vaultId,value){
 try{localStorage.setItem(vaultMetadataCacheKey(vaultId),JSON.stringify(value));return true}catch{return false}
}
function safeVaultMetadataCacheDelete(vaultId){try{localStorage.removeItem(vaultMetadataCacheKey(vaultId))}catch{}}
async function restoreVaultMetadataCache(folder,key){
 if(!folder?.id||!key)return {revision:'',complete:false,count:0};
 const generation=vaultMetadataRestoreGeneration,active=()=>vaultKey===key&&generation===vaultMetadataRestoreGeneration;
 let revision;try{revision=await vaultMetadataRevision(folder)}catch{return {revision:'',complete:false,count:0}}
 if(!active())return {revision,complete:false,count:0};
 const record=safeVaultMetadataCacheRead(folder.id);
 const partial=folder.paged===true;
 if(!record||record.v!==VAULT_METADATA_CACHE_VERSION||(!partial&&record.revision!==revision)||typeof record.payload!=='string'){
  if(record)safeVaultMetadataCacheDelete(folder.id);
  return {revision,complete:false,count:0};
 }
 try{
  const decoded=JSON.parse(vaultDecoder.decode(await vaultDecrypt(key,b64Bytes(record.payload),`metadata-index:${folder.id}`)));
  if(!active())return {revision,complete:false,count:0};
  if(decoded?.v!==VAULT_METADATA_CACHE_VERSION||!decoded.items||typeof decoded.items!=='object')throw Error('invalid-vault-metadata-cache');
  const valid=new Map((folder.items||[]).map(item=>[item.id,item]));let count=0;vaultMetadataCacheRecords.clear();
  for(const [id,value] of Object.entries(decoded.items)){
   if(!active())return {revision,complete:false,count:0};
   if(!value||typeof value!=='object'||typeof value._fingerprint!=='string')continue;
   const cached={...value};delete cached._fingerprint;const normalized=normalizeVaultMetadata(cached,{id});vaultMetadataCacheRecords.set(id,{fingerprint:value._fingerprint,value:normalized});
   const item=valid.get(id);if(!item||value._fingerprint!==vaultMetadataItemFingerprint(item))continue;
   vaultNames.set(id,normalized);count++;
  }
  const expected=Number(folder.item_count)||valid.size;return {revision,complete:record.complete===true&&count===expected,count};
 }catch{
  safeVaultMetadataCacheDelete(folder.id);return {revision,complete:false,count:0};
 }
}
function scheduleVaultMetadataCacheRestore(folder,key){
 if(!folder?.id||!key||vaultKey!==key||vaultMetadataRestorePending||vaultMetadataRestoreStarted)return;
 // Start immediately, but do not await it here. The first secure-folder
 // viewport can then reuse the encrypted index while the rest of the page is
 // being prepared. Deferring this until an idle callback made a cold browse
 // decrypt the same visible metadata one item at a time before the cache was
 // available.
 startVaultMetadataCacheRestore(folder,key);
}
function startVaultMetadataCacheRestore(folder,key){
 if(!folder?.id||!key||vaultKey!==key)return null;
 if(vaultMetadataRestorePending)return vaultMetadataRestorePending;
 if(vaultMetadataRestoreStarted)return null;
 vaultMetadataRestoreStarted=true;
 const pending=restoreVaultMetadataCache(folder,key).catch(()=>({revision:'',complete:false,count:0}));
 vaultMetadataRestorePending=pending;
 pending.then(()=>{if(vaultMetadataRestorePending===pending)vaultMetadataRestorePending=null});
 return pending;
}
async function persistVaultMetadataCache(folder,key,complete=true){
 if(!folder?.id||!key)return false;
 try{
  const revision=await vaultMetadataRevision(folder),items={};
  // A paged browse may stop after the first viewport. Do not replace a
  // previously complete/partial cache with only that page: nested secure
  // folders still need the cached names from older pages to avoid decrypting
  // them again on the next visit. Current page values win so renamed or
  // relabelled items replace stale cached values immediately.
  for(const [id,record] of vaultMetadataCacheRecords){
   if(!record?.value||typeof record.fingerprint!=='string')continue;
   items[id]={...record.value,_fingerprint:record.fingerprint};
  }
  for(const item of folder.items||[]){const value=vaultNames.get(item.id);if(value)items[item.id]={...value,_fingerprint:vaultMetadataItemFingerprint(item)}}
  const plain=vaultEncoder.encode(JSON.stringify({v:VAULT_METADATA_CACHE_VERSION,items})),payload=await vaultEncrypt(key,plain,`metadata-index:${folder.id}`);
  if(vaultKey!==key)return false;
  return safeVaultMetadataCacheWrite(folder.id,{v:VAULT_METADATA_CACHE_VERSION,revision,complete:!!complete,payload:bytesB64(payload),saved:Date.now()});
 }catch{return false}
}
function scheduleVaultMetadataCacheSave(folder,key,complete=false){
 if(!folder?.id||!key||vaultKey!==key)return;
 const vaultId=folder.id;if(vaultMetadataCacheSaveTimers.has(vaultId))return;
 const timer=setTimeout(()=>{
  vaultMetadataCacheSaveTimers.delete(vaultId);
  if(vaultKey!==key)return;
  void persistVaultMetadataCache(folder,key,complete).catch(()=>{});
 },complete?0:350);
 vaultMetadataCacheSaveTimers.set(vaultId,timer);
}
function vaultLogicalPath(value){return String(value||'').replace(/\\/g,'/').split('/').map(part=>part.trim()).filter(part=>part&&part!=='.'&&part!=='..').join('/')}
function vaultFolderPath(vaultId,subpath=''){const clean=vaultLogicalPath(subpath);return `${VAULT_HOME_PATH}/${vaultId}${clean?`/${clean}`:''}`}
function vaultBrowseProgressLabel(done,total){return locale==='ko'?`보안 목록 확인 중 ${done}/${total} · 보이는 항목부터 표시합니다.`:`Checking secure list ${done}/${total} · Showing visible items first.`}
function syncVaultBrowseProgress(done,total,folderId,subpath='',active=true){
 const countNode=$('#count');
 if(!active){vaultBrowseProgress={active:false,done:0,total:0,folderId:'',subpath:''};countNode?.removeAttribute('aria-busy');return}
 vaultBrowseProgress={active:true,done:Math.max(0,Math.min(Number(total)||0,Number(done)||0)),total:Math.max(0,Number(total)||0),folderId:String(folderId||''),subpath:vaultLogicalPath(subpath)};
 countNode?.setAttribute('aria-busy','true');
 if(path===vaultFolderPath(folderId,subpath))$('#count').textContent=vaultBrowseProgressLabel(vaultBrowseProgress.done,vaultBrowseProgress.total);
}
function vaultFolderParts(value=path){const match=String(value||'').match(new RegExp(`^${VAULT_HOME_PATH}/([0-9a-f-]{36})(?:/(.*))?$`));return match?{id:match[1],subpath:vaultLogicalPath(match[2]||'')}:{id:'',subpath:''}}
function vaultFolderId(value=path){return vaultFolderParts(value).id}
function vaultFolderSubpath(value=path){return vaultFolderParts(value).subpath}
function vaultItemPath(vaultId,itemId){return `${vaultFolderPath(vaultId)}/${itemId}`}
function vaultItemIdFromPath(value=path){const match=String(value||'').match(new RegExp(`^${VAULT_HOME_PATH}/[0-9a-f-]{36}/([A-Za-z0-9_-]{20,128})$`));return match?match[1]:''}
function vaultBrowsePath(value=path){const parts=vaultFolderParts(value);return !!parts.id&&!vaultItemIdFromPath(value)}
function bytesB64(bytes){let binary='';const data=bytes instanceof Uint8Array?bytes:new Uint8Array(bytes);for(let index=0;index<data.length;index+=0x8000)binary+=String.fromCharCode(...data.subarray(index,index+0x8000));return btoa(binary)}
function b64Bytes(value){const binary=atob(value);const bytes=new Uint8Array(binary.length);for(let index=0;index<binary.length;index++)bytes[index]=binary.charCodeAt(index);return bytes}
function bytesHex(bytes){return [...(bytes instanceof Uint8Array?bytes:new Uint8Array(bytes))].map(value=>value.toString(16).padStart(2,'0')).join('')}
function vaultAad(value){return vaultEncoder.encode('shNAS-vault-v1:'+value)}
async function deriveVaultKey(passphrase,salt,iterations){
 const material=await crypto.subtle.importKey('raw',vaultEncoder.encode(passphrase),{name:'PBKDF2'},false,['deriveKey']);
 return crypto.subtle.deriveKey({name:'PBKDF2',salt,iterations,hash:'SHA-256'},material,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
}
async function importVaultDataKey(raw){
 return crypto.subtle.importKey('raw',raw,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
}
async function unlockVaultKey(folder,passphrase){
 const passwordKey=await deriveVaultKey(passphrase,b64Bytes(folder.salt),Number(folder.iterations));
 const check=await vaultDecrypt(passwordKey,new Uint8Array([...b64Bytes(folder.check_nonce),...b64Bytes(folder.check_ciphertext)]),'check');
 if(vaultDecoder.decode(check)!==VAULT_CHECK_TEXT)throw Error('wrong');
 if(Number(folder.crypto_version||1)<2)return passwordKey;
 if(!folder.key_nonce||!folder.key_ciphertext)throw Error('vault-key-missing');
 const raw=await vaultDecrypt(passwordKey,new Uint8Array([...b64Bytes(folder.key_nonce),...b64Bytes(folder.key_ciphertext)]),'keywrap');
 if(raw.length!==32)throw Error('vault-key-invalid');
 return importVaultDataKey(raw);
}
async function vaultEncrypt(key,plain,aad){
 const nonce=crypto.getRandomValues(new Uint8Array(12));const encrypted=await crypto.subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:vaultAad(aad)},key,plain);const payload=new Uint8Array(nonce.length+encrypted.byteLength);payload.set(nonce);payload.set(new Uint8Array(encrypted),nonce.length);return payload;
}
async function vaultDecrypt(key,payload,aad){
 const bytes=payload instanceof Uint8Array?payload:new Uint8Array(payload);if(bytes.length<28)throw Error('vault-ciphertext-short');
 return new Uint8Array(await crypto.subtle.decrypt({name:'AES-GCM',iv:bytes.slice(0,12),additionalData:vaultAad(aad)},key,bytes.slice(12)));
}
const VAULT_THUMB_EDGE=320;
const VAULT_THUMB_IMAGE_EXTENSIONS=new Set(['jpg','jpeg','png','webp','gif','bmp','avif']);
const VAULT_THUMB_VIDEO_EXTENSIONS=new Set(['mp4','webm','mov','m4v','avi','mkv']);
const VAULT_MIME_BY_EXTENSION={
 jpg:'image/jpeg',jpeg:'image/jpeg',png:'image/png',gif:'image/gif',webp:'image/webp',avif:'image/avif',bmp:'image/bmp',svg:'image/svg+xml',
 mp4:'video/mp4',m4v:'video/mp4',webm:'video/webm',mov:'video/quicktime',mkv:'video/x-matroska',avi:'video/x-msvideo',
 mp3:'audio/mpeg',m4a:'audio/mp4',wav:'audio/wav',ogg:'audio/ogg',oga:'audio/ogg',opus:'audio/ogg',flac:'audio/flac',aac:'audio/aac',
 pdf:'application/pdf',pptx:'application/vnd.openxmlformats-officedocument.presentationml.presentation'
};
function vaultMimeType(name,type=''){
 const supplied=String(type||'').toLowerCase();
 if(supplied&&supplied!=='application/octet-stream'&&supplied!=='binary/octet-stream')return supplied;
 const suffix=String(name||'').toLowerCase().split('.').pop();
 return VAULT_MIME_BY_EXTENSION[suffix]||supplied||'application/octet-stream';
}
let renderedListSignature='';
function vaultThumbnailKind(file){
 const suffix=String(file?.name||'').toLowerCase().split('.').pop();
 const type=String(file?.type||'').toLowerCase();
 if(type==='image/svg+xml'||suffix==='svg')return '';
 if(type.startsWith('image/')||VAULT_THUMB_IMAGE_EXTENSIONS.has(suffix))return 'image';
 if(type.startsWith('video/')||VAULT_THUMB_VIDEO_EXTENSIONS.has(suffix))return 'video';
 return '';
}
// Waiting for metadata is not waiting for a decoded video frame. Every wait is
// cancellable and bounded so one corrupt/unsupported movie cannot hold the queue.
function vaultLoadedMedia(element,eventName,{signal,timeout=15000}={}){
 return new Promise((resolve,reject)=>{
  if(signal?.aborted){reject(new DOMException('Aborted','AbortError'));return}
  let settled=false,timer=0;
  const events=eventName==='seeked'?['seeked','loadeddata','canplay']:[eventName];
  const cleanup=()=>{clearTimeout(timer);for(const name of events)element.removeEventListener(name,done);element.removeEventListener('error',fail);signal?.removeEventListener('abort',abort)};
  const finish=error=>{if(settled)return;settled=true;cleanup();error?reject(error):resolve()};
  const ready=()=>eventName==='load'?element.complete&&element.naturalWidth>0:eventName==='loadedmetadata'?element.readyState>=1:element.readyState>=2&&!element.seeking;
  const done=()=>{if(ready())finish()};
  const fail=()=>finish(Error('vault-thumbnail-decode-failed'));
  const abort=()=>finish(new DOMException('Aborted','AbortError'));
  for(const name of events)element.addEventListener(name,done);
  element.addEventListener('error',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});
  timer=setTimeout(()=>finish(Error('vault-thumbnail-timeout')),Math.max(1,timeout));
  if(element.error)fail();else done();
 });
}
async function vaultThumbnailFrame(video,signal){
 await vaultLoadedMedia(video,'loadedmetadata',{signal});
 const duration=Number(video.duration);
 if(Number.isFinite(duration)&&duration>0){
  const target=Math.min(3,duration/10);
  if(Math.abs(video.currentTime-target)>.01)video.currentTime=target;
 }
 // A timeout must reject, never authorize drawImage on an undecoded black frame.
 await vaultLoadedMedia(video,'seeked',{signal});
}
async function createVaultThumbnail(file,{signal}={}){
 const kind=vaultThumbnailKind(file);if(!kind||signal?.aborted)return null;
 // A local File URL can seek even a large video without copying it into memory.
 if(kind==='image'&&file.size>128*1024*1024)return null;
 const sourceUrl=URL.createObjectURL(file);let source=null,closeSource=false;
 try{
  if(kind==='image'){
   if(typeof createImageBitmap==='function'){source=await createImageBitmap(file);closeSource=true}
   else{source=new Image();source.decoding='async';source.src=sourceUrl;await vaultLoadedMedia(source,'load',{signal})}
  }else{
   source=document.createElement('video');source.preload='auto';source.muted=true;source.playsInline=true;source.src=sourceUrl;
   await vaultThumbnailFrame(source,signal);
  }
  if(signal?.aborted)return null;
  const width=source.videoWidth||source.naturalWidth||source.width,height=source.videoHeight||source.naturalHeight||source.height;
  if(!width||!height)return null;
  const scale=Math.min(1,VAULT_THUMB_EDGE/width,VAULT_THUMB_EDGE/height),canvas=document.createElement('canvas');canvas.width=Math.max(1,Math.round(width*scale));canvas.height=Math.max(1,Math.round(height*scale));
  const context=canvas.getContext('2d',{alpha:false});if(!context)return null;context.drawImage(source,0,0,canvas.width,canvas.height);
  return await new Promise(resolve=>canvas.toBlob(resolve,'image/jpeg',0.82));
 }catch{return null}
 finally{if(closeSource)source?.close();if(kind==='video'&&source){try{source.pause();source.removeAttribute('src');source.load()}catch{}}URL.revokeObjectURL(sourceUrl)}
}
const vaultThumbnailRetries=new Map(),vaultThumbnailLoadControllers=new Map();
function vaultPlaybackBusy(){return !!vaultViewerEntry?.encrypted_vault_item&&['video','audio'].includes(mediaKind(vaultViewerEntry))&&!$('#viewer').classList.contains('hidden')}
function vaultThumbnailCanRetry(item,meta){
 if(!vaultThumbnailKind({name:meta?.name,type:meta?.type}))return false;
 const attempt=vaultThumbnailRetries.get(item.id);
 return !attempt||attempt.key!==vaultKey||(attempt.count<3&&Date.now()>=attempt.nextAt);
}
function clearVaultThumbnailUrls(){for(const controller of vaultThumbnailLoadControllers.values())controller.abort();vaultThumbnailLoadControllers.clear();vaultThumbnailRetries.clear();renderedListSignature='';vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;for(const url of vaultThumbnailUrls.values())URL.revokeObjectURL(url);vaultThumbnailUrls.clear();vaultThumbnailLoads.clear();vaultThumbnailRepairCandidates.clear();vaultThumbnailRepairAttempted.clear()}
// A mounted thumbnail is either the node itself, because the gallery replaces
// its placeholder outright, or the node's only child, because a file row keeps
// its icon frame. Both spellings have to count as shown, otherwise a rebuild
// either re-creates a picture that is already there or leaves a card blank.
function vaultThumbnailShown(host,url){
 if(host.tagName==='IMG')return host.src===url;
 const child=host.firstElementChild;
 return child?.tagName==='IMG'&&child.src===url;
}
function vaultThumbnailHosts(id){return $$('.vault-file-thumb,[data-vault-list-thumb],[data-vault-gallery-thumb]').filter(node=>node.dataset.vaultThumb===id||node.dataset.vaultListThumb===id||node.dataset.vaultGalleryThumb===id)}
function mountVaultThumbnail(id,url){
 for(const host of vaultThumbnailHosts(id)){
  if(vaultThumbnailShown(host,url))continue;
  const image=document.createElement('img');image.src=url;image.alt='';image.draggable=false;image.loading='eager';image.decoding='async';
  // A gallery card's slot is a centred status box with padding, so putting the
  // picture inside it would shrink the picture to a fraction of the card. The
  // slot is replaced there, matching how the server-backed gallery swaps its
  // own placeholder. A file row's slot is the icon frame and stays put.
  if(host.classList.contains('media-loading')||host.classList.contains('media-error')){
   image.dataset.vaultGalleryThumb=id;host.replaceWith(image);continue;
  }
  // A decrypted row thumbnail is a picture, not a lock icon. Keeping the old
  // vault-lock class left theme overlays above a successfully loaded image.
  host.classList.add('thumb','has-thumb');host.classList.remove('vault-lock');host.removeAttribute?.('data-p4-mark');host.removeAttribute?.('aria-label');host.setAttribute('aria-hidden','true');
  host.replaceChildren(image);
 }
}
// Re-attach every thumbnail this session already decrypted. Rendering is
// destructive -- a streaming vault listing rebuilds its rows several times
// while metadata is still being scanned -- and without this the pictures
// blink out on each pass and wait on the viewport observer to fetch them
// again. The URLs are already in memory, so this costs nothing.
function remountVaultThumbnails(){
 if(!vaultThumbnailUrls.size)return;
 // Walk the slots once and look each one up in the cache. Asking
 // mountVaultThumbnail for every cached id instead would run a whole-document
 // selector query per id -- with several hundred decrypted pictures and a
 // virtualised view that rebuilds on every scroll step, that is the difference
 // between one pass over the visible nodes and hundreds of passes over the
 // document.
 for(const host of $$('.vault-file-thumb,[data-vault-list-thumb],[data-vault-gallery-thumb]')){
  const id=host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb;
  if(!id)continue;
  const url=vaultThumbnailUrls.get(id);
  if(!url||vaultThumbnailShown(host,url))continue;
  const image=document.createElement('img');image.src=url;image.alt='';image.draggable=false;image.loading='eager';image.decoding='async';
  if(host.classList.contains('media-loading')||host.classList.contains('media-error')){
   image.dataset.vaultGalleryThumb=id;host.replaceWith(image);continue;
  }
  host.classList.add('thumb','has-thumb');host.classList.remove('vault-lock');host.removeAttribute?.('data-p4-mark');host.removeAttribute?.('aria-label');host.setAttribute('aria-hidden','true');
  host.replaceChildren(image);
 }
}
function vaultSummaryState(){
 const state=$('#vaultState');if(!state)return;
 if(!vaultMeta){state.textContent=t('vault.notCreated');return}
 const count=Number.isFinite(Number(vaultMeta.item_count))?Number(vaultMeta.item_count):(vaultMeta.items?.length||0);
 state.textContent=`${t(vaultKey?'vault.unlocked':'vault.locked')} · ${t('vault.itemCount',count)}`;
}
function verifyVaultPassphrase(folder){
 return new Promise(resolve=>{
  if(!folder){resolve(false);return}
  const folderName=folder.name||t('vault.title');
  modal(`<h2 id="modalTitle">${esc(t('vault.deletePasswordTitle'))}</h2><p class="muted">${esc(t('vault.deletePasswordHint',folderName))}</p><form id="vaultDeleteAuthForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultDeleteAuthStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultDeleteAuthCancel">${esc(t('action.cancel'))}</button><button class="danger" type="submit">${esc(t('vault.deletePasswordAction'))}</button></div></form>`);
  const dialog=$('#modal'),form=$('#vaultDeleteAuthForm'),status=$('#vaultDeleteAuthStatus'),input=form?.elements.passphrase;
  let settled=false;
  const onClose=()=>finish(false);
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  dialog.addEventListener('close',onClose);
  $('#vaultDeleteAuthCancel').onclick=()=>finish(false);
  form.onsubmit=async event=>{
   event.preventDefault();
   const submit=form.querySelector('button[type="submit"]');submit.disabled=true;
   try{
    await unlockVaultKey(folder,input.value);
    finish(true);
   }catch{
    status.textContent=t('vault.wrongPassphrase');input.value='';input.focus();submit.disabled=false;
   }
  };
 });
}
async function loadVaultSummary({summary=false}={}){
 if(!me||me.guest){vaultFolders=[];vaultMeta=null;vaultKey=null;clearVaultMetadataMemory();clearVaultThumbnailUrls();syncVaultHomeAction();return null}
 try{
  const data=await json(summary?'/api/v2/vault?summary=1':'/api/v2/vault');
  if(data.v!==1||!Array.isArray(data.vaults))throw Error(t('error.badResponse',t('vault.title')));
  if(!summary)vaultPageStates.clear();
  vaultFolders=data.vaults;
  vaultMeta=vaultSessionId?vaultFolders.find(folder=>folder.id===vaultSessionId)||null:null;
  vaultSummaryState();syncVaultHomeAction();return data;
 }catch(error){
  vaultFolders=[];vaultMeta=null;vaultKey=null;clearVaultMetadataMemory();clearVaultThumbnailUrls();vaultSummaryState();syncVaultHomeAction();
  const state=$('#vaultState');if(state)state.textContent=error.message;
  return null;
 }
}
async function fetchVaultListing(){
 const data=await json('/api/v2/vault');
 if(data.v!==1||!Array.isArray(data.vaults))throw Error(t('error.badResponse',t('vault.title')));
 return data;
}
async function fetchVaultListingPage(vaultId,cursor='',limit=VAULT_PAGE_LIMIT){
 const query=new URLSearchParams({paged:'1',vault_id:String(vaultId||''),limit:String(limit)});if(cursor)query.set('cursor',cursor);
 const data=await json(`/api/v2/vault?${query}`);
 const folder=data.vaults?.find(value=>value.id===vaultId);
 if(data.v!==1||!folder||!Array.isArray(folder.items))throw Error(t('error.badResponse',t('vault.title')));
 return {data,folder};
}
async function fetchVaultFirstPage(folder){
 const vaultId=String(folder?.id||'');if(!vaultId)throw Error(t('error.vault-not-found'));
 try{return await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit())}
 catch(error){
  // Verify the passphrase before reaching this function. A slow or stale
  // listing request must never make a valid password look invalid.
  const status=Number(error?.status||0),retryable=!!error?.networkFailure||[408,425,429,500,502,503,504].includes(status);
  if(retryable){await new Promise(resolve=>setTimeout(resolve,180));try{return await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit())}catch(retryError){error=retryError}}
  if(['authentication-required','password-change-required','password_change_required','csrf-invalid'].includes(error?.code))throw error;
  // Keep clients usable during a rolling update where the new paged endpoint
  // is not available yet. This is an emergency compatibility path; normal
  // unlocks still use the small first page.
  const data=await fetchVaultListing(),legacy=data.vaults?.find(value=>value.id===vaultId);
  if(!legacy||!Array.isArray(legacy.items))throw error;
  return {data:{...data,next_cursor:'',item_count:legacy.items.length},folder:legacy};
 }
}
function setVaultPageState(folder,nextCursor='',total=0){
 if(!folder?.id)return null;
 const state=vaultPageStates.get(folder.id)||{nextCursor:'',total:0,loading:null};state.nextCursor=String(nextCursor||'');state.total=Math.max(0,Number(total)||Number(folder.item_count)||0);state.loaded=Array.isArray(folder.items)?folder.items.length:0;vaultPageStates.set(folder.id,state);return state;
}
function mergeVaultPage(folder,pageFolder,data){
 if(!folder||!pageFolder)return folder;
 const existing=new Map((folder.items||[]).map(item=>[item.id,item]));for(const item of pageFolder.items||[])existing.set(item.id,item);
 folder.items=[...existing.values()];folder.item_count=Number(data.item_count)||Number(pageFolder.item_count)||folder.items.length;folder.summary=false;folder.paged=true;
 setVaultPageState(folder,data.next_cursor,folder.item_count);return folder;
}
async function loadNextVaultPage(folder){
 const state=vaultPageStates.get(folder?.id);if(!folder||!state||!state.nextCursor)return false;
 if(state.loading)return state.loading;
 const cursor=state.nextCursor;
 state.loading=(async()=>{const page=await fetchVaultListingPage(folder.id,cursor,VAULT_PAGE_LIMIT);mergeVaultPage(folder,page.folder,page.data);return true})().finally(()=>{if(state.loading)state.loading=null});
 return state.loading;
}
async function ensureVaultAllItems(folder){
 const state=vaultPageStates.get(folder?.id),activeKey=vaultKey;if(!folder||!state)return folder;
 while(state.nextCursor){if(vaultKey!==activeKey)break;const before=state.nextCursor,loaded=await loadNextVaultPage(folder);if(!loaded||state.nextCursor===before)break}
 return folder;
}
async function loadVaultFull(vaultId){
 const data=await fetchVaultListing();
 const folder=data.vaults.find(value=>value.id===vaultId);
 if(!folder)throw Error(t('error.vault-not-found'));
 vaultPageStates.delete(vaultId);
 vaultFolders=data.vaults;vaultMeta=folder;vaultSummaryState();syncVaultHomeAction();return folder;
}
// A mutation refresh must not fall back to the legacy full listing. Keep the
// locked/home summary cheap, and when the active secure folder is open fetch
// only the first viewport-sized ciphertext page; the browse scanner will fetch
// later pages again only when its list sentinel requests them.
async function refreshVaultBrowseFolder(vaultId){
 cancelVaultMetadataCacheSaves(vaultId);
 const data=await loadVaultSummary({summary:true}),summary=data?.vaults?.find(folder=>folder.id===vaultId);
 if(!summary)throw Error(t('error.vault-not-found'));
 if(!vaultKey)return summary;
 const page=await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit());
 const folder={...summary,...page.folder,items:[...(page.folder.items||[])],summary:false,paged:true};
 vaultPageStates.delete(vaultId);setVaultPageState(folder,page.data.next_cursor,folder.item_count);
 const index=vaultFolders.findIndex(value=>value.id===vaultId);
 vaultFolders=index<0?[...vaultFolders,folder]:vaultFolders.map((value,position)=>position===index?folder:value);
 if(vaultSessionId===vaultId||vaultMeta?.id===vaultId)vaultMeta=folder;
 vaultSummaryState();syncVaultHomeAction();return folder;
}
let vaultModalItems=[],vaultModalRendered=0,vaultModalNextCursor='',vaultModalPageLoading=false,vaultModalRenderObserver=null,vaultModalScrollHandler=null,vaultModalRenderToken=0;
function clearVaultModalRender(){
 vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
 const list=$('#vaultFileList');if(list&&vaultModalScrollHandler)list.removeEventListener('scroll',vaultModalScrollHandler);
 vaultModalScrollHandler=null;vaultModalItems=[];vaultModalRendered=0;vaultModalNextCursor='';vaultModalPageLoading=false;vaultModalRenderToken++;
}
function vaultModalRowHtml(item){
 const known=vaultNames.get(item.id),modified=vaultTimestamp(known?.modified||item.modified||item.created);
 return `<article class="vault-file-row" data-vault-id="${esc(item.id)}"><div class="vault-file-main"><span class="vault-file-thumb" data-vault-thumb="${esc(item.id)}">${item.thumbnail?fileIconSvg('file'):''}</span><span class="vault-file-copy"><b data-vault-name>${esc(known?.name||t('label.unknown'))}</b><small data-vault-meta>${esc(fmt(item.plaintext_size))} · ${esc(dateTime(modified))}</small></span></div><div class="vault-file-actions"><button type="button" data-vault-download="${esc(item.id)}">${esc(t('vault.download'))}</button><button type="button" class="danger" data-vault-delete="${esc(item.id)}">${esc(t('vault.delete'))}</button></div></article>`;
}
function bindVaultModalRows(nodes){
 for(const row of nodes){
  const id=row.dataset.vaultId,current=()=>vaultMeta?.items?.find(item=>item.id===id);
  row.querySelector('[data-vault-download]')?.addEventListener('click',()=>{const item=current();if(item)downloadVaultItem(item)});
  row.querySelector('[data-vault-delete]')?.addEventListener('click',()=>{const item=current();if(item)deleteVaultItem(item)});
 }
}
function armVaultModalRows(token){
 const list=$('#vaultFileList');if(!list||token!==vaultModalRenderToken||(vaultModalRendered>=vaultModalItems.length&&!vaultModalNextCursor))return;
 const sentinel=document.createElement('div');sentinel.className='vault-render-sentinel';sentinel.setAttribute('aria-hidden','true');list.append(sentinel);
 const append=async()=>{
  if(token!==vaultModalRenderToken){sentinel.remove();return}
  sentinel.remove();vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
  if(vaultModalScrollHandler){list.removeEventListener('scroll',vaultModalScrollHandler);vaultModalScrollHandler=null}
  if(vaultModalRendered<vaultModalItems.length){renderVaultModalRows(token);return}
  if(!vaultModalNextCursor||vaultModalPageLoading)return;
  const cursor=vaultModalNextCursor;vaultModalPageLoading=true;
  try{
   const page=await fetchVaultListingPage(vaultMeta?.id,cursor,VAULT_PAGE_LIMIT);
   if(token!==vaultModalRenderToken||!vaultMeta?.id)return;
   mergeVaultPage(vaultMeta,page.folder,page.data);vaultModalItems=(vaultMeta.items||[]).slice();vaultModalNextCursor=String(page.data.next_cursor||'');renderVaultModalRows(token);
  }catch(error){if(token===vaultModalRenderToken)setVaultStatus(error?.message||t('error.operation-failed'),true)}
  finally{if(token===vaultModalRenderToken)vaultModalPageLoading=false}
 };
 if(typeof IntersectionObserver==='function'){
  const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))void append()},{root:list,rootMargin:'320px 0px',threshold:0});
  vaultModalRenderObserver=observer;observer.observe(sentinel);return;
 }
 vaultModalScrollHandler=()=>{if(list.scrollTop+list.clientHeight>=list.scrollHeight-240)void append()};list.addEventListener('scroll',vaultModalScrollHandler,{passive:true});
}
function renderVaultModalRows(token=vaultModalRenderToken){
 const list=$('#vaultFileList');if(!list||token!==vaultModalRenderToken)return;
 vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
 if(vaultModalScrollHandler){list.removeEventListener('scroll',vaultModalScrollHandler);vaultModalScrollHandler=null}
 list.querySelector('.vault-render-sentinel')?.remove();
 if(!vaultModalItems.length){list.replaceChildren(Object.assign(document.createElement('p'),{className:'empty-inline',textContent:t('vault.empty')}));return}
 const visibleHeight=list.clientHeight||Math.round((window.innerHeight||720)*.48),rowHeight=matchMedia('(max-width:600px)').matches?96:68,batchSize=Math.max(12,Math.min(32,Math.ceil(visibleHeight/rowHeight)+6)),batch=vaultModalItems.slice(vaultModalRendered,vaultModalRendered+batchSize),template=document.createElement('template');
 template.innerHTML=batch.map(vaultModalRowHtml).join('');const nodes=[...template.content.querySelectorAll('.vault-file-row')];list.append(template.content);vaultModalRendered+=batch.length;bindVaultModalRows(nodes);
 if(vaultModalRendered<vaultModalItems.length||vaultModalNextCursor)armVaultModalRows(token);
 void resolveVaultNames(batch).catch(()=>{});
 loadVaultListThumbnails();
}
function renderVaultModal(){
 if(!vaultMeta){
  clearVaultModalRender();
  modal(`<h2 id="modalTitle">${esc(t('vault.create'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultCreateForm" class="form"><label>${esc(t('vault.folderName'))}<input name="name" type="text" maxlength="255" autocomplete="off" required></label><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="new-password" minlength="${VAULT_MIN_PASSPHRASE}" required></label><label>${esc(t('vault.confirmPassphrase'))}<input name="confirm" type="password" autocomplete="new-password" minlength="${VAULT_MIN_PASSPHRASE}" required></label><p id="vaultModalStatus" class="error" role="alert"></p><button class="lime">${esc(t('vault.createAction'))}</button></form>`);
  $('#vaultCreateForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,status=$('#vaultModalStatus'),folderName=form.elements.name.value.trim(),passphrase=form.elements.passphrase.value,confirmation=form.elements.confirm.value;if(!folderName){status.textContent=t('vault.folderName');return}if(passphrase!==confirmation){status.textContent=t('vault.confirmPassphrase');return}if(passphrase.length<VAULT_MIN_PASSPHRASE){status.textContent=t('vault.passphraseHint');return}try{const salt=crypto.getRandomValues(new Uint8Array(16)),iterations=VAULT_DEFAULT_ITERATIONS,passwordKey=await deriveVaultKey(passphrase,salt,iterations),dataKeyMaterial=crypto.getRandomValues(new Uint8Array(32)),wrapped=await vaultEncrypt(passwordKey,dataKeyMaterial,'keywrap'),check=await vaultEncrypt(passwordKey,vaultEncoder.encode(VAULT_CHECK_TEXT),'check');dataKeyMaterial.fill(0);await post('/api/v2/vault',{v:1,name:folderName,salt:bytesB64(salt),iterations,crypto_version:2,check_nonce:bytesB64(check.slice(0,12)),check_ciphertext:bytesB64(check.slice(12)),key_nonce:bytesB64(wrapped.slice(0,12)),key_ciphertext:bytesB64(wrapped.slice(12))});vaultMeta=null;vaultSessionId='';vaultKey=null;clearVaultMetadataMemory();vaultDialogSession=false;$('#modal').close();toast(t('vault.created'));await loadVaultSummary({summary:true});if(currentPage==='files'&&scope==='home'&&!path)loadFiles()}catch(error){status.textContent=error.message}};
  return;
 }
 if(!vaultKey){
  clearVaultModalRender();
  modal(`<h2 id="modalTitle">${esc(t('vault.unlock'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultUnlockForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultModalStatus" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('vault.unlockAction'))}</button></form>`);
  $('#vaultUnlockForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,status=$('#vaultModalStatus'),submit=form.querySelector('button[type="submit"]')||form.querySelector('button'),summaryFolder=vaultMeta?.summary===true?vaultMeta:null;if(submit)submit.disabled=true;status.classList.remove('error');status.textContent=t('vault.unlocking');let key=null;try{
   // Derive and verify the key first. The old order started the listing
   // request before password verification, so a stale session or slow page
   // could strand a valid unlock attempt in this dialog.
   key=await unlockVaultKey(vaultMeta,form.passphrase.value);let folder=vaultMeta;
   // A valid passphrase enters the secure folder immediately. Listing hydration
   // and upload recovery are follow-up work and must never block navigation.
   vaultKey=key;key=null;vaultMeta=folder;clearVaultMetadataMemory();vaultDialogSession=false;$('#modal').close();path=vaultFolderPath(vaultMeta.id);syncRoute(true);
   const enterUnlockedFolder=async()=>{try{await loadFiles()}catch(error){toast(error?.message||t('error.operation-failed'),true)}};
   void enterUnlockedFolder();
   if(summaryFolder){
    void fetchVaultFirstPage(summaryFolder).then(async page=>{
     if(!page?.folder||vaultSessionId!==summaryFolder.id||!vaultKey)return;
     folder={...summaryFolder,...page.folder,items:[...(page.folder.items||[])],summary:false,paged:true};setVaultPageState(folder,page.data.next_cursor,folder.item_count);const index=vaultFolders.findIndex(value=>value.id===folder.id);vaultFolders=index<0?[...vaultFolders,folder]:vaultFolders.map((value,position)=>position===index?folder:value);vaultMeta=folder;vaultSummaryState();syncVaultHomeAction();scheduleVaultMetadataCacheRestore(vaultMeta,vaultKey);await enterUnlockedFolder();
    }).catch(error=>toast(error?.message||t('error.operation-failed'),true));
   }else scheduleVaultMetadataCacheRestore(vaultMeta,vaultKey);
   void bindVaultQueuedUploads(vaultMeta,vaultKey).catch(error=>console.warn('vault queued upload recovery failed',error));
  }catch(error){status.classList.add('error');status.textContent=error?.message==='wrong'?t('vault.wrongPassphrase'):(error?.message||t('error.operation-failed'));if(submit)submit.disabled=false;form.elements.passphrase.select()}};
  return;
 }
 const modalItems=(vaultMeta.items||[]).slice();clearVaultModalRender();vaultModalItems=modalItems;vaultModalNextCursor=String(vaultPageStates.get(vaultMeta.id)?.nextCursor||'');
  modal(`<h2 id="modalTitle">${esc(vaultMeta.name||t('vault.title'))}</h2><p class="muted">${esc(t('vault.subtitle'))}</p><div class="modal-actions vault-toolbar"><label class="button-link lime">${esc(t('vault.upload'))}<input id="vaultFileInput" type="file" multiple hidden></label><label class="button-link">${esc(t('vault.uploadFolder'))}<input id="vaultFolderInput" type="file" webkitdirectory directory multiple hidden></label><button type="button" id="vaultLock">${esc(t('vault.lock'))}</button></div><p id="vaultModalStatus" class="muted" role="status"></p><div id="vaultFileList" class="vault-file-list"></div>`);
 $('#vaultFileInput').onchange=secureFileUpload;
 $('#vaultFolderInput').onchange=secureFileUpload;
 $('#vaultFileInput').onclick=event=>armUploadInput(event.currentTarget,true);
 $('#vaultFolderInput').onclick=event=>armUploadInput(event.currentTarget,true);
 const vaultFolderLabel=$('#vaultFolderInput')?.closest('label');
 vaultFolderLabel?.addEventListener('click',event=>{
  if(event.target instanceof HTMLInputElement)return;
  event.preventDefault();event.stopPropagation();openFolderUploadChooser(true);
 });
 $('#vaultLock').onclick=()=>lockVault(true);
 syncVaultUploadProgress();
 renderVaultModalRows();
}
async function loadVaultThumbnail(item,meta){
 if(!item.thumbnail||!vaultKey)return false;
 const cached=vaultThumbnailUrls.get(item.id);if(cached){mountVaultThumbnail(item.id,cached);return true}
 const ongoing=vaultThumbnailLoads.get(item.id);if(ongoing)return ongoing;
 const activeKey=vaultKey,controller=new AbortController();vaultThumbnailLoadControllers.set(item.id,controller);const promise=(async()=>{let fetched=false;try{
  const fileKey=await vaultItemKey(item,meta,activeKey),response=await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{signal:controller.signal}),payload=new Uint8Array(await response.arrayBuffer());fetched=true;
  let plain,legacyKey=false;
  try{plain=await vaultDecrypt(fileKey,payload,`thumb:${item.id}`)}
  catch(primaryError){if(fileKey===activeKey)throw primaryError;plain=await vaultDecrypt(activeKey,payload,`thumb:${item.id}`);legacyKey=true}
  if(vaultKey!==activeKey||!vaultMeta?.items?.some(value=>value.id===item.id))return false;
  const url=URL.createObjectURL(new Blob([plain],{type:'image/jpeg'})),old=vaultThumbnailUrls.get(item.id);if(old)URL.revokeObjectURL(old);vaultThumbnailUrls.set(item.id,url);vaultThumbnailRepairCandidates.delete(item.id);mountVaultThumbnail(item.id,url);
  // Older thumbnails used the vault key. They are still authenticated, so show
  // them immediately and migrate only the tiny thumbnail ciphertext in place.
  if(legacyKey)void vaultEncrypt(fileKey,plain,`thumb:${item.id}`).then(body=>request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{method:'PUT',body,headers:{'Content-Type':'application/octet-stream'}})).catch(()=>{});
  return true;
 }catch{if(fetched)vaultThumbnailRepairCandidates.add(item.id);return false}})();vaultThumbnailLoads.set(item.id,promise);try{return await promise}finally{if(vaultThumbnailLoads.get(item.id)===promise)vaultThumbnailLoads.delete(item.id);if(vaultThumbnailLoadControllers.get(item.id)===controller)vaultThumbnailLoadControllers.delete(item.id)}
}
// Rebuilding the viewport observer throws away whatever it was about to
// deliver. A secure folder republishes its listing every few frames while
// encrypted names are still being decrypted, so tearing this down on every
// pass pushed each pending thumbnail another frame out and abandoned rows
// whose observer entry had not fired yet: pictures arrived late, and some
// never arrived at all. Keep one observation session per list and take in
// only the rows that are new.
let vaultThumbnailSession=null;
function observeVaultThumbnailJobs(jobs,{root=null,allowBackfill=false,modalMode=false,activeKey=vaultKey,activeVaultId=vaultMeta?.id,onLoaded=null}={}){
 const key=[modalMode?'m':(onLoaded?'g':'l'),allowBackfill?'b':'-',String(activeVaultId||''),String(sessionGeneration)].join('\u0000');
 let session=vaultThumbnailSession;
 if(!session||session.key!==key||session.root!==root||session.activeKey!==activeKey){
  vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;
  const generation=vaultThumbnailObserverGeneration,activeSessionGeneration=sessionGeneration,observers=new Map();
  session={key,root,activeKey,modalMode,observers,jobMap:new Map(),hosts:new Map(),
   normalQueue:[],backfillQueue:[],normalActive:0,backfillActive:0,fallbackLoaded:0,onLoaded,retryTimers:new Map()};
  session.isCurrent=()=>generation===vaultThumbnailObserverGeneration&&sessionGeneration===activeSessionGeneration&&vaultKey===activeKey&&
   (!activeVaultId||modalMode||vaultFolderId()===activeVaultId);
  session.pump=()=>{
   if(!session.isCurrent()){session.normalQueue.length=0;session.backfillQueue.length=0;for(const timer of session.retryTimers.values())clearTimeout(timer);session.retryTimers.clear();return}
   while(session.normalActive<VAULT_THUMBNAIL_FETCH_PARALLEL&&session.normalQueue.length){const job=session.normalQueue.shift();session.normalActive++;Promise.resolve(loadVaultThumbnail(job.item,job.meta)).then(loaded=>{if(!loaded&&session.isCurrent()&&allowBackfill&&vaultThumbnailRepairCandidates.has(job.item.id)&&!vaultThumbnailRepairAttempted.has(job.item.id)){vaultThumbnailRepairAttempted.add(job.item.id);session.backfillQueue.push({...job,repair:true})}else if(session.isCurrent())session.onLoaded?.({...job,loaded:!!loaded})}).finally(()=>{session.normalActive--;session.pump()})}
   while(!vaultPlaybackBusy()&&session.backfillActive<VAULT_THUMBNAIL_BACKFILL_PARALLEL&&session.backfillQueue.length){const job=session.backfillQueue.shift();session.backfillActive++;Promise.resolve(backfillVaultThumbnail(job.item,job.meta,{repair:!!job.repair})).then(loaded=>{
    if(!session.isCurrent())return;session.onLoaded?.({...job,loaded:!!loaded});
    const attempt=vaultThumbnailRetries.get(job.item.id);
    if(!loaded&&!job.item.thumbnail&&attempt?.key===activeKey&&attempt.count<3&&!session.retryTimers.has(job.item.id)){
     session.retryTimers.set(job.item.id,setTimeout(()=>{session.retryTimers.delete(job.item.id);if(!session.isCurrent())return;session.backfillQueue.push(job);session.pump()},Math.max(250,attempt.nextAt-Date.now())));
    }
   }).finally(()=>{session.backfillActive--;session.pump()})}
  };
  session.schedule=id=>{
   const job=session.jobMap.get(id);if(!job||!session.isCurrent())return;
   session.jobMap.delete(id);
   if(job.item.thumbnail)session.normalQueue.push(job);
   else if(allowBackfill)session.backfillQueue.push(job);
   session.pump();
  };
  // Existing encrypted thumbnails are cheap to fetch slightly ahead of the
  // viewport, but generating a missing one decrypts the whole source file.
  // That backfill stays viewport-only so opening a large secure folder never
  // starts work for hidden rows.
  session.observe=(host,rootMargin)=>{
   let observer=observers.get(rootMargin);
   if(observer===undefined){
    observer=typeof IntersectionObserver==='function'?new IntersectionObserver(entries=>{
     for(const entry of entries){if(!entry.isIntersecting)continue;observer.unobserve(entry.target);session.schedule(entry.target.dataset.vaultThumb||entry.target.dataset.vaultListThumb||entry.target.dataset.vaultGalleryThumb)}
    },{root,rootMargin,threshold:0.01}):null;
    observers.set(rootMargin,observer);
   }
   if(observer){observer.observe(host);return}
   // Very old WebViews may not expose IntersectionObserver. Keep the fallback
   // bounded so an old client still never decrypts hundreds of hidden files.
   const bounds=root?.getBoundingClientRect()||{top:0,bottom:window.innerHeight||720},margin=Number.parseInt(rootMargin,10)||0,rect=host.getBoundingClientRect();
   if(rect.bottom<bounds.top-margin||rect.top>bounds.bottom+margin||session.fallbackLoaded>=24)return;
   session.fallbackLoaded++;session.schedule(host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb);
  };
  vaultThumbnailSession=session;
  vaultThumbnailObserver={disconnect:()=>{session.normalQueue.length=0;session.backfillQueue.length=0;for(const timer of session.retryTimers.values())clearTimeout(timer);session.retryTimers.clear();for(const observer of observers.values())observer?.disconnect();observers.clear();if(vaultThumbnailSession===session)vaultThumbnailSession=null}};
 }
 if(onLoaded)session.onLoaded=onLoaded;
 if(!jobs.length)return;
 const selector=modalMode?'.vault-file-thumb':'[data-vault-list-thumb],[data-vault-gallery-thumb]';
 const hostMap=new Map();
 for(const host of (root?root.querySelectorAll(selector):document.querySelectorAll(selector))){const id=host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb;if(id&&!hostMap.has(id))hostMap.set(id,host)}
 for(const job of jobs){
  const id=job.item.id,host=hostMap.get(id);
  if(!host)continue;
  // A cached thumbnail only counts as handled while its picture is actually on
  // screen. Virtualised views rebuild their nodes, so the same id can need
  // mounting again against a fresh host.
  const cached=vaultThumbnailUrls.get(id);
  if(cached){if(!vaultThumbnailShown(host,cached))mountVaultThumbnail(id,cached);continue}
  if(session.hosts.get(id)===host)continue;
  session.hosts.set(id,host);session.jobMap.set(id,job);
  // The encrypted thumbnails are only a few KiB each and decrypt independently
  // from their large source files. Once the stable secure list exists, fetch all
  // stored thumbnails with the bounded queue so scrolling never reveals blanks.
  // Missing thumbnails still stay viewport-only because creating one may read a
  // large encrypted original.
  if(job.item.thumbnail&&!modalMode)session.schedule(id);else session.observe(host,job.item.thumbnail?'120px 0px':'0px');
 }
 session.pump();
}
async function loadVaultListThumbnails(){
 const modalMode=!!$('#vaultFileList');
 if((!vaultBrowsePath()&&!modalMode)||!vaultKey||privacyMode||!vaultMeta?.items)return;
 const activeKey=vaultKey,activeVaultId=vaultMeta.id,allowBackfill=!vaultUploadPending(activeVaultId);
 // The item metadata may describe hundreds of files, but thumbnail work is
 // scheduled only when a row enters the viewport (plus a small look-ahead).
 const jobs=vaultMeta.items.map(item=>({item,meta:vaultNames.get(item.id)})).filter(value=>value.meta&&
  (value.item.thumbnail||vaultThumbnailCanRetry(value.item,value.meta)));
 observeVaultThumbnailJobs(jobs,{root:modalMode?$('#vaultFileList'):null,allowBackfill:!modalMode&&allowBackfill,modalMode,activeKey,activeVaultId});
}
async function resolveVaultNames(requestedItems=null){
 if(!vaultKey||!vaultMeta?.items)return;
 const activeKey=vaultKey,source=(Array.isArray(requestedItems)?requestedItems:vaultMeta.items).slice(),modalList=$('#vaultFileList');
 const rowMap=new Map([...(modalList?.querySelectorAll('.vault-file-row')||[])].map(row=>[row.dataset.vaultId,row]));
 const metadataParallel=matchMedia('(max-width:768px)').matches?6:12;
 const resolveBatch=async batch=>{
  let cursor=0;
  const metadataWorker=async()=>{for(;;){const item=batch[cursor++];if(!item)return;if(vaultKey!==activeKey)return;try{
    const cached=vaultNames.get(item.id),data=cached||normalizeVaultMetadata(JSON.parse(vaultDecoder.decode(await vaultDecrypt(activeKey,new Uint8Array([...b64Bytes(item.name_nonce),...b64Bytes(item.name_ciphertext)]),'meta:'+item.id))),item);
    if(vaultKey!==activeKey)return;
    if(typeof data.name==='string')vaultNames.set(item.id,data);
    const row=rowMap.get(item.id),name=row?.querySelector('[data-vault-name]'),meta=row?.querySelector('[data-vault-meta]');
    if(name)name.textContent=data.name;if(meta)meta.textContent=`${fmt(item.plaintext_size)} · ${dateTime(vaultTimestamp(data.modified||item.modified||item.created))}`;
   }catch{}}};
  await Promise.all(Array.from({length:Math.min(metadataParallel,Math.max(1,batch.length))},()=>metadataWorker()));
 };
 // The secure browse route must inspect every encrypted name to discover which
 // items belong to a nested path. The modal, however, only requests the rows
 // that were just mounted; more rows are resolved when the user scrolls.
 const fullScan=!Array.isArray(requestedItems),firstCount=modalList?Math.min(source.length,Math.max(24,Math.ceil((modalList.clientHeight||440)/68)+12)):source.length;
 const backgroundBatchSize=fullScan&&modalList?96:source.length;
 for(let start=0;start<source.length;){
  if(vaultKey!==activeKey)return;
  const size=fullScan&&start===0&&modalList?firstCount:backgroundBatchSize;
  await resolveBatch(source.slice(start,start+size));
  await loadVaultListThumbnails();
  start+=size;
  if(start<source.length)await new Promise(resolve=>requestAnimationFrame(resolve));
 }
 if(fullScan)await persistVaultMetadataCache(vaultMeta,activeKey,true);
}
function ensureVaultHomeButton(){
 const host=$('#filesPage .toolbar>div:last-child');
 if(!host)return;
 let button=$('#newVaultFolder');
 if(!button){
  button=document.createElement('button');
  button.id='newVaultFolder';button.type='button';button.className='icon-button hidden';button.dataset.tipKey='vault.create';
  button.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg>';
  button.onclick=createVaultFromHome;
  const folder=$('#newFolder');
  if(folder)folder.insertAdjacentElement('afterend',button);else host.prepend(button);
 }
 let lockButton=$('#lockVaultBrowse');
 if(!lockButton){
  lockButton=document.createElement('button');
  lockButton.id='lockVaultBrowse';lockButton.type='button';lockButton.className='icon-button hidden';lockButton.dataset.tipKey='vault.lock';
  lockButton.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-lock"></use></svg>';
  lockButton.onclick=()=>leaveVaultBrowse(true);
  host.prepend(lockButton);
 }
 applyTips(host);
}
function syncVaultHomeAction(){
 ensureVaultHomeButton();
 const button=$('#newVaultFolder');if(!button)return;
 const show=!!me&&!me.guest&&currentPage==='files'&&scope==='home'&&!path;
 button.classList.toggle('hidden',!show);
 const lockButton=$('#lockVaultBrowse');
 if(lockButton)lockButton.classList.toggle('hidden',!(!!me&&!me.guest&&currentPage==='files'&&scope==='home'&&vaultBrowsePath()));
 // Folder selection is routed through defaultFileUpload, which encrypts every
 // selected file when the current view is a secure folder. Keep the same
 // toolbar action available there as in ordinary folders.
 $('#newFolder')?.classList.toggle('hidden',vaultBrowsePath()||scopeAccess()==='read');
 if(typeof syncPersona4Frame==='function')syncPersona4Frame();
}
function vaultHomeItem(data){
 return {name:data.name||t('vault.title'),path:vaultFolderPath(data.id),directory:true,size:0,
         modified:Number(data.updated)||0,revision:'vault-'+data.id+'-'+(Number(data.updated)||0),
         type:'inode/directory',entries:Number.isFinite(Number(data.item_count))?Number(data.item_count):(Array.isArray(data.items)?data.items.length:0),
         encrypted_vault:true,vault_id:data.id,locked:true};
}
async function createVaultFromHome(){
 if(!crypto?.subtle){toast(t('vault.invalidCrypto'),true);return}
 if(!me||me.guest||scope!=='home'||path)return;
 vaultSessionId='';vaultMeta=null;lockVault(false);
 await loadVaultSummary({summary:true});
 renderVaultModal();vaultDialogSession=true;
}
async function openVaultFolder(vault){
 if(!crypto?.subtle){toast(t('vault.invalidCrypto'),true);return}
 if(!vault?.vault_id)return;
 lockVault(false);vaultSessionId=vault.vault_id;vaultMeta=null;
 const cached=vaultFolders.find(folder=>folder.id===vaultSessionId);
 if(cached){
  vaultMeta=cached;renderVaultModal();vaultDialogSession=true;return;
 }
 const data=await loadVaultSummary({summary:true});
 vaultMeta=data?.vaults?.find(folder=>folder.id===vaultSessionId)||null;
 if(!vaultMeta){vaultSessionId='';syncVaultHomeAction();return}
 renderVaultModal();vaultDialogSession=true;
}
// Kept as a compatibility alias for older in-page callers; entering the folder
// always starts from the locked state and therefore asks for the passphrase.
function openVaultModal(){return openVaultFolder(vaultFolders[0]?{vault_id:vaultFolders[0].id}:null)}
async function refreshVault(){
 const activeId=vaultFolderId()||vaultSessionId||vaultMeta?.id||'';
 if(vaultKey&&activeId)await refreshVaultBrowseFolder(activeId);else{
  const data=await loadVaultSummary({summary:true});
  vaultMeta=data?.vaults?.find(folder=>folder.id===vaultSessionId)||vaultMeta;
 }
 if($('#modal').open&&vaultKey)renderVaultModal();
 if(vaultKey&&vaultBrowsePath())await loadFiles();
}
function setVaultStatus(message,bad=false){const node=$('#vaultModalStatus');if(node){node.textContent=message;node.classList.toggle('error',bad)}syncVaultUploadProgress()}
function vaultUploadPending(vaultId){
 return uploads.some(job=>job.kind==='vault'&&(job.vaultId||job.targetFolder?.id)===vaultId&&['queued','uploading','retrying','verifying'].includes(job.status));
}
function cancelVaultThumbnailBackfills(vaultId=''){
 for(const entry of vaultThumbnailBackfills.values())if(!vaultId||entry.vaultId===vaultId)entry.controller.abort();
}
async function claimVaultThumbnail(item,signal){if(!item||item.thumbnail||item.thumbnail_attempted)return false;try{const result=await uploadPost(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail/claim`,{v:1},{signal});item.thumbnail_attempted=true;return result?.claimed===true}catch(error){if(error?.name==='AbortError')throw error;return false}}
const VAULT_UPLOAD_RETRY_LIMIT=8,VAULT_UPLOAD_PARALLEL=2,VAULT_UPLOAD_FILE_CONCURRENCY=2,VAULT_BATCH_REFRESH_MS=1000;
let vaultBatchRefreshTimer=0,vaultBatchRefreshFolders=new Set(),vaultUploadThumbnailQueue=[],vaultUploadThumbnailWorker=null,vaultUploadThumbnailActive=null;
function vaultUploadTransportPlan(file){
 const mobile=!!navigator.userAgentData?.mobile||matchMedia('(max-width:768px)').matches,memory=Number(navigator.deviceMemory)||0,saveData=!!navigator.connection?.saveData;
 const sourceName=file?.vaultName||file?.webkitRelativePath||file?.name||'',video=mediaKind({name:sourceName,type:file?.type})==='video';
 const chunkSize=video?(mobile?VAULT_VIDEO_MOBILE_CHUNK:VAULT_VIDEO_CHUNK):(!mobile&&!saveData&&(memory===0||memory>=4)?VAULT_DESKTOP_CHUNK:VAULT_CLIENT_CHUNK);
 return {chunkSize,partParallel:VAULT_UPLOAD_PARALLEL};
}
function vaultUploadQueueBusy(vaultId=''){
 return uploads.some(job=>job.kind==='vault'&&(!vaultId||(job.vaultId||job.targetFolder?.id)===vaultId)&&['queued','uploading','retrying','verifying','fetching'].includes(job.status));
}
function scheduleVaultBatchRefresh(vaultId='',immediate=false){
 if(vaultId)vaultBatchRefreshFolders.add(vaultId);
 if(vaultBatchRefreshTimer&&!immediate)return;
 if(vaultBatchRefreshTimer)clearTimeout(vaultBatchRefreshTimer);
 vaultBatchRefreshTimer=setTimeout(flushVaultBatchRefresh,immediate?100:VAULT_BATCH_REFRESH_MS);
}
async function flushVaultBatchRefresh(){
 vaultBatchRefreshTimer=0;if(!vaultBatchRefreshFolders.size)return;
 const folders=new Set(vaultBatchRefreshFolders);vaultBatchRefreshFolders.clear();
 try{
  const activeId=vaultFolderId();
  if(vaultKey&&activeId&&folders.has(activeId))await refreshVaultBrowseFolder(activeId);
  else await loadVaultSummary({summary:true});
  if(vaultKey&&vaultBrowsePath()&&activeId&&folders.has(activeId))await loadFiles();
  loadQuota();
 }catch{}
 finally{if(vaultBatchRefreshFolders.size&&!vaultUploadQueueBusy())scheduleVaultBatchRefresh('',true)}
}
function queueVaultUploadThumbnail(file,itemId,fileKey,vaultId,logicalName,type){
 const kind=vaultThumbnailKind({name:logicalName,type});if(!kind)return;
 vaultUploadThumbnailQueue.push({file,itemId,fileKey,vaultId,logicalName,type,kind,controller:null});startVaultUploadThumbnailDrain();
}
function cancelVaultUploadThumbnailWork(vaultId=''){
 if(vaultUploadThumbnailActive&&(!vaultId||vaultUploadThumbnailActive.vaultId===vaultId))vaultUploadThumbnailActive.controller?.abort();
 vaultUploadThumbnailQueue=vaultUploadThumbnailQueue.filter(task=>{const drop=!vaultId||task.vaultId===vaultId;if(drop){task.file=null;task.fileKey=null}return !drop});
}
function startVaultUploadThumbnailDrain(){
 if(vaultUploadThumbnailWorker||vaultUploadQueueBusy()||vaultPlaybackBusy()||!vaultUploadThumbnailQueue.length)return;
 vaultUploadThumbnailWorker=(async()=>{
  while(vaultUploadThumbnailQueue.length&&!vaultUploadQueueBusy()&&!vaultPlaybackBusy()){
   const task=vaultUploadThumbnailQueue.shift(),controller=task.controller=new AbortController();vaultUploadThumbnailActive=task;
   try{
    const thumbnail=task.file?await createVaultThumbnail(task.file,{signal:controller.signal}):null;
    if(controller.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
    if(thumbnail){const payload=await vaultEncrypt(task.fileKey,new Uint8Array(await thumbnail.arrayBuffer()),`thumb:${task.itemId}`);await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(task.itemId)}/thumbnail`,{method:'PUT',body:payload,signal:controller.signal,headers:{'Content-Type':'application/octet-stream'}})}
    // A failed or skipped thumbnail remains eligible for a bounded retry on browse.
   }catch(error){if(error?.name!=='AbortError')console.warn('vault thumbnail deferred',error?.message||error)}
   finally{task.file=null;task.fileKey=null;if(vaultUploadThumbnailActive===task)vaultUploadThumbnailActive=null}
  }
 })().finally(()=>{vaultUploadThumbnailWorker=null;if(vaultUploadThumbnailQueue.length&&!vaultUploadQueueBusy())startVaultUploadThumbnailDrain()});
}

const VAULT_TRANSIENT_HTTP_STATUS=new Set([408,409,425,429,499,500,502,503,504,520,521,522,523,524]);
function vaultUploadRetryable(error){
 const status=Number(error?.status||0);
 const transientStatus=status===409?!error?.code:VAULT_TRANSIENT_HTTP_STATUS.has(status);
 return error?.networkFailure||!navigator.onLine||transientStatus||
  (status===400&&error?.responseEmpty)||['network-request-failed','vault-storage-invalid','vault-publish-failed','vault-part-busy'].includes(error?.code);
}
function vaultUploadWait(ms,signal){
 return new Promise((resolve,reject)=>{
  const timer=setTimeout(done,ms);
  function done(){signal?.removeEventListener('abort',abort);resolve()}
  function abort(){clearTimeout(timer);signal?.removeEventListener('abort',abort);reject(Object.assign(Error('aborted'),{name:'AbortError'}))}
  if(signal?.aborted){abort();return}
  signal?.addEventListener('abort',abort,{once:true});
 });
}
function updateVaultUploadJob(job,status,error=''){
 if(!job)return;
 job.status=status;job.error=error;
 renderUploads();syncVaultUploadProgress();
}
async function vaultUploadStatus(itemId,signal){
 const d=await uploadJson(`/api/v2/vault/items/${encodeURIComponent(itemId)}/upload-status`,{signal});
 if(!d||d.v!==1||d.id!==itemId||!['uploading','complete'].includes(d.state)||typeof d.vault_id!=='string'||!Number.isSafeInteger(d.plaintext_size)||!Number.isSafeInteger(d.chunk_size)||!Number.isSafeInteger(d.chunk_count)||!Array.isArray(d.received_parts)||d.received_parts.some(index=>!Number.isSafeInteger(index)||index<0||index>=d.chunk_count)||typeof d.name_nonce!=='string'||typeof d.name_ciphertext!=='string')throw Error(t('upload.err.badStatus'));
 return d;
}
function vaultConfirmedBytes(size,chunkSize,parts){
 let bytes=0;
 for(const index of parts){const start=index*chunkSize;if(start<size)bytes+=Math.min(chunkSize,size-start)}
 return Math.min(size,bytes);
}
async function uploadVaultFile(file,targetFolder=vaultMeta,targetKey=vaultKey,{refresh=true,announce=true,throwOnError=false,job=null,signal=null}={}){
 const logicalName=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file',idHint=logicalName||file.name;
 let created=null,fileKey=null,metadata=null,thumbnail=null;
 try{
  if(signal?.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
  if(!targetFolder?.id||!targetKey)throw Error(t('upload.err.vaultLocked'));
  updateVaultUploadJob(job,'uploading');setVaultStatus(t('vault.uploading'));
  if(job?.itemId){
   try{created=await vaultUploadStatus(job.itemId,signal)}
   catch(error){
    if(error?.code==='vault-item-expired')try{await request(`/api/v2/vault/items/${encodeURIComponent(job.itemId)}`,{method:'DELETE',signal})}catch{}
    if(['vault-item-not-found','vault-item-expired'].includes(error?.code)){job.itemId='';created=null;saveQueue()}
    else throw error
   }
  }
  if(created?.state==='complete'){
   if(job){job.offset=job.size;job.percent=100;job.status='done';job.error='';job.file=null;job.speedBps=0;job.speedUpdatedAt=0;forgetUpload(job);renderUploads()}
   if(announce)toast(t('vault.uploaded'));if(refresh)scheduleVaultBatchRefresh(targetFolder.id,true);return created;
  }
  if(created){
   const resumeChunk=Number(created.chunk_size),expectedCount=resumeChunk>0?Math.max(1,Math.ceil(file.size/resumeChunk)):0;
   if(created.vault_id!==targetFolder.id||created.plaintext_size!==file.size||resumeChunk<1024*1024||resumeChunk>VAULT_MAX_CHUNK||created.chunk_count!==expectedCount)throw Error(t('upload.err.badStatus'));
   metadata=await vaultItemMetadata(created,targetKey);fileKey=await vaultItemKey(created,metadata,targetKey);
  }else{
   const itemId=crypto.randomUUID(),fileKeyMaterial=crypto.getRandomValues(new Uint8Array(32));fileKey=await importVaultDataKey(fileKeyMaterial);
   const wrappedFileKey=await vaultEncrypt(targetKey,fileKeyMaterial,'filekey:'+itemId);fileKeyMaterial.fill(0);
   metadata={name:logicalName,type:vaultMimeType(logicalName,file.type),modified:vaultTimestamp(file.lastModified||0),tags:[],favorite:false,file_key:bytesB64(wrappedFileKey)};
   const plan=vaultUploadTransportPlan(file),chunkSize=plan.chunkSize,meta=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+itemId),chunkCount=Math.max(1,Math.ceil(file.size/chunkSize));
   if(job){job.itemId=itemId;job.vaultId=targetFolder.id;job.chunkSize=chunkSize;job.partParallel=plan.partParallel;job.chunkCount=chunkCount;persistUpload(job);saveQueue()}
   let response;
   try{response=await uploadPost('/api/v2/vault/items',{v:1,id:itemId,vault_id:targetFolder.id,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),plaintext_size:file.size,chunk_size:chunkSize,chunk_count:chunkCount},{signal})}
   catch(error){if(error?.code==='vault-item-conflict')response=await vaultUploadStatus(itemId,signal);else throw error}
   created={...response,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),received_parts:response.received_parts||[]};
   if(job){job.expires=response.expires||0;persistUpload(job);saveQueue()}
  }
  if(targetFolder.id===vaultMeta?.id&&targetKey===vaultKey)vaultNames.set(created.id,metadata);
  const chunkSize=created.chunk_size||VAULT_CLIENT_CHUNK,chunkCount=created.chunk_count||Math.max(1,Math.ceil(file.size/chunkSize)),received=new Set(created.received_parts||[]);
  let completedBytes=vaultConfirmedBytes(file.size,chunkSize,received),cursor=0;
  const startBytes=completedBytes,startAt=performance.now(),missing=[];
  for(let index=0;index<chunkCount;index++)if(!received.has(index))missing.push(index);
  function noteVaultPart(index){
   received.add(index);completedBytes=vaultConfirmedBytes(file.size,chunkSize,received);
   if(job){const elapsed=Math.max(.05,(performance.now()-startAt)/1000),moved=Math.max(0,completedBytes-startBytes);job.speedBps=moved/elapsed;job.speedUpdatedAt=Date.now();job.offset=completedBytes;job.percent=file.size?Math.floor(completedBytes/file.size*100):100;job.status='uploading';job.error='';refreshUploadProgress(job)}
   setVaultStatus(`${t('vault.uploading')} ${received.size}/${chunkCount}`);
  }
  if(job){job.offset=completedBytes;job.percent=file.size?Math.floor(completedBytes/file.size*100):100;job.status='uploading';job.error='';refreshUploadProgress(job)}
  async function uploadPart(index){
   if(signal?.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
   const start=index*chunkSize,end=Math.min(file.size,start+chunkSize),plain=await file.slice(start,end).arrayBuffer(),payload=await vaultEncrypt(fileKey,plain,`part:${created.id}:${index}:${file.size}`),hash=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',payload)));
   let attempt=0;
   for(;;){
    try{
     await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(created.id)}?part=${index}`,{method:'PUT',body:payload,signal,headers:{'Content-Type':'application/octet-stream','X-SHNAS-Vault-Part-SHA256':hash}});
     noteVaultPart(index);return;
    }catch(error){
     if(error?.name==='AbortError')throw error;
     attempt++;if(attempt>VAULT_UPLOAD_RETRY_LIMIT||!vaultUploadRetryable(error))throw error;
     // The origin may have committed a part just before the tunnel lost the
     // response.  Reconcile markers before sending the same ciphertext again.
     try{
      const status=await vaultUploadStatus(created.id,signal);
      for(const part of status.received_parts)received.add(part);
      if(status.state==='complete'||received.has(index)){noteVaultPart(index);return}
     }catch(statusError){
      if(statusError?.name==='AbortError')throw statusError;
      if(['vault-item-not-found','vault-item-expired'].includes(statusError?.code))throw statusError;
     }
     updateVaultUploadJob(job,'retrying',t('upload.err.retrying',attempt));await vaultUploadWait(Math.min(15000,750*2**(attempt-1)),signal);updateVaultUploadJob(job,'uploading');
    }
   }
  }
  async function worker(){for(;;){const position=cursor++;if(position>=missing.length)return;await uploadPart(missing[position])}}
  await Promise.all(Array.from({length:Math.min(Math.max(1,job?.partParallel||VAULT_UPLOAD_PARALLEL),missing.length)},()=>worker()));
  updateVaultUploadJob(job,'verifying');await uploadPost(`/api/v2/vault/items/${encodeURIComponent(created.id)}/complete`,{v:1},{signal});
  // Thumbnail decoding is not part of the upload critical path. Keep only the
  // File handle and CryptoKey, then generate one thumbnail at a time after all
  // secure uploads are idle. Native clients can use the same server protocol.
  queueVaultUploadThumbnail(file,created.id,fileKey,targetFolder.id,logicalName,file.type);
  if(job){job.offset=job.size;job.percent=100;job.speedBps=0;job.speedUpdatedAt=0;job.status='done';job.error='';job.file=null;forgetUpload(job);renderUploads()}
  if(announce)toast(t('vault.uploaded'));if(refresh)scheduleVaultBatchRefresh(targetFolder.id,true);return created;
 }catch(error){
  if(job){job.speedBps=0;job.speedUpdatedAt=0;job.status=error?.name==='AbortError'?(job.canceling?'cleanup':job.terminal?'revoked':'paused'):(!navigator.onLine?'offline':'failed');job.error=job.canceling?'':error?.name==='AbortError'?'':error.message;persistUpload(job);saveQueue();renderUploads()}
  setVaultStatus(`${t('vault.fileFailed',idHint)} ${error.message||''}`,true);if(throwOnError)throw error;return null;
 }
}
async function vaultFileFingerprint(file){
 const edge=64*1024,head=new Uint8Array(await file.slice(0,Math.min(edge,file.size)).arrayBuffer()),tailStart=Math.max(0,file.size-edge),tail=new Uint8Array(await file.slice(tailStart,file.size).arrayBuffer()),meta=vaultEncoder.encode(`${file.size}:${file.lastModified||0}:`),bytes=new Uint8Array(meta.length+head.length+tail.length);bytes.set(meta);bytes.set(head,meta.length);bytes.set(tail,meta.length+head.length);return bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)));
}
async function prepareVaultUpload(files,targetFolder,targetKey,context=null){
 const target=context||vaultUploadContext(targetFolder,targetKey);
 const current=()=>vaultUploadContextCurrent(target)&&target.folder.id===targetFolder?.id&&target.key===targetKey;
 if(!current())return null;
 const existing=new Map(),entries=[];
 try{
  toast(t('upload.duplicateChecking'));
  await ensureVaultAllItems(targetFolder);
  if(!current())return null;
  for(const item of targetFolder.items||[]){
   let meta=vaultNames.get(item.id);
   if(!meta){meta=await vaultItemMetadata(item,targetKey);if(!current())return null;vaultNames.set(item.id,meta)}
   const logical=vaultLogicalPath(meta?.name||'');if(!logical)continue;
   const parts=logical.split('/');existing.set(logical,{path:parts.slice(0,-1).join('/'),name:parts[parts.length-1],kind:'file',itemId:item.id});
  }
  for(const file of files){
   const logical=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file',parts=logical.split('/');
   entries.push({file,logical,path:parts.slice(0,-1).join('/'),name:parts[parts.length-1]});
  }
 }catch(error){if(current())toast(error.message||t('upload.duplicateFailed'),true);return null}
 const conflicts=entries.map(entry=>{const item=existing.get(entry.logical);return item?{...item,file:entry.file,logical:entry.logical}:null}).filter(Boolean);
 if(!conflicts.length)return {files:entries.map(entry=>entry.file)};
 const policy=await chooseUploadConflictPolicy(conflicts,!me.guest);
 if(!current()||!['skip','overwrite'].includes(policy))return null;
 const conflictNames=new Set(conflicts.map(item=>item.logical));
 if(policy==='skip'){
  const remaining=entries.filter(entry=>!conflictNames.has(entry.logical)).map(entry=>entry.file);
  toast(t('upload.skipped',files.length-remaining.length));return remaining.length?{files:remaining}:null;
 }
 try{
  for(const item of new Map(conflicts.map(value=>[value.itemId,value])).values()){
   if(!current())return null;
   await request(`/api/v2/vault/items/${encodeURIComponent(item.itemId)}`,{method:'DELETE',sessionGeneration:target.generation});
   if(!current())return null;
   if(targetFolder.items)targetFolder.items=targetFolder.items.filter(value=>value.id!==item.itemId);
   vaultNames.delete(item.itemId);
  }
 }catch(error){if(current())toast(error.message||t('upload.overwriteFailed'),true);return null}
 return {files:entries.map(entry=>entry.file)};
}
async function bindVaultQueuedUploads(folder,key){
 const jobs=uploads.filter(job=>job.kind==='vault'&&(job.vaultId||job.targetFolder?.id)===folder.id&&!UPLOAD_SETTLED.has(job.status));
 for(const job of jobs){job.targetFolder=folder;job.targetKey=key;job.vaultId=folder.id;if(job.file&&job.status==='paused'){job.status='queued';job.error=''}}
 renderUploads();pumpUploads();
}
async function queueVaultUploads(files,targetFolder=vaultMeta,targetKey=vaultKey,context=null){
 const target=context||vaultUploadContext(targetFolder,targetKey);
 const current=()=>vaultUploadContextCurrent(target)&&target.folder.id===targetFolder?.id&&target.key===targetKey;
 if(!files.length||!current())return [];
 const prepared=await prepareVaultUpload([...files],targetFolder,targetKey,target);
 if(!current()||!prepared?.files?.length)return [];
 // Complete asynchronous fingerprints before publishing any queue changes.
 const staged=[];
 for(const file of prepared.files){
  const name=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file';
  const fingerprint=await vaultFileFingerprint(file);
  if(!current())return [];
  staged.push({file,name,fingerprint});
 }
 cancelVaultThumbnailBackfills(targetFolder.id);setUploadPanelDismissed(false);
 const wasEmpty=!uploads.length,added=[],newJobs=[],included=new Set(),queueIndex=new Map();
 const queueKey=(name,size,fingerprint)=>`${name}\u0000${size}\u0000${fingerprint}`;
 for(const job of uploads){if(job.kind==='vault'&&job.generation===target.generation&&!UPLOAD_SETTLED.has(job.status)&&(job.vaultId||job.targetFolder?.id)===targetFolder.id)queueIndex.set(queueKey(job.name,job.size,job.fingerprint),job);}
 for(const {file,name,fingerprint} of staged){
  // Equal contents under distinct logical names are distinct user files.
  const key=queueKey(name,file.size,fingerprint),existing=queueIndex.get(key);
  if(existing){
   if(!['uploading','retrying','verifying'].includes(existing.status))Object.assign(existing,{file,name,type:file.type,lastModified:file.lastModified||0,targetFolder,targetKey,vaultId:targetFolder.id,needsFile:false,status:'queued',error:''});
   if(!included.has(existing)){included.add(existing);added.push(existing)}continue;
  }
  const job={kind:'vault',file,name,size:file.size,type:file.type,scope:'vault',path:vaultFolderPath(targetFolder.id),generation:target.generation,ownerId:target.ownerId,targetFolder,targetKey,vaultId:targetFolder.id,itemId:'',key:crypto.randomUUID(),fingerprint,lastModified:file.lastModified||0,offset:0,percent:0,speedBps:0,speedUpdatedAt:0,status:'queued',error:'',controller:null,terminal:false,needsFile:false};
  queueIndex.set(key,job);included.add(job);added.push(job);newJobs.push(job);
 }
 for(const job of newJobs)uploads.push(job);
 if(wasEmpty)setUploadPanelExpanded(true);renderUploads();pumpUploads();return added;
}
async function startVaultUploadJob(job){
 if(!job||job.kind!=='vault'||job.generation!==sessionGeneration||job.terminal||['uploading','retrying','verifying','done'].includes(job.status))return;
 if(!job.file){job.status='needsFile';job.error=t('upload.err.vaultLocked');renderUploads();return}
 if(!job.targetFolder||!job.targetKey){job.status='paused';job.error=t('upload.err.vaultLocked');renderUploads();return}
 if(!navigator.onLine){job.status='offline';job.error=t('upload.err.offline');renderUploads();return}
 cancelVaultThumbnailBackfills(job.vaultId||job.targetFolder.id);
 const targetFolderId=job.vaultId||job.targetFolder.id;job.controller?.abort();job.controller=new AbortController();job.status='uploading';job.error='';job.speedBps=0;job.speedUpdatedAt=0;renderUploads();
 try{
  if(job.status==='done')return;
  const result=await uploadVaultFile(job.file,job.targetFolder,job.targetKey,{refresh:false,announce:false,throwOnError:true,job,signal:job.controller.signal});
  if(result){forgetUpload(job);toast(t('vault.uploaded'));scheduleVaultBatchRefresh(targetFolderId);job.targetKey=null;job.targetFolder=null}
 }catch{}finally{job.controller=null;renderUploads();pumpUploads();if(!vaultUploadQueueBusy()){scheduleVaultBatchRefresh(targetFolderId,true);startVaultUploadThumbnailDrain()}syncVaultUploadProgress()}
}
async function uploadVaultFiles(files){return queueVaultUploads([...files],vaultMeta,vaultKey)}
function vaultCopyName(name){
 const value=String(name||'secure-file'),slash=Math.max(value.lastIndexOf('/'),value.lastIndexOf('\\')),prefix=slash<0?'':value.slice(0,slash+1),leaf=slash<0?value:value.slice(slash+1),dot=leaf.lastIndexOf('.');
 return `${prefix}${dot>0?leaf.slice(0,dot):leaf} (copy)${dot>0?leaf.slice(dot):''}`;
}
async function vaultTransferPartWithRetry(itemId,index,payload){
 const hash=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',payload)));let attempt=0;
 for(;;){
  try{return await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(itemId)}?part=${index}`,{method:'PUT',body:payload,headers:{'Content-Type':'application/octet-stream','X-SHNAS-Vault-Part-SHA256':hash}})}
  catch(error){if(error?.name==='AbortError')throw error;if(++attempt>VAULT_UPLOAD_RETRY_LIMIT||!vaultUploadRetryable(error))throw error;await vaultUploadWait(Math.min(15000,750*2**(attempt-1)))}
 }
}
async function transferVaultItemStreaming(sourceItem,sourceMeta,sourceKey,targetFolder,targetKey,logicalName){
 const sourceFileKey=await vaultItemKey(sourceItem,sourceMeta,sourceKey),itemId=crypto.randomUUID(),fileKeyMaterial=crypto.getRandomValues(new Uint8Array(32)),targetFileKey=await importVaultDataKey(fileKeyMaterial),wrappedFileKey=await vaultEncrypt(targetKey,fileKeyMaterial,'filekey:'+itemId);fileKeyMaterial.fill(0);
 const metadata={...sourceMeta,name:logicalName,file_key:bytesB64(wrappedFileKey)},meta=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+itemId),chunkSize=Number(sourceItem.chunk_size),chunkCount=Number(sourceItem.chunk_count),size=Number(sourceItem.plaintext_size);
 let created=null;
 try{
  try{created=await uploadPost('/api/v2/vault/items',{v:1,id:itemId,vault_id:targetFolder.id,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),plaintext_size:size,chunk_size:chunkSize,chunk_count:chunkCount})}
  catch(error){if(error?.code==='vault-item-conflict')created=await vaultUploadStatus(itemId);else throw error}
  let cursor=0;
  async function worker(){
   for(;;){
    const index=cursor++;if(index>=chunkCount)return;
    const plainLength=Math.max(0,Math.min(chunkSize,size-index*chunkSize)),cipherLength=plainLength+28,cipherOffset=index*(chunkSize+28),response=await request(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}`,{headers:{Range:`bytes=${cipherOffset}-${cipherOffset+cipherLength-1}`}}),sourcePayload=new Uint8Array(await response.arrayBuffer());
    if(sourcePayload.length!==cipherLength)throw Error('vault-ciphertext-size');
    const plain=await vaultDecrypt(sourceFileKey,sourcePayload,`part:${sourceItem.id}:${index}:${size}`),targetPayload=await vaultEncrypt(targetFileKey,plain,`part:${itemId}:${index}:${size}`);
    await vaultTransferPartWithRetry(itemId,index,targetPayload);
   }
  }
  await Promise.all(Array.from({length:Math.min(VAULT_UPLOAD_PARALLEL,chunkCount)},()=>worker()));
  await uploadPost(`/api/v2/vault/items/${encodeURIComponent(itemId)}/complete`,{v:1});
  if(sourceItem.thumbnail){
   try{const response=await request(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}/thumbnail`),sourceThumb=new Uint8Array(await response.arrayBuffer()),plainThumb=await vaultDecrypt(sourceFileKey,sourceThumb,`thumb:${sourceItem.id}`),targetThumb=await vaultEncrypt(targetFileKey,plainThumb,`thumb:${itemId}`);await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(itemId)}/thumbnail`,{method:'PUT',body:targetThumb,headers:{'Content-Type':'application/octet-stream'}})}catch{}
  }
  return {id:itemId,metadata};
 }catch(error){if(created?.id)try{await request(`/api/v2/vault/items/${encodeURIComponent(created.id)}`,{method:'DELETE'})}catch{}throw error}
}
// Per-file-key (v2) items can be moved by renaming their encrypted payload on
// the server. Only the small metadata envelope and file-key wrapper cross the
// browser; legacy v1 items intentionally return false and keep the streamed
// decrypt/re-encrypt fallback below.
async function moveVaultItemAtomic(sourceItem,sourceMeta,sourceKey,targetFolder,targetKey,logicalName){
 if(typeof sourceMeta?.file_key!=='string'||!sourceMeta.file_key)return false;
 const raw=await vaultDecrypt(sourceKey,b64Bytes(sourceMeta.file_key),'filekey:'+sourceItem.id);
 if(raw.length!==32)throw Error('vault-file-key-invalid');
 try{
  const wrapped=await vaultEncrypt(targetKey,raw,'filekey:'+sourceItem.id);
  const metadata={...sourceMeta,name:logicalName,file_key:bytesB64(wrapped)};
  const encrypted=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+sourceItem.id);
  await post(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}/move`,{v:1,target_vault_id:targetFolder.id,name_nonce:bytesB64(encrypted.slice(0,12)),name_ciphertext:bytesB64(encrypted.slice(12))});
  return true;
 }finally{raw.fill(0)}
}
function vaultMoveTargetPath(value){
 const raw=String(value||'').replace(/\\/g,'/').trim();if(raw.length>1024)throw Error(t('error.invalid-vault-item-name'));
 const parts=raw?raw.split('/').map(part=>part.trim()).filter(Boolean):[];
 if(parts.some(part=>part==='.'||part==='..'||part.length>255||[...part].some(char=>{const code=char.charCodeAt(0);return code<0x20||code===0x7f})))throw Error(t('error.invalid-vault-item-name'));
 return parts.join('/');
}
function vaultLeafName(value){const parts=vaultLogicalPath(value).split('/').filter(Boolean);return parts.at(-1)||'secure-file'}
function vaultJoinMovePath(folder,name){const clean=vaultMoveTargetPath(folder),leaf=vaultLeafName(name);return clean?`${clean}/${leaf}`:leaf}
function vaultKnownSubpaths(){const paths=new Set();for(const meta of vaultNames.values()){const parts=vaultLogicalPath(meta?.name||'').split('/').filter(Boolean);for(let i=1;i<parts.length;i++)paths.add(parts.slice(0,i).join('/'))}return [...paths].sort((a,b)=>a.localeCompare(b))}
async function ensureVaultMoveMetadata(folder,key){
 if(!folder||!key||vaultKey!==key)throw Error(t('error.vault-not-found'));
 if(vaultMetadataRestorePending)try{await vaultMetadataRestorePending}catch{}
 await ensureVaultAllItems(folder);
 if(vaultKey!==key)throw Error('vault-locked');
 const source=folder.items||[];let cursor=0;
 async function worker(){
  for(;;){
   const item=source[cursor++];if(!item)return;
   if(vaultNames.has(item.id))continue;
   const cached=vaultMetadataCacheRecords.get(item.id);
   if(cached?.fingerprint===vaultMetadataItemFingerprint(item)&&cached.value){vaultNames.set(item.id,cached.value);continue}
   const meta=await vaultItemMetadata(item,key);if(vaultKey!==key)throw Error('vault-locked');vaultNames.set(item.id,meta);
  }
 }
 await Promise.all(Array.from({length:Math.min(8,Math.max(1,source.length))},()=>worker()));
 if(vaultKey!==key)throw Error('vault-locked');
 return source;
}
function vaultLogicalMoveConflict(a,b){return a===b||a.startsWith(b+'/')||b.startsWith(a+'/')}
function vaultPlanLogicalMove(entries,itemNames,targetPath){
 const cleanTarget=vaultMoveTargetPath(targetPath),rows=(itemNames||[]).map(row=>({id:String(row.id||''),name:vaultLogicalPath(row.name||'')})).filter(row=>row.id&&row.name),nameById=new Map(rows.map(row=>[row.id,row.name]));
 const rawFolders=entries.filter(entry=>entry?.encrypted_vault_folder).map(entry=>vaultLogicalPath(vaultFolderSubpath(entry.path||''))).filter(Boolean).sort((a,b)=>a.length-b.length||a.localeCompare(b)),folderSources=[];
 for(const source of rawFolders)if(!folderSources.some(parent=>source===parent||source.startsWith(parent+'/')))folderSources.push(source);
 for(const source of folderSources)if(cleanTarget===source||cleanTarget.startsWith(source+'/'))throw Error(t('vault.dragInvalid'));
 const folderMoves=folderSources.map(source=>({source,target:vaultJoinMovePath(cleanTarget,source)})).filter(move=>move.target!==move.source),folderTargets=new Set();
 for(const move of folderMoves){if(folderTargets.has(move.target))throw Error(t('error.vault-item-conflict'));folderTargets.add(move.target)}
 const moves=new Map();
 for(const move of folderMoves){for(const row of rows)if(row.name===move.source||row.name.startsWith(move.source+'/'))moves.set(row.id,{id:row.id,name:move.target+row.name.slice(move.source.length)})}
 for(const entry of entries.filter(entry=>entry?.encrypted_vault_item)){
  const id=String(entry.vault_item_id||''),oldName=nameById.get(id);if(!oldName)throw Error(t('error.vault-item-not-found'));
  if(folderSources.some(source=>oldName===source||oldName.startsWith(source+'/')))continue;
  const name=vaultJoinMovePath(cleanTarget,oldName);if(name!==oldName)moves.set(id,{id,name});
 }
 const plan=[...moves.values()].map(move=>({...move,name:vaultMoveTargetPath(move.name)}));if(plan.length>VAULT_METADATA_BATCH_MAX)throw Error(t('vault.moveTooMany',VAULT_METADATA_BATCH_MAX));
 const movingIds=new Set(plan.map(move=>move.id)),stationary=rows.filter(row=>!movingIds.has(row.id));
 for(const target of folderTargets)for(const row of stationary)if(row.name===target||row.name.startsWith(target+'/')||target.startsWith(row.name+'/'))throw Error(t('error.vault-item-conflict'));
 for(const move of plan)for(const row of stationary)if(vaultLogicalMoveConflict(move.name,row.name))throw Error(t('error.vault-item-conflict'));
 for(let i=0;i<plan.length;i++)for(let j=i+1;j<plan.length;j++)if(vaultLogicalMoveConflict(plan[i].name,plan[j].name))throw Error(t('error.vault-item-conflict'));
 return {cleanTarget,moves:plan,folderMoves};
}
async function moveVaultEntriesWithinFolder(entries,targetPath){
 const folder=vaultMeta,key=vaultKey;if(!folder||!key)throw Error(t('error.vault-not-found'));
 if(!entries.length||entries.some(entry=>entry?.vault_id!==folder.id||(!entry?.encrypted_vault_item&&!entry?.encrypted_vault_folder)))throw Error(t('vault.moveUnavailable'));
 await ensureVaultMoveMetadata(folder,key);
 const itemNames=(folder.items||[]).map(item=>({id:item.id,name:vaultNames.get(item.id)?.name||''})),plan=vaultPlanLogicalMove(entries,itemNames,targetPath);
 if(!plan.moves.length)throw Error(t('vault.sameFolder'));
 const updates=[],cache=[];
 for(const move of plan.moves){const item=folder.items?.find(value=>value.id===move.id),meta=item&&vaultNames.get(item.id);if(!item||!meta)throw Error(t('error.vault-item-not-found'));const next={...meta,name:move.name},payload=await vaultEncrypt(key,vaultEncoder.encode(JSON.stringify(next)),'meta:'+item.id),nonce=bytesB64(payload.slice(0,12)),ciphertext=bytesB64(payload.slice(12));updates.push({id:item.id,name_nonce:nonce,name_ciphertext:ciphertext});cache.push({item,next,nonce,ciphertext})}
 if(vaultKey!==key||vaultMeta?.id!==folder.id)throw Error('vault-locked');
 const saved=await post('/api/v2/vault/items/metadata-batch',{v:1,vault_id:folder.id,items:updates}),updated=Number(saved?.updated)||Math.floor(Date.now()/1000);
 if(vaultKey!==key||vaultMeta?.id!==folder.id)return;
 for(const row of cache){row.item.name_nonce=row.nonce;row.item.name_ciphertext=row.ciphertext;row.item.modified=updated;vaultNames.set(row.item.id,row.next)}
 for(const entry of entries)selected.delete(entry.path);
 safeVaultMetadataCacheDelete(folder.id);vaultMetadataCacheRecords.clear();
 if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
 toast(t('vault.moved',updates.length));
}
async function transferVaultItems(mode,entries,targetId,targetPath=''){
 const sourceFolder=vaultMeta,sourceKey=vaultKey,targetFolder=vaultFolders.find(folder=>folder.id===targetId),cleanTarget=vaultMoveTargetPath(targetPath);
 if(!sourceFolder||!sourceKey||!targetFolder)throw Error(t('error.vault-not-found'));
 if(mode==='move'&&targetFolder.id===sourceFolder.id)return moveVaultEntriesWithinFolder(entries,cleanTarget);
 const targetKey=targetFolder.id===sourceFolder.id?sourceKey:await requestVaultKey(targetFolder);if(!targetKey)return;
 const plan=[];
 for(const entry of entries){const sourceItem=sourceFolder.items?.find(item=>item.id===entry.vault_item_id);if(!sourceItem)throw Error(t('error.vault-item-not-found'));const meta=vaultNames.get(sourceItem.id)||await vaultItemMetadata(sourceItem,sourceKey),leaf=mode==='copy'&&targetFolder.id===sourceFolder.id?vaultCopyName(vaultLeafName(meta.name)):vaultLeafName(meta.name),logicalName=vaultJoinMovePath(cleanTarget,leaf);plan.push({entry,sourceItem,meta,logicalName})}
 if(mode==='move'&&targetFolder.id!==sourceFolder.id){
  const failed=[],stream=[];
  for(const row of plan){
   try{if(await moveVaultItemAtomic(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName)){vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path);continue}}catch(error){failed.push(`${row.entry.name}: ${error.message}`);continue}
   stream.push(row);
  }
  const staged=[];
  for(const row of stream){try{const created=await transferVaultItemStreaming(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName);staged.push({...row,targetId:created.id})}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}
  for(const row of staged){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.sourceItem.id)}`,{method:'DELETE'});vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path)}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}
  if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
  const completed=plan.length-failed.length;toast(failed.length?t('toast.partial',completed,failed.length):t('vault.moved',completed),!!failed.length);return;
 }
 const staged=[];
 try{for(const row of plan){const created=await transferVaultItemStreaming(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName);staged.push({...row,targetId:created.id})}}
 catch(error){for(const row of staged.reverse()){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.targetId)}`,{method:'DELETE'})}catch{}}throw error}
 const failed=[];
 if(mode==='move'){for(const row of staged){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.sourceItem.id)}`,{method:'DELETE'});vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path)}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}}
 if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
 const completed=staged.length-failed.length;toast(failed.length?t('toast.partial',completed,failed.length):t(mode==='move'?'vault.moved':'vault.copied',staged.length),!!failed.length);
}
function vaultTargetPicker(mode,entries){
 if(!entries.length)return;
 closeRowMenu();
 const current=vaultMeta?.id||'',containsFolder=entries.some(entry=>entry?.encrypted_vault_folder),folders=vaultFolders.filter(folder=>folder?.id&&(!containsFolder||folder.id===current)),subpaths=vaultKnownSubpaths();
 if(containsFolder&&mode!=='move'){toast(t('vault.moveUnavailable'),true);return}
 if(!folders.length){toast(t('error.vault-not-found'),true);return}
 modal(`<h2 id="modalTitle">${esc(t(mode==='move'?'vault.moveTitle':'vault.copyTitle'))}</h2><p class="muted">${esc(t('vault.targetHint',entries.length))}</p><form id="vaultTargetForm" class="form"><label>${esc(t('vault.targetFolder'))}<select name="target">${folders.map(folder=>`<option value="${esc(folder.id)}"${folder.id===current?' selected':''}>${esc(folder.name)}</option>`).join('')}</select></label><label>${esc(t('vault.targetPath'))}<input name="subpath" list="vaultTargetPaths" maxlength="1024" autocomplete="off" placeholder="${esc(t('vault.targetPathHint'))}"><datalist id="vaultTargetPaths">${subpaths.map(value=>`<option value="${esc(value)}"></option>`).join('')}</datalist></label><p class="muted">${esc(t('vault.targetPathHint'))}</p><p id="vaultTargetStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultTargetCancel">${esc(t('action.cancel'))}</button><button class="lime" type="submit">${esc(t('action.confirm'))}</button></div></form>`);
 const dialog=$('#modal'),form=$('#vaultTargetForm');$('#vaultTargetCancel').onclick=()=>dialog.close();form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{const target=form.elements.target.value,subpath=form.elements.subpath.value;dialog.close();await transferVaultItems(mode,entries,target,subpath)}catch(error){toast(error.message,true);submit.disabled=false}};
}
function vaultTimestamp(value){const number=Number(value)||0;return number>100000000000?Math.floor(number/1000):Math.max(0,Math.floor(number))}
function normalizeVaultMetadata(data,item=null){
 const value=data&&typeof data==='object'&&!Array.isArray(data)?{...data}:{};
 value.name=typeof value.name==='string'&&value.name?value.name:(item?.id||'secure-file');
 value.type=vaultMimeType(value.name,value.type||'');
 value.modified=vaultTimestamp(value.modified);
 value.tags=Array.isArray(value.tags)?[...new Set(value.tags.filter(tag=>typeof tag==='string').map(tag=>tag.trim()).filter(Boolean))].slice(0,20):[];
 value.favorite=!!value.favorite;
 return value;
}
async function vaultItemMetadata(item,key=vaultKey){
 const payload=new Uint8Array([...b64Bytes(item.name_nonce),...b64Bytes(item.name_ciphertext)]);
 return normalizeVaultMetadata(JSON.parse(vaultDecoder.decode(await vaultDecrypt(key,payload,'meta:'+item.id))),item);
}
function secureItemName(value){
 const name=String(value||'').trim();
 if(!name||name==='.'||name==='..'||name.length>255||/[\\/\0]/.test(name)||[...name].some(char=>{const code=char.charCodeAt(0);return code<0x20||code===0x7f}))throw Error(t('error.invalid-vault-item-name'));
 return name;
}
function secureRenamedLogicalName(oldName,newName){
 const slash=Math.max(String(oldName||'').lastIndexOf('/'),String(oldName||'').lastIndexOf('\\'));
 const leaf=secureItemName(newName);
 return slash<0?leaf:`${String(oldName).slice(0,slash+1).replace(/\\/g,'/')}${leaf}`;
}
function normalizeVaultTags(tags){
 if(!Array.isArray(tags)||tags.length>20||tags.some(tag=>typeof tag!=='string'||tag.trim().length>64))throw Error(t('error.invalid-tags'));
 return [...new Set(tags.map(tag=>tag.trim()).filter(Boolean))];
}
async function saveVaultItemMetadata(item,metadata){
 if(!item||!vaultKey)throw Error('vault-locked');
 const value=normalizeVaultMetadata(metadata,item),encrypted=await vaultEncrypt(vaultKey,vaultEncoder.encode(JSON.stringify(value)),'meta:'+item.id);
 const saved=await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/metadata`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,name_nonce:bytesB64(encrypted.slice(0,12)),name_ciphertext:bytesB64(encrypted.slice(12))})});
 item.name_nonce=bytesB64(encrypted.slice(0,12));item.name_ciphertext=bytesB64(encrypted.slice(12));item.modified=Number(saved.updated)||Math.floor(Date.now()/1000);
 vaultNames.set(item.id,value);
 return value;
}
async function renameVaultItem(entry,name){
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
 const current=vaultNames.get(item.id)||await vaultItemMetadata(item),next={...current,name:secureRenamedLogicalName(current.name,name)};
 await saveVaultItemMetadata(item,next);entry.name=next.name;entry.modified=item.modified;entry.revision=`vault-item-${item.id}-${item.modified}`;
 toast(t('vault.itemRenamed'));await loadFiles();
}
async function saveVaultItemLabels(entry,tags,favorite){
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
 const current=vaultNames.get(item.id)||await vaultItemMetadata(item),next={...current,tags:normalizeVaultTags(tags),favorite:!!favorite};
 await saveVaultItemMetadata(item,next);entry.tags=next.tags;entry.favorite=next.favorite;entry.modified=item.modified;entry.revision=`vault-item-${item.id}-${item.modified}`;
 toast(t('toast.metadataSaved'));await loadFiles();
}
async function vaultItemKey(item,meta,key=vaultKey){
 if(typeof meta.file_key!=='string'||!meta.file_key)return key;
 const raw=await vaultDecrypt(key,b64Bytes(meta.file_key),'filekey:'+item.id);
 if(raw.length!==32)throw Error('vault-file-key-invalid');
 return importVaultDataKey(raw);
}
async function readVaultPlainFile(item,meta,key=vaultKey,options={}){
 const fileKey=options?.fileKey||await vaultItemKey(item,meta,key),response=options?.response||await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{signal:options?.signal}),state=options?.streamState||{controller:{signal:options?.signal},doneBytes:0,cipherBytes:0},plain=[];
 if(options?.firstChunk){plain.push(options.firstChunk);options?.onProgress?.(state.doneBytes,Number(item.plaintext_size)||0)}
 const stream=options?.chunkStream||vaultReadEncryptedChunks(response,item,fileKey,state);
 for await(const decrypted of stream){plain.push(decrypted);options?.onProgress?.(state.doneBytes,Number(item.plaintext_size)||0)}
 return {fileKey,blob:new Blob(plain,{type:vaultMimeType(meta.name,meta.type)})};
}
function vaultStreamStatus(id,message,done=0,total=0){
 const node=$$('[data-vault-stream-status]').find(value=>value.dataset.vaultStreamStatus===id);if(!node)return;
 node.textContent=message;
 const bar=$$('[data-vault-stream-progress]').find(value=>value.dataset.vaultStreamProgress===id);if(bar){bar.max=Math.max(1,total||1);bar.value=Math.max(0,Math.min(total||1,done||0));bar.hidden=!(total>0)}
}
function vaultStreamIsCurrent(id,state){return vaultViewerStreams.get(id)===state&&vaultKey===state.key&&vaultViewerEntry?.vault_item_id===id&&!$('#viewer').classList.contains('hidden')}
const VAULT_MSE_MAX_BUFFER_AHEAD=45,VAULT_MSE_BUFFER_WAKE_MS=250;
function vaultMediaBufferedAhead(media){
 if(!media?.buffered?.length)return 0;
 const current=Math.max(0,Number(media.currentTime)||0);
 for(let index=0;index<media.buffered.length;index++){
  try{const start=media.buffered.start(index),end=media.buffered.end(index);if(current>=start-.25&&current<=end+.25)return Math.max(0,end-current)}catch{return 0}
 }
 return 0;
}
async function vaultWaitForBufferRoom(state,sourceBuffer,signal){
 const media=state.media;if(!media||!sourceBuffer)return;
 while(!signal?.aborted&&media.isConnected&&vaultMediaBufferedAhead(media)>VAULT_MSE_MAX_BUFFER_AHEAD){
  await new Promise((resolve,reject)=>{
   let timer=0;const events=['timeupdate','playing','progress','seeking','canplay'];
   const cleanup=()=>{if(timer)clearTimeout(timer);for(const name of events)media.removeEventListener(name,wake);signal?.removeEventListener('abort',abort)};
   const wake=()=>{cleanup();resolve()};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};
   for(const name of events)media.addEventListener(name,wake,{once:true});signal?.addEventListener('abort',abort,{once:true});timer=setTimeout(wake,VAULT_MSE_BUFFER_WAKE_MS);
  });
 }
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
}
function vaultMediaSourceOpen(mediaSource,signal){return new Promise((resolve,reject)=>{
 const done=()=>{cleanup();resolve()};const fail=()=>{cleanup();reject(Error('vault-media-source-failed'))};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};const cleanup=()=>{mediaSource.removeEventListener('sourceopen',done);mediaSource.removeEventListener('error',fail);signal?.removeEventListener('abort',abort)};
 if(mediaSource.readyState==='open'){resolve();return}mediaSource.addEventListener('sourceopen',done,{once:true});mediaSource.addEventListener('error',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});
 })}
function vaultAppendBuffer(sourceBuffer,bytes,signal){return new Promise((resolve,reject)=>{
 let started=false,waitingAppend=null;const done=()=>{if(!started)return;cleanup();resolve()};const fail=()=>{cleanup();reject(Error('vault-media-append-failed'))};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};const cleanup=()=>{sourceBuffer.removeEventListener('updateend',done);sourceBuffer.removeEventListener('error',fail);sourceBuffer.removeEventListener('abort',fail);if(waitingAppend)sourceBuffer.removeEventListener('updateend',waitingAppend);signal?.removeEventListener('abort',abort)};const append=()=>{waitingAppend=null;try{sourceBuffer.appendBuffer(bytes);started=true}catch(error){cleanup();reject(error)}};
 sourceBuffer.addEventListener('updateend',done);sourceBuffer.addEventListener('error',fail,{once:true});sourceBuffer.addEventListener('abort',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});if(sourceBuffer.updating){waitingAppend=append;sourceBuffer.addEventListener('updateend',waitingAppend,{once:true})}else append();
 })}
async function* vaultReadEncryptedChunks(response,item,fileKey,state){
 const reader=response.body?.getReader();if(!reader)throw Error('vault-stream-unavailable');state.reader=reader;const pieces=[],totalCiphertext=Number(response.headers.get('content-length'))||0,expectedCiphertext=Number(item.plaintext_size||0)+Number(item.chunk_count||0)*28;let available=0;
 if(totalCiphertext&&totalCiphertext!==expectedCiphertext)throw Error('vault-ciphertext-size');
 const reportCipherProgress=bytes=>{
  if(!bytes)return;
  state.cipherBytes=Math.max(0,Number(state.cipherBytes)||0)+bytes;
  const plainTotal=Math.max(0,Number(item.plaintext_size)||0),cipherTotal=Math.max(1,totalCiphertext||expectedCiphertext),estimated=Math.min(plainTotal,Math.floor(state.cipherBytes*plainTotal/cipherTotal));
  state.onCipherProgress?.(estimated,plainTotal);
 };
 const readChunk=async expected=>{while(available<expected){const next=await reader.read();if(next.done)throw Error('vault-ciphertext-short');const value=new Uint8Array(next.value);if(value.length){pieces.push(value);available+=value.length;reportCipherProgress(value.length)}}
  const output=new Uint8Array(expected);let offset=0;while(offset<expected){const head=pieces[0],take=Math.min(head.length,expected-offset);output.set(head.subarray(0,take),offset);offset+=take;available-=take;if(take===head.length)pieces.shift();else pieces[0]=head.subarray(take)}return output};
 let plainBytes=0;
 for(let index=0;index<item.chunk_count;index++){
  if(state.controller?.signal?.aborted)throw new DOMException('Aborted','AbortError');const plainLength=Math.min(item.chunk_size,Math.max(0,item.plaintext_size-index*item.chunk_size)),payload=await readChunk(plainLength+28),decrypted=await vaultDecrypt(fileKey,payload,`part:${item.id}:${index}:${item.plaintext_size}`);plainBytes+=decrypted.length;state.doneBytes=plainBytes;state.onProgress?.(plainBytes,Math.max(0,Number(item.plaintext_size)||0));yield decrypted;
 }
 if(available!==0)throw Error('vault-ciphertext-size');
}
async function vaultVideoBlobFallback(item,meta,state,source={}){
 state.fallback=true;if(!source.chunkStream&&!source.firstChunk)state.doneBytes=0;vaultStreamStatus(item.id,source.firstChunk?t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0):t('vault.videoPreparing'),state.doneBytes,Number(item.plaintext_size)||0);
 try{
  const data=await readVaultPlainFile(item,meta,state.key,{signal:state.controller.signal,response:source.response,fileKey:source.fileKey,chunkStream:source.chunkStream,firstChunk:source.firstChunk,streamState:state,onProgress:(done,total)=>{state.doneBytes=done;vaultStreamStatus(item.id,t('vault.videoBuffering',done,total),done,total)}});
  if(!vaultStreamIsCurrent(item.id,state))return;
  const old=vaultViewerUrls.get(item.id);if(old)URL.revokeObjectURL(old.url);const url=URL.createObjectURL(data.blob);vaultViewerUrls.set(item.id,{url,blob:data.blob});vaultViewerStreams.delete(item.id);vaultStreamStatus(item.id,t('vault.videoReady'),Number(item.plaintext_size)||0,Number(item.plaintext_size)||0);renderViewer();
 }catch(error){if(error?.name==='AbortError')return;if(vaultStreamIsCurrent(item.id,state)){vaultViewerStreams.delete(item.id);vaultStreamStatus(item.id,t('vault.videoFailed'));const host=$('#viewerBody');host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')}}
}
async function streamVaultMedia(item,meta){
 const id=item.id,existing=vaultViewerStreams.get(id);existing?.controller.abort();
 const state={key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:true,reader:null};
 state.onCipherProgress=(done,total)=>{if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.fileBuffering',done,total),done,total)};
 vaultViewerStreams.set(id,state);
 try{
  vaultStreamStatus(id,t('vault.filePreparing'),0,Number(item.plaintext_size)||0);
  const data=await readVaultPlainFile(item,meta,state.key,{signal:state.controller.signal,streamState:state,onProgress:(done,total)=>{state.doneBytes=done;if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.fileBuffering',done,total),done,total)}});
  if(!vaultStreamIsCurrent(id,state))return;
  const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);
  vaultViewerUrls.set(id,{url:URL.createObjectURL(data.blob),blob:data.blob});
  vaultViewerStreams.delete(id);renderViewer();
 }catch(error){
  if(error?.name==='AbortError')return;
  state.error=true;
  if(vaultStreamIsCurrent(id,state)){vaultStreamStatus(id,t('vault.mediaFailed'));const host=$('#viewerBody');host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')}
 }
}
function renderVaultDecrypting(x,host){
 const id=x.vault_item_id,state=vaultViewerStreams.get(id),total=Math.max(0,Number(x.size)||0),done=Math.max(0,Math.min(total,Number(state?.doneBytes)||0));
 if(state?.error){host.classList.add('viewer-media-error');host.classList.remove('viewer-media-loading');host.innerHTML=`<p class="viewer-text-status error">${esc(t('vault.mediaFailed'))}</p>`;return}
 host.classList.add('viewer-media-stage','viewer-media-loading');
 host.style.backgroundImage='';
 host.innerHTML=`<div class="vault-video-buffering"><strong>${esc(t('vault.filePreparing'))}</strong><progress data-vault-stream-progress="${esc(id)}" max="${Math.max(1,total)}" value="${done}"></progress><small data-vault-stream-status="${esc(id)}">${esc(done?t('vault.fileBuffering',done,total):t('vault.filePreparing'))}</small></div>`;
}
function vaultBytesContain(bytes,needle){
 const source=bytes instanceof Uint8Array?bytes:new Uint8Array(bytes),target=needle instanceof Uint8Array?needle:new Uint8Array(needle);
 if(!target.length||target.length>source.length)return false;
 outer:for(let index=0;index<=source.length-target.length;index++){for(let offset=0;offset<target.length;offset++)if(source[index+offset]!==target[offset])continue outer;return true}
 return false;
}
function vaultLikelyMseStream(mime,bytes){
 const base=String(mime||'').toLowerCase().split(';',1)[0];
 // MSE does not accept an arbitrary ordinary MP4/MOV file. It needs an
 // initialization segment and media segments; these signatures let us avoid
 // feeding a normal moov/mdat file into SourceBuffer and then falling back
 // only after a long, silent failure.
 if(base==='video/mp4')return vaultBytesContain(bytes,[0x6d,0x6f,0x6f,0x66]);
 if(base==='video/webm')return vaultBytesContain(bytes,[0x1f,0x43,0xb6,0x75]);
 return false;
}
// Secure-folder video used to be fully downloaded and decrypted before playback,
// because MediaSource rejects a plain (non-fragmented) MP4. The service worker can
// instead answer Range requests for a virtual URL by decrypting only the chunks a
// span covers, so the element streams and seeks like any ordinary file. The chunk
// layout is deterministic (chunk_size plaintext + 28 bytes of nonce/tag), which is
// what makes a plaintext offset map onto an exact ciphertext offset.
const VAULT_SW_STREAM_MIN_BYTES=6*1024*1024;
let vaultSwStreamToken=0;
function vaultSwController(){
 const controller=navigator.serviceWorker?.controller;
 return controller&&controller.state==='activated'?controller:navigator.serviceWorker?.controller||null;
}
// A freshly loaded document is not controlled by the worker yet: registration is
// asynchronous, and a page that loaded before the first worker activated stays
// uncontrolled until it claims the client. Treating that instant as "no worker"
// made every secure-folder video on a cold load fall back to downloading and
// decrypting the whole file before frame one, which is exactly the symptom of a
// large video appearing to buffer forever. Waiting briefly for the controller
// keeps the streaming path available instead.
const VAULT_SW_CONTROLLER_WAIT_MS=3000;
let vaultSwControllerWait=null;
function vaultSwControllerReady(){
 const existing=vaultSwController();
 if(existing)return Promise.resolve(existing);
 if(!('serviceWorker'in navigator))return Promise.resolve(null);
 if(vaultSwControllerWait)return vaultSwControllerWait;
 vaultSwControllerWait=new Promise(resolve=>{
  let settled=false;
  const finish=()=>{if(settled)return;settled=true;cleanup();resolve(vaultSwController())};
  const cleanup=()=>{clearTimeout(timer);navigator.serviceWorker.removeEventListener('controllerchange',finish)};
  const timer=setTimeout(finish,VAULT_SW_CONTROLLER_WAIT_MS);
  navigator.serviceWorker.addEventListener('controllerchange',finish);
  // `ready` resolves once a worker owns the scope; the controller usually appears
  // with it, and the timeout covers the case where it does not.
  navigator.serviceWorker.ready.then(()=>{if(vaultSwController())finish()}).catch(()=>{});
 }).finally(()=>{vaultSwControllerWait=null});
 return vaultSwControllerWait;
}
function vaultSwStreamable(item,mime){
 const size=Number(item?.plaintext_size)||0,chunkSize=Number(item?.chunk_size)||0,chunkCount=Number(item?.chunk_count)||0;
 if(!size||!chunkSize||!chunkCount)return false;
 if(size<VAULT_SW_STREAM_MIN_BYTES)return false;
 if(Math.ceil(size/chunkSize)!==chunkCount)return false;
 const base=String(mime||'').toLowerCase().split(';',1)[0];
 return base.startsWith('video/')||base.startsWith('audio/');
}
// Layout and type say whether an item *can* stream; the worker only decides
// whether it can right now. Keeping the two apart lets the caller await the
// controller instead of silently choosing the whole-file path.
async function vaultSwStreamReady(item,mime){
 if(!vaultSwStreamable(item,mime))return false;
 return !!await vaultSwControllerReady();
}
function vaultSwStreamClose(token){
 if(!token)return;
 try{vaultSwController()?.postMessage({type:'vault-stream-close',token})}catch{}
}
async function vaultSwStreamOpen(item,meta,key,mime,{signal}={}){
 const controller=vaultSwController();if(!controller)throw Error('vault-stream-unavailable');
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
 const wrapped=typeof meta.file_key==='string'&&meta.file_key
  ?await crypto.subtle.importKey('raw',await vaultDecrypt(key,b64Bytes(meta.file_key),'filekey:'+item.id),{name:'AES-GCM',length:256},false,['decrypt']):key;
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
 // A per-document counter collides when two tabs open the same vault item.
 const token='v'+crypto.randomUUID();
 await new Promise((resolve,reject)=>{
  let settled=false,timer=0;
  const cleanup=()=>{clearTimeout(timer);navigator.serviceWorker.removeEventListener('message',onMessage);signal?.removeEventListener('abort',abort)};
  const finish=error=>{if(settled)return;settled=true;cleanup();if(error){try{controller.postMessage({type:'vault-stream-close',token})}catch{}reject(error)}else resolve()};
  const abort=()=>finish(new DOMException('Aborted','AbortError'));
  const onMessage=event=>{if(event.source&&event.source!==controller)return;if(event.data?.type==='vault-stream-ready'&&event.data.token===token)finish()};
  navigator.serviceWorker.addEventListener('message',onMessage);signal?.addEventListener('abort',abort,{once:true});
  timer=setTimeout(()=>finish(Error('vault-stream-timeout')),4000);
  try{controller.postMessage({type:'vault-stream-open',token,id:item.id,key:wrapped,chunkSize:Number(item.chunk_size),chunkCount:Number(item.chunk_count),plaintextSize:Number(item.plaintext_size),mime})}catch(error){finish(error)}
 });
 return {token,url:'/__shnas_vault_stream__/'+encodeURIComponent(token)};
}
async function streamVaultRange(item,meta,{recoveryCount=0,resume=null}={}){
 const id=item.id,existing=vaultViewerStreams.get(id);stopVaultViewerStream(existing);
 const mime=vaultMimeType(meta.name,meta.type),state={id,key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:false,reader:null,media:null,swStream:true};
 vaultViewerStreams.set(id,state);
 try{
  const opened=await vaultSwStreamOpen(item,meta,state.key,mime,{signal:state.controller.signal});
  if(!vaultStreamIsCurrent(id,state)){vaultSwStreamClose(opened.token);return true}
  state.swToken=opened.token;
  const old=vaultViewerUrls.get(id);if(old)releaseVaultViewerUrl(old);
  vaultViewerUrls.set(id,{url:opened.url,swToken:opened.token,range:true,recoveryCount,resume});
  vaultViewerStreams.delete(id);renderViewer();return true;
 }catch(error){
  if(vaultViewerStreams.get(id)===state)vaultViewerStreams.delete(id);
  if(error?.name==='AbortError'||state.controller.signal.aborted)return true;
  return false;
 }
}
async function recoverVaultRangePlayer(x,host,player,record){
 const key=vaultKey;
 const current=()=>!!key&&vaultKey===key&&vaultViewerEntry?.vault_item_id===x.vault_item_id&&vaultViewerUrls.get(x.vault_item_id)===record&&host.contains(player.media);
 if(!current()||record.recovering)return;
 const fail=()=>{if(current()){host.classList.add('viewer-media-error');player.fail(t('vault.mediaFailed'))}};
 if((record.recoveryCount||0)>=1){fail();return}
 record.recovering=true;player.status(t('vault.videoPreparing'),'',0,0);
 const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id),meta=item&&vaultNames.get(item.id);
 if(!item||!meta){fail();return}
 const resume={time:Math.max(0,player.media.currentTime||0),playing:!!record.playing,muted:player.media.muted,volume:player.media.volume,rate:player.media.playbackRate};
 try{
  const ready=await vaultSwStreamReady(item,vaultMimeType(meta.name,meta.type));if(!current())return;
  if(ready&&await streamVaultRange(item,meta,{recoveryCount:1,resume}))return;
 }catch{}
 fail();
}
async function streamVaultVideo(item,meta){
 const id=item.id,existing=vaultViewerStreams.get(id);existing?.controller.abort();const state={id,key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:false,reader:null,media:null,mediaSource:null};state.onCipherProgress=(done,total)=>{if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.videoBuffering',done,total),done,total)};vaultViewerStreams.set(id,state);const activeKey=state.key;
 try{
  const mime=vaultMimeType(meta.name,meta.type),response=await request(`/api/v2/vault/items/${encodeURIComponent(id)}`,{signal:state.controller.signal}),fileKey=await vaultItemKey(item,meta,activeKey),chunks=vaultReadEncryptedChunks(response,item,fileKey,state),first=await chunks.next();
  if(first.done){await vaultVideoBlobFallback(item,meta,state);return}
  if(!(typeof MediaSource!=='undefined'&&typeof MediaSource.isTypeSupported==='function'&&MediaSource.isTypeSupported(mime)&&vaultLikelyMseStream(mime,first.value))){
   await vaultVideoBlobFallback(item,meta,state,{response,fileKey,chunkStream:chunks,firstChunk:first.value});return
  }
  const mediaSource=new MediaSource();state.mediaSource=mediaSource;const url=URL.createObjectURL(mediaSource);state.url=url;const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);vaultViewerUrls.set(id,{url,mediaSource});if(vaultStreamIsCurrent(id,state))renderViewer();await vaultMediaSourceOpen(mediaSource,state.controller.signal);if(!vaultStreamIsCurrent(id,state))return;
  const sourceBuffer=mediaSource.addSourceBuffer(mime);state.sourceBuffer=sourceBuffer;await vaultAppendBuffer(sourceBuffer,first.value,state.controller.signal);vaultStreamStatus(id,t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0),state.doneBytes,Number(item.plaintext_size)||0);for await(const decrypted of chunks){if(!vaultStreamIsCurrent(id,state))return;await vaultWaitForBufferRoom(state,sourceBuffer,state.controller.signal);await vaultAppendBuffer(sourceBuffer,decrypted,state.controller.signal);vaultStreamStatus(id,t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0),state.doneBytes,Number(item.plaintext_size)||0)}
  if(mediaSource.readyState==='open')mediaSource.endOfStream();if(!vaultStreamIsCurrent(id,state))return;state.complete=true;vaultStreamStatus(id,t('vault.videoReady'),Number(item.plaintext_size)||0,Number(item.plaintext_size)||0);
 }catch(error){
  if(error?.name==='AbortError'||state.controller.signal.aborted)return;if(vaultStreamIsCurrent(id,state)){const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);vaultViewerUrls.delete(id);renderViewer();await vaultVideoBlobFallback(item,meta,state)}
 }
}
const VAULT_EXTRACT_MAX_ENTRIES=20000,VAULT_EXTRACT_MAX_BYTES=20*1024**3,VAULT_EXTRACT_MAX_RATIO=200;
function vaultZipSafeName(raw){
 const value=String(raw||'').replace(/\\/g,'/');
 if(!value||value.startsWith('/')||/^[A-Za-z]:/.test(value))throw Error('invalid-archive-member');
 const parts=value.split('/').filter(Boolean);
 if(!parts.length||parts.some(part=>part==='..'||part.startsWith('.')))throw Error('invalid-archive-member');
 return parts.join('/');
}
function vaultZipText(bytes){return vaultDecoder.decode(bytes)}
async function readVaultZipEntries(blob){
 const tailLength=Math.min(blob.size,65557),tail=new Uint8Array(await blob.slice(blob.size-tailLength).arrayBuffer());let end=-1;
 for(let index=tail.length-22;index>=0;index--)if(new DataView(tail.buffer,index,4).getUint32(0,true)===0x06054b50){end=index;break}
 if(end<0)throw Error('invalid-archive');
 const footer=new DataView(tail.buffer,end),disk=footer.getUint16(4,true),centralDisk=footer.getUint16(6,true),entriesDisk=footer.getUint16(8,true),entriesTotal=footer.getUint16(10,true),centralSize=footer.getUint32(12,true),centralOffset=footer.getUint32(16,true);
 if(disk!==0||centralDisk!==0||entriesDisk!==entriesTotal||entriesTotal===0xffff||centralSize===0xffffffff||centralOffset===0xffffffff)throw Error('unsupported-archive');
 if(centralOffset+centralSize>blob.size)throw Error('invalid-archive');
 const central=new Uint8Array(await blob.slice(centralOffset,centralOffset+centralSize).arrayBuffer()),entries=[];let offset=0,totalBytes=0,compressedBytes=0;
 for(let index=0;index<entriesTotal;index++){
  if(offset+46>central.length||new DataView(central.buffer,offset,4).getUint32(0,true)!==0x02014b50)throw Error('invalid-archive');
  const view=new DataView(central.buffer,offset),flags=view.getUint16(8,true),method=view.getUint16(10,true),compressedSize=view.getUint32(20,true),size=view.getUint32(24,true),nameLength=view.getUint16(28,true),extraLength=view.getUint16(30,true),commentLength=view.getUint16(32,true),localOffset=view.getUint32(42,true),endOffset=offset+46+nameLength+extraLength+commentLength;
  if(endOffset>central.length||compressedSize===0xffffffff||size===0xffffffff||localOffset===0xffffffff)throw Error('unsupported-archive');
  const rawName=central.subarray(offset+46,offset+46+nameLength),decodedName=vaultZipText(rawName),directory=decodedName.endsWith('/')||decodedName.endsWith('\\'),name=vaultZipSafeName(decodedName);
  if(flags&1)throw Error('archive-encrypted');
  if(method!==0&&method!==8)throw Error('unsupported-archive');
  if(!directory){totalBytes+=size;compressedBytes+=compressedSize;entries.push({name,method,compressedSize,size,localOffset})}
  offset=endOffset;
  if(entries.length>VAULT_EXTRACT_MAX_ENTRIES||totalBytes>VAULT_EXTRACT_MAX_BYTES)throw Error(entries.length>VAULT_EXTRACT_MAX_ENTRIES?'archive-too-many-entries':'archive-too-large');
 }
 if(compressedBytes&&totalBytes>64*1024*1024&&totalBytes/compressedBytes>VAULT_EXTRACT_MAX_RATIO)throw Error('archive-ratio-suspicious');
 return {entries,totalBytes};
}
async function readVaultZipEntry(blob,entry){
 const headerBytes=new Uint8Array(await blob.slice(entry.localOffset,entry.localOffset+30).arrayBuffer());
 if(headerBytes.length!==30||new DataView(headerBytes.buffer).getUint32(0,true)!==0x04034b50)throw Error('invalid-archive');
 const header=new DataView(headerBytes.buffer),nameLength=header.getUint16(26,true),extraLength=header.getUint16(28,true),dataStart=entry.localOffset+30+nameLength+extraLength;
 if(dataStart+entry.compressedSize>blob.size)throw Error('invalid-archive');
 const compressed=blob.slice(dataStart,dataStart+entry.compressedSize);
 if(entry.method===0){if(compressed.size!==entry.size)throw Error('archive-member-size-mismatch');return compressed}
 if(typeof DecompressionStream!=='function')throw Error('vault-extract-unsupported-browser');
 const stream=compressed.stream().pipeThrough(new DecompressionStream('deflate-raw')),plain=await new Response(stream).blob();
 if(plain.size!==entry.size)throw Error('archive-member-size-mismatch');
 return plain;
}
function vaultArchiveError(error){
 const code=String(error?.message||'invalid-archive');if(code==='vault-locked')return t('vault.lockedToast');
 const key=code==='vault-extract-unsupported-browser'?'vault.extractUnsupported':'error.'+code,result=t(key);
 return result===key?t('error.invalid-archive'):result;
}
async function extractVaultArchive(item,entry){
 if(!item||!vaultKey)return;
 closeRowMenu();toast(t('extract.running'));
 try{
  const activeKey=vaultKey,meta=vaultNames.get(item.id)||await vaultItemMetadata(item);if(vaultKey!==activeKey)throw Error('vault-locked');
  const archive=(await readVaultPlainFile(item,meta)).blob,parsed=await readVaultZipEntries(archive);
  if(!parsed.entries.length){toast(t('preview.archiveEmpty'),true);return}
  const archiveBase=(meta.name||entry.name||'archive').split(/[\\/]/).pop().replace(/\.zip$/i,'')||'archive',files=[];
  for(const zipEntry of parsed.entries){
   if(vaultKey!==activeKey)throw Error('vault-locked');
   const content=await readVaultZipEntry(archive,zipEntry),relative=`${archiveBase}/${zipEntry.name}`,parts=relative.split('/'),file=new File([content],parts[parts.length-1],{type:vaultMimeType(relative,'')});
   Object.defineProperty(file,'vaultName',{value:relative,configurable:true});files.push(file);
  }
  await uploadVaultFiles(files);toast(t('extract.done',files.length));await refreshVault();
 }catch(error){toast(vaultArchiveError(error),true)}
}
async function vaultStreamThumbnail(item,meta,key,signal){
 const mime=vaultMimeType(meta.name,meta.type);if(!mime.startsWith('video/')||signal?.aborted)return null;
 let opened=null,video=null;
 try{
  const fileKey=await vaultItemKey(item,meta,key);
  opened=await vaultSwStreamOpen(item,meta,key,mime,{signal});
  if(signal?.aborted)return null;
  video=document.createElement('video');video.preload='auto';video.muted=true;video.playsInline=true;video.src=opened.url;
  await vaultThumbnailFrame(video,signal);
  if(signal?.aborted)return null;
  const width=video.videoWidth,height=video.videoHeight;if(!width||!height)return null;
  const scale=Math.min(1,VAULT_THUMB_EDGE/width,VAULT_THUMB_EDGE/height),canvas=document.createElement('canvas');
  canvas.width=Math.max(1,Math.round(width*scale));canvas.height=Math.max(1,Math.round(height*scale));
  const context=canvas.getContext('2d',{alpha:false});if(!context)return null;
  context.drawImage(video,0,0,canvas.width,canvas.height);
  const blob=await new Promise(resolve=>canvas.toBlob(resolve,'image/jpeg',.82));return blob?{blob,fileKey}:null;
 }catch{return null}
 finally{if(video){try{video.pause();video.removeAttribute('src');video.load()}catch{}}if(opened)vaultSwStreamClose(opened.token)}
}
function backfillVaultThumbnail(item,meta,{repair=false}={}){
 const vaultId=item?.vault_id||vaultMeta?.id,size=Math.max(0,Number(item?.plaintext_size)||0);
 if(!vaultId||!vaultKey||(!repair&&item.thumbnail)||!vaultThumbnailCanRetry(item,meta)||vaultUploadPending(vaultId)||vaultPlaybackBusy())return Promise.resolve(false);
 const existing=vaultThumbnailBackfills.get(item.id);if(existing&&!existing.controller.signal.aborted)return existing.promise;
 const activeKey=vaultKey,prior=vaultThumbnailRetries.get(item.id),attempt={key:activeKey,count:prior?.key===activeKey?prior.count+1:1,nextAt:0};
 vaultThumbnailRetries.set(item.id,attempt);
 const controller=new AbortController(),entry={vaultId,controller,promise:null};
 const current=()=>!controller.signal.aborted&&vaultKey===activeKey&&vaultMeta?.id===vaultId;
 entry.promise=(async()=>{try{
  const mime=vaultMimeType(meta.name,meta.type),streamable=await vaultSwStreamReady(item,mime);
  if(!current())return false;
  if(size>VAULT_THUMBNAIL_BACKFILL_MAX&&!streamable)return false;
  // The durable claim is not a permanent failure flag. Old interrupted claims
  // may retry three times per unlock, only while their row is visible.
  if(!repair&&!item.thumbnail_attempted)await claimVaultThumbnail(item,controller.signal);
  if(!current())return false;
  let fileKey,thumbnail;
  if(streamable&&mime.startsWith('video/')){
   const framed=await vaultStreamThumbnail(item,meta,activeKey,controller.signal);
   if(!framed)return false;fileKey=framed.fileKey;thumbnail=framed.blob;
  }else{
   const data=await readVaultPlainFile(item,meta,activeKey,{signal:controller.signal});if(!current())return false;
   fileKey=data.fileKey;
   thumbnail=await createVaultThumbnail(new File([data.blob],meta.name||'secure-file',{type:mime}),{signal:controller.signal});
  }
  if(!thumbnail||!current()||vaultUploadPending(vaultId))return false;
  const payload=await vaultEncrypt(fileKey,new Uint8Array(await thumbnail.arrayBuffer()),`thumb:${item.id}`);
  if(!current())return false;
  await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{method:'PUT',body:payload,signal:controller.signal,headers:{'Content-Type':'application/octet-stream'}});
  if(!current())return false;
  item.thumbnail=true;item.thumbnail_attempted=true;
  const url=URL.createObjectURL(thumbnail),old=vaultThumbnailUrls.get(item.id);if(old)URL.revokeObjectURL(old);
  vaultThumbnailUrls.set(item.id,url);vaultThumbnailRepairCandidates.delete(item.id);mountVaultThumbnail(item.id,url);return true;
 }catch{return false}finally{
  if(vaultThumbnailRetries.get(item.id)===attempt){if(controller.signal.aborted)attempt.count=Math.max(0,attempt.count-1);attempt.nextAt=Date.now()+(controller.signal.aborted?250:attempt.count*5000)}
  if(vaultThumbnailBackfills.get(item.id)===entry)vaultThumbnailBackfills.delete(item.id);
 }})();
 vaultThumbnailBackfills.set(item.id,entry);return entry.promise;
}
async function downloadVaultItem(item,{key=vaultKey,silent=false}={}){
 if(!item||!key)return false;
 try{
  const meta=await vaultItemMetadata(item,key),data=await readVaultPlainFile(item,meta,key),url=URL.createObjectURL(data.blob),anchor=document.createElement('a');anchor.href=url;anchor.download=(meta.name||'secure-file').split(/[\\/]/).pop()||'secure-file';anchor.rel='noopener';document.body.append(anchor);anchor.click();anchor.remove();setTimeout(()=>URL.revokeObjectURL(url),30000);await new Promise(resolve=>setTimeout(resolve,350));return true;
 }catch(error){if(!silent)toast(error.message,true);return false}
}
function requestVaultKey(folder){
 return new Promise(resolve=>{
  if(!folder){resolve(null);return}
  modal(`<h2 id="modalTitle">${esc(t('vault.unlock'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultOperationUnlockForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultOperationUnlockStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultOperationUnlockCancel">${esc(t('action.cancel'))}</button><button class="lime" type="submit">${esc(t('vault.unlockAction'))}</button></div></form>`);
  const dialog=$('#modal'),form=$('#vaultOperationUnlockForm'),status=$('#vaultOperationUnlockStatus'),input=form?.elements.passphrase;let settled=false;
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  const onClose=()=>finish(null);dialog.addEventListener('close',onClose);$('#vaultOperationUnlockCancel').onclick=()=>finish(null);
  form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{finish(await unlockVaultKey(folder,input.value))}catch{status.textContent=t('vault.wrongPassphrase');submit.disabled=false;input.select()}};
  input.focus();
 });
}
function vaultArchiveOutputName(raw,fallback='secure-file'){
 const parts=String(raw||'').replace(/\\/g,'/').split('/').filter(part=>part&&part!=='.'&&part!=='..');
 return parts.length?parts.join('/'):fallback;
}
let vaultCrcTable=null;
function vaultCrc32(bytes){
 if(!vaultCrcTable){vaultCrcTable=new Uint32Array(256);for(let index=0;index<256;index++){let value=index;for(let bit=0;bit<8;bit++)value=value&1?0xedb88320^(value>>>1):value>>>1;vaultCrcTable[index]=value>>>0}}
 let crc=0xffffffff;for(const byte of bytes)crc=vaultCrcTable[(crc^byte)&255]^(crc>>>8);return (crc^0xffffffff)>>>0;
}
function vaultZipHeader(central,nameLength,crc,size,offset=0){
 const bytes=new Uint8Array(central?46:30),view=new DataView(bytes.buffer);view.setUint32(0,central?0x02014b50:0x04034b50,true);
 if(central){view.setUint16(4,20,true);view.setUint16(6,20,true);view.setUint16(8,0x800,true);view.setUint16(10,0,true);view.setUint32(16,crc,true);view.setUint32(20,size,true);view.setUint32(24,size,true);view.setUint16(28,nameLength,true);view.setUint32(42,offset,true)}
 else{view.setUint16(4,20,true);view.setUint16(6,0x800,true);view.setUint16(8,0,true);view.setUint32(14,crc,true);view.setUint32(18,size,true);view.setUint32(22,size,true);view.setUint16(26,nameLength,true)}
 return bytes;
}
async function createVaultStoredZip(entries){
 const local=[],central=[];let offset=0;
 for(const entry of entries){const name=vaultEncoder.encode(entry.name),bytes=new Uint8Array(await entry.blob.arrayBuffer()),size=bytes.byteLength;if(size>0xffffffff||offset>0xffffffff)throw Error('vault-download-too-large');const crc=vaultCrc32(bytes);local.push(vaultZipHeader(false,name.length,crc,size),name,bytes);central.push(vaultZipHeader(true,name.length,crc,size,offset),name);offset+=30+name.length+size}
 const centralSize=central.reduce((sum,part)=>sum+part.byteLength,0);if(offset>0xffffffff||centralSize>0xffffffff)throw Error('vault-download-too-large');const footer=new Uint8Array(22),view=new DataView(footer.buffer);view.setUint32(0,0x06054b50,true);view.setUint16(8,entries.length,true);view.setUint16(10,entries.length,true);view.setUint32(12,centralSize,true);view.setUint32(16,offset,true);return new Blob([...local,...central,footer],{type:'application/zip'});
}
const VAULT_DOWNLOAD_ARCHIVE_MAX=1024*1024*1024;
async function downloadVaultFolder(folder,key=vaultKey){
 if(!folder||!key)return false;
 const activeKey=key,entries=[],used=new Map();let total=0;
 try{
  for(const item of folder.items||[]){
   if(key!==activeKey)throw Error('vault-locked');
   const meta=await vaultItemMetadata(item,key),data=await readVaultPlainFile(item,meta,key);total+=data.blob.size;
   if(total>VAULT_DOWNLOAD_ARCHIVE_MAX)throw Error('vault-download-too-large');
   const base=vaultArchiveOutputName(meta.name,`secure-${item.id}`),count=used.get(base)||0;used.set(base,count+1);const dot=base.lastIndexOf('.'),name=count?`${dot>0?base.slice(0,dot):base} (${count})${dot>0?base.slice(dot):''}`:base;entries.push({name,blob:data.blob});
  }
  if(!entries.length)return false;
  const blob=await createVaultStoredZip(entries),url=URL.createObjectURL(blob),link=document.createElement('a');link.href=url;link.download=`${vaultArchiveOutputName(folder.name,'secure-folder')}.zip`.split('/').pop();document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(url),30000);return true;
 }catch(error){if(error.message==='vault-download-too-large')toast(t('vault.downloadFolderTooLarge'),true);else toast(error.message,true);return false}
}
async function deleteVaultItem(item){
 if(!item||!vaultKey||!confirm(t('vault.confirmDelete',vaultNames.get(item.id)?.name||t('label.unknown'))))return;
 const row=$$('.vault-file-row').find(node=>node.dataset.vaultId===item.id),button=row?.querySelector('[data-vault-delete]');
 if(row){row.dataset.state='deleting';row.setAttribute('aria-busy','true')}
 if(button){button.disabled=true;button.textContent=t('vault.deleting')}
 setVaultStatus(t('vault.deleting'));
 try{
  await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE'});
  vaultNames.delete(item.id);
  const thumbnailUrl=vaultThumbnailUrls.get(item.id);if(thumbnailUrl)URL.revokeObjectURL(thumbnailUrl);vaultThumbnailUrls.delete(item.id);vaultThumbnailLoads.delete(item.id);
  if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(value=>value.id!==item.id);
  selected.delete(vaultItemPath(item.vault_id||vaultMeta?.id,item.id));
  const listEntry=items.find(value=>value.encrypted_vault_item&&value.vault_item_id===item.id);
  if(listEntry)applyLocalDelete(listEntry);else if($('#modal').open&&vaultKey)renderVaultModal();
  toast(t('vault.itemDeleted'));
  void refreshVault().catch(()=>{});
  void loadQuota();
 }catch(error){
  if(row){delete row.dataset.state;row.removeAttribute('aria-busy')}
  if(button){button.disabled=false;button.textContent=t('vault.delete')}
  setVaultStatus(error.message,true);toast(error.message,true)
 }
}
function lockVault(showToast=false,{preserveUploads=false}={}){draggedVaultPaths=[];vaultDragRenderPending=false;const activeVaultId=vaultMeta?.id||vaultSessionId||'';cancelVaultBrowse();cancelVaultThumbnailBackfills(activeVaultId);if(!preserveUploads)cancelVaultUploadThumbnailWork(activeVaultId);const wasBrowsing=vaultBrowsePath(),modalBrowse=wasBrowsing&&$('#modal').open&&$('#vaultFileList');for(const job of uploads){if(job.kind!=='vault'||job.terminal||['done','expired','revoked'].includes(job.status))continue;const keepUpload=preserveUploads&&['queued','uploading','retrying','verifying'].includes(job.status)&&job.file&&job.targetKey&&job.targetFolder;if(keepUpload)continue;job.controller?.abort();job.targetKey=null;job.targetFolder=null;if(job.file){job.status='paused';job.error=t('upload.err.vaultLocked')}}if((vaultViewerEntry?.encrypted_vault_item||vaultItemIdFromPath(viewerPath))&&!$('#viewer').classList.contains('hidden'))closeViewer();vaultKey=null;clearVaultMetadataMemory();vaultArchiveState=null;clearVaultThumbnailUrls();clearVaultViewerUrls();clearVaultGalleryUrls();if(modalBrowse){vaultDialogSession=false;$('#modal').close();}if(wasBrowsing){path='';listGeneration++;listAbort?.abort();if(currentPage==='files'){items=[];renderFiles()}syncRoute()}renderUploads();vaultSummaryState();syncVaultHomeAction();if(modalBrowse&&currentPage==='files'&&me){loadFiles();loadQuota()}if(showToast)toast(t('vault.lockedToast'));return wasBrowsing}
function leaveVaultBrowse(showToast=false){const wasBrowsing=lockVault(showToast);if(wasBrowsing&&currentPage==='files'&&me){loadFiles();loadQuota()}return wasBrowsing}
const SHARED_TTL_CHOICES=[1800,3600,10800,21600,43200,86400];
let sharedPolicy={ttl_max:86400,ttl_default:1800};
let retainSeconds=Number(localStorage.getItem('shnas-retain')||0)||0;
// Retention is chosen per upload, so the control sits with the file toolbar and
// only appears while the shared scope is open.
async function loadRetentionChoice(){
 const host=$('#retentionChoice');
 if(!host)return;
 try{
  const d=await json('/api/v2/shared/policy');
  sharedPolicy={ttl_max:d.ttl_max,ttl_default:d.ttl_default};
 }catch{}
 if(!retainSeconds||retainSeconds>sharedPolicy.ttl_max)retainSeconds=sharedPolicy.ttl_default;
 const allowed=SHARED_TTL_CHOICES.filter(value=>value<=sharedPolicy.ttl_max);
 host.innerHTML=allowed.map(value=>
  `<button type="button" role="radio" aria-checked="${value===retainSeconds}" data-retain="${value}">${esc(durationLabel(value))}</button>`).join('');
 for(const button of $$('#retentionChoice button'))button.onclick=()=>{
  retainSeconds=Number(button.dataset.retain);
  localStorage.setItem('shnas-retain',String(retainSeconds));
  for(const peer of $$('#retentionChoice button'))peer.setAttribute('aria-checked',String(peer===button));
  $('#retentionHint').textContent=t('shared.retainHint',durationLabel(retainSeconds));
 };
 $('#retentionHint').textContent=t('shared.retainHint',durationLabel(retainSeconds));
}
function syncRetentionBar(){
 const bar=$('#retentionBar');
 if(!bar)return;
 const visible=scope==='shared'&&currentPage==='files'&&capabilities.resumable_upload;
 bar.classList.toggle('hidden',!visible);
 if(visible&&!$('#retentionChoice').childElementCount)loadRetentionChoice();
}
function durationLabel(seconds){
 const hours=seconds/3600;
 return hours<1?t('duration.minutes',Math.round(seconds/60)):t('duration.hours',hours);
}
// The profile lives on the account, so it follows the user across devices.
function loadProfile(){
 const form=$('#profileForm');
 if(!form)return;
 const profile=me?.profile||{};
 form.display_name.value=profile.display_name||'';
 form.email.value=profile.email||'';
 form.timezone.value=profile.timezone||'';
 const options=$('#timezoneOptions');
 if(options&&!options.childElementCount){
  const zones=typeof Intl.supportedValuesOf==='function'?Intl.supportedValuesOf('timeZone'):[Intl.DateTimeFormat().resolvedOptions().timeZone];
  options.innerHTML=zones.filter(Boolean).map(zone=>`<option value="${esc(zone)}"></option>`).join('');
 }
 if($('#settingsCreated'))$('#settingsCreated').textContent=me?.created?dateTime(me.created):'—';
 if($('#settingsPasswordAge'))$('#settingsPasswordAge').textContent=me?.password_changed?dateTime(me.password_changed):'—';
 form.onsubmit=async event=>{
  event.preventDefault();
  const status=$('#profileStatus');
  const body={display_name:form.display_name.value,email:form.email.value,timezone:form.timezone.value,locale:me?.profile?.locale||''};
  try{
   const d=await post('/api/v2/me/profile',{v:1,...body});
   if(me)me.profile=d.profile;
   renderAccountButton();
   status.textContent=t('settings.saved');
   toast(t('settings.saved'));
  }catch(e){status.textContent=e.message;toast(e.message,true)}
 };
 $('#settingsSignOutAll').onclick=async()=>{
  if(!confirm(t('confirm.signOutAll')))return;
  try{await post('/api/v2/me/sessions/revoke',{v:1});toast(t('toast.signedOutAll'));showLogin()}catch(e){toast(e.message,true)}
 };
}
// A locale stored on the account wins on a device that has no explicit choice yet.
// The inspector is not listed here: its visibility belongs to the capacity toggle,
// and forcing it open on every shell refresh would fight that state.
const GUEST_HIDDEN=['#showDashboard','#showRecent','#showFavorites','#showDuplicates',
                    '#capacityToggle','#galleryToggle','#viewToggle','#toolsMenu',
                    '#newFolder','#searchPanel'];
function applyGuestSettings(){
 const guest=!!me?.guest;
 // Guests get browser preferences only. Account, storage, team, snapshot and
 // security controls remain unavailable because they belong to a real account.
 $$('#settingsPage > .settings-grid > .setting-card:nth-child(n+3):not(#customThemeCard), #settingsPage > .admin-section')
  .forEach(node=>node.classList.toggle('hidden',guest));
}
function applyGuestShell(){
 const guest=!!me?.guest;
 document.body.classList.toggle('guest-session',guest);
 $('#scope-home')?.classList.toggle('hidden',guest);
 // Shared is the only guest workspace. This covers both the desktop rail and
 // the mobile bottom navigation, including capability-driven calendar links.
 for(const node of $$('[data-page]'))node.classList.toggle('hidden',guest&&node.dataset.page!=='files');
 for(const node of $$('[data-page=admin]'))node.classList.toggle('hidden',guest||me?.role!=='admin');
 for(const selector of GUEST_HIDDEN)$(selector)?.classList.toggle('hidden',guest);
 $('.density')?.classList.toggle('hidden',guest);
 applyGuestSettings();
 if(guest)$('#inspector')?.classList.add('hidden');
 if(guest&&scope!=='shared'){scope='shared';path='';selected.clear()}
 if(guest){
  $$('[data-scope]').forEach(node=>{const active=node.dataset.scope==='shared';node.setAttribute('aria-selected',String(active));node.tabIndex=active?0:-1});
  $('#scopeLabel').textContent='SHARED ARCHIVE';
  $('#accountInitials').textContent='G';
 }
 syncRetentionBar();
 if(typeof syncPersona4Frame==='function')syncPersona4Frame();
}
function applyAccountLocale(){
 if(me?.guest)return;
 const stored=me?.profile?.locale||'';
 if(!stored||localePreference||!LOCALES.includes(stored))return;
 locale=stored;
 applyLocale();
 document.dispatchEvent(new CustomEvent('shnas:locale'));
}
function setTip(target,key){const el=typeof target==='string'?$(target):target;if(!el)return;el.dataset.tipKey=key;el.dataset.tip=t(key);el.setAttribute('aria-label',t(key))}
function syncSort(){
 for(const button of $$('.col-sort')){
  const active=button.dataset.sort===sortKey;
  button.setAttribute('aria-pressed',String(active));
  button.classList.toggle('active',active);
  const icon=button.querySelector('use');
  if(icon)icon.setAttribute('href',active&&!ascending?'#i-sort-desc':'#i-sort-asc');
  button.dataset.tip=t(active&&ascending?'tip.sortDesc':'tip.sortAsc');
 }
}
function bindListHeader(){
 const master=$('#selectAll');
 if(master)master.onchange=async()=>{
  const checked=master.checked;if(checked&&fileListCursor)await loadAllFilePages();
  if(checked&&vaultBrowseCompletion){completeVaultBrowse();try{await vaultBrowseCompletion}catch{}}
  const rows=fileRenderRows.length?fileRenderRows:sortedItems();selected.clear();
  if(checked)for(const item of rows)selected.add(item.path);
  for(const row of $$('.file-row'))row.querySelector('input').checked=checked;
  syncSelectionUi();
 };
 for(const button of $$('.col-sort'))button.onclick=()=>{
  const key=button.dataset.sort,wasPaged=fileListPaged||!!fileListCursor;
  if(key===sortKey)ascending=!ascending; else {sortKey=key;ascending=true}
  if(wasPaged||sortKey!=='kind')loadFiles();else renderFiles();
 };
}
bindListHeader();
// Row density: larger rows mean larger thumbnails, which is what browsing photos needs.
const DENSITY_KEY='shnas-density',DENSITIES=['compact','cozy','roomy'];
function setDensity(value){
 const density=DENSITIES.includes(value)?value:'cozy';
 localStorage.setItem(DENSITY_KEY,density);
 document.documentElement.dataset.density=density;
 for(const button of $$('[data-density]'))button.setAttribute('aria-checked',String(button.dataset.density===density));
 // Keep virtual-list spacer heights in sync when the row density changes.
 window.dispatchEvent(new Event('resize'));
}
function bindDensity(){
 for(const button of $$('[data-density]'))button.onclick=()=>setDensity(button.dataset.density);
 setDensity(localStorage.getItem(DENSITY_KEY)||'cozy');
}
bindDensity();
const THEMES=['system','light','dark'];
const themeQuery=new URLSearchParams(location.search).get('theme');
function preferredTheme(){
 const stored=localStorage.getItem('shnas-theme')||'system';
 return THEMES.includes(themeQuery)?themeQuery:(THEMES.includes(stored)?stored:'system');
}
function effectiveTheme(mode){
 const prefersDark=window.matchMedia?.('(prefers-color-scheme: dark)').matches===true;
 return mode==='dark'||(mode==='system'&&prefersDark)?'dark':'light';
}
function setTheme(next){
 const value=THEMES.includes(next)?next:'system';
 const effective=effectiveTheme(value);
 localStorage.setItem('shnas-theme',value);
 document.documentElement.dataset.themeMode=value;
 document.documentElement.dataset.theme=effective;
 document.documentElement.style.colorScheme=`only ${effective==='dark'?'dark':'light'}`;
 document.dispatchEvent(new CustomEvent('shnas:theme',{detail:{mode:value,effective}}));
}
const themeMedia=window.matchMedia?.('(prefers-color-scheme: dark)');
themeMedia?.addEventListener?.('change',()=>{
 if((localStorage.getItem('shnas-theme')||'system')==='system')setTheme('system');
});
const CUSTOM_THEMES=['default','persona4'];
const customThemeQuery=themeQuery==='persona4'?themeQuery:null;
function preferredCustomTheme(){
 const stored=localStorage.getItem('shnas-custom-theme')||'default';
 return customThemeQuery|| (CUSTOM_THEMES.includes(stored)?stored:'default');
}
function setCustomTheme(next){
 const value=CUSTOM_THEMES.includes(next)?next:'default';
 localStorage.setItem('shnas-custom-theme',value);
 document.documentElement.dataset.customTheme=value;
 document.documentElement.classList.toggle('p4-theme',value==='persona4');
 document.dispatchEvent(new CustomEvent('shnas:custom-theme',{detail:{theme:value}}));
 if(value==='persona4'&&typeof ensurePersona4Lobby==='function')ensurePersona4Lobby();
 if(value==='persona4'&&typeof ensurePersona4Frame==='function')ensurePersona4Frame();
 if(typeof syncPersona4Frame==='function')syncPersona4Frame();
}
const UPLOAD_PANEL_DISMISSED_KEY='shnas-upload-panel-dismissed-v1';
function readUploadPanelDismissed(){try{return localStorage.getItem(UPLOAD_PANEL_DISMISSED_KEY)==='1'}catch{return false}}
function setUploadPanelDismissed(value){
 uploadPanelDismissed=!!value;
 try{if(uploadPanelDismissed)localStorage.setItem(UPLOAD_PANEL_DISMISSED_KEY,'1');else localStorage.removeItem(UPLOAD_PANEL_DISMISSED_KEY)}catch{}
}
window.__shnasSetUploadPanelDismissed=setUploadPanelDismissed;
let currentPage='files';
let csrf='',me=null,capabilities={media:false,resumable_upload:false,notifications:false,comments:false,mentions:false,totp:false,oidc:false,ldap:false,sync_tokens:false,fulltext_search:false},scope='home',path='',items=[],selected=new Set(),grid=false,gallery=false,ascending=true,sortKey='name',listGeneration=0,listAbort=null,quotaAbort=null,uploads=[],uploadPanelDismissed=readUploadPanelDismissed(),sessionGeneration=0,drawerFocus=null,transitioning=false,totpHandoffActive=false,totpEnrollmentId='',privacyMode=false,vaultKey=null,vaultMeta=null;
// Public Shared storage is an explicit, page-lifetime choice. The server still
// issues a restricted anonymous capability internally, but a reload must return
// to the login gate instead of silently restoring that capability.
let anonymousSharedOpening=false;
let directUploadState={base:'',token:'',expires:0,checkedAt:0,disabledUntil:0,promise:null};
function syncDocumentTitle(){
 const login=$('#login'),password=$('#changePassword'),heading=$('#title');
 const label=login&&!login.classList.contains('hidden')?t('login.title'):password&&!password.classList.contains('hidden')?t('password.title'):heading?.textContent?.trim()||'shNAS';
 document.title=label&&label!=='shNAS'?`shNAS — ${label}`:'shNAS';
}

const P4_CAST={
 yuu:{name:'YU',role:'LEAD INVESTIGATOR',quote:'All files present. Let\'s make the truth visible.',hero:'/assets/persona4/ch-yuu.png?v=20260814-r112-login-session1',icon:'/assets/persona4/icon_yuu.png?v=20260814-r112-login-session1'},
 yousuke:{name:'YOSUKE',role:'SIGNAL SCOUT',quote:'Junes is ready. The share link is live.',hero:'/assets/persona4/ch-yousuke.png?v=20260814-r112-login-session1',icon:'/assets/persona4/icon_yousuke.png?v=20260814-r112-login-session1'},
 chie:{name:'CHIE',role:'ARCHIVE GUARDIAN',quote:'Kick the clutter out. Keep the good stuff.',hero:'/assets/persona4/ch-chie.png?v=20260814-r112-login-session1',icon:'/assets/persona4/icon_chie.png?v=20260814-r112-login-session1'},
 yukiko:{name:'YUKIKO',role:'VAULT CURATOR',quote:'A quiet archive is a happy archive.',hero:'/assets/persona4/ch-yukiko.png?v=20260814-r112-login-session1',icon:'/assets/persona4/icon_yukiko.png?v=20260814-r112-login-session1'},
 rise:{name:'RISE',role:'REMOTE SUPPORT',quote:'I can see the signal. You\'re good to go.',hero:'/assets/persona4/ch-rise.png?v=20260814-r112-login-session1',icon:'/assets/persona4/icon_rise.png?v=20260814-r112-login-session1'}
};
const P4_AUTH_CAST={
 yuu:{name:'YU',role:'LEAD INVESTIGATOR',hero:'/assets/persona4/login/official-lobby-yuu.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-yuu.png?v=20260814-r112-login-session1'},
 yousuke:{name:'YOSUKE',role:'SIGNAL SCOUT',hero:'/assets/persona4/login/official-lobby-yousuke.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-yousuke.png?v=20260814-r112-login-session1'},
 chie:{name:'CHIE',role:'ARCHIVE GUARDIAN',hero:'/assets/persona4/login/official-lobby-chie.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-chie.png?v=20260814-r112-login-session1'},
 yukiko:{name:'YUKIKO',role:'VAULT CURATOR',hero:'/assets/persona4/login/official-lobby-yukiko.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-yukiko.png?v=20260814-r112-login-session1'},
 teddie:{name:'TEDDIE',role:'TV WORLD GUIDE',hero:'/assets/persona4/login/official-lobby-teddie.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-teddie.png?v=20260814-r112-login-session1'},
 kanji:{name:'KANJI',role:'FRONTLINE DEFENDER',hero:'/assets/persona4/login/official-lobby-kanji.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-kanji.png?v=20260814-r112-login-session1'},
 rise:{name:'RISE',role:'REMOTE SUPPORT',hero:'/assets/persona4/login/official-lobby-rise.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-rise.png?v=20260814-r112-login-session1'},
 naoto:{name:'NAOTO',role:'TRUTH ANALYST',hero:'/assets/persona4/login/official-lobby-naoto.jpg?v=20260814-r112-login-session1',icon:'/assets/persona4/login/official-icon-naoto.png?v=20260814-r112-login-session1'}
};
let p4SelectedCharacter='yuu',p4SyncQueued=false,p4Observer=null;

function ensurePersona4Lobby(){
 const login=$('#login');
 if(!login)return;
 if(!$('#p4AuthLobby')){
  const authButtons=Object.entries(P4_AUTH_CAST).map(([key,cast])=>`<button type="button" data-p4-auth-character="${key}" aria-label="${cast.name}" aria-pressed="${key==='yuu'}"><img src="${cast.icon}" alt="${cast.name}"></button>`).join('');
 login.insertAdjacentHTML('afterbegin',`<div id="p4AuthLobby" class="p4-auth-lobby" aria-hidden="true">
  <div class="p4-auth-lobby-copy"><p class="p4-auth-eyebrow">TV WORLD // LOBBY 04</p><h2>ENTER<br><span>THE FOG</span></h2><p>PRIVATE CLOUD NETWORK / JUNES NODE</p></div>
  <div class="p4-auth-readout"><small>NETWORK STATUS</small><strong>ONLINE</strong><small id="p4AuthCharacterLabel">YU // LEAD INVESTIGATOR</small><span>CHANNEL 04 / SECURE</span></div>
  <div class="p4-auth-cast"><small>PARTY SIGNAL // SELECT CHARACTER</small><div>${authButtons}</div></div>
  <div class="p4-auth-floor-code"><b>SHNAS</b><span>PRIVATE ARCHIVE / ACCESS TERMINAL</span></div>
 </div>`);
 }
 for(const button of $$('#p4AuthLobby [data-p4-auth-character]'))button.onclick=()=>setPersona4AuthCharacter(button.dataset.p4AuthCharacter);
 setPersona4AuthCharacter(login.dataset.authCharacter||'yuu');
}

function setPersona4AuthCharacter(key){
 const cast=P4_AUTH_CAST[key]||P4_AUTH_CAST.yuu,login=$('#login');
 if(!login)return;
 login.style.setProperty('--p4-auth-hero',`url('${cast.hero}')`);
 login.dataset.authCharacter=Object.hasOwn(P4_AUTH_CAST,key)?key:'yuu';
 if($('#p4AuthCharacterLabel'))$('#p4AuthCharacterLabel').textContent=`${cast.name} // ${cast.role}`;
 for(const button of $$('[data-p4-auth-character]'))button.setAttribute('aria-pressed',String(button.dataset.p4AuthCharacter===login.dataset.authCharacter));
}

function ensurePersona4Frame(){
 const filesPage=$('#filesPage');
 if(!filesPage)return;
 ensurePersona4Subpages();
 const rail=$('#rail'),railNav=rail?.querySelector('nav');
 if(railNav&&!$('#p4RailTeam'))railNav.insertAdjacentHTML('afterend',`<section id="p4RailTeam" class="p4-rail-team" aria-label="Investigation Team"><small>ACTIVE PARTY // 05</small><strong>INVESTIGATION<br>TEAM</strong><div class="p4-team-icons"><button type="button" class="p4-rail-member" data-p4-character="yuu" aria-selected="true" aria-label="Yu Narukami"><img src="/assets/persona4/icon_yuu.png?v=20260814-r112-login-session1" alt="Yu Narukami"></button><button type="button" class="p4-rail-member" data-p4-character="yousuke" aria-selected="false" aria-label="Yosuke Hanamura"><img src="/assets/persona4/icon_yousuke.png?v=20260814-r112-login-session1" alt="Yosuke Hanamura"></button><button type="button" class="p4-rail-member" data-p4-character="chie" aria-selected="false" aria-label="Chie Satonaka"><img src="/assets/persona4/icon_chie.png?v=20260814-r112-login-session1" alt="Chie Satonaka"></button><button type="button" class="p4-rail-member" data-p4-character="yukiko" aria-selected="false" aria-label="Yukiko Amagi"><img src="/assets/persona4/icon_yukiko.png?v=20260814-r112-login-session1" alt="Yukiko Amagi"></button><button type="button" class="p4-rail-member" data-p4-character="rise" aria-selected="false" aria-label="Rise Kujikawa"><img src="/assets/persona4/icon_rise.png?v=20260814-r112-login-session1" alt="Rise Kujikawa"></button></div></section>`);
 if(!$('#persona4Frame')){
  filesPage.insertAdjacentHTML('afterbegin',`<section id="persona4Frame" class="p4-home-frame" aria-labelledby="p4FrameHeading">
   <header class="p4-case-banner">
    <div class="p4-case-copy">
     <p class="p4-eyebrow">CASE FILE 04 / NAS ROOT</p>
     <h2 id="p4FrameHeading">PERSONA <span>// FILES</span></h2>
     <p id="p4FrameNote" class="p4-case-note">A living archive for the files that should not disappear into the fog.</p>
     <div class="p4-case-actions">
      <button id="p4UploadEvidence" type="button" class="p4-action-primary"><b>＋</b> Upload Evidence</button>
      <button id="p4FindEvidence" type="button" class="p4-action-secondary"><b>⌕</b> Find in Archive</button>
     </div>
    </div>
    <div class="p4-case-art">
     <span class="p4-hero-badge"><small id="p4HeroRole">LEAD INVESTIGATOR</small><b id="p4HeroLabel">YU</b></span>
     <img id="p4HeroImage" src="/assets/persona4/ch-yuu.png?v=20260814-r112-login-session1" alt="Yu Narukami">
    </div>
   </header>
   <section class="p4-quick-grid" aria-label="Archive shortcuts">
    <button type="button" class="p4-quick-card p4-quick-yellow" data-p4-action="home"><span class="p4-card-index">01</span><strong id="p4HomeValue">FOG ARCHIVE</strong><small id="p4HomeMeta">—</small><i>↗</i></button>
    <button type="button" class="p4-quick-card p4-quick-aqua" data-p4-action="shared"><span class="p4-card-index">02</span><strong>JUNES SHARE</strong><small id="p4SharedMeta">OPEN CHANNEL</small><i>↗</i></button>
    <button type="button" class="p4-quick-card p4-quick-red" data-p4-action="recent"><span class="p4-card-index">03</span><strong>TV LISTINGS</strong><small id="p4RecentMeta">RECENT SIGNALS</small><i>↗</i></button>
    <button type="button" class="p4-quick-card p4-quick-black" data-p4-action="capacity"><span class="p4-card-index">04</span><strong>PERSONA DATA</strong><small id="p4CapacityMeta">CAPACITY SCAN</small><i>↗</i></button>
   </section>
   <div class="p4-section-head">
    <div><p class="p4-eyebrow">TRANSMISSION LOG / LIVE FILE SYSTEM</p><h3>ACTIVE INVESTIGATION</h3></div>
    <div class="p4-section-actions"><button id="p4NewFolder" type="button">＋ New Folder</button><button id="p4Sort" type="button">↕ Sort: Recent</button></div>
   </div>
   <aside class="p4-side-grid">
    <section class="p4-side-card p4-team-card">
     <div class="p4-side-heading"><div><p class="p4-eyebrow">INVESTIGATION TEAM</p><h4>THE SOCIAL LINK</h4></div><span class="p4-live-dot">LIVE</span></div>
     <div class="p4-cast-grid">
      <button type="button" class="p4-cast-card" data-p4-character="yuu" aria-selected="true"><img src="/assets/persona4/icon_yuu.png?v=20260814-r112-login-session1" alt="Yu"><span>YU</span></button>
      <button type="button" class="p4-cast-card" data-p4-character="yousuke" aria-selected="false"><img src="/assets/persona4/icon_yousuke.png?v=20260814-r112-login-session1" alt="Yosuke"><span>YOSUKE</span></button>
      <button type="button" class="p4-cast-card" data-p4-character="chie" aria-selected="false"><img src="/assets/persona4/icon_chie.png?v=20260814-r112-login-session1" alt="Chie"><span>CHIE</span></button>
      <button type="button" class="p4-cast-card" data-p4-character="yukiko" aria-selected="false"><img src="/assets/persona4/icon_yukiko.png?v=20260814-r112-login-session1" alt="Yukiko"><span>YUKIKO</span></button>
      <button type="button" class="p4-cast-card" data-p4-character="rise" aria-selected="false"><img src="/assets/persona4/icon_rise.png?v=20260814-r112-login-session1" alt="Rise"><span>RISE</span></button>
     </div>
     <p id="p4SelectedRole" class="p4-selected-role">LEAD INVESTIGATOR</p><strong id="p4SelectedName">YU</strong><p id="p4SelectedQuote" class="p4-selected-quote">All files present. Let's make the truth visible.</p>
    </section>
    <section class="p4-side-card p4-storage-card">
     <div class="p4-side-heading"><div><p class="p4-eyebrow">STORAGE STATUS</p><h4>FOG GAUGE</h4></div><span class="p4-side-code">SYS/04</span></div>
     <strong id="p4StorageValue" class="p4-storage-value">—</strong><div class="p4-storage-track"><i id="p4StorageFill"></i></div><p id="p4StorageMeta" class="p4-side-note">Checking available space...</p>
     <div class="p4-storage-grid"><span><b id="p4StorageItems">—</b><small>ITEMS</small></span><span><b id="p4StorageFolders">—</b><small>FOLDERS</small></span></div>
    </section>
    <section class="p4-side-card p4-weather-card">
     <p class="p4-eyebrow">TV WORLD / 23:59</p><h4>FOG INDEX</h4><div class="p4-weather-value"><b>LOW</b><span>VISIBILITY</span></div><div class="p4-weather-lines"><i></i><i></i><i></i><i></i><i></i><i></i></div><p class="p4-side-note">The channel is clear. Keep your evidence close.</p>
    </section>
   </aside>
  </section>`);
  const frame=$('#persona4Frame');
  if(frame&&!$('#p4ContentGrid')){
   const content=document.createElement('div');content.id='p4ContentGrid';content.className='p4-content-grid';
   const live=document.createElement('div');live.id='p4LiveColumn';live.className='p4-live-column';
   const side=document.createElement('aside');side.id='p4SideColumn';side.className='p4-side-column';
   const first=frame.nextElementSibling;
   filesPage.insertBefore(content,first);
   content.append(live,side);
   for(const selector of ['.scope-tabs','.toolbar','#searchPanel','#retentionBar','#offline','#listError','.archive']){
    const node=filesPage.querySelector(selector);
    if(node)live.append(node);
   }
   const sideGrid=frame.querySelector('.p4-side-grid');
   if(sideGrid)side.append(sideGrid);
  }
  ensurePersona4Console();
  $('#p4UploadEvidence').onclick=()=>openMobileUploadChooser($('#p4UploadEvidence'));
  $('#p4FindEvidence').onclick=()=>{
   const themeSearch=$('#p4SearchInput');
   if(themeSearch){themeSearch.focus();themeSearch.select();return}
   const panel=$('#searchPanel');
   if(panel){panel.open=true;panel.scrollIntoView({behavior:'smooth',block:'center'});setTimeout(()=>panel.querySelector('input')?.focus(),80)}
   else $('#search')?.focus();
  };
  $('#p4NewFolder').onclick=()=>$('#newFolder')?.click();
  $('#p4Sort').onclick=()=>{
   if(sortKey!=='modified'){sortKey='modified';ascending=false}else ascending=!ascending;
   syncSort();loadFiles();toast(`Sort: ${ascending?'oldest first':'recent first'}`);
  };
  for(const button of $$('[data-p4-action]'))button.onclick=()=>{
   const action=button.dataset.p4Action;
   if(action==='home'){if(me?.guest)selectScope('shared');else navigateHome()}
   if(action==='shared')selectScope('shared');
   if(action==='recent')$('#showRecent')?.click();
   if(action==='capacity')$('#capacityToggle')?.click();
  };
  for(const button of $$('[data-p4-character]'))button.onclick=()=>setP4Character(button.dataset.p4Character);
  const watched=['#count','#quota','#scopeLabel','#meter','#statItems','#statFolders','#crumbs','#trashList'];
  p4Observer=new MutationObserver(()=>{if(!p4SyncQueued){p4SyncQueued=true;requestAnimationFrame(()=>{p4SyncQueued=false;syncPersona4Frame()})}});
  for(const selector of watched){const node=$(selector);if(node)p4Observer.observe(node,{subtree:true,childList:true,characterData:true,attributes:true,attributeFilter:['style']})}
 }
 syncPersona4Frame();
}
function setP4Character(key){
 const cast=P4_CAST[key]||P4_CAST.yuu;p4SelectedCharacter=P4_CAST[key]?key:'yuu';
 const hero=$('#p4HeroImage');if(hero){hero.src=cast.hero;hero.alt=`${cast.name} Persona 4 character`}
 if($('#p4HeroRole'))$('#p4HeroRole').textContent=cast.role;
 if($('#p4HeroLabel'))$('#p4HeroLabel').textContent=cast.name;
 if($('#p4SelectedRole'))$('#p4SelectedRole').textContent=cast.role;
 if($('#p4SelectedName'))$('#p4SelectedName').textContent=cast.name;
 if($('#p4SelectedQuote'))$('#p4SelectedQuote').textContent=cast.quote;
 for(const button of $$('[data-p4-character]'))button.setAttribute('aria-selected',String(button.dataset.p4Character===p4SelectedCharacter));
}
function syncPersona4Frame(){
 const frame=$('#persona4Frame'),active=document.documentElement.dataset.customTheme==='persona4'&&currentPage==='files';
 if(!frame)return;
 const brand=$('#home');
 if(brand){
  const brandName=brand.querySelector('.brand-name');
  if(!brand.dataset.p4DefaultText)brand.dataset.p4DefaultText=brandName?.textContent||brand.textContent||'shNAS';
  if(brandName)brandName.textContent=active?'MIDNIGHT ARCHIVE':brand.dataset.p4DefaultText;
  brand.setAttribute('aria-label',active?'shNAS home':t('nav.home'));
 }
 const title=$('#title');
 if(title){
  if(active){if(!title.dataset.p4OriginalI18n)title.dataset.p4OriginalI18n=title.dataset.i18n||'page.files';title.removeAttribute('data-i18n');title.textContent='FILES'}
  else if(title.dataset.p4OriginalI18n){title.dataset.i18n=title.dataset.p4OriginalI18n;title.textContent=t(title.dataset.i18n)}
 }
 const heading=$('#fileHeading');
 if(heading){
  if(active){if(!heading.dataset.p4OriginalI18n)heading.dataset.p4OriginalI18n=heading.dataset.i18n||'files.heading';heading.removeAttribute('data-i18n');heading.textContent='EVIDENCE LOCKER'}
  else if(heading.dataset.p4OriginalI18n){heading.dataset.i18n=heading.dataset.p4OriginalI18n;heading.textContent=t(heading.dataset.i18n)}
 }
 frame.classList.toggle('p4-current',active);
 const count=$('#count')?.textContent||'—',label=$('#scopeLabel')?.textContent||'ARCHIVE';
 const isShared=scope==='shared'||scope.startsWith('team:');
 if($('#p4ConsoleCount'))$('#p4ConsoleCount').textContent=`${count} / ${label}`;
 const p4Search=$('#p4SearchInput'),originalSearch=$('#search');
 if(p4Search&&originalSearch&&document.activeElement!==p4Search)p4Search.value=originalSearch.value;
 for(const button of $$('[data-p4-console-scope]')){
  const active=button.dataset.p4ConsoleScope===scope;
  button.setAttribute('aria-selected',String(active));
  button.classList.toggle('hidden',button.dataset.p4ConsoleScope==='home'&&!!me?.guest);
 }
 const visibility=[['#p4ConsoleNewFolder','#newFolder'],['#p4ConsoleVault','#newVaultFolder'],['#p4ConsoleLockVault','#lockVaultBrowse']];
 for(const [target,source] of visibility){const targetNode=$(target);if(targetNode)targetNode.classList.toggle('hidden',!p4ActionAvailable(source))}
 const uploadAvailable=['#fileInput','#folderInput','#mediaInput'].some(p4ActionAvailable);
 $('#p4ConsoleUpload')?.classList.toggle('hidden',!uploadAvailable);
 const viewActive=['#galleryToggle','#viewToggle','#capacityToggle'].some(selector=>$(selector)?.getAttribute('aria-pressed')==='true');
 $('#p4ConsoleView')?.classList.toggle('is-active',viewActive);
 const refresh=$('#refreshFiles'),refreshProxy=$('#p4ConsoleRefresh');
 if(refreshProxy&&refresh){refreshProxy.disabled=refresh.disabled;refreshProxy.setAttribute('aria-busy',refresh.getAttribute('aria-busy')||'false')}
 const originalCrumbs=$('#crumbs'),consoleCrumbs=$('#p4ConsoleCrumbs');
 if(originalCrumbs&&consoleCrumbs){
  const sourceButtons=[...originalCrumbs.querySelectorAll('button')],showCrumbs=sourceButtons.length>1||!!path;
  consoleCrumbs.classList.toggle('hidden',!showCrumbs);
  if(showCrumbs){
   // Preserve the active drop target while the original toolbar updates.
   if(!draggedVaultPaths.length){
    consoleCrumbs.innerHTML=originalCrumbs.innerHTML;
    [...consoleCrumbs.querySelectorAll('button')].forEach((button,index)=>{
     button.onclick=()=>sourceButtons[index]?.click();
     for(const type of ['dragover','dragleave','drop'])button.addEventListener(type,event=>{
      const original=sourceButtons[index];if(!original)return;
      const forwarded=new DragEvent(type,{cancelable:true,dataTransfer:event.dataTransfer});
      if(!original.dispatchEvent(forwarded)){event.preventDefault();event.stopPropagation()}
      button.classList.toggle('drop-target',original.classList.contains('drop-target'));
     });
    });
   }
  }else consoleCrumbs.replaceChildren();
 }
 if($('#p4HomeValue'))$('#p4HomeValue').textContent=isShared?'SHARED ARCHIVE':'FOG ARCHIVE';
 if($('#p4HomeMeta'))$('#p4HomeMeta').textContent=`${count} / ${label}`;
 if($('#p4SharedMeta'))$('#p4SharedMeta').textContent=isShared?'CURRENT CHANNEL':'OPEN CHANNEL';
 if($('#p4RecentMeta'))$('#p4RecentMeta').textContent=sortKey==='modified'?'SORTED BY RECENT':'RECENT SIGNALS';
 const quota=$('#quota')?.textContent||'—',quotaText=$('#quotaText')?.textContent||'Capacity scan pending';
 if($('#p4CapacityMeta'))$('#p4CapacityMeta').textContent=quota;
 if($('#p4StorageValue'))$('#p4StorageValue').textContent=quota;
 if($('#p4StorageMeta'))$('#p4StorageMeta').textContent=quotaText;
 const meter=$('#meter'),fill=$('#p4StorageFill');if(fill)fill.style.width=meter?.style.width||'0%';
 if($('#p4StorageItems'))$('#p4StorageItems').textContent=$('#statItems')?.textContent||'—';
 if($('#p4StorageFolders'))$('#p4StorageFolders').textContent=$('#statFolders')?.textContent||'—';
 const trashRows=$$('#trashList .trash-row').length;
 if($('#p4TrashCount'))$('#p4TrashCount').textContent=String(trashRows).padStart(2,'0');
 if($('#p4TrashState'))$('#p4TrashState').textContent=trashRows?'RECOVERY QUEUE ACTIVE':'QUEUE CLEAR';
 if($('#p4SettingsMode'))$('#p4SettingsMode').textContent=(document.documentElement.dataset.themeMode||'system').toUpperCase();
 if($('#p4SettingsCustom'))$('#p4SettingsCustom').textContent=(document.documentElement.dataset.customTheme||'default')==='persona4'?'P4 ACTIVE':'DEFAULT';
 setP4Character(p4SelectedCharacter);
}

function ensurePersona4Subpages(){
 const trash=$('#trashPage');
 if(trash&&!$('#p4TrashDecor'))trash.insertAdjacentHTML('afterbegin',`<section id="p4TrashDecor" class="p4-subpage-cover p4-trash-cover" aria-labelledby="p4TrashTitle"><div><p class="p4-eyebrow">RECOVERY LOG / TV WORLD</p><h2 id="p4TrashTitle">LOST SIGNALS</h2><p>Deleted evidence stays recoverable until the archive decides it is time to let go.</p></div><div class="p4-cover-readout"><strong id="p4TrashCount">00</strong><small>ITEMS IN QUEUE</small><b id="p4TrashState">QUEUE CLEAR</b></div></section>`);
 const settings=$('#settingsPage');
 if(settings&&!$('#p4SettingsDecor'))settings.insertAdjacentHTML('afterbegin',`<section id="p4SettingsDecor" class="p4-subpage-cover p4-settings-cover" aria-labelledby="p4SettingsTitle"><div><p class="p4-eyebrow">SYSTEM CONFIG / MIDNIGHT ARCHIVE</p><h2 id="p4SettingsTitle">CONTROL ROOM</h2><p>Tune the language, light and custom TV World layer that shapes this archive.</p></div><div class="p4-cover-stats"><span><b id="p4SettingsMode">SYSTEM</b><small>COLOR MODE</small></span><span><b id="p4SettingsCustom">P4 ACTIVE</b><small>CUSTOM LAYER</small></span><span><b>LOCAL</b><small>PROFILE</small></span></div></section>`);
 const admin=$('#adminPage');
 if(admin&&!$('#p4AdminDecor'))admin.insertAdjacentHTML('afterbegin',`<section id="p4AdminDecor" class="p4-subpage-cover p4-admin-cover" aria-labelledby="p4AdminTitle"><div><p class="p4-eyebrow">OPERATOR CONSOLE / SYSTEM ROOT</p><h2 id="p4AdminTitle">OPERATIONS</h2><p>Keep the archive healthy, the channels deliberate and the fog outside.</p></div><div class="p4-cover-stamp">NAS<br><b>04</b></div></section>`);
}

function syncPersona4ConsoleScopes(){
 const host=$('#p4ConsoleTabs'),source=$('#scopeTabs');
 if(!host||!source)return;
 host.replaceChildren();
 for(const sourceButton of source.querySelectorAll('[data-scope]')){
  const button=document.createElement('button'),value=sourceButton.dataset.scope;
  button.type='button';button.dataset.p4ConsoleScope=value;button.setAttribute('role','tab');button.setAttribute('aria-selected',String(value===scope));button.tabIndex=value===scope?0:-1;button.textContent=sourceButton.textContent;
  if(sourceButton.dataset.tip)button.dataset.tip=sourceButton.dataset.tip;
  button.onclick=()=>selectScope(value);
  host.append(button);
 }
}

function p4ActionCarrier(selector){
 const source=$(selector);return source?.closest('label')||source||null;
}
function p4ActionAvailable(selector){
 const carrier=p4ActionCarrier(selector);return !!carrier&&!carrier.hidden&&!carrier.classList.contains('hidden');
}
function p4TriggerSource(selector){
 const source=$(selector);if(!source)return;
 if(selector==='#fileInput'||selector==='#mediaInput'){armUploadInput(source)?.click();return}
 if(selector==='#folderInput'){openFolderUploadChooser();return}
 source.click();
}
function p4OpenCommandMenu(anchor,title,items){
 const available=items.filter(item=>item&&(!item.source||p4ActionAvailable(item.source))&&(item.visible?.()??true));
 if(!available.length)return;
 rowMenu(`<p class="row-menu-title">${esc(title)}</p><div class="row-menu-items p4-command-menu">${available.map((item,index)=>{
  const active=item.active?.()||false;
  return `<button id="p4Command${index}" type="button"${active?' data-active="true"':''}><span>${esc(item.label)}</span>${active?'<b>ON</b>':''}</button>`;
 }).join('')}</div>`,anchor);
 available.forEach((item,index)=>$('#p4Command'+index)?.addEventListener('click',()=>{
  closeRowMenu();
  if(item.run)item.run();else if(item.source)p4TriggerSource(item.source);
  requestAnimationFrame(()=>syncPersona4Frame());
 }));
}
function p4OpenBrowseMenu(anchor){
 p4OpenCommandMenu(anchor,'ARCHIVE CHANNEL',[
  {label:'DASHBOARD',source:'#showDashboard'},
  {label:'RECENT',source:'#showRecent'},
  {label:'FAVORITES',source:'#showFavorites'},
  {label:'DUPLICATES',source:'#showDuplicates'},
  {label:'ADVANCED SEARCH',source:'#searchPanel',run:()=>{const panel=$('#searchPanel');if(panel){panel.open=true;panel.scrollIntoView({behavior:'smooth',block:'center'});setTimeout(()=>panel.querySelector('input')?.focus(),80)}}}
 ]);
}
function p4OpenViewMenu(anchor){
 const pressed=selector=>()=>$(selector)?.getAttribute('aria-pressed')==='true';
 const density=value=>()=>document.documentElement.dataset.density===value||$(`.density [data-density="${value}"]`)?.getAttribute('aria-checked')==='true';
 p4OpenCommandMenu(anchor,'DISPLAY CHANNEL',[
  {label:'GALLERY',source:'#galleryToggle',active:pressed('#galleryToggle')},
  {label:'GRID / LIST',source:'#viewToggle',active:pressed('#viewToggle')},
  {label:'CAPACITY',source:'#capacityToggle',active:pressed('#capacityToggle')},
  {label:'DENSITY S',source:'.density [data-density="compact"]',active:density('compact')},
  {label:'DENSITY M',source:'.density [data-density="cozy"]',active:density('cozy')},
  {label:'DENSITY L',source:'.density [data-density="roomy"]',active:density('roomy')}
 ]);
}
function p4OpenUploadMenu(anchor){
 p4OpenCommandMenu(anchor,'UPLOAD CHANNEL',[
  {label:'FILES',source:'#fileInput'},
  {label:'FOLDER',source:'#folderInput'},
  {label:'MEDIA',source:'#mediaInput'}
 ]);
}
function p4OpenSortMenu(anchor){
 const item=(key,label)=>({label,source:`.col-sort[data-sort="${key}"]`,active:()=>sortKey===key});
 p4OpenCommandMenu(anchor,'SORT EVIDENCE',[item('name','NAME'),item('kind','TYPE'),item('size','SIZE'),item('modified','MODIFIED')]);
}
function ensurePersona4Console(){
 const live=$('#p4LiveColumn');
 if(!live||$('#p4Console'))return;
 live.insertAdjacentHTML('afterbegin',`<section id="p4Console" class="p4-console" aria-labelledby="p4ConsoleHeading">
  <div class="p4-console-bar">
   <div class="p4-console-context">
    <div class="p4-console-scope"><p class="p4-eyebrow">STORAGE CHANNEL</p><div id="p4ConsoleTabs" class="p4-console-tabs" role="tablist" aria-label="Storage channel"></div></div>
    <div id="p4ConsoleCrumbs" class="p4-console-crumbs hidden" aria-label="Current folder"></div>
   </div>
   <label class="p4-search-shell" for="p4SearchInput"><span aria-hidden="true">⌕</span><input id="p4SearchInput" type="search" autocomplete="off" placeholder="SEARCH EVIDENCE..."></label>
   <div class="p4-console-tools" aria-label="Archive commands">
    <button id="p4ConsoleBrowse" type="button" aria-haspopup="menu" aria-expanded="false">BROWSE</button>
    <button id="p4ConsoleView" type="button" aria-haspopup="menu" aria-expanded="false">VIEW</button>
    <button id="p4ConsoleRefresh" type="button">↻ REFRESH</button>
   </div>
  </div>
  <div class="p4-console-heading">
   <div><p class="p4-eyebrow">TRANSMISSION LOG / RECENT ACTIVITY</p><h3 id="p4ConsoleHeading">EVIDENCE LOCKER</h3><small id="p4ConsoleCount">—</small></div>
   <div class="p4-console-actions">
    <button id="p4ConsoleNewFolder" type="button">＋ NEW FOLDER</button>
    <button id="p4ConsoleVault" class="hidden" type="button">▣ SECURE</button>
    <button id="p4ConsoleLockVault" class="hidden" type="button">◆ LOCK</button>
    <button id="p4ConsoleUpload" type="button" aria-haspopup="menu" aria-expanded="false">↑ UPLOAD</button>
    <button id="p4ConsoleSort" type="button" aria-haspopup="menu" aria-expanded="false">↕ SORT</button>
   </div>
  </div>
 </section>`);
 syncPersona4ConsoleScopes();
 for(const button of $$('[data-p4-console-scope]'))button.onclick=()=>selectScope(button.dataset.p4ConsoleScope);
 $('#p4SearchInput').oninput=event=>{const original=$('#search');if(!original)return;original.value=event.currentTarget.value;original.dispatchEvent(new Event('input',{bubbles:true}))};
 $('#p4ConsoleBrowse').onclick=event=>p4OpenBrowseMenu(event.currentTarget);
 $('#p4ConsoleView').onclick=event=>p4OpenViewMenu(event.currentTarget);
 $('#p4ConsoleRefresh').onclick=()=>$('#refreshFiles')?.click();
 $('#p4ConsoleUpload').onclick=event=>p4OpenUploadMenu(event.currentTarget);
 $('#p4ConsoleSort').onclick=event=>p4OpenSortMenu(event.currentTarget);
 $('#p4ConsoleNewFolder').onclick=()=>$('#newFolder')?.click();
 $('#p4ConsoleVault').onclick=()=>$('#newVaultFolder')?.click();
 $('#p4ConsoleLockVault').onclick=()=>$('#lockVaultBrowse')?.click();
}

// Keep only the installable shell and a small set of read-only responses offline.
// IndexedDB also preserves File handles so a refresh can resume a large upload
// without asking the user to pick hundreds of files again.
const OFFLINE_DB='shnas-offline-v1';
const OFFLINE_API_TTL_MS=5*60*1000;
const OFFLINE_API_MAX_BYTES=2*1024*1024;
let offlineDbPromise=null;
let vaultNames=new Map();
let vaultThumbnailUrls=new Map();
let vaultThumbnailLoads=new Map();
let vaultThumbnailRepairCandidates=new Set(),vaultThumbnailRepairAttempted=new Set();
let vaultThumbnailObserver=null,vaultThumbnailObserverGeneration=0;
const VAULT_THUMBNAIL_FETCH_PARALLEL=8,VAULT_THUMBNAIL_BACKFILL_PARALLEL=2,VAULT_THUMBNAIL_BACKFILL_MAX=64*1024*1024;
let vaultThumbnailBackfills=new Map();
let vaultViewerUrls=new Map();
let vaultViewerStreams=new Map();
let vaultGalleryUrls=new Map();
let vaultGalleryVirtualState=null,vaultGalleryVirtualToken=0;
let vaultArchiveState=null;
let vaultViewerEntry=null;
function stopVaultViewerStream(stream){if(!stream)return;stream.controller?.abort();if(stream.swToken)vaultSwStreamClose(stream.swToken);try{const cancelled=stream.reader?.cancel?.();cancelled?.catch?.(()=>{})}catch{}}
function releaseVaultViewerUrl(entry){if(!entry)return;if(entry.swToken){vaultSwStreamClose(entry.swToken);return}URL.revokeObjectURL(entry.url)}
function clearVaultViewerUrls(){for(const stream of vaultViewerStreams.values())stopVaultViewerStream(stream);vaultViewerStreams.clear();for(const entry of vaultViewerUrls.values())releaseVaultViewerUrl(entry);vaultViewerUrls.clear();vaultViewerEntry=null}
function cancelVaultViewerStreamsExcept(keep=''){for(const [id,entry] of vaultViewerUrls){if(id!==keep&&entry.swToken){releaseVaultViewerUrl(entry);vaultViewerUrls.delete(id)}}for(const [id,state] of vaultViewerStreams){if(id===keep)continue;stopVaultViewerStream(state);vaultViewerStreams.delete(id);const entry=vaultViewerUrls.get(id);if(entry){releaseVaultViewerUrl(entry);vaultViewerUrls.delete(id)}}}
function clearVaultGalleryVirtualizer(){
 const state=vaultGalleryVirtualState;
 if(state?.frame){clearTimeout(state.frame);state.frame=0}
 if(state?.scrollHandler){window.removeEventListener('scroll',state.scrollHandler);window.removeEventListener('resize',state.scrollHandler);window.visualViewport?.removeEventListener('scroll',state.scrollHandler)}
 if(state?.visibilityHandler)document.removeEventListener('visibilitychange',state.visibilityHandler);
 vaultGalleryVirtualState=null;vaultGalleryVirtualToken++;
}
function clearVaultGalleryUrls(){clearVaultGalleryVirtualizer();for(const url of vaultGalleryUrls.values())URL.revokeObjectURL(url);vaultGalleryUrls.clear()}
function offlineDb(){
 if(!('indexedDB' in window))return Promise.resolve(null);
 if(offlineDbPromise)return offlineDbPromise;
 offlineDbPromise=new Promise(resolve=>{
  const open=indexedDB.open(OFFLINE_DB,1);
  open.onupgradeneeded=()=>{const db=open.result;if(!db.objectStoreNames.contains('api'))db.createObjectStore('api');if(!db.objectStoreNames.contains('uploads'))db.createObjectStore('uploads')};
  open.onsuccess=()=>resolve(open.result);open.onerror=()=>resolve(null);open.onblocked=()=>resolve(null);
 });
 return offlineDbPromise;
}
function offlineRead(store,key){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve(null);let tx;try{tx=db.transaction(store,'readonly')}catch{return resolve(null)}const req=tx.objectStore(store).get(key);req.onsuccess=()=>resolve(req.result??null);req.onerror=()=>resolve(null)}))}
function offlineWrite(store,key,value){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.onabort=()=>resolve();tx.objectStore(store).put(value,key)}))}
function offlineDelete(store,key){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.objectStore(store).delete(key)}))}
function offlineClear(store){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.objectStore(store).clear()}))}
function offlineApiAllowed(url){
 if(privacyMode)return false;
 try{const parsed=new URL(url,location.origin);if(parsed.origin!==location.origin||parsed.pathname.startsWith('/api/v2/security/')||parsed.pathname.includes('/thumbnail')||parsed.pathname.includes('/preview')||parsed.pathname.includes('/download'))return false;return ['/api/v2/me','/api/v2/files/list','/api/v2/folders','/api/v2/groups','/api/v2/storage'].includes(parsed.pathname)}catch{return false}
}
async function offlinePutApi(url,response){
 if(!offlineApiAllowed(url)||!response?.ok)return;
 try{
  const length=Number(response.headers.get('content-length')||0);
  if(length>OFFLINE_API_MAX_BYTES)return;
  const body=await response.clone().arrayBuffer();
  if(body.byteLength>OFFLINE_API_MAX_BYTES)return;
  const headers={};response.headers.forEach((value,key)=>{if(['content-type','cache-control'].includes(key))headers[key]=value});
  await offlineWrite('api',url,{body,headers,saved:Date.now()});
 }catch{}
}
async function offlineCachedApi(url){
 if(!offlineApiAllowed(url))return null;
 const entry=await offlineRead('api',url);if(!entry?.body)return null;
 if(!Number.isFinite(entry.saved)||Date.now()-entry.saved>OFFLINE_API_TTL_MS){offlineDelete('api',url).catch(()=>{});return null}
 try{return new Response(entry.body,{status:200,headers:entry.headers||{'Content-Type':'application/json'}})}catch{return null}
}
function persistUpload(u){if(privacyMode||u?.kind==='vault'||!u?.key||!u.file)return;offlineWrite('uploads',u.key,{kind:u.kind||'file',name:u.name,size:u.size,type:u.type,scope:u.scope,path:u.path,file:u.file}).catch(()=>{})}
function forgetUpload(u){if(u?.key)offlineDelete('uploads',u.key).catch(()=>{})}

const fmt=n=>{for(const u of ['B','KB','MB','GB','TB']){if(n<1024)return `${n.toFixed(u==='B'?0:1)} ${u}`;n/=1024}return `${n.toFixed(1)} PB`};
const BYTES_PER_GB=1024**3;
function quotaBytesToGb(bytes){const value=Math.max(0,Number(bytes)||0)/BYTES_PER_GB;return Number.isInteger(value)?String(value):String(Number(value.toFixed(2)))}
function quotaGbToBytes(raw){const gb=Number(String(raw??'').trim());if(!Number.isFinite(gb)||gb<=0)return 0;const bytes=Math.round(gb*BYTES_PER_GB/1024)*1024;return Number.isSafeInteger(bytes)?bytes:0}
const esc=s=>String(s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
function toast(text,bad=false){
 if(window.ShNASUX)return window.ShNASUX.toast(text,bad);
 const n=document.createElement('div');n.className='toast'+(bad?' bad':'');n.textContent=text;$('#toast').append(n);setTimeout(()=>n.remove(),4000)
}
function errorInfo(data){const error=data?.error,code=typeof error==='object'?error?.code:error,message=typeof error==='object'?error?.message:error;const localized=t('error.'+code,true);return {code,message:(localized==='error.'+code?null:localized)||message||t('error.generic'),requestId:data?.request_id||data?.requestId||error?.request_id||error?.requestId||''}}
function setQuotaMeter(pct){
 const bar=$('#meter');if(!bar)return;
 const value=Math.max(0,Math.min(100,Number(pct)||0));
 bar.style.width=`${value}%`;
 // Colour-code storage pressure so a nearly-full volume is visible without
 // reading the byte counts.
 bar.dataset.level=value>=95?'critical':value>=80?'warn':'ok';
 const gauge=bar.parentElement;
 if(gauge&&gauge.getAttribute('role')==='progressbar')gauge.setAttribute('aria-valuenow',String(Math.round(value)));
}
function clearQuota(){ $('#quota').textContent='—';$('#quotaText').textContent=t('quota.calculating');$('#quotaPolicy').textContent='';setQuotaMeter(0) }
function clearPrincipalState(clearCsrf=true){
 window.ShNASUX?.reset();
 resetDirectUploadState();
 uploadBatchSpeedStates.clear();
 cancelVaultBrowse();cancelVaultThumbnailBackfills();offlineClear('api').catch(()=>{});offlineClear('uploads').catch(()=>{});vaultDialogSession=false;vaultSessionId='';vaultFolders=[];vaultKey=null;vaultMeta=null;clearVaultMetadataMemory();vaultPageStates.clear();vaultArchiveState=null;clearVaultThumbnailUrls();clearVaultViewerUrls();clearVaultGalleryUrls();vaultUploadProgress={active:false,total:0,completed:0,current:0,currentName:''};privacyMode=false;document.body.classList.remove('privacy-mode');$('#newVaultFolder')?.classList.add('hidden');
 sessionStorage.removeItem('shnas-upload-metadata-v1');
 sessionStorage.removeItem('shnas-upload-metadata-v2');
 try{window.__shnasClearNativeUploadDismissals?.()}catch{}
 setUploadPanelDismissed(false);
 sessionGeneration++;listGeneration++;listAbort?.abort();quotaAbort?.abort();listAbort=quotaAbort=null;uploads.forEach(u=>u.controller?.abort());uploads=[];uploadPanelDismissed=false;$('#fileInput').value='';$('#uploadQueue').replaceChildren();$('#uploadPanel').classList.add('hidden');document.body.classList.remove('uploads-open');if(clearCsrf)csrf='';me=null;scope='home';path='';items=[];selected.clear();grid=false;ascending=true;$('#search').value='';$('#fileList').replaceChildren();$('#fileList').classList.remove('grid');$('#count').textContent=t('count.items',0);$('#empty').classList.add('hidden');$('#listError').classList.add('hidden');$('#trashList').replaceChildren();$('#trashEmpty').classList.add('hidden');$('#trashStatus').classList.add('hidden');$('#trashError').classList.add('hidden');$('#users').replaceChildren();$('#searchResults').replaceChildren();$('#searchResults').classList.add('hidden');$('#searchEmpty').classList.add('hidden');$('#searchStatus').textContent='';$('#fileList').classList.remove('hidden');searchActive=false;$('#searchIndexReport')?.remove();$('#sessionsList').replaceChildren();$('#devicesList').replaceChildren();$('#sessionsEmpty').classList.add('hidden');$('#devicesEmpty').classList.add('hidden');$('#recoveryCard').classList.add('hidden');$('#auditList').replaceChildren();$('#systemDashboard').replaceChildren();$('#adminNav').classList.add('hidden');$('#adminBottom').classList.add('hidden');clearQuota();const dialog=$('#modal');dialog.close();$('#modalBody').replaceChildren();$('#filesPage').classList.remove('hidden');['trashPage','settingsPage','adminPage'].forEach(id=>$('#'+id).classList.add('hidden'));currentPage='files';$('#title').dataset.i18n='page.files';$('#title').textContent=t('page.files');$('#scopeLabel').textContent='PRIVATE VAULT';$$('[data-page]').forEach(x=>{const active=x.dataset.page==='files';x.classList.toggle('active',active);x.setAttribute('aria-current',active?'page':'false')});$$('[data-scope]').forEach(x=>{const active=x.dataset.scope==='home';x.setAttribute('aria-selected',String(active));x.tabIndex=active?0:-1});$('#fileList').setAttribute('aria-labelledby','scope-home');crumbs();setDrawer(false);$('#viewer')?.classList.add('hidden');setViewerScrollLock(false);
}
function resetCredentials(){
 $('#loginForm').reset();$('#passwordForm').reset();$('#loginError').textContent='';$('#passwordError').textContent='';$('#bootstrapWrap').classList.add('hidden');$('#challengeWrap').classList.add('hidden');
}
function resetSession(view='login'){
 clearPrincipalState();syncMobileUploadStatus();resetCredentials();$('#app').classList.toggle('hidden',view!=='app');$('#login').classList.toggle('hidden',view!=='login');$('#changePassword').classList.toggle('hidden',view!=='password');if(view==='login')$('#username').focus();if(view==='password')$('#currentPassword').focus();
}
function revealShell(){$('#splash')?.classList.add('hidden');syncDocumentTitle()}
// The shell keeps page, scope and folder in the query string so a reload lands
// where the user already was instead of snapping back to Home. History entries
// are replaced rather than pushed for state the user did not navigate to.
const ROUTE_PAGES=['files','calendar','contacts','trash','settings','admin'];
let routeRestoring=false;
function routeState(){
 const params=new URLSearchParams(location.search);
 const page=params.get('page')||'files';
 return {page:ROUTE_PAGES.includes(page)?page:'files',
         scope:params.get('scope')||'home',
         path:params.get('path')||''};
}
function routeQuery(next={}){
 const state={page:currentPage,scope,path,...next};
 const params=new URLSearchParams();
 if(state.page!=='files')params.set('page',state.page);
 if(state.scope&&state.scope!=='home')params.set('scope',state.scope);
 if(state.path)params.set('path',state.path);
 const query=params.toString();
 return location.pathname+(query?'?'+query:'');
}
function syncRoute(push=false){
 if(routeRestoring)return;
 const url=routeQuery();
 if(url===location.pathname+location.search){if(!push)history.replaceState(routeState(),'',url);return}
 history[push?'pushState':'replaceState'](routeState(),'',url);
}
// A stored scope may not exist for this principal, so anything unknown falls
// back to Home rather than leaving the list stuck on a dead tab.
function scopeAvailable(candidate){
 if(candidate==='shared')return true;
 if(candidate==='home')return !me?.guest;
 if(candidate.startsWith('team:'))return teamFolders.some(f=>'team:'+f.id===candidate);
 return false;
}
function restoreRoute(){
 const wanted=routeState();
 routeRestoring=true;
 try{
  const targetScope=scopeAvailable(wanted.scope)?wanted.scope:(me?.guest?'shared':'home');
  scope=targetScope;
  path=wanted.scope===targetScope?wanted.path:'';
  selected.clear();
  $$('[data-scope]').forEach(node=>{const active=node.dataset.scope===scope;node.setAttribute('aria-selected',String(active));node.tabIndex=active?0:-1});
  $('#fileList').setAttribute('aria-labelledby',scope.startsWith('team:')?'fileHeading':`scope-${scope}`);
  const folder=teamFolders.find(f=>'team:'+f.id===scope);
  $('#scopeLabel').textContent=folder?folder.name.toUpperCase():(scope==='home'?'PRIVATE VAULT':'SHARED ARCHIVE');
  applyScopeAccess();
  const guestPage=me?.guest&&!['files','settings'].includes(wanted.page)?'files':wanted.page;
  const allowed=guestPage==='admin'&&me?.role!=='admin'?'files':guestPage;
  setPage(allowed);
 }finally{routeRestoring=false}
 syncRoute();
 loadFiles();loadQuota();
}
window.addEventListener('popstate',()=>{if(me&&!$('#app').classList.contains('hidden'))restoreRoute()});
function showLogin(message=''){
 anonymousSharedOpening=false;
 if(transitioning)return;transitioning=true;resetSession('login');transitioning=false;$('#loginForm').classList.remove('hidden');$('#signupForm').classList.add('hidden');$('#signupError').textContent='';if(message)$('#loginError').textContent=message;revealShell();refreshGuestOffer()
}
function showPassword(){
 const username=me?.username||'';clearPrincipalState(false);syncMobileUploadStatus();resetCredentials();$('#passwordUsername').value=username;$('#app').classList.add('hidden');$('#login').classList.add('hidden');$('#changePassword').classList.remove('hidden');revealShell();$('#currentPassword').focus();
}
const CLIENT_INSTANCE_KEY='shnas-client-instance-v1';
function clientInstanceId(){
 try{
  let value=localStorage.getItem(CLIENT_INSTANCE_KEY)||'';
  if(/^[A-Za-z0-9._-]{20,128}$/.test(value))return value;
  value=crypto.randomUUID?.()||Array.from(crypto.getRandomValues(new Uint8Array(24)),byte=>byte.toString(16).padStart(2,'0')).join('');
  if(!/^[A-Za-z0-9._-]{20,128}$/.test(value))return '';
  localStorage.setItem(CLIENT_INSTANCE_KEY,value);return value;
 }catch{return ''}
}
async function request(url,opt={}){
 const generation=opt.sessionGeneration??sessionGeneration;const {sessionGeneration:_,...options}=opt;const method=String(options.method||'GET').toUpperCase();let r;
 try{
  try{const instance=clientInstanceId();r=await fetch(url,{credentials:'same-origin',cache:'no-store',...options,headers:{...(options.headers||{}),'X-CSRF-Token':csrf,...(instance?{'X-NAS-Client-Instance':instance}:{})}})}
  catch(failure){
   if(failure.name==='AbortError')throw failure;
   if(method==='GET'){const cached=await offlineCachedApi(url);if(cached)return cached}
   const network=Error(failure.message||'network-request-failed');network.code='network-request-failed';network.networkFailure=true;throw network
  }
  if(!r.ok){const data=await r.json().catch(()=>null),info=errorInfo(data),error=Error(info.message);Object.assign(error,info,{status:r.status,responseEmpty:!data});if(generation===sessionGeneration&&['authentication-required','password-change-required','password_change_required'].includes(info.code)){const hadSession=!!me;showLogin(hadSession?info.message+(info.requestId?` (${info.requestId})`:''):'');}throw error}
  if(method==='GET')offlinePutApi(url,r).catch(()=>{});
  return r
 }catch(e){if(!navigator.onLine)$('#offline').classList.remove('hidden');throw e}
}
async function json(url,opt={}){return (await request(url,opt)).json()}
async function initOidcLogin(){
 const form=$('#loginForm');if(!form)return;
 const query=new URL(location.href).searchParams,error=query.get('oidc_error');
 if(error&&/^[a-z0-9-]{1,64}$/.test(error)){
  $('#loginError').textContent=t('oidc.failed');query.delete('oidc_error');const clean=location.pathname+(query.toString()?`?${query}`:'')+location.hash;history.replaceState(history.state,'',clean);
 }
 try{
  const response=await fetch('/api/v2/oidc/config',{credentials:'same-origin',cache:'no-store'});if(!response.ok)return;const data=await response.json();
  if(data?.v!==1||data.enabled!==true||typeof data.label!=='string'||data.label.length<1||data.label.length>64||data.start_url!=='/api/v2/oidc/start')return;
  let host=$('#oidcLoginChoice');if(!host){host=document.createElement('div');host.id='oidcLoginChoice';host.className='oidc-login-choice';const submit=form.querySelector('button[type="submit"]');submit?.insertAdjacentElement('afterend',host)}
  host.replaceChildren();const separator=document.createElement('span');separator.className='oidc-login-separator';separator.textContent=t('oidc.separator');const button=document.createElement('button');button.type='button';button.className='oidc-login-button';button.textContent=t('oidc.loginWith',data.label);button.onclick=()=>{button.disabled=true;$('#loginError').textContent=t('oidc.connecting');location.assign(`${data.start_url}?remember=${$('#rememberLogin')?.checked?'1':'0'}`)};host.append(separator,button);
 }catch{}
}
async function initLdapLogin(){
 const form=$('#loginForm');if(!form)return;
 try{
  const response=await fetch('/api/v2/ldap/config',{credentials:'same-origin',cache:'no-store'});if(!response.ok)return;const data=await response.json();
  if(data?.v!==1||data.enabled!==true||typeof data.label!=='string'||data.label.length<1||data.label.length>64||data.login_url!=='/api/v2/ldap/login')return;
  let host=$('#ldapLoginChoice');if(!host){host=document.createElement('div');host.id='ldapLoginChoice';host.className='oidc-login-choice';const submit=form.querySelector('button[type="submit"]');submit?.insertAdjacentElement('afterend',host)}
  host.replaceChildren();const separator=document.createElement('span');separator.className='oidc-login-separator';separator.textContent=t('oidc.separator');const button=document.createElement('button');button.type='button';button.className='oidc-login-button';button.textContent=t('ldap.loginWith',data.label);
  button.onclick=async()=>{const generation=sessionGeneration;button.disabled=true;$('#loginError').textContent='';try{const body={username:$('#username').value,password:$('#password').value,remember:!!$('#rememberLogin')?.checked,totp_code:$('#totpCode').value.trim(),recovery_code:$('#recoveryCode').value.trim()};const result=await json(data.login_url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body),sessionGeneration:generation});if(generation!==sessionGeneration)return;csrf=result.csrf;await boot()}catch(error){if(generation!==sessionGeneration)return;$('#loginError').textContent=error.message+(error.requestId?` (${error.requestId})`:'');if(error.code==='two-factor-required'){$('#challengeWrap').classList.remove('hidden');$('#totpCode').focus()}button.disabled=false}};host.append(separator,button);
 }catch{}
}
async function loadOidcStatus(){
 const card=$('#oidcAccountCard');if(!card||me?.guest)return;card.classList.toggle('hidden',!capabilities.oidc);if(!capabilities.oidc)return;
 const state=$('#oidcAccountState'),status=$('#oidcAccountStatus'),button=$('#oidcAccountConnect');status.textContent='';button.disabled=true;
 try{
  const data=await json('/api/v2/oidc/status');if(data?.v!==1||data.enabled!==true||typeof data.linked!=='boolean')throw Error(t('error.badResponse',t('oidc.title')));
  state.textContent=data.linked?`${t('oidc.linked')}${data.last_login?` · ${t('oidc.lastLogin',dateTime(data.last_login))}`:''}`:t('oidc.notLinked');button.classList.toggle('hidden',data.linked);button.disabled=data.linked;
  if(!data.linked)button.onclick=async()=>{button.disabled=true;status.textContent=t('oidc.connecting');try{const result=await post('/api/v2/oidc/link/start',{});const target=new URL(result.authorization_url);if(target.protocol!=='https:'||target.username||target.password||!target.hostname)throw Error(t('error.badResponse',t('oidc.title')));location.assign(target.href)}catch(error){status.textContent=error.message;button.disabled=false}};
 }catch(error){state.textContent=error.message;button.classList.add('hidden')}
}
function ensureOidcAdminSection(){
 if($('#oidcAdminSection'))return;const anchor=$('#advisorHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="oidcAdminSection" class="admin-section hidden" aria-labelledby="oidcAdminHeading"><div class="admin-top"><div><h3 id="oidcAdminHeading" data-i18n="oidc.adminTitle"></h3><p class="muted" data-i18n="oidc.adminSubtitle"></p></div></div><p id="oidcAdminSummary" class="muted"></p><form id="oidcAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="oidc.subject"></span><input name="subject" maxlength="255" autocomplete="off" required></label><button class="lime" data-i18n="oidc.manualLink"></button></form><p id="oidcAdminStatus" class="muted" role="status"></p><div id="oidcAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadOidcAdmin(){
 ensureOidcAdminSection();const section=$('#oidcAdminSection');if(!section)return;
 try{
  const [data,users]=await Promise.all([json('/api/v2/admin/oidc'),adminUsers.length?Promise.resolve({users:adminUsers}):json('/api/v2/admin/users')]);if(data?.v!==1||typeof data.enabled!=='boolean'||!Array.isArray(data.links))throw Error(t('error.badResponse',t('oidc.adminTitle')));
  section.classList.toggle('hidden',!data.enabled);if(!data.enabled)return;adminUsers=Array.isArray(users.users)?users.users:adminUsers;
  $('#oidcAdminSummary').textContent=`${data.issuer} · ${t('oidc.autoProvision')}: ${data.auto_provision?t('feature.on'):t('feature.off')}${data.required_group?` · ${t('oidc.requiredGroup')}: ${data.required_group}`:''}`;
  const form=$('#oidcAdminLinkForm');form.user_id.innerHTML=adminUsers.filter(user=>user.guest!==true&&user.state==='active').map(user=>`<option value="${esc(user.id)}">${esc(user.username)}</option>`).join('');
  rowList('#oidcAdminLinks',data.links,link=>`<article class="lifecycle-row"><div><b>${esc(link.username)}</b><small>${esc(link.subject_hint)}${link.email?` · ${esc(link.email)}`:''}${link.last_login?` · ${esc(t('oidc.lastLogin',dateTime(link.last_login)))}`:''}</small></div><button class="danger" data-oidc-unlink="${esc(link.user_id)}" data-oidc-name="${esc(link.username)}">${esc(t('oidc.unlink'))}</button></article>`);
  for(const button of $$('[data-oidc-unlink]'))button.onclick=async()=>{if(!confirm(t('oidc.unlinkConfirm',button.dataset.oidcName)))return;button.disabled=true;try{await request(`/api/v2/admin/oidc/links/${encodeURIComponent(button.dataset.oidcUnlink)}`,{method:'DELETE'});toast(t('oidc.unlinked'));loadOidcAdmin()}catch(error){button.disabled=false;$('#oidcAdminStatus').textContent=error.message}};
  form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{await post('/api/v2/admin/oidc/links',{v:1,user_id:form.user_id.value,subject:form.subject.value.trim()});form.subject.value='';toast(t('oidc.saved'));loadOidcAdmin()}catch(error){$('#oidcAdminStatus').textContent=error.message}finally{submit.disabled=false}};
 }catch(error){section.classList.remove('hidden');$('#oidcAdminStatus').textContent=error.message}
}
function linkLdapAccount(){
 modal(`<h2 id="modalTitle">${esc(t('ldap.linkModalTitle'))}</h2><p class="muted">${esc(t('ldap.linkHint'))}</p><form id="ldapLinkForm" class="form"><label>${esc(t('ldap.directoryUsername'))}<input name="username" maxlength="256" autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus></label><label>${esc(t('ldap.directoryPassword'))}<input name="password" type="password" maxlength="4096" autocomplete="current-password" required></label><button class="lime">${esc(t('ldap.connect'))}</button><p id="ldapLinkStatus" class="error" role="alert"></p></form>`);const form=$('#ldapLinkForm');form.onsubmit=async event=>{event.preventDefault();const button=form.querySelector('button');button.disabled=true;try{await post('/api/v2/ldap/link',{v:1,username:form.username.value.trim(),password:form.password.value});form.password.value='';$('#modal').close();toast(t('ldap.saved'));loadLdapStatus()}catch(error){form.password.value='';$('#ldapLinkStatus').textContent=error.message;button.disabled=false}};
}
async function loadLdapStatus(){
 const card=$('#ldapAccountCard');if(!card||me?.guest)return;card.classList.toggle('hidden',!capabilities.ldap);if(!capabilities.ldap)return;
 const state=$('#ldapAccountState'),status=$('#ldapAccountStatus'),button=$('#ldapAccountConnect');status.textContent='';button.disabled=true;
 try{const data=await json('/api/v2/ldap/status');if(data?.v!==1||data.enabled!==true||typeof data.linked!=='boolean')throw Error(t('error.badResponse',t('ldap.title')));state.textContent=data.linked?`${t('ldap.linked')}${data.directory_username?` · ${data.directory_username}`:''}${data.last_verified?` · ${t('ldap.lastLogin',dateTime(data.last_verified))}`:''}`:t('ldap.notLinked');button.classList.toggle('hidden',data.linked);button.disabled=data.linked;if(!data.linked)button.onclick=linkLdapAccount}catch(error){state.textContent=error.message;button.classList.add('hidden')}
}
function ensureLdapAdminSection(){
 if($('#ldapAdminSection'))return;const anchor=$('#advisorHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="ldapAdminSection" class="admin-section hidden" aria-labelledby="ldapAdminHeading"><div class="admin-top"><div><h3 id="ldapAdminHeading" data-i18n="ldap.adminTitle"></h3><p class="muted" data-i18n="ldap.adminSubtitle"></p></div></div><p id="ldapAdminSummary" class="muted"></p><form id="ldapAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="ldap.directoryUsername"></span><input name="directory_username" maxlength="256" autocomplete="off" required></label><button class="lime" data-i18n="ldap.manualLink"></button></form><p id="ldapAdminStatus" class="muted" role="status"></p><div id="ldapAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadLdapAdmin(){
 ensureLdapAdminSection();const section=$('#ldapAdminSection');if(!section)return;
 try{const [data,users]=await Promise.all([json('/api/v2/admin/ldap'),adminUsers.length?Promise.resolve({users:adminUsers}):json('/api/v2/admin/users')]);if(data?.v!==1||typeof data.enabled!=='boolean'||!Array.isArray(data.links))throw Error(t('error.badResponse',t('ldap.adminTitle')));section.classList.toggle('hidden',!data.enabled);if(!data.enabled)return;adminUsers=Array.isArray(users.users)?users.users:adminUsers;$('#ldapAdminSummary').textContent=`${data.label} · ${data.directory_id} · ${t('ldap.autoProvision')}: ${data.auto_provision?t('feature.on'):t('feature.off')}${data.required_group?` · ${t('ldap.requiredGroup')}: ${data.required_group}`:''}`;const form=$('#ldapAdminLinkForm');form.user_id.innerHTML=adminUsers.filter(user=>user.guest!==true&&user.state==='active').map(user=>`<option value="${esc(user.id)}">${esc(user.username)}</option>`).join('');rowList('#ldapAdminLinks',data.links,link=>`<article class="lifecycle-row"><div><b>${esc(link.username)}</b><small>${esc(link.directory_username)} · ${esc(link.subject_hint)}${link.email?` · ${esc(link.email)}`:''}${link.last_verified?` · ${esc(t('ldap.lastLogin',dateTime(link.last_verified)))}`:''}</small></div><button class="danger" data-ldap-unlink="${esc(link.user_id)}" data-ldap-name="${esc(link.username)}">${esc(t('ldap.unlink'))}</button></article>`);for(const button of $$('[data-ldap-unlink]'))button.onclick=async()=>{if(!confirm(t('ldap.unlinkConfirm',button.dataset.ldapName)))return;button.disabled=true;try{await request(`/api/v2/admin/ldap/links/${encodeURIComponent(button.dataset.ldapUnlink)}`,{method:'DELETE'});toast(t('ldap.unlinked'));loadLdapAdmin()}catch(error){button.disabled=false;$('#ldapAdminStatus').textContent=error.message}};form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{await post('/api/v2/admin/ldap/links',{v:1,user_id:form.user_id.value,directory_username:form.directory_username.value.trim()});form.directory_username.value='';toast(t('ldap.saved'));loadLdapAdmin()}catch(error){$('#ldapAdminStatus').textContent=error.message}finally{submit.disabled=false}}
 }catch(error){section.classList.remove('hidden');$('#ldapAdminStatus').textContent=error.message}
}
function post(url,data,opt={}){return json(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data),...opt})}
function resetDirectUploadState({cooldown=0}={}){
 // Replace the state cell. Late cleanup may only touch its original cell.
 const previous=directUploadState;
 directUploadState={base:'',token:'',expires:0,checkedAt:cooldown?Date.now():0,
  disabledUntil:cooldown?Date.now()+cooldown:0,promise:null,flight:null,
  ownerId:String(me?.id||''),generation:sessionGeneration};
 previous?.flight?.controller.abort();
}
function directUploadSnapshot(state){
 return Object.freeze({base:state.base,token:state.token,expires:state.expires,
  ownerId:state.ownerId,generation:state.generation});
}
function uploadTransportContext(opt={}){
 const generation=opt.sessionGeneration??sessionGeneration,ownerId=String(me?.id||'');
 return {generation,ownerId,check(){
  if(!ownerId||generation!==sessionGeneration||ownerId!==String(me?.id||'')||opt.signal?.aborted)
   throw new DOMException('Upload context is no longer active','AbortError');
 }};
}
function waitUploadCapability(work,signal){
 // Cancelling one waiter must not cancel the shared capability for others.
 if(!signal)return work;
 if(signal.aborted)return Promise.reject(new DOMException('Upload cancelled','AbortError'));
 return new Promise((resolve,reject)=>{
  const abort=()=>{signal.removeEventListener('abort',abort);reject(new DOMException('Upload cancelled','AbortError'))};
  signal.addEventListener('abort',abort,{once:true});
  Promise.resolve(work).then(value=>{signal.removeEventListener('abort',abort);resolve(value)},error=>{signal.removeEventListener('abort',abort);reject(error)});
 });
}
async function ensureDirectUpload(force=false){
 const ownerId=String(me?.id||'');
 if(directUploadState.ownerId!==ownerId||directUploadState.generation!==sessionGeneration)resetDirectUploadState();
 if(!ownerId)return null;
 const state=directUploadState,now=Date.now(),expired=!!state.token&&state.expires<=Math.floor(now/1000)+45;
 if(state.token&&!expired)return directUploadSnapshot(state);
 if(expired){state.base='';state.token='';state.expires=0}
 if(!force&&now<state.disabledUntil)return null;
 if(state.promise)return state.promise;
 if(!force&&!expired&&now-state.checkedAt<300000)return null;
 const flight={controller:new AbortController()};state.flight=flight;state.checkedAt=now;
 const current=()=>directUploadState===state&&state.flight===flight&&state.generation===sessionGeneration&&state.ownerId===String(me?.id||'')&&!flight.controller.signal.aborted;
 const work=(async()=>{
  try{
   const result=await post('/api/v2/upload-token',{v:1,ttl:3600},{signal:flight.controller.signal,sessionGeneration:state.generation});
   if(!current())return null;
   if(!result||result.v!==1||result.enabled!==true){resetDirectUploadState({cooldown:300000});return null}
   const base=String(result.upload_base||'').replace(/\/+$/,''),token=String(result.token||''),expires=Number(result.expires),url=new URL(base);
   if(url.protocol!=='https:'||url.username||url.password||url.pathname!=='/'||url.search||url.hash||!token||!Number.isFinite(expires)||expires<=Math.floor(Date.now()/1000)+45)throw Error('invalid-direct-upload-capability');
   state.base=base;state.token=token;state.expires=expires;return directUploadSnapshot(state);
  }catch(error){
   if(!current())return null;
   resetDirectUploadState({cooldown:60000});
   if(error?.name==='AbortError')throw error;
   return null;
  }
 })().finally(()=>{
  if(directUploadState===state&&state.flight===flight){state.promise=null;state.flight=null}
 });
 state.promise=work;return work;
}
function directUploadFallbackStatus(status){return status===401||status===404||status===405||status===408||status===425||status===429||status===499||status===500||status===502||status===503||status===504||(status>=520&&status<=524)}
async function uploadRequest(url,opt={}){
 const context=uploadTransportContext(opt);context.check();
 const {sessionGeneration:_,...options}=opt;
 const fallback=async()=>{
  context.check();
  try{const response=await request(url,{...options,sessionGeneration:context.generation});context.check();return response}
  catch(error){context.check();throw error}
 };
 const state=await waitUploadCapability(ensureDirectUpload(),options.signal);context.check();
 if(!state||typeof url!=='string'||!url.startsWith('/api/v2/'))return fallback();
 const run=async()=>{
  context.check();let response;
  try{response=await fetch(state.base+url,{...options,credentials:'omit',cache:'no-store',mode:'cors',headers:{...(options.headers||{}),Authorization:`Bearer ${state.token}`}})}
  catch(failure){context.check();if(failure.name==='AbortError')throw failure;const error=Error(failure.message||'network-request-failed');error.code='network-request-failed';error.networkFailure=true;throw error}
  context.check();
  if(!response.ok){const data=await response.json().catch(()=>null);context.check();const info=errorInfo(data),error=Error(info.message);Object.assign(error,info,{status:response.status,responseEmpty:!data});throw error}
  return response;
 };
 try{return await run()}
 catch(error){
  context.check();if(error?.name==='AbortError')throw error;
  if(error?.networkFailure||directUploadFallbackStatus(Number(error?.status||0))){
   // A failed old transfer must not invalidate a newly refreshed capability.
   if(directUploadState.ownerId===state.ownerId&&directUploadState.generation===state.generation&&directUploadState.token===state.token)resetDirectUploadState({cooldown:60000});
   return fallback();
  }
  throw error;
 }
}
async function uploadJson(url,opt={}){
 const context=uploadTransportContext(opt);context.check();
 try{const response=await uploadRequest(url,{...opt,sessionGeneration:context.generation});context.check();const value=await response.json();context.check();return value}
 catch(error){context.check();throw error}
}
function uploadPost(url,data,opt={}){return uploadJson(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data),...opt})}
function capabilityDto(value){const keys=['v','capabilities'],features=['media','resumable_upload','notifications','comments','mentions','totp','oidc','ldap','sync_tokens','fulltext_search','calendar','contacts','federation','document_preview','document_editing'];return !!value&&value.v===1&&Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key))&&!!value.capabilities&&Object.keys(value.capabilities).length===features.length&&features.every(key=>typeof value.capabilities[key]==='boolean')}
function applyCapabilities(value){if(!capabilityDto(value))throw Error(t('error.badResponse','capabilities'));capabilities=value.capabilities;$('#galleryToggle').classList.toggle('hidden',!capabilities.media||privacyMode);$('#fileInput').closest('label').classList.toggle('hidden',!capabilities.resumable_upload);$('#mediaInput').closest('label').classList.toggle('hidden',!capabilities.resumable_upload);$('#mobileUpload').classList.toggle('hidden',!capabilities.resumable_upload);if(!capabilities.resumable_upload){uploads.forEach(u=>u.controller?.abort());$('#uploadPanel').classList.add('hidden')}if((!capabilities.media||privacyMode)&&gallery){gallery=false;$('#galleryToggle').setAttribute('aria-pressed','false');$('#galleryToggle').textContent=t('tip.gallery');$('#fileList').className='file-list'}$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);$('#totpEnroll').classList.toggle('hidden',!capabilities.totp);syncPimNavigation()}
function applyPrivacyShell(){
 document.body.classList.toggle('privacy-mode',privacyMode);
 $('#galleryToggle')?.classList.toggle('hidden',privacyMode||!capabilities.media);
 if(privacyMode&&gallery){gallery=false;$('#galleryToggle')?.setAttribute('aria-pressed','false');$('#fileList').className='file-list'}
 if(privacyMode)offlineClear('api').catch(()=>{});
 if(currentPage==='files'&&items.length)renderFiles();
 if(typeof syncPersona4Frame==='function')syncPersona4Frame();
}
async function closeAnonymousSharedSession(token=csrf){
 anonymousSharedOpening=false;
 try{await fetch('/api/v2/logout',{method:'POST',credentials:'same-origin',cache:'no-store',headers:{'Content-Type':'application/json','X-CSRF-Token':token||''},body:'{}'})}catch{}
 showLogin();
}
async function boot(){const generation=sessionGeneration;try{const d=await json('/api/v2/me',{sessionGeneration:generation});if(generation!==sessionGeneration)return;if(d.user?.guest&&!anonymousSharedOpening){csrf=d.csrf||'';await closeAnonymousSharedSession(csrf);return}if(me&&me.id!==d.user.id){showLogin();return}applyCapabilities(d.capabilities);csrf=d.csrf;me=d.user;const instance=clientInstanceId();if(instance)post('/api/v2/me/device/bind',{v:1},{sessionGeneration:generation}).catch(()=>{});if(generation!==sessionGeneration)return;privacyMode=!!me.privacy_mode;applyPrivacyShell();applyAccountLocale();renderAccountButton();applyGuestShell();if(me.must_change_password||me.state==='password_change_required'){showPassword();return}$('#login').classList.add('hidden');$('#changePassword').classList.add('hidden');$('#app').classList.remove('hidden');revealShell();$('#adminNav').classList.toggle('hidden',me.role!=='admin');$('#adminBottom').classList.toggle('hidden',me.role!=='admin');const queueTask=capabilities.resumable_upload&&!uploads.length?restoreQueue():Promise.resolve();
 // Team tabs must exist before the stored scope is validated, otherwise a
 // shared-folder URL would be discarded as unknown on every reload.
 const teamTask=loadTeamFolders();await Promise.allSettled([queueTask,teamTask]);if(generation!==sessionGeneration)return;restoreRoute();openSyncEnrollmentFromQuery()}catch(e){
  if(generation!==sessionGeneration)return;
  if(['authentication-required','csrf-invalid'].includes(e.code))showLogin();else if(['password-change-required','password_change_required'].includes(e.code))showPassword();else{showLogin();toast(e.message,true)}
 }}
$('#loginForm').addEventListener('submit',async e=>{e.preventDefault();const generation=sessionGeneration;$('#loginError').textContent='';try{const body={username:$('#username').value,password:$('#password').value,remember:!!$('#rememberLogin')?.checked},token=$('#bootstrap').value.trim(),totp=$('#totpCode').value.trim(),recovery=$('#recoveryCode').value.trim();if(token)body.bootstrap_token=token;if(totp)body.totp_code=totp;if(recovery)body.recovery_code=recovery;const d=await json('/api/v2/login',{method:'POST',headers:{'Content-Type':'application/json',...(token?{'X-NAS-Bootstrap-Token':token}:{})},body:JSON.stringify(body),sessionGeneration:generation});if(generation!==sessionGeneration)return;csrf=d.csrf;$('#bootstrap').value='';await boot()}catch(e){if(generation!==sessionGeneration)return;$('#loginError').textContent=e.message+(e.requestId?` (${e.requestId})`:'');if(e.code==='bootstrap-token-required'){$('#bootstrapWrap').classList.remove('hidden');$('#bootstrap').focus()}if(e.code==='two-factor-required'){$('#challengeWrap').classList.remove('hidden');$('#totpCode').focus()}}});
$('#passwordForm').addEventListener('submit',async e=>{e.preventDefault();const generation=sessionGeneration;try{await post('/api/v2/me/password',{current_password:$('#currentPassword').value,new_password:$('#newPassword').value},{sessionGeneration:generation});if(generation!==sessionGeneration)return;toast(t('toast.passwordChanged'));showLogin();$('#password').focus()}catch(e){if(generation===sessionGeneration)$('#passwordError').textContent=e.message+(e.requestId?` (${e.requestId})`:'')}});
function crumbs(){
 const vaultId=vaultFolderId();
 if(vaultId){
  const folder=vaultFolders.find(value=>value.id===vaultId),label=folder?.name||t('vault.title'),subpath=vaultFolderSubpath(),parts=subpath?subpath.split('/'):[];
  let html=`<button data-vault-path="__home">Home</button><span>/</span><button data-vault-path="">${esc(label)}</button>`;
  parts.forEach((part,index)=>{const target=parts.slice(0,index+1).join('/');html+=`<span>/</span><button data-vault-path="${esc(target)}">${esc(part)}</button>`});
  $('#crumbs').innerHTML=html;
  $$('[data-vault-path]').forEach(button=>{const target=button.dataset.vaultPath;button.onclick=()=>{if(target==='__home')return leaveVaultBrowse(false);path=vaultFolderPath(vaultId,target);syncRoute(true);loadFiles()};if(target==='__home')return;button.addEventListener('dragover',event=>{if(!isVaultInternalDrag(event)||!canDropVaultInto(target))return;event.preventDefault();event.dataTransfer.dropEffect='move';button.classList.add('drop-target')});button.addEventListener('dragleave',()=>button.classList.remove('drop-target'));button.addEventListener('drop',event=>{restoreVaultDraggedPaths(event);if(!isVaultInternalDrag(event)||!canDropVaultInto(target))return;event.preventDefault();button.classList.remove('drop-target');void moveVaultDragged(target)})});
  return;
 }
 const p=path?path.split('/'):[];const crumbFolder=teamFolders.find(f=>'team:'+f.id===scope);const rootLabel=crumbFolder?crumbFolder.name:(scope==='home'?'Home':'Shared');$('#crumbs').innerHTML=`<button data-path="">${esc(rootLabel)}</button>`+p.map((x,i)=>`<span>/</span><button data-path="${esc(p.slice(0,i+1).join('/'))}">${esc(x)}</button>`).join('');$$('#crumbs button').forEach(b=>{b.onclick=()=>{path=b.dataset.path;syncRoute(true);loadFiles()};b.addEventListener('dragover',event=>{if(!isInternalDrag(event)||!canDropInto(b.dataset.path))return;event.preventDefault();event.dataTransfer.dropEffect='move';b.classList.add('drop-target')});b.addEventListener('dragleave',()=>b.classList.remove('drop-target'));b.addEventListener('drop',event=>{if(!isInternalDrag(event)||!canDropInto(b.dataset.path))return;event.preventDefault();b.classList.remove('drop-target');moveDragged(b.dataset.path)})})}
function fileIconSvg(kind='file'){
 const attrs='class="file-kind-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"';
 const icons={
  folder:'<path class="icon-folder-back" d="M3.5 9V7.4A1.4 1.4 0 014.9 6h3.6l2.1 2.4h8.5A1.4 1.4 0 0120.5 9.8v1.1"/><path class="icon-folder-front" d="M3.5 10.2h17l-1 7.8a1.7 1.7 0 01-1.7 1.5H6.2A1.7 1.7 0 014.5 18z"/>',
  file:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/>',
  document:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.7 12h6.6M8.7 15h6.6M8.7 18h4.4"/>',
  text:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.6 11.8h6.8M8.6 14.8h6.8M8.6 17.8h5.1"/>',
  pdf:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.5 16.8c1.4-4 2.2-5.4 3-5.4 1.1 0-.2 5.9-2.1 7.2M9.3 16.3c2.1-.5 4.3-.8 6.2-.5M13 13.2c.7 1.3 1.7 2.6 3 3.3"/>',
  image:'<rect x="3.5" y="4.5" width="17" height="15" rx="1.7"/><circle class="icon-dot" cx="8.4" cy="9.5" r="1.4"/><path class="icon-image-land" d="M4.7 17l4.6-4.2 3.4 3 2.7-2.3 3.9 3.5"/>',
  video:'<rect x="3.5" y="5" width="17" height="14" rx="1.7"/><path class="icon-play" d="M10 9l5 3-5 3z"/>',
  audio:'<path class="icon-note" d="M9.3 17V7.2l8-1.7v9.6"/><path d="M9.3 7.2l8-1.7"/><ellipse cx="6.9" cy="17.2" rx="2.4" ry="1.8"/><ellipse cx="14.9" cy="15.3" rx="2.4" ry="1.8"/>',
  archive:'<rect x="4" y="4.5" width="16" height="15" rx="1.5"/><path d="M4 9h16"/><path class="icon-zip" d="M11 4.5h2M11 7h2M11 9.5h2M10.2 13h3.6v3.2h-3.6z"/>',
  code:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-code" d="M10.2 12.1L8 14.3l2.2 2.2M13.8 12.1l2.2 2.2-2.2 2.2"/>'
 };
 return `<svg ${attrs}>${icons[kind]||icons.file}</svg>`;
}
function type(x){
 if(x.directory)return ['folder',fileIconSvg('folder')];
 const kind=kindKey(x),lower=String(x.name||'').toLowerCase(),pdf=x.type==='application/pdf'||lower.endsWith('.pdf');
 if(pdf)return ['pdf document',fileIconSvg('pdf')];
 if(kind==='image')return ['media image',fileIconSvg('image')];
 if(kind==='video')return ['media video',fileIconSvg('video')];
 if(kind==='audio')return ['media audio',fileIconSvg('audio')];
 if(kind==='archive')return ['archive',fileIconSvg('archive')];
 if(kind==='code')return ['code',fileIconSvg('code')];
 if(kind==='text')return ['text document',fileIconSvg('text')];
 if(kind==='document')return ['document',fileIconSvg('document')];
 return ['file',fileIconSvg('file')];
}
// Formats the server can downscale, or lift a frame from, into a cached JPEG.
const THUMB_IMAGE_SUFFIXES=['.jpg','.jpeg','.png','.webp','.gif','.avif','.bmp','.svg','.ico','.heic','.heif','.tif','.tiff'];
const THUMB_VIDEO_SUFFIXES=['.mp4','.mov','.webm','.mkv','.m4v','.avi'];
const THUMB_SUFFIXES=[...THUMB_IMAGE_SUFFIXES,...THUMB_VIDEO_SUFFIXES];
function isVideoName(name){
 const lower=(name||'').toLowerCase();
 return THUMB_VIDEO_SUFFIXES.some(suffix=>lower.endsWith(suffix));
}
// Text is readable without any plugin, so it belongs in the viewer alongside media.
const TEXT_VIEW_SUFFIXES=['.txt','.text','.md','.log','.csv','.json','.yml','.yaml','.xml','.ini','.conf',
                          '.js','.ts','.py','.java','.c','.cc','.cpp','.h','.go','.rs','.rb','.php',
                          '.sh','.css','.html','.htm','.sql','.toml'];
const TEXT_VIEW_MAX=512*1024;
const HWP_VIEW_SUFFIXES=['.hwp','.hwpx'];
// Formats the docrender sidecar turns into a PDF, and the ones it flattens to a JPEG.
const DOC_PDF_SUFFIXES=['.doc','.docx','.odt','.rtf','.dot','.dotx','.wps','.pages',
                        '.xls','.xlsx','.ods','.xlsm','.numbers',
                        '.ppt','.pptx','.odp','.pps','.ppsx','.key'];
const DOC_IMAGE_SUFFIXES=['.psd','.psb','.ai','.eps','.ps','.xps','.ttf','.otf',
                          '.dng','.cr2','.cr3','.nef','.arw','.orf','.rw2','.raf',
                          '.pef','.srw','.dcr','.x3f','.tga','.pcx','.xcf','.dds',
                          '.exr','.hdr','.jp2','.j2k','.tif','.tiff','.heic','.heif'];
const DOC_ARCHIVE_SUFFIXES=['.zip','.7z','.rar','.tar','.gz','.tgz','.bz2','.xz',
                            '.iso','.cab','.lzh','.cbz','.cbr'];
function previewable(x){
 if(x.directory)return false;
 const name=(x.name||'').toLowerCase();
 if(THUMB_SUFFIXES.some(suffix=>name.endsWith(suffix)))return true;
 // Documents, layered images, RAW and text get a rendered cover from the sidecar.
 return capabilities.document_preview&&
        (name.endsWith('.pdf')||DOC_PDF_SUFFIXES.some(suffix=>name.endsWith(suffix))||
         DOC_IMAGE_SUFFIXES.some(suffix=>name.endsWith(suffix))||
         TEXT_VIEW_SUFFIXES.some(suffix=>name.endsWith(suffix)));
}
// The grouping a person actually sees: extension family, not raw MIME type.
const KIND_GROUPS=[['image',/\.(jpe?g|png|gif|webp|avif|bmp|svg|heic|heif|tiff?|jp2|j2k|tga|pcx|ico|dds|exr|hdr)$/i],
                   ['image',/\.(psd|psb|xcf|dng|cr2|cr3|nef|arw|orf|rw2|raf|pef|srw|dcr|x3f)$/i],
                   ['video',/\.(mp4|mov|webm|mkv|m4v|avi|flv|wmv)$/i],
                   ['audio',/\.(mp3|wav|flac|m4a|aac|ogg|opus|wma)$/i],
                   ['document',/\.(pdf|docx?|dotx?|pptx?|ppsx?|xlsx?|xlsm|odt|ods|odp|rtf|hwpx?|wps|pages|numbers|key|ai|eps|ps|xps)$/i],
                   ['text',/\.(txt|md|log|csv|tsv|json|ya?ml|xml|ini|conf)$/i],
                   ['code',/\.(js|ts|py|java|c|cc|cpp|h|go|rs|rb|php|sh|css|html?|sql|toml)$/i],
                   ['archive',/\.(zip|tar|gz|tgz|bz2|xz|7z|rar|iso|cab|lzh|cbz|cbr)$/i]];
function kindKey(entry){
 if(entry.directory)return 'folder';
 const name=(entry.name||'').toLowerCase();
 for(const [key,pattern] of KIND_GROUPS)if(pattern.test(name))return key;
 return 'other';
}
function kindLabel(entry){return t('kind.'+kindKey(entry))}
function sortedItems(){
 const direction=ascending?1:-1;
 const compare=(a,b)=>{
  // Folders always lead, the way a file manager behaves.
  if(a.directory!==b.directory)return a.directory?-1:1;
  if(sortKey==='size'){
   const left=a.directory?-1:a.size,right=b.directory?-1:b.size;
   if(left!==right)return (left-right)*direction;
  }else if(sortKey==='modified'){
   if(a.modified!==b.modified)return (a.modified-b.modified)*direction;
  }else if(sortKey==='kind'){
   const left=kindLabel(a),right=kindLabel(b);
   if(left!==right)return left.localeCompare(right,locale==='ko'?'ko':'en')*direction;
  }
  return a.name.localeCompare(b.name,locale==='ko'?'ko':'en',{numeric:true})*direction;
 };
 return items.slice().sort(compare);
}
const FILE_RENDER_BATCH=100,FILE_INITIAL_RENDER_BATCH=40;
// Secure-folder rows are virtual: their names have to be decrypted in the
// browser before we can place them in a directory. Keep the first paint small
// while that work continues. Ordinary folders keep the larger batch so paging
// remains fast on desktop.
function fileRenderBatchSize(){
 const secure=fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder);
 if(!secure)return fileRenderCount===0?FILE_INITIAL_RENDER_BATCH:FILE_RENDER_BATCH;
 if(fileRenderRows.length<=VAULT_EAGER_RENDER_LIMIT)return Math.max(1,fileRenderRows.length);
 const rowHeight=matchMedia('(max-width:768px)').matches?62:54;
 return Math.max(12,Math.min(40,Math.ceil((window.innerHeight||720)/rowHeight)+6));
}
let lastPicked='',fileRenderRows=[],fileRenderIndex=new Map(),fileRenderCount=0,fileRenderObserver=null,fileRenderScrollHandler=null,fileRenderScrollRoot=null,fileRenderToken=0;
let fileVirtualScrollHandler=null,fileVirtualVisibilityHandler=null,fileVirtualScrollFrame=0,fileVirtualRange={start:-1,end:-1,total:-1},fileVirtualToken=0;
let fileThumbnailObserver=null,mediaGalleryObserver=null;
let fileListCursor='',fileListTotal=0,fileListFolders=0,fileListPaged=false,fileListPageLoading=false,fileListContext=null,fileListSyntheticCount=0;
function syncSelectionUi(){
 const total=fileListPaged?fileListTotal:fileRenderRows.length,chosen=[...selected].reduce((count,path)=>count+(fileRenderIndex.has(path)?1:0),0);
 const master=$('#selectAll');
 if(master){
  master.checked=!!total&&chosen===total;
  master.indeterminate=chosen>0&&chosen<total;
 }
 const actions=$('#selectionActions');
 if(actions)actions.hidden=!chosen;
 if($('#statSelected'))$('#statSelected').textContent=String(chosen);
 if($('#selectionCount'))$('#selectionCount').textContent=t('files.selectedCount',chosen);
}
function fileMeta(x){
 if(x.directory)return x.entries==null?t('item.folder'):t('files.entryCount',x.entries);
 return fmt(x.size);
}
function fileRowHtml(x){
 const [c,i]=type(x),secureItem=!!x.encrypted_vault_item,secureFolder=!!x.encrypted_vault_folder,secureEntry=!!(x.encrypted_vault||secureItem||secureFolder);
 const p4Kind=kindKey(x),isPdf=String(x.name||'').toLowerCase().endsWith('.pdf')||x.type==='application/pdf',p4Mark=secureEntry?'LOCK':x.directory?'F':isPdf?'PDF':p4Kind==='image'?'IMG':p4Kind==='video'?'VID':({archive:'ZIP',audio:'AUD',document:'DOC',text:'TXT',code:'CODE'}[p4Kind]||'FILE');
 const label=x.name,fallback=directImageViewable(x)?` data-thumb-preview="${esc(previewUrl(x))}"`:'';
 const thumb=x.encrypted_vault?`<span class="type folder vault-lock p4-kind-${p4Kind}" data-p4-mark="LOCK" aria-label="${esc(t('vault.locked'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg></span>`
  :secureItem?`<span class="type vault-lock p4-kind-${p4Kind}" data-p4-mark="LOCK" data-vault-list-thumb="${esc(x.vault_item_id)}" aria-label="${esc(t('vault.unlocked'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-lock"></use></svg></span>`
  :secureFolder?`<span class="type folder vault-lock p4-kind-folder" data-p4-mark="LOCK" aria-label="${esc(t('vault.folder'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg></span>`
  :!privacyMode&&previewable(x)?`<span class="type ${c} thumb p4-kind-${p4Kind}${isVideoName(x.name)?' thumb-video':''}" data-p4-mark="${p4Mark}" data-thumb="${esc(x.path)}" data-thumb-revision="${esc(x.revision||x.modified||0)}"${fallback} aria-hidden="true">${i}</span>`
  :`<span class="type ${c} p4-kind-${p4Kind}" data-p4-mark="${p4Mark}" aria-hidden="true">${i}</span>`;
 const select=`<input type="checkbox" aria-label="${esc(t('item.select',label))}" ${selected.has(x.path)?'checked':''}>`,more=`<button class="more icon-button" data-tip="${esc(t('item.menu',label))}" aria-label="${esc(t('item.menu',label))}"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-more"/></svg></button>`;
 return `<article class="file-row" data-path="${esc(x.path)}" data-directory="${x.directory?'1':''}" data-encrypted-vault="${x.encrypted_vault?'1':'0'}" data-encrypted-vault-item="${secureItem?'1':'0'}" data-encrypted-vault-folder="${secureFolder?'1':'0'}" draggable="true">`
  +`${select}<button class="file-name" aria-label="${esc(t('item.open',label))}">${thumb}<span class="file-copy"><b>${esc(label)}</b><small class="file-mobile-meta" title="${esc(dateTime(x.modified))}">${esc(fileMeta(x))} · ${esc(dateShort(x.modified))}</small></span></button>`
  +`<span class="kind">${esc(kindLabel(x))}</span><span class="size">${esc(fileMeta(x))}</span>`
  +`<span class="modified">${esc(dateShort(x.modified))}${x.expires?`<small class="expiry" title="${esc(t('expiry.at',dateTime(x.expires)))}"><span>${esc(t('expiry.in',remainingLabel(x.expires)))}</span><span class="expiry-at">${esc(t('expiry.listAt',dateTime(x.expires)))}</span></small>`:(scope==='shared'&&!x.directory?`<small class="expiry expiry-none">${esc(t('expiry.none'))}</small>`:'')}</span>${more}</article>`;
}
function bindFileRows(nodes){
 for(const row of nodes){
  const x=fileRenderIndex.get(row.dataset.path);if(!x)continue;
  const secureItem=row.dataset.encryptedVaultItem==='1',secureFolder=row.dataset.encryptedVaultFolder==='1',checkbox=row.querySelector('input');
  checkbox.onclick=event=>{
   if(event.shiftKey&&lastPicked&&lastPicked!==x.path){
    const from=fileRenderRows.findIndex(item=>item.path===lastPicked),to=fileRenderRows.findIndex(item=>item.path===x.path);
    if(from>=0&&to>=0){
     const [low,high]=from<to?[from,to]:[to,from];
     for(const item of fileRenderRows.slice(low,high+1))selected.add(item.path);
     event.preventDefault();lastPicked=x.path;
     requestAnimationFrame(()=>{for(const node of $$('.file-row'))node.querySelector('input').checked=selected.has(node.dataset.path);syncSelectionUi()});
     return;
    }
   }
  };
  checkbox.onchange=event=>{event.target.checked?selected.add(x.path):selected.delete(x.path);lastPicked=x.path;syncSelectionUi()};
  row.querySelector('.file-name').onclick=()=>{if(x.encrypted_vault)return openVaultFolder(x);if(secureFolder){path=x.path;syncRoute(true);return loadFiles()}if(secureItem)return openVaultListItem(x);return openItem(x)};
  row.querySelector('.more').onclick=event=>actions(x,event.currentTarget);
  if(secureItem||secureFolder)bindVaultRowDrag(row,x);else if(!x.encrypted_vault)bindRowDrag(row,x);else row.draggable=false;
 }
}
function clearFileRenderObserver(){
 fileRenderObserver?.disconnect();fileRenderObserver=null;
 if(fileRenderScrollHandler){window.removeEventListener('scroll',fileRenderScrollHandler);fileRenderScrollRoot?.removeEventListener('scroll',fileRenderScrollHandler);fileRenderScrollHandler=null;fileRenderScrollRoot=null}
}
function clearFileVirtualizer(){
 if(fileVirtualScrollFrame){clearTimeout(fileVirtualScrollFrame);fileVirtualScrollFrame=0}
 if(fileVirtualScrollHandler){window.removeEventListener('scroll',fileVirtualScrollHandler);window.removeEventListener('resize',fileVirtualScrollHandler);window.visualViewport?.removeEventListener('scroll',fileVirtualScrollHandler);fileVirtualScrollHandler=null}
 if(fileVirtualVisibilityHandler){document.removeEventListener('visibilitychange',fileVirtualVisibilityHandler);fileVirtualVisibilityHandler=null}
 fileVirtualRange={start:-1,end:-1,total:-1};fileVirtualToken=0;
}
function secureFileVirtualMode(){
 return !!vaultBrowsePath()&&!gallery&&!grid&&fileRenderRows.length>VAULT_EAGER_RENDER_LIMIT&&(fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder)||secureBrowseScanPending());
}
function secureFileRowHeight(){
 const root=document.documentElement,mobile=matchMedia('(max-width:768px)').matches,density=root.dataset.density||'cozy';
 if(root.dataset.customTheme==='persona4'){
  const icon=({compact:28,cozy:34,roomy:48}[density]||34),rowMinimum=icon+28,content=Math.max(40,icon+12);
  return Math.max(rowMinimum,content+20+1);
 }
 return mobile?({compact:48,cozy:60,roomy:80}[density]||60):({compact:48,cozy:62,roomy:96}[density]||62);
}
function secureFileVirtualWindow(token,force=false){
 if(token!==fileRenderToken||!secureFileVirtualMode())return;
 const host=$('#fileList');if(!host)return;
 host.classList.add('file-list-virtual');
 const total=fileRenderRows.length,rowHeight=secureFileRowHeight(),scrollY=window.scrollY||document.documentElement.scrollTop||0;
 const hostTop=host.getBoundingClientRect().top+scrollY,viewportHeight=window.innerHeight||720;
 const viewportTop=Math.max(0,scrollY-hostTop),overscan=Math.max(6,Math.ceil(viewportHeight/rowHeight));
 let start=Math.max(0,Math.floor(viewportTop/rowHeight)-overscan),end=Math.min(total,Math.ceil((viewportTop+viewportHeight)/rowHeight)+overscan);
 if(total&&!end)end=Math.min(total,Math.max(1,start+1));
 const sameRange=fileVirtualToken===token&&fileVirtualRange.start===start&&fileVirtualRange.end===end&&fileVirtualRange.total===total;
 if(!force&&sameRange)return;
 if(draggedVaultPaths.length)return;
 // Rows already on screen are reused by path. A secure folder republishes its
 // listing while encrypted names are still being decrypted, and a freshly
 // discovered item sorts into the middle of the list, so comparing positions
 // was not enough: a plain rebuild threw away rows the user was already
 // reading and dropped the thumbnails decrypted for them. Matching on row
 // identity keeps every surviving row, and its picture, untouched.
 const spacers=host.querySelectorAll(':scope>.file-virtual-spacer');
 const wanted=fileRenderRows.slice(start,end);
 if(fileVirtualToken===token&&spacers.length===2){
  const existing=new Map();
  for(const node of host.querySelectorAll(':scope>.file-row'))if(!existing.has(node.dataset.path))existing.set(node.dataset.path,node);
  const missing=wanted.filter(row=>!existing.has(row.path));
  let fresh=[];
  if(missing.length){
   const template=document.createElement('template');template.innerHTML=missing.map(fileRowHtml).join('');
   fresh=[...template.content.querySelectorAll('.file-row')];
   for(const node of fresh)existing.set(node.dataset.path,node);
  }
  const ordered=wanted.map(row=>existing.get(row.path));
  if(ordered.every(Boolean)){
   clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
   spacers[0].style.height=`${start*rowHeight}px`;
   spacers[1].style.height=`${Math.max(0,total-end)*rowHeight}px`;
   host.replaceChildren(spacers[0],...ordered,spacers[1]);
   fileVirtualRange={start,end,total};fileRenderCount=total;
   if(fresh.length){bindFileRows(fresh);loadThumbnails()}
   syncSelectionUi();remountVaultThumbnails();loadVaultListThumbnails();
   armFileRenderSentinel(token);
   return;
  }
 }
 clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
 const fragment=document.createDocumentFragment(),top=document.createElement('div'),bottom=document.createElement('div');
 top.className='file-virtual-spacer';top.setAttribute('aria-hidden','true');top.style.height=`${start*rowHeight}px`;
 bottom.className='file-virtual-spacer';bottom.setAttribute('aria-hidden','true');bottom.style.height=`${Math.max(0,total-end)*rowHeight}px`;
 fragment.append(top);
 if(wanted.length){const template=document.createElement('template');template.innerHTML=wanted.map(fileRowHtml).join('');fragment.append(template.content)}
 fragment.append(bottom);host.replaceChildren(fragment);
 fileVirtualRange={start,end,total};fileVirtualToken=token;fileRenderCount=total;
 const nodes=[...host.querySelectorAll('.file-row')];bindFileRows(nodes);syncSelectionUi();remountVaultThumbnails();loadThumbnails();loadVaultListThumbnails();
 armFileRenderSentinel(token);
 if(!fileVirtualScrollHandler){
  const schedule=()=>{
   if(fileVirtualScrollFrame||fileVirtualToken!==token)return;
   // A backgrounded Android WebView may throttle requestAnimationFrame until
   // the page is visible again. A short timer must still release the scroll
   // range so the next visible frame cannot remain stuck on the old window.
   fileVirtualScrollFrame=setTimeout(()=>{fileVirtualScrollFrame=0;secureFileVirtualWindow(token)},16);
  };
  fileVirtualScrollHandler=schedule;fileVirtualToken=token;
  window.addEventListener('scroll',schedule,{passive:true});window.addEventListener('resize',schedule,{passive:true});window.visualViewport?.addEventListener('scroll',schedule,{passive:true});
  const wake=()=>{if(document.visibilityState!=='visible')return;if(fileVirtualScrollFrame){clearTimeout(fileVirtualScrollFrame);fileVirtualScrollFrame=0}secureFileVirtualWindow(token,true)};
  fileVirtualVisibilityHandler=wake;document.addEventListener('visibilitychange',wake);
 }
}
function armFileRenderSentinel(token){
 const secureMore=secureBrowseScanPending();
 if(token!==fileRenderToken||fileRenderObserver||fileRenderScrollHandler||(!fileListCursor&&fileRenderCount>=fileRenderRows.length&&!secureMore))return;
 const host=$('#fileList');if(!host)return;host.querySelector('.file-render-sentinel')?.remove();
 const sentinel=document.createElement('div');sentinel.className='file-render-sentinel';sentinel.setAttribute('aria-hidden','true');host.append(sentinel);
 const append=async()=>{
  if(token!==fileRenderToken){clearFileRenderObserver();sentinel.remove();return}
  clearFileRenderObserver();sentinel.remove();
  if(token!==fileRenderToken)return;
  if(fileRenderCount<fileRenderRows.length)appendFileRenderBatch(token);
  else if(fileListCursor){await loadNextFilePage(token,false);if(token===fileRenderToken)appendFileRenderBatch(token)}
  else if(secureBrowseScanPending())requestVaultBrowseMore();
 };
 if(typeof IntersectionObserver==='function'){
  fileRenderObserver=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))void append()},{rootMargin:(fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder)?'96px 0px':'1200px 0px')});
  fileRenderObserver.observe(sentinel);
 }else{
  // Older Android WebViews can lack IntersectionObserver. Use the sentinel's
  // viewport position so paging and secure-folder continuation still work.
  const check=()=>{if(token!==fileRenderToken){clearFileRenderObserver();return}const rect=sentinel.getBoundingClientRect();if(rect.top<=(window.innerHeight||720)+1200)void append()};
  fileRenderScrollHandler=check;fileRenderScrollRoot=host;window.addEventListener('scroll',check,{passive:true});host.addEventListener('scroll',check,{passive:true});requestAnimationFrame(check);
 }
}
function appendFileRenderBatch(token){
 if(token!==fileRenderToken)return;
 if(secureFileVirtualMode()){fileRenderCount=fileRenderRows.length;secureFileVirtualWindow(token,true);return}
 const host=$('#fileList');if(!host)return;
 clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
 const batch=fileRenderRows.slice(fileRenderCount,fileRenderCount+fileRenderBatchSize());
 if(batch.length){
  const template=document.createElement('template');template.innerHTML=batch.map(fileRowHtml).join('');
  const nodes=[...template.content.querySelectorAll('.file-row')];host.append(template.content);fileRenderCount+=batch.length;bindFileRows(nodes);
  syncSelectionUi();remountVaultThumbnails();loadThumbnails();loadVaultListThumbnails();
 }
 armFileRenderSentinel(token);
}
// A streaming secure folder republishes its rows while the encrypted index is
// still being scanned. Rebuilding everything each time is what made the list
// flicker on first open and what kept restarting thumbnail work, so growth of
// the same listing is handled as an update rather than a fresh render.
function listSignature(){
 return [scope,path,gallery?'g':grid?'r':'l',sortKey,ascending?'a':'d',vaultFolderId()||''].join('\u0000');
}
function renderFiles(){
 // Keep the live drag source mounted during metadata scan updates.
 if(draggedVaultPaths.length&&vaultKey&&vaultDragBrowsePath===path){vaultDragRenderPending=true;return}
 const signature=listSignature(),incremental=signature===renderedListSignature&&secureFileVirtualMode();
 renderedListSignature=signature;
 clearVaultGalleryVirtualizer();
 ensureVaultHomeButton();crumbs();applyScopeAccess();
 if(incremental)clearFileRenderObserver();
 else{
  clearFileRenderObserver();clearFileVirtualizer();fileRenderToken++;
  fileThumbnailObserver?.disconnect();fileThumbnailObserver=null;
  mediaGalleryObserver?.disconnect();mediaGalleryObserver=null;
  vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;
 }
 const rows=fileListPaged?items.slice():sortedItems(),token=fileRenderToken;fileRenderRows=rows;fileRenderIndex=new Map(rows.map(item=>[item.path,item]));fileRenderCount=0;
 const total=fileListPaged?fileListTotal:rows.length,folders=fileListPaged?fileListFolders:rows.filter(x=>x.directory).length;
 const scanning=vaultBrowseProgress.active&&path===vaultFolderPath(vaultBrowseProgress.folderId,vaultBrowseProgress.subpath);
 $('#count').textContent=scanning?vaultBrowseProgressLabel(vaultBrowseProgress.done,vaultBrowseProgress.total):t('count.items',total);if($('#statItems'))$('#statItems').textContent=String(total);if($('#statFolders'))$('#statFolders').textContent=String(folders);
 $('#empty').classList.toggle('hidden',!!total);if($('#listHeader'))$('#listHeader').hidden=!total||gallery;
 const readOnlyScope=scopeAccess()==='read',emptyBody=$('#empty')?.querySelector('p'),emptyActions=$('#emptyActions'),emptyUpload=$('#emptyUpload'),emptyFolder=$('#emptyNewFolderAction');
 if(emptyBody){emptyBody.dataset.i18n=readOnlyScope?'files.emptyReadOnly':'files.emptyBody';emptyBody.textContent=t(emptyBody.dataset.i18n)}
 if(emptyActions)emptyActions.hidden=readOnlyScope;
 if(emptyUpload)emptyUpload.hidden=readOnlyScope||!capabilities.resumable_upload;
 if(emptyFolder)emptyFolder.hidden=readOnlyScope;
 if(!incremental){$('#fileList').classList.remove('file-list-virtual');$('#fileList').replaceChildren()}
 if(rows.length||fileListCursor||secureBrowseScanPending())appendFileRenderBatch(token);else syncSelectionUi();
 syncSort();if(!$('#viewer').classList.contains('hidden'))renderViewer();syncVaultHomeAction();
}
// How long a shared upload has left before the sweeper removes it.
function remainingLabel(expires){
 const left=Math.max(0,expires-Math.floor(Date.now()/1000));
 if(left<60)return t('duration.minutes',1);
 if(left<3600)return t('duration.minutes',Math.round(left/60));
 const hours=left/3600;
 return t('duration.hours',hours<10?Math.round(hours*10)/10:Math.round(hours));
}
function dateShort(seconds){
 if(!seconds)return '—';
 const when=new Date(seconds*1000),now=new Date();
 const sameYear=when.getFullYear()===now.getFullYear();
 return when.toLocaleDateString(locale==='ko'?'ko-KR':'en-US',
  sameYear?{month:'short',day:'numeric'}:{year:'numeric',month:'short',day:'numeric'});
}
// Thumbnails come straight from the file itself. The browser scales it, so a
// photo shows up as soon as the row renders, with no worker in the loop.
function loadThumbnails(){
 const cells=$$('[data-thumb]');
 if(!cells.length)return;
 const generation=sessionGeneration;
 const loadCell=cell=>{
  if(!cell||cell.dataset.thumbLoaded)return;
  fileThumbnailObserver?.unobserve(cell);cell.dataset.thumbLoaded='1';
  const image=new Image();image.alt='';image.decoding='async';
  image.onload=()=>{if(generation!==sessionGeneration||!cell.isConnected)return;cell.classList.add('has-thumb');cell.replaceChildren(image)};
  let fallbackTried=false;image.onerror=()=>{const fallback=cell.dataset.thumbPreview;if(fallback&&!fallbackTried){fallbackTried=true;image.src=fallback;return}delete cell.dataset.thumbLoaded};
  image.src=`/api/v2/files/thumbnail?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(cell.dataset.thumb)}&v=${encodeURIComponent(cell.dataset.thumbRevision||0)}`;
 };
 if(typeof IntersectionObserver==='function'){
  if(!fileThumbnailObserver)fileThumbnailObserver=new IntersectionObserver(entries=>{for(const entry of entries)if(entry.isIntersecting)loadCell(entry.target)},{rootMargin:'600px 0px'});
  for(const cell of cells){if(cell.dataset.thumbObserved)continue;cell.dataset.thumbObserved='1';fileThumbnailObserver.observe(cell)}
 }else{
  // Keep the fallback bounded; loading a small first batch is preferable to
  // freezing an old WebView while it creates every thumbnail at once.
  cells.slice(0,24).forEach(loadCell);
 }
}
function exactDto(data,fields){const keys=['request_id','v',...fields];return !!data&&data.v===1&&typeof data.request_id==='string'&&data.request_id.length>0&&Object.keys(data).length===keys.length&&keys.every(key=>Object.hasOwn(data,key))}
function exactEnvelope(data,fields){const keys=['request_id',...fields];return !!data&&typeof data.request_id==='string'&&data.request_id.length>0&&Object.keys(data).length===keys.length&&keys.every(key=>Object.hasOwn(data,key))}
function routeUrl(value,pattern){try{const url=new URL(value,location.origin);return url.origin===location.origin&&pattern.test(url.pathname)&&!url.search&&!url.hash?url.pathname:''}catch{return ''}}
async function fileDownloadUrl(fileScope,filePath){if(me&&!me.guest)return `/api/v2/files/download?${new URLSearchParams({scope:fileScope,path:filePath})}`;const d=await post('/api/v2/files/download-ticket',{v:1,scope:fileScope,path:filePath});if(!exactDto(d,['url','expires'])||!Number.isSafeInteger(d.expires)||d.expires<=Math.floor(Date.now()/1000))throw Error(t('error.badResponse',t('menu.download')));const url=routeUrl(d.url,/^\/d\/d2\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/);if(!url)throw Error(t('error.badResponse',t('menu.download')));return url}
async function startFileDownload(fileScope,filePath,fileName=''){const generation=sessionGeneration,owner=me?.id;const url=await fileDownloadUrl(fileScope,filePath);if(generation!==sessionGeneration||owner!==me?.id)throw new DOMException(t('error.authentication-required'),'AbortError');const link=document.createElement('a');link.href=url;if(fileName)link.download=fileName;link.rel='noopener';document.body.append(link);link.click();link.remove()}
function mediaResult(data,id=''){const state=data?.state;if(state==='failed'){if(!exactDto(data,['state','error'])||typeof data.error!=='string'||!data.error)throw Error(t('preview.badFailure'));return data}const fields=state==='succeeded'?['state','derivative_id','artifact_url']:['state','derivative_id'];if(!['queued','running','cancelled','succeeded'].includes(state)||!exactDto(data,fields)||typeof data.derivative_id!=='string'||!data.derivative_id||(id&&data.derivative_id!==id))throw Error(t('preview.badResponse'));if(state==='succeeded'&&!routeUrl(data.artifact_url,/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}\/artifact$/))throw Error(t('preview.badUrl'));return data}
async function derivativeUrl(mediaPath,preset){const created=await post('/api/v2/media/derivatives',{v:1,scope,path:mediaPath,preset});if(!exactDto(created,['state','derivative_id','poll_url'])||created.state!=='queued'||typeof created.derivative_id!=='string'||!created.derivative_id)throw Error(t('preview.badCreate'));const poll=routeUrl(created.poll_url,/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}$/);if(!poll||!poll.endsWith(`/${created.derivative_id}`))throw Error(t('preview.badPoll'));for(let attempt=0;attempt<30;attempt++){const status=await json(poll);if(status?.state==='succeeded')return mediaResult(status,created.derivative_id).artifact_url;if(status?.state==='failed')throw Error(mediaResult(status).error);const result=mediaResult(status,created.derivative_id);if(result.state==='cancelled')throw Error(t('preview.cancelled'));await new Promise(resolve=>setTimeout(resolve,1000))}throw Error(t('preview.timeout'));}
async function loadGallery(){
 const generation=sessionGeneration;mediaGalleryObserver?.disconnect();mediaGalleryObserver=null;$('#count').textContent=t('gallery.loading');
 try{
  const d=await json(`/api/v2/media/gallery?scope=${encodeURIComponent(scope)}&limit=100`,{sessionGeneration:generation});
  if(!exactDto(d,['items','next_cursor'])||!Array.isArray(d.items)||!(d.next_cursor===null||typeof d.next_cursor==='string'))throw Error(t('error.badResponse',t('tip.gallery')));
  const rows=d.items;if(!rows.every(x=>x&&Object.keys(x).length===7&&['id','path','kind','size','modified','created','url'].every(key=>Object.hasOwn(x,key))&&typeof x.path==='string'&&routeUrl(x.url,/^\/api\/v2\/media\/assets\/[a-f0-9]{64}$/)))throw Error(t('error.badResponse',t('tip.gallery')));
  if(generation!==sessionGeneration||!gallery)return;
  $('#count').textContent=t('gallery.count',rows.length);$('#empty').classList.toggle('hidden',!!rows.length);$('#fileList').className='file-list media-gallery';
  $('#fileList').innerHTML=rows.map(x=>`<button class="media-card" data-media-path="${esc(x.path)}" data-media-kind="${esc(x.kind)}" aria-label="${esc(t('item.open',x.path.split('/').pop()))}"><span class="media-loading" role="status" aria-label="${esc(t('gallery.preparing'))}"></span></button>`).join('');
  const cards=$$('[data-media-path]');
  const loadCard=card=>{
   if(!card||card.dataset.mediaLoaded||generation!==sessionGeneration||!gallery)return;
   card.dataset.mediaLoaded='1';const source=card.dataset.mediaPath,name=source.split('/').pop();
   derivativeUrl(source,'thumbnail').then(url=>{if(generation!==sessionGeneration||!gallery||!card.isConnected)return;const loading=card.querySelector('.media-loading');if(loading)loading.outerHTML=`<img loading="eager" decoding="async" alt="" src="${esc(url)}">`}).catch(()=>{if(generation!==sessionGeneration||!card.isConnected)return;const loading=card.querySelector('.media-loading');if(loading){loading.className='media-error';loading.textContent=t('gallery.previewFailed')}});
  };
  const openCard=async card=>{const source=card.dataset.mediaPath,name=source.split('/').pop();try{const url=await derivativeUrl(source,'preview');modal(`<h2 id="modalTitle">${esc(name)}</h2><img class="preview-media" alt="${esc(name)} 미리보기" src="${esc(url)}"><div class="modal-actions"><button id="previewDownload">${esc(t('menu.download'))}</button></div>`);$('#previewDownload').onclick=async()=>{try{await startFileDownload(scope,source,name)}catch(e){toast(e.message,true)}}}catch(e){toast(t('preview.loadFailed',e.message),true)}};
  for(const card of cards)card.onclick=()=>openCard(card);
  if(typeof IntersectionObserver==='function'){
   const observer=new IntersectionObserver(entries=>{for(const entry of entries){if(!entry.isIntersecting)continue;observer.unobserve(entry.target);loadCard(entry.target)}},{rootMargin:'600px 0px',threshold:.01});
   mediaGalleryObserver=observer;for(const card of cards)observer.observe(card);
  }else cards.slice(0,24).forEach(loadCard);
 }catch(e){$('#listError').textContent=t('gallery.loadFailed',e.message);$('#listError').classList.remove('hidden')}
}
function vaultGalleryMetrics(host){
 const style=getComputedStyle(host),paddingLeft=Number.parseFloat(style.paddingLeft)||0,paddingRight=Number.parseFloat(style.paddingRight)||0;
 const width=Math.max(1,host.clientWidth-paddingLeft-paddingRight),gap=Math.max(0,Number.parseFloat(style.columnGap||style.gap)||6),narrow=matchMedia('(max-width:600px)').matches;
 const columns=narrow&&width>=240?2:Math.max(1,Math.floor((width+gap)/(240+gap))),cardWidth=Math.max(1,(width-gap*(columns-1))/columns),cardHeight=Math.ceil(cardWidth);
 return {width,gap,columns,cardWidth,cardHeight,rowHeight:cardHeight+gap,paddingTop:Number.parseFloat(style.paddingTop)||0};
}
function vaultGalleryCardHtml(entry){
 return `<button class="media-card" draggable="true" data-vault-gallery="${esc(entry.vault_item_id)}" aria-label="${esc(t('item.open',entry.name))}"><span class="media-loading" data-vault-gallery-thumb="${esc(entry.vault_item_id)}" role="status" aria-label="${esc(t('gallery.preparing'))}"></span></button>`;
}
function renderVaultGalleryWindow(state,force=false){
 const host=$('#fileList');if(!host||vaultGalleryVirtualState!==state||!gallery||draggedVaultPaths.length)return;
 const total=state.rows.length;if(!total){host.replaceChildren();if(secureBrowseScanPending())requestVaultBrowseMore();return}
 const metrics=vaultGalleryMetrics(host),totalRows=Math.ceil(total/metrics.columns),scrollY=window.scrollY||document.documentElement.scrollTop||0;
 const contentTop=host.getBoundingClientRect().top+scrollY+metrics.paddingTop,viewportTop=Math.max(0,scrollY-contentTop),viewportHeight=window.innerHeight||720;
 const overscan=Math.max(2,Math.ceil(viewportHeight/metrics.rowHeight)+2),startRow=Math.max(0,Math.floor(viewportTop/metrics.rowHeight)-overscan),endRow=Math.min(totalRows,Math.ceil((viewportTop+viewportHeight)/metrics.rowHeight)+overscan);
 const start=Math.min(total,startRow*metrics.columns),end=Math.min(total,Math.max(start+1,endRow*metrics.columns));
 const same=!force&&state.range?.start===start&&state.range?.end===end&&state.range?.total===total&&state.range?.columns===metrics.columns&&state.range?.width===metrics.width;
 if(same)return;
 const track=document.createElement('div');track.className='media-gallery-track';track.style.height=`${Math.max(0,totalRows*metrics.rowHeight-metrics.gap)}px`;
 const fragment=document.createDocumentFragment(),template=document.createElement('template');template.innerHTML=state.rows.slice(start,end).map(vaultGalleryCardHtml).join('');
 const cards=[...template.content.querySelectorAll('.media-card')];cards.forEach((card,index)=>{
  const absolute=start+index,row=Math.floor(absolute/metrics.columns),column=absolute%metrics.columns;
  card.style.left=`${Math.round(column*(metrics.cardWidth+metrics.gap))}px`;card.style.top=`${Math.round(row*metrics.rowHeight)}px`;card.style.width=`${Math.floor(metrics.cardWidth)}px`;card.style.height=`${metrics.cardHeight}px`;
  const entry=state.rows[absolute];card.onclick=()=>openVaultListItem(entry);bindVaultRowDrag(card,entry);fragment.append(card);
 });
 track.append(fragment);host.classList.add('media-gallery-virtual');host.replaceChildren(track);
 // Every card in the window was just built from markup, so any thumbnail this
 // session already decrypted has to be put back. Without this the new nodes
 // keep their "preparing" placeholder forever, because the observer below
 // treats a cached item as done and never schedules it again.
 remountVaultThumbnails();
 state.range={start,end,total,columns:metrics.columns,width:metrics.width};
 const jobs=state.rows.slice(start,end).map(entry=>({entry,item:state.itemMap.get(entry.vault_item_id),meta:vaultNames.get(entry.vault_item_id)})).filter(value=>value.item&&value.meta&&
  (value.item.thumbnail||vaultThumbnailCanRetry(value.item,value.meta)));
 observeVaultThumbnailJobs(jobs.map(value=>({item:value.item,meta:value.meta})),{root:null,allowBackfill:!vaultUploadPending(state.activeVaultId),activeKey:state.activeKey,activeVaultId:state.activeVaultId,onLoaded:job=>{
  if(sessionGeneration!==state.generation||vaultKey!==state.activeKey||!gallery)return;
  const hostNode=[...host.querySelectorAll('[data-vault-gallery-thumb]')].find(node=>node.dataset.vaultGalleryThumb===job.item.id);
  if(!hostNode)return;
  if(!job.loaded&&hostNode.tagName!=='IMG'){hostNode.className='media-error';hostNode.textContent=t('gallery.previewFailed')}
 }});
 if(end>=total&&secureBrowseScanPending())requestVaultBrowseMore();
 if(!state.scrollHandler){
  const schedule=()=>{if(state.frame||vaultGalleryVirtualState!==state)return;state.frame=setTimeout(()=>{state.frame=0;renderVaultGalleryWindow(state)},16)};
  state.scrollHandler=schedule;window.addEventListener('scroll',schedule,{passive:true});window.addEventListener('resize',schedule,{passive:true});window.visualViewport?.addEventListener('scroll',schedule,{passive:true});
  const wake=()=>{if(document.visibilityState!=='visible'||vaultGalleryVirtualState!==state)return;if(state.frame){clearTimeout(state.frame);state.frame=0}renderVaultGalleryWindow(state,true)};
  state.visibilityHandler=wake;document.addEventListener('visibilitychange',wake);
 }
}
async function loadVaultGallery(){
 const generation=sessionGeneration,activeKey=vaultKey,rows=items.filter(entry=>entry.encrypted_vault_item&&['image','video'].includes(mediaKind(entry)));
 clearFileRenderObserver();clearFileVirtualizer();fileThumbnailObserver?.disconnect();fileThumbnailObserver=null;mediaGalleryObserver?.disconnect();mediaGalleryObserver=null;
 clearVaultGalleryUrls();$('#count').textContent=t('gallery.count',rows.length);$('#empty').classList.toggle('hidden',!!rows.length||secureBrowseScanPending());$('#fileList').className='file-list media-gallery';
 const state={generation,activeKey,activeVaultId:vaultMeta?.id||'',rows,itemMap:new Map((vaultMeta?.items||[]).map(item=>[item.id,item])),range:null,scrollHandler:null,visibilityHandler:null,frame:0};vaultGalleryVirtualState=state;renderVaultGalleryWindow(state,true);
}
const serverLoadGallery=loadGallery;
loadGallery=function(){return vaultBrowsePath()?loadVaultGallery():serverLoadGallery()};
async function vaultBrowseItems(folder,subpath='',onRows=null,onProgress=null){
 cancelVaultBrowse();
 const activeKey=vaultKey;
 // The encrypted metadata index can be large. Let the first viewport scan run
 // immediately and restore the cache in parallel; restored names are reused by
 // the workers below as soon as they become available.
 const cacheRestore=vaultMetadataRestorePending;
 if(cacheRestore&&!vaultMetadataCacheRecords.size){
  // A short warm-up avoids decrypting the same first-page names individually
  // when a local encrypted index is already available, while still guaranteeing
  // that a slow/large cache can never block the first viewport indefinitely.
  await Promise.race([cacheRestore,new Promise(resolve=>setTimeout(resolve,50))]);
 }
 if(vaultKey!==activeKey)return [];
 const activeVaultId=folder?.id,prefix=vaultLogicalPath(subpath),prefixParts=prefix?prefix.split('/'):[],directories=new Map(),rows=[];
 const source=[],sourceIds=new Set();let sourceCursor=0,scanned=0,lastProgress=0,lastProgressAt=0,lastEmit=0,pendingEmit=0,hasEmitted=false,pageLoad=null;
 const rowHeight=matchMedia('(max-width:768px)').matches?62:54;
 const firstPaintTarget=Math.max(8,Math.min(16,Math.ceil((window.innerHeight||720)/rowHeight)+2));
 const browseBatchSize=()=>Math.max(16,Math.min(64,Math.ceil((window.innerHeight||720)/rowHeight)+8));
 const firstPaintScanLimit=firstPaintTarget+8,firstPaintAt=performance.now();
 // Resolve the complete encrypted index after unlock. The previous viewport
 // gate resumed only when a bottom sentinel became visible, so the list grew
 // underneath an active scroll and appeared to jump back. A bounded worker pool
 // still limits crypto work, but scrolling is no longer a data-loading trigger.
 let paused=false,cancelled=false,gatePromise=null,gateResolve=null,pauseAt=Number.POSITIVE_INFINITY;
 const demand={activeVaultId,subpath,paused:false,requestMore:()=>{
  if(cancelled||!paused)return false;
  pauseAt=Math.max(firstPaintTarget,directRowCount()+browseBatchSize());paused=false;demand.paused=false;
  const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.();return true;
 },complete:()=>{
  if(cancelled)return false;
  pauseAt=Number.POSITIVE_INFINITY;
  if(paused){paused=false;demand.paused=false;const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.()}
  return true;
 },cancel:()=>{
  cancelled=true;paused=false;demand.paused=false;
  const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.();
 }};
 vaultBrowseDemand=demand;
 const addSourceItems=items=>{for(const item of items||[]){if(!item?.id||sourceIds.has(item.id))continue;sourceIds.add(item.id);source.push(item)}};
 addSourceItems(folder?.items||[]);
 const pageState=vaultPageStates.get(activeVaultId);let nextCursor=pageState?.nextCursor||'';const totalItems=Math.max(Number(folder?.item_count)||0,source.length);
 const loadNextPage=async()=>{
  if(!nextCursor)return false;
  if(!pageLoad){const cursor=nextCursor;pageLoad=(async()=>{const page=await fetchVaultListingPage(activeVaultId,cursor,VAULT_PAGE_LIMIT);if(vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return false;addSourceItems(page.folder.items);nextCursor=String(page.data.next_cursor||'');const state=vaultPageStates.get(activeVaultId);if(state){state.nextCursor=nextCursor;state.total=Number(page.data.item_count)||state.total;state.loaded=source.length}folder.items=source.slice();folder.item_count=Number(page.data.item_count)||folder.item_count;return source.length>0})().finally(()=>{pageLoad=null})}
  return pageLoad;
 };
 let scannedTotal=Math.max(totalItems,source.length);
 const directRowCount=()=>directories.size+rows.length;
 const pauseScan=()=>{
  if(paused||cancelled)return;
  paused=true;demand.paused=true;gatePromise=new Promise(resolve=>{gateResolve=resolve});
  // Persist the metadata already decrypted for the first viewport. The cache
  // is itself encrypted with the vault key, so a later visit can reuse this
  // work without exposing filenames to localStorage. A partial record is
  // deliberately allowed; the server page fingerprint still decides whether
  // each cached item is usable.
  scheduleVaultMetadataCacheSave(folder,activeKey,false);
  emit(true);
 };
 const waitForDemand=async()=>{
  while(paused&&!cancelled){const pending=gatePromise;if(pending)await pending;else await Promise.resolve()}
 };
 const reportProgress=(force=false)=>{if(!onProgress)return;const now=performance.now();if(!force&&scanned<scannedTotal&&scanned-lastProgress<24&&now-lastProgressAt<100)return;lastProgress=scanned;lastProgressAt=now;onProgress(scanned,scannedTotal)};
 const snapshot=()=>[...directories.values(),...rows];
 const emit=(force=false)=>{
  if(!onRows||!pendingEmit&&!force)return;
  const now=performance.now();
  // Metadata is encrypted, so the browser must inspect items to discover the
  // current folder. Stop after a viewport-sized batch instead of eagerly
  // decrypting every page; the file-list sentinel resumes this scan on demand.
  if(!force&&!hasEmitted&&(pendingEmit<firstPaintTarget&&scanned<firstPaintScanLimit&&now-firstPaintAt<150))return;
  if(!force&&hasEmitted&&pendingEmit<96&&now-lastEmit<120)return;
  pendingEmit=0;lastEmit=now;hasEmitted=true;onRows(snapshot());
 };
 const add=(item,meta)=>{
  const logical=vaultLogicalPath(meta?.name||t('label.unknown')),parts=logical?logical.split('/'):[],modified=vaultTimestamp(meta?.modified||item.modified||item.created),samePrefix=prefixParts.every((part,index)=>parts[index]===part);
  if(!samePrefix||parts.length<=prefixParts.length)return;
  const rest=parts.slice(prefixParts.length);
  if(rest.length>1){
   const name=rest[0],key=[...prefixParts,name].join('/'),current=directories.get(key);
   directories.set(key,{name,path:vaultFolderPath(folder.id,key),directory:true,size:0,modified:Math.max(current?.modified||0,modified),entries:(current?.entries||0)+1,encrypted_vault_folder:true,vault_id:folder.id});
  }else rows.push({name:parts[parts.length-1]||t('label.unknown'),path:vaultItemPath(folder.id,item.id),directory:false,
   size:Number(item.plaintext_size)||0,modified,
   revision:`vault-item-${item.id}-${modified}`,type:vaultMimeType(meta?.name||'',meta?.type||''),tags:meta?.tags||[],favorite:!!meta?.favorite,
   encrypted_vault_item:true,vault_id:folder.id,vault_item_id:item.id,thumbnail:!!item.thumbnail});
  pendingEmit++;emit();if(!paused&&directRowCount()>=pauseAt)pauseScan();
 };
 const worker=async()=>{
  for(;;){
   await waitForDemand();
   if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return;
   if(sourceCursor>=source.length){const loaded=await loadNextPage();if(!loaded)return;scannedTotal=Math.max(scannedTotal,Number(folder.item_count)||source.length);if(sourceCursor>=source.length)continue}
   const item=source[sourceCursor++];if(!item)continue;
   scanned++;reportProgress();
   if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return;
   let meta=vaultNames.get(item.id)||null;
   if(!meta){const cached=vaultMetadataCacheRecords.get(item.id);if(cached?.fingerprint===vaultMetadataItemFingerprint(item)){meta=cached.value;vaultNames.set(item.id,meta)}}
   if(!meta){try{meta=await vaultItemMetadata(item);if(typeof meta.name==='string')vaultNames.set(item.id,meta)}catch{}}
   add(item,meta);
  }
 };
 const metadataParallel=matchMedia('(max-width:768px)').matches?6:12;
 try{
  await Promise.all(Array.from({length:Math.min(metadataParallel,Math.max(1,source.length))},()=>worker()));
  reportProgress(true);
  if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return [];
  emit(true);
  cancelVaultMetadataCacheSaves(activeVaultId);
  void persistVaultMetadataCache(folder,activeKey,!nextCursor).catch(()=>{});
  return snapshot();
 }finally{if(vaultBrowseDemand===demand)vaultBrowseDemand=null}
}
async function loadNextFilePage(token,render=true){
 if(!fileListCursor||fileListPageLoading||!fileListContext||token!==fileRenderToken)return;
 const context=fileListContext,cursor=fileListCursor;fileListPageLoading=true;
 try{
  const d=await json(`/api/v2/files/list?scope=${encodeURIComponent(context.scope)}&path=${encodeURIComponent(context.path)}&paged=1&limit=${FILE_RENDER_BATCH}&sort=${encodeURIComponent(context.sort||'name')}&ascending=${context.ascending===false?'0':'1'}&cursor=${encodeURIComponent(cursor)}`,{signal:listAbort?.signal,sessionGeneration:context.generation});
  if(context.generation!==sessionGeneration||context.request!==listGeneration||context.scope!==scope||context.path!==path||token!==fileRenderToken)return;
  const added=Array.isArray(d.items)?d.items:[];items.push(...added);fileListCursor=typeof d.next_cursor==='string'?d.next_cursor:'';
  fileListTotal=Math.max(items.length,(Number(d.total)||0)+fileListSyntheticCount);fileListFolders=(Number(d.folders)||0)+fileListSyntheticCount;
  fileRenderRows=items.slice();for(const item of added)fileRenderIndex.set(item.path,item);
  $('#count').textContent=t('count.items',fileListTotal);if($('#statItems'))$('#statItems').textContent=String(fileListTotal);if($('#statFolders'))$('#statFolders').textContent=String(fileListFolders);
  if(render)appendFileRenderBatch(token);
 }finally{if(fileListContext===context&&token===fileRenderToken)fileListPageLoading=false}
}
async function loadAllFilePages(){
 const token=fileRenderToken;
 while(fileListCursor&&token===fileRenderToken){if(fileListPageLoading){await new Promise(resolve=>setTimeout(resolve,25));continue}await loadNextFilePage(token,false)}
 if(token===fileRenderToken){fileRenderRows=items.slice();fileRenderIndex=new Map(fileRenderRows.map(item=>[item.path,item]));armFileRenderSentinel(token)}
}
async function loadFiles(){
 const generation=sessionGeneration,request=++listGeneration;cancelVaultBrowse();listAbort?.abort();const controller=listAbort=new AbortController(),requestedScope=scope,requestedPath=path;
 const uxLoad=requestedScope==='home'&&vaultFolderId(requestedPath)?null:window.ShNASUX?.beginLoading($('#fileList'));
 syncVaultBrowseProgress(0,0,'','',false);
 fileListCursor='';fileListTotal=0;fileListFolders=0;fileListPaged=false;fileListPageLoading=false;fileListContext=null;fileListSyntheticCount=0;
 try{
  selected.clear();syncSelectionUi();
  const requestedVaultId=requestedScope==='home'?vaultFolderId(requestedPath):'';
  if(requestedVaultId){
   if(!vaultKey||vaultSessionId!==requestedVaultId){
    await loadVaultSummary({summary:true});
    if(generation===sessionGeneration&&request===listGeneration&&requestedScope===scope&&requestedPath===path){path='';vaultSessionId='';syncRoute();return loadFiles()}
    return;
   }
   const folder=vaultFolders.find(value=>value.id===requestedVaultId);if(!folder)throw Error(t('error.vault-not-found'));
   vaultMeta=folder;items=[];$('#fileList').replaceChildren();$('#listHeader').hidden=true;$('#empty').classList.add('hidden');$('#listError').classList.add('hidden');$('#count').textContent=t('files.loading');
   const secureSubpath=vaultFolderSubpath(requestedPath);syncVaultBrowseProgress(0,Math.max(Number(folder.item_count)||0,folder.items?.length||0),requestedVaultId,secureSubpath);
   scheduleVaultMetadataCacheRestore(folder,vaultKey);
   const publishVaultProgress=(done,total)=>{if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;syncVaultBrowseProgress(done,total,requestedVaultId,secureSubpath)};
   const browsePromise=vaultBrowseItems(folder,secureSubpath,null,publishVaultProgress);vaultBrowseCompletion=browsePromise;try{items=await browsePromise}finally{if(vaultBrowseCompletion===browsePromise)vaultBrowseCompletion=null}if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;
   syncVaultBrowseProgress(0,0,'','',false);
   if(gallery)loadVaultGallery();else renderFiles();$('#listError').classList.add('hidden');return;
  }
  const vaultSummary=requestedScope==='home'&&!requestedPath&&!me?.guest?await loadVaultSummary({summary:true}):null,usePaged=true;
  const suffix=usePaged?`&paged=1&limit=${FILE_RENDER_BATCH}&sort=${encodeURIComponent(sortKey)}&ascending=${ascending?'1':'0'}`:'';
  const d=await json(`/api/v2/files/list?scope=${encodeURIComponent(requestedScope)}&path=${encodeURIComponent(requestedPath)}${suffix}`,{signal:controller.signal,sessionGeneration:generation});
  if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;
  items=Array.isArray(d.items)?d.items:[];const vaultItems=vaultSummary?.vaults?.length?vaultSummary.vaults.map(vaultHomeItem):[];if(vaultItems.length)items.unshift(...vaultItems);
  fileListPaged=usePaged;fileListSyntheticCount=vaultItems.length;fileListCursor=usePaged&&typeof d.next_cursor==='string'?d.next_cursor:'';
  fileListTotal=usePaged?(Number(d.total)||0)+fileListSyntheticCount:items.length;fileListFolders=usePaged?(Number(d.folders)||0)+fileListSyntheticCount:items.filter(item=>item.directory).length;
  if(usePaged)fileListContext={generation,request,scope:requestedScope,path:requestedPath,sort:sortKey,ascending};renderFiles();$('#listError').classList.add('hidden')
 }catch(e){if(e.name==='AbortError'||generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;syncVaultBrowseProgress(0,0,'','',false);items=[];fileListPaged=false;renderFiles();const error=$('#listError'),message=document.createElement('span'),retry=document.createElement('button');message.textContent=t('files.loadFailed',e.message);retry.type='button';retry.className='quiet';retry.textContent=t('action.retry');retry.onclick=()=>{error.classList.add('hidden');void loadFiles();void loadQuota()};error.replaceChildren(message,retry);error.classList.add('notice-actions');error.classList.remove('hidden')}finally{uxLoad?.finish()}
}
async function loadQuota(observationAttempt=0){
 const generation=sessionGeneration,requestedScope=scope;quotaAbort?.abort();const controller=quotaAbort=new AbortController();if(!observationAttempt)clearQuota();
 try{
  const d=await json(`/api/v2/storage?scope=${encodeURIComponent(requestedScope)}`,{signal:controller.signal,sessionGeneration:generation});
  if(generation!==sessionGeneration||requestedScope!==scope||controller!==quotaAbort)return;
  const observation=d.usage_observation||{},state=observation.state||'fresh',known=d.used!==null&&d.used!==undefined&&Number.isFinite(Number(d.used)),used=known?Math.max(0,Number(d.used)):null,quota=Math.max(0,Number(d.quota_bytes)||0),metered=typeof d.quota_metered==='boolean'?d.quota_metered:quota>0,reserved=Math.max(0,Number(d.reserved_bytes)||0),uploadFree=Math.max(0,Number(d.upload_free_bytes)||0),reservedLabel=reserved?` · ${locale==='ko'?'업로드 예약':'Upload reserved'} ${fmt(reserved)}`:'';
  const shared=requestedScope==='shared',team=requestedScope.startsWith('team:'),policyKey=shared?(metered?'quota.sharedPolicy':'quota.sharedUnlimitedPolicy'):team?(metered?'quota.teamPolicy':'quota.teamUnlimitedPolicy'):(metered?'quota.homePolicy':'quota.homeUnlimitedPolicy');
  $('#quotaPolicy').textContent=t(policyKey);
  if(!known){
   $('#quota').textContent=metered?`— / ${fmt(quota)}`:'—';
   $('#quotaText').textContent=(state==='error'?(locale==='ko'?'사용량을 확인하지 못했습니다. 잠시 후 다시 확인합니다.':'Usage could not be checked. Retrying shortly.'):t('quota.calculating'))+reservedLabel;
   setQuotaMeter(0);
  }else{
   $('#quota').textContent=metered?`${fmt(used)} / ${fmt(quota)}`:t('label.unlimited');
   $('#quotaText').textContent=(metered?t('quota.free',fmt(uploadFree)):t('quota.used',fmt(used)))+reservedLabel;
   if(metered&&quota===0)$('#quotaText').textContent+=locale==='ko'?' · 업로드 용량이 배정되지 않았습니다.':' · No upload capacity has been assigned.';
   if(state!=='fresh'){
    const stamp=Number(observation.as_of)>0?new Date(Number(observation.as_of)*1000).toLocaleString(locale==='ko'?'ko-KR':'en-US'):'';
    $('#quotaText').textContent+=locale==='ko'?` · 이전 계산${stamp?` (${stamp})`:''}${state==='error'?' · 갱신 대기':' · 업데이트 중'}`:` · Previous estimate${stamp?` (${stamp})`:''}${state==='error'?' · Update pending':' · Updating'}`;
   }
   if(requestedScope==='home'&&me){me.usage_bytes=used;me.quota_bytes=quota;}
   setQuotaMeter(metered?(quota?Math.min(100,used/quota*100):(used?100:0)):0);
  }
  if(state!=='fresh'&&observationAttempt<8){setTimeout(()=>{if(me&&generation===sessionGeneration&&requestedScope===scope&&controller===quotaAbort&&currentPage==='files')void loadQuota(observationAttempt+1)},Math.min(10000,2000*(observationAttempt+1)));}
 }catch(e){if(e.name!=='AbortError'&&generation===sessionGeneration&&requestedScope===scope&&controller===quotaAbort){clearQuota();toast(e.message,true)}}
}
function previewUrl(x,kind='preview'){
 if(x.encrypted_vault_item)return vaultViewerUrls.get(x.vault_item_id)?.url||'';
 // A member inside an archive carries its container, so the viewer reads it through
 // the member endpoint instead of a storage path.
 if(x.container)return archiveMemberUrl(x.container,x.path,kind==='download');
 const revision=x.revision||x.modified||0;
 return `/api/v2/files/${kind}?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&v=${encodeURIComponent(revision)}`;
}
function textViewable(x){
 if(x.directory)return false;
 if(/^text\//.test(x.type||''))return true;
 if(x.type==='application/json'||x.type==='application/xml')return true;
 const name=(x.name||'').toLowerCase();
 return TEXT_VIEW_SUFFIXES.some(suffix=>name.endsWith(suffix));
}
function hwpViewable(x){
 if(x.directory||x.encrypted_vault_item)return false;
 return HWP_VIEW_SUFFIXES.includes(suffixOf(x));
}
function pdfViewable(x){
 if(x.directory)return false;
 return x.type==='application/pdf'||/\.pdf$/i.test(x.name||'');
}
function suffixOf(x){
 const name=(x.name||'').toLowerCase(),dot=name.lastIndexOf('.');
 return dot<0?'':name.slice(dot);
}
const IMAGE_VIEW_SUFFIXES=['.jpg','.jpeg','.png','.gif','.webp','.avif','.bmp','.svg','.ico','.tif','.tiff','.jp2','.j2k','.heic','.heif'];
const VIDEO_VIEW_SUFFIXES=['.mp4','.mov','.webm','.mkv','.m4v','.avi','.flv','.wmv'];
const AUDIO_VIEW_SUFFIXES=['.mp3','.wav','.ogg','.oga','.opus','.flac','.m4a','.aac'];
function mediaKind(x){
 const type=String(x?.type||'').toLowerCase();
 if(type.startsWith('image/'))return 'image';
 if(type.startsWith('video/'))return 'video';
 if(type.startsWith('audio/'))return 'audio';
 const suffix=suffixOf(x);
 if(IMAGE_VIEW_SUFFIXES.includes(suffix))return 'image';
 if(VIDEO_VIEW_SUFFIXES.includes(suffix))return 'video';
 if(AUDIO_VIEW_SUFFIXES.includes(suffix))return 'audio';
 return '';
}
function convertedKind(x){
 if(x.directory||!capabilities.document_preview||x.container||x.encrypted_vault_item)return null;
 const suffix=suffixOf(x);
 if(DOC_PDF_SUFFIXES.includes(suffix))return 'pdf';
 if(DOC_IMAGE_SUFFIXES.includes(suffix))return 'image';
 return null;
}
function directImageViewable(x){
 if(mediaKind(x)!=='image')return false;
 // Browsers do not reliably decode TIFF/HEIC. Those formats go through the
 // authenticated sidecar and come back as a browser-safe JPEG instead.
 return !DOC_IMAGE_SUFFIXES.includes(suffixOf(x));
}
// Editing is a separate page with its own policy, so this only decides whether the
// entry point is offered. The server still checks the grant and write access.
const OFFICE_EDIT_SUFFIXES=['.docx','.xlsx','.pptx','.odt','.ods','.odp','.txt','.csv','.rtf'];
const HWP_EDIT_SUFFIXES=['.hwp','.hwpx'];
const TEXT_EDIT_SUFFIXES=['.txt','.text','.md','.log','.tsv','.json','.yml','.yaml','.xml','.ini','.conf',
                          '.js','.mjs','.ts','.py','.java','.c','.cc','.cpp','.h','.go','.rs','.rb','.php',
                          '.sh','.css','.html','.htm','.sql','.toml'];
function entryWritable(x){return !!me&&scopeAccess()!=='read'&&!(scope==='shared'&&!me.guest&&me.role!=='admin'&&x.owned_by_me!==true);}
function hwpEditable(x){return entryWritable(x)&&!x.directory&&!x.container&&HWP_EDIT_SUFFIXES.includes(suffixOf(x));}
function textEditable(x){return entryWritable(x)&&!x.directory&&!x.container&&TEXT_EDIT_SUFFIXES.includes(suffixOf(x));}
function officeEditable(x){
 if(x.encrypted_vault_item)return false;
 return hwpEditable(x)||textEditable(x)||
        (!x.directory&&!x.container&&!!capabilities.document_editing&&entryWritable(x)&&
         OFFICE_EDIT_SUFFIXES.includes(suffixOf(x)));
}
async function openOffice(x,mode='edit'){
 closeRowMenu();
 const suffix=suffixOf(x);
 const page=hwpEditable(x)?'/assets/hwp.html':(suffix==='.csv'||!textEditable(x))?'/assets/office.html':'/assets/text.html';
 let guestGrant='';
 if(me?.guest&&mode==='edit'){
  const password=await guestFilePasswordFor(x.name);
  if(!password)return;
  try{
   const result=await post('/api/v2/files/guest-edit',{v:1,scope,path:x.path},{headers:{'Content-Type':'application/json',...guestFileRequestHeaders(password)}});
   guestGrant=result.grant||'';
  }catch(error){toast(error.message,true);return}
 }
 const pageVersion=page==='/assets/office.html'
  ? '&mode='+encodeURIComponent(mode)+'&v='+encodeURIComponent('20260902-r185-onlyoffice-session-reset')
  : page==='/assets/hwp.html' ? '&asset='+encodeURIComponent('20260902-r186-hwp-isolated-studio') : '';
 const target=page+'?scope='+encodeURIComponent(scope)
  +'&path='+encodeURIComponent(x.path)+pageVersion;
 location.href=target+(guestGrant?'#guest-edit='+encodeURIComponent(guestGrant):'');
}
function archiveListable(x){
 // Nested archives are not opened: the inner bytes would have to be staged first,
 // which is what the explicit extract action is for.
 return !x.directory&&!x.container&&!x.encrypted_vault_item&&capabilities.document_preview&&
        DOC_ARCHIVE_SUFFIXES.includes(suffixOf(x));
}
function inlineViewable(x){
 return !!mediaKind(x)||pdfViewable(x)||textViewable(x)||hwpViewable(x)||
        !!convertedKind(x);
}
function securePptxViewable(x){return !!x?.encrypted_vault_item&&/\.pptx$/i.test(x.name||'')}
async function openVaultArchiveViewer(item,entry,meta,archiveBlob=null){
 try{
  const archive=archiveBlob||((await readVaultPlainFile(item,meta)).blob),parsed=await readVaultZipEntries(archive);vaultArchiveState={item,entry,archive,entries:parsed.entries};
  modal(`<h2 id="modalTitle">${esc(meta.name)}</h2><p class="muted">${esc(t('preview.archiveCount',parsed.entries.length))}</p><div id="vaultArchiveEntries" class="archive-preview"></div><div class="modal-actions"><button id="vaultArchiveDownload" class="lime" type="button">${esc(t('menu.download'))}</button></div>`);
  const list=$('#vaultArchiveEntries');list.innerHTML=parsed.entries.map((zipEntry,index)=>`<button type="button" class="archive-entry" data-vault-archive-member="${index}"><span class="type ${zipEntry.name.endsWith('/')?'folder':(mediaKind({name:zipEntry.name,type:vaultMimeType(zipEntry.name,'')})||'file')}" aria-hidden="true">${fileIconSvg(zipEntry.name.endsWith('/')?'folder':'file')}</span><b>${esc(zipEntry.name)}</b><small>${esc(fmt(zipEntry.size))}</small></button>`).join('')||`<p class="empty-inline">${esc(t('preview.archiveEmpty'))}</p>`;
  $('#vaultArchiveDownload').onclick=()=>downloadVaultItem(item);
  for(const button of $$('[data-vault-archive-member]'))button.onclick=async()=>{
   const index=Number(button.dataset.vaultArchiveMember),zipEntry=vaultArchiveState?.entries?.[index];if(!zipEntry)return;
   try{
    const content=await readVaultZipEntry(vaultArchiveState.archive,zipEntry);if(/\.zip$/i.test(zipEntry.name)){await openVaultArchiveViewer(item,{...entry,name:zipEntry.name},normalizeVaultMetadata({...meta,name:zipEntry.name},item),content);return}const syntheticId=`${item.id}-archive-${index}`,old=vaultViewerUrls.get(syntheticId);if(old)releaseVaultViewerUrl(old);vaultViewerUrls.set(syntheticId,{url:URL.createObjectURL(content),blob:content});
    openViewer({name:zipEntry.name,path:`${entry.path}::archive::${index}`,directory:false,size:zipEntry.size,modified:entry.modified||0,type:vaultMimeType(zipEntry.name,''),encrypted_vault_item:true,encrypted_vault_archive_member:true,vault_id:entry.vault_id,vault_item_id:syntheticId});
   }catch(error){toast(vaultArchiveError(error),true)}
  };
 }catch(error){toast(vaultArchiveError(error),true)}
}
let vaultViewerOpenSequence=0;
async function openVaultListItem(entry){
 const opening=++vaultViewerOpenSequence,activeKey=vaultKey;
 const stillOpening=()=>opening===vaultViewerOpenSequence&&activeKey===vaultKey;
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);
 if(!item||!vaultKey)return;
 try{
  cancelVaultViewerStreamsExcept(item.id);
  const meta=vaultNames.get(item.id)||await vaultItemMetadata(item,activeKey);
  if(!stillOpening())return;
  if(typeof meta.name==='string')vaultNames.set(item.id,meta);
  const previewEntry={...entry,name:meta.name||entry.name,type:vaultMimeType(meta.name||entry.name,meta.type||entry.type),size:Number(item.plaintext_size)||entry.size};
  if(/\.zip$/i.test(previewEntry.name)){await openVaultArchiveViewer(item,previewEntry,meta);return}
  if(mediaKind(previewEntry)){
   // Open the viewer before decrypting. Videos stream progressively; images and
   // audio still need a complete plaintext Blob for browser decoding, but the
   // user sees the decryption progress immediately instead of a silent wait.
   vaultViewerEntry=previewEntry;openViewer(previewEntry);
   if(vaultPlaybackBusy()){cancelVaultThumbnailBackfills(vaultMeta.id);vaultUploadThumbnailActive?.controller?.abort()}
   const previewKind=mediaKind(previewEntry);
   if(previewKind==='video'||previewKind==='audio'){
    // Range streaming is the fast path; a browser without an active worker, or an
    // item whose layout does not match, still gets the previous behaviour.
    const ready=await vaultSwStreamReady(item,previewEntry.type);
    if(!stillOpening()||$('#viewer').classList.contains('hidden')||vaultViewerEntry?.vault_item_id!==item.id)return;
    if(ready&&await streamVaultRange(item,meta))return;
    if(!stillOpening())return;
    if(previewKind==='video')streamVaultVideo(item,meta);else streamVaultMedia(item,meta);
   }
   else streamVaultMedia(item,meta);
   return;
  }
  // Documents without a browser-safe preview are still available, but opening
  // the row must never silently trigger a download.
  if(!mediaKind(previewEntry)&&!pdfViewable(previewEntry)&&!textViewable(previewEntry)&&!securePptxViewable(previewEntry)){
   modal(`<h2 id="modalTitle">${esc(previewEntry.name)}</h2><p class="muted">${esc(t('vault.previewUnavailable'))}</p><div class="modal-actions"><button id="vaultDownloadOnly" class="lime" type="button">${esc(t('vault.download'))}</button></div>`);
   $('#vaultDownloadOnly').onclick=()=>downloadVaultItem(item);
   return;
  }
  // Documents use the same immediate-viewer path as media. The document
  // renderer still needs a complete plaintext Blob, but the user gets a
  // visible decrypting state instead of a silent wait while a large PDF or
  // presentation is being assembled.
  vaultViewerEntry=previewEntry;
  openViewer(previewEntry);
  streamVaultMedia(item,meta);
 }catch(error){toast(error.message,true)}
}
function openItem(x){
 if(x.encrypted_vault){openVaultFolder(x);return}
 if(x.encrypted_vault_item){openVaultListItem(x);return}
 if(x.directory){path=x.path;syncRoute(true);loadFiles();return}
 // An archive opens in the viewer and is browsed there, so a single file can be
 // taken out of it without unpacking anything into storage.
 if(archiveListable(x)){openViewer(x);return}
 if(inlineViewable(x)){openViewer(x);return}
 location.href=previewUrl(x,'download');
}
function archiveMemberUrl(container,memberPath,download=false){
 return `/api/v2/files/archive-member?scope=${encodeURIComponent(scope)}`
  +`&path=${encodeURIComponent(container)}&member=${encodeURIComponent(memberPath)}`
  +(download?'&download=1':'');
}
// A full-bleed viewer with prev/next and a details tab, the way a drive behaves.
let viewerPath='',viewerTab='preview';
let viewerImage=null,viewerImagePath='';
function releaseViewerImage(){
 if(viewerImage)viewerImage.destroy();
 viewerImage=null;viewerImagePath='';
}
function mountViewerImage(host,image){
 if(!window.ShnasImageViewer)return;
 if(viewerImage?.image===image&&viewerImage.viewport.isConnected){viewerImage.refresh();return}
 releaseViewerImage();
 viewerImage=window.ShnasImageViewer.create(host,image,{onChange:showViewerChrome,onTap:toggleViewerChrome});
 viewerImagePath=viewerPath;
}

function viewerNeighbours(){
 // Secure files are decrypted into a short-lived blob URL for the current viewer.
 // Keep them out of the normal neighbour prefetch path, which only knows how to
 // request ordinary storage URLs.
 const secureItemId=vaultItemIdFromPath(viewerPath);
 const secureCurrent=vaultViewerEntry?.encrypted_vault_item&&vaultViewerEntry.path===viewerPath?vaultViewerEntry:null;
 if(secureItemId||secureCurrent){
  // Secure rows are virtual files. They use the same ordered, viewable set as
  // ordinary files, but each next item must be decrypted before it is shown.
  const rows=sortedItems().filter(item=>item.encrypted_vault_item&&
   (mediaKind(item)||pdfViewable(item)||textViewable(item)||hwpViewable(item)||
    securePptxViewable(item)||!!convertedKind(item)));
  const index=rows.findIndex(item=>item.path===viewerPath);
  return {rows,index};
 }
 // Inside an archive the neighbours are the viewable files of the level being
 // browsed, so stepping works there the same way it does in a folder.
 const rows=viewerMember&&archiveLevelRows.length
  ?archiveLevelRows.filter(row=>!row.directory&&inlineViewable(archiveEntryOf(row)))
                   .map(row=>archiveEntryOf(row))
  :sortedItems().filter(item=>!item.directory&&inlineViewable(item));
 const index=rows.findIndex(item=>item.path===viewerPath);
 return {rows,index};
}
// Keep decoded originals around so stepping back and forth is instant.
const viewerCache=new Map();
const VIEWER_CACHE_LIMIT=12;
function cachedImage(x){
 const key=previewUrl(x);
 let entry=viewerCache.get(key);
 if(!entry){
  entry=new Image();
  entry.decoding='async';
  entry.loading='eager';
  try{entry.fetchPriority='high'}catch{}
  entry.src=key;
  viewerCache.set(key,entry);
  if(viewerCache.size>VIEWER_CACHE_LIMIT)viewerCache.delete(viewerCache.keys().next().value);
 }
 return entry;
}
// Warm the neighbours in both directions so a fast click finds them ready.
function prefetchNeighbours(){
 const {rows,index}=viewerNeighbours();
 if(index<0)return;
 for(const offset of [1,-1,2,-2]){
  const next=rows[index+offset];
  if(next&&directImageViewable(next)&&!next.encrypted_vault_item)cachedImage(next);
 }
}
// One player instance owns the stage at a time. The native controls are not used
// because their fullscreen button fights the viewer fullscreen state and their
// chrome cannot auto-hide, which is what made playback feel cluttered.
let viewerPlayer=null,viewerPlayerKey='';
function playerStrings(){
 return {
  play:t('player.play'),pause:t('player.pause'),replay:t('player.replay'),
  back10:t('player.back10'),forward10:t('player.forward10'),
  mute:t('player.mute'),unmute:t('player.unmute'),volume:t('player.volume'),
  speed:t('player.speed'),pip:t('player.pip'),seek:t('player.seek'),
  fullscreen:t('viewer.fullscreen'),exitFullscreen:t('viewer.exitFullscreen'),
  lockControls:t('player.lockControls'),unlockControls:t('player.unlockControls'),
  lockRotation:t('player.lockRotation'),unlockRotation:t('player.unlockRotation'),rotationUnavailable:t('player.rotationUnavailable')
 };
}
function releaseViewerPlayer(){
 viewerPlayerKey='';
 if(!viewerPlayer)return;
 try{viewerPlayer.destroy()}catch{}
 viewerPlayer=null;
}
function mountViewerPlayer(host,kind,source,entry,options={}){
 const key=[kind,entry?.path||'',entry?.vault_item_id||'',source].join('|');
 if(viewerPlayer&&viewerPlayerKey===key&&viewerPlayer.root.isConnected)return viewerPlayer;
 releaseViewerPlayer();
 // Whatever the stage held before (a buffering panel, a previous element) goes now,
 // not earlier, so a re-render of the same source keeps playing.
 host.replaceChildren();
 host.classList.add('viewer-player-stage');
 $('#viewer')?.classList.add('viewer-player-active');
 viewerPlayer=window.ShnasPlayer.create(host,{
  kind,src:source,label:entry?.name,strings:playerStrings(),
  preload:options.preload||'metadata',poster:options.poster||'',
  isFullscreen:()=>viewerFullscreenActive(),
  onFullscreen:()=>toggleViewerFullscreen(),
  onNotice:(message,bad=false)=>toast(message,bad),
  onChromeChange:visible=>{
   // The header and the arrows belong to the same chrome as the player bar, so
   // an idle stage hides all of it at once rather than in two stages.
   const viewer=$('#viewer');if(!viewer)return;
   viewer.classList.toggle('viewer-chrome-on',visible);
   viewer.classList.toggle('viewer-chrome-hidden',!visible);
  }
 });
 viewerPlayerKey=key;
 return viewerPlayer;
}
function viewerMedia(x){
 const url=previewUrl(x);
 const kind=mediaKind(x);
 if(kind==='image')return `<img class="viewer-image" alt="${esc(x.name)}" src="${url}">`;
 if(kind==='video'||kind==='audio')return '';
 return `<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
}
function renderDirectMedia(x,host){
 const url=previewUrl(x),kind=mediaKind(x)==='audio'?'audio':'video';
 host.classList.remove('viewer-media-error');
 if(kind==='video')host.classList.add('viewer-media-stage');
 host.style.backgroundImage='';
 const player=mountViewerPlayer(host,kind,url,x,{preload:'auto'});
 player.media.addEventListener('error',()=>{host.classList.add('viewer-media-error');player.fail(t('preview.videoFailed'))},{once:true});
}
let vaultPptxSession=null,vaultPptxLibraryPromise=null,vaultPptxToken=0;
function releaseVaultPptx(){
 vaultPptxToken++;
 const session=vaultPptxSession;vaultPptxSession=null;
 try{session?.preview?.destroy()}catch{}
}
function vaultPptxLibrary(){
 if(window.pptxPreview?.init)return Promise.resolve(window.pptxPreview);
 if(vaultPptxLibraryPromise)return vaultPptxLibraryPromise;
 vaultPptxLibraryPromise=new Promise((resolve,reject)=>{
  const script=document.createElement('script');script.src='/assets/vendor/pptx-preview/pptx-preview.umd.js?v=1';script.async=true;
  script.onload=()=>window.pptxPreview?.init?resolve(window.pptxPreview):reject(Error('pptx-preview-unavailable'));
  script.onerror=()=>reject(Error('pptx-preview-unavailable'));document.head.append(script);
 }).catch(error=>{vaultPptxLibraryPromise=null;throw error});
 return vaultPptxLibraryPromise;
}
async function loadVaultPptxPreview(x,host){
 releaseVaultPptx();
 const token=++vaultPptxToken,generation=sessionGeneration;
 host.classList.add('viewer-pptx-stage');
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 try{
  const library=await vaultPptxLibrary(),cached=vaultViewerUrls.get(x.vault_item_id);
  if(!cached?.blob)throw Error(t('preview.cannotRender'));
  const bytes=await cached.blob.arrayBuffer();
  if(token!==vaultPptxToken||generation!==sessionGeneration)return;
  const wrapper=document.createElement('div');wrapper.className='pptx-preview-host';host.replaceChildren(wrapper);
  const width=Math.max(280,Math.min(1100,host.clientWidth-28)),height=Math.max(220,Math.round(width*9/16));
  const preview=library.init(wrapper,{width,height,mode:'list'});
  await preview.preview(bytes);
  if(token!==vaultPptxToken||generation!==sessionGeneration){try{preview.destroy()}catch{};return}
  vaultPptxSession={entry:x,preview,host};
 }catch(error){
  if(token!==vaultPptxToken||generation!==sessionGeneration)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(error.message||t('preview.cannotRender'))}</p>`;
 }
}
function viewerDetails(x){
 // A member's location is the archive it sits in, not a storage folder.
 const where=x.encrypted_vault_item
  ?(scopeLabelText()+'/'+(vaultMeta?.name||t('vault.title')))
  :x.container
  ?(scopeLabelText()+'/'+x.container+'/'+(x.path.split('/').slice(0,-1).join('/')||''))
  :(scopeLabelText()+'/'+(x.path.split('/').slice(0,-1).join('/')||''));
 const rows=[[t('detail.name'),x.name],
  [t('detail.location'),where.replace(/\/+$/,'')],
  [t('detail.type'),x.directory?t('item.folder'):(x.type||'—')],
  [t('detail.size'),x.directory?(x.entries==null?'—':t('files.entryCount',x.entries)):fmt(x.size||0)],
  [t('detail.modified'),dateTime(x.modified)]];
 // A Shared upload is deleted on a schedule, so the exact moment belongs here and
 // not only in a tooltip on the row.
 if(x.expires)rows.push([t('detail.expires'),
  dateTime(x.expires)+' ('+t('expiry.in',remainingLabel(x.expires))+')']);
 if(scope==='shared'&&!x.directory&&!x.container)rows.push([t('detail.uploader'),x.uploader?(x.uploader.guest?t('detail.guestUploader'):(x.uploader.name||x.uploader.username)):t('detail.unknownUploader')]);
 if(Array.isArray(x.tags)&&x.tags.length)rows.push([t('field.tags'),x.tags.join(', ')]);
 if(x.favorite)rows.push([t('detail.favorite'),t('detail.yes')]);
 return `<dl class="detail-list">${rows.map(([term,value])=>
  `<div><dt>${esc(term)}</dt><dd>${esc(String(value))}</dd></div>`).join('')}</dl>`;
}
let viewerCommentsToken=0;
function commentTime(value){return dateTime(Number(value)||0)}
function commentHtml(comment){
 const author=comment.author?.username||t('label.unknown'),body=comment.deleted?t('comments.deleted'):comment.body||'';
 const actions=comment.editable&&!comment.deleted?`<button type="button" data-comment-edit="${esc(comment.id)}">${esc(t('comments.edit'))}</button><button type="button" class="quiet" data-comment-delete="${esc(comment.id)}">${esc(t('comments.delete'))}</button>`:'';
 return `<article class="viewer-comment${comment.deleted?' is-deleted':''}" data-comment-id="${esc(comment.id)}"><header><b>@${esc(author)}</b><time>${esc(commentTime(comment.created))}</time>${comment.updated>comment.created&&!comment.deleted?`<small>${esc(t('comments.edited'))}</small>`:''}</header><p>${esc(body).replace(/\n/g,'<br>')}</p><footer>${!comment.deleted?`<button type="button" data-comment-reply="${esc(comment.id)}" data-comment-author="${esc(author)}">${esc(t('comments.reply'))}</button>`:''}${actions}</footer></article>`;
}
async function loadViewerComments(x,host,focus=false){
 const token=++viewerCommentsToken,generation=sessionGeneration;
 host.classList.add('viewer-comments-stage');
 host.innerHTML=`<section class="viewer-comments"><p class="viewer-comments-status muted">${esc(t('comments.loading'))}</p></section>`;
 try{
  const data=await json(`/api/v2/comments?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&limit=200`);
  if(token!==viewerCommentsToken||generation!==sessionGeneration||viewerTab!=='comments'||viewerPath!==x.path)return;
  const section=document.createElement('section');section.className='viewer-comments';
  const list=document.createElement('div');list.className='viewer-comments-list';list.innerHTML=(data.comments||[]).map(commentHtml).join('')||`<p class="viewer-comments-empty muted">${esc(t('comments.empty'))}</p>`;
  const form=document.createElement('form');form.className='viewer-comment-form';form.innerHTML=`<input type="hidden" name="parent_id"><label><span class="sr-only">${esc(t('viewer.comments'))}</span><textarea name="body" maxlength="4000" required placeholder="${esc(t('comments.placeholder'))}"></textarea></label><div><small class="viewer-comment-reply muted" hidden></small><button class="lime" type="submit">${esc(t('comments.send'))}</button></div>`;
  section.append(list,form);host.replaceChildren(section);
  const refresh=()=>loadViewerComments(x,host);
  list.onclick=async event=>{
   const reply=event.target.closest('[data-comment-reply]');if(reply){form.elements.parent_id.value=reply.dataset.commentReply;form.elements.body.value=`@${reply.dataset.commentAuthor} `;const label=form.querySelector('.viewer-comment-reply');label.hidden=false;label.textContent=`↳ @${reply.dataset.commentAuthor}`;form.elements.body.focus();return}
   const edit=event.target.closest('[data-comment-edit]');if(edit){const current=(data.comments||[]).find(item=>item.id===edit.dataset.commentEdit);const next=prompt(t('comments.editPrompt'),current?.body||'');if(next==null)return;edit.disabled=true;try{await json(`/api/v2/comments/${encodeURIComponent(current.id)}`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,body:next})});refresh()}catch(error){edit.disabled=false;toast(error.message||t('comments.failed'),true)}return}
   const remove=event.target.closest('[data-comment-delete]');if(remove){if(!confirm(t('comments.deleteConfirm')))return;remove.disabled=true;try{await json(`/api/v2/comments/${encodeURIComponent(remove.dataset.commentDelete)}`,{method:'DELETE'});refresh()}catch(error){remove.disabled=false;toast(error.message||t('comments.failed'),true)}}
  };
  form.onsubmit=async event=>{event.preventDefault();const button=form.querySelector('button[type="submit"]'),body=form.elements.body.value,parent=form.elements.parent_id.value;button.disabled=true;try{await post('/api/v2/comments',{v:1,scope,path:x.path,body,parent_id:parent||null});refresh()}catch(error){button.disabled=false;toast(error.message||t('comments.failed'),true)}};
  if(focus)form.elements.body.focus();
 }catch(error){if(token!==viewerCommentsToken)return;host.innerHTML=`<section class="viewer-comments"><p class="viewer-comments-status error">${esc(error.message||t('comments.failed'))}</p></section>`;}
}
function scopeLabelText(){
 const folder=teamFolders.find(f=>'team:'+f.id===scope);
 return folder?folder.name:(scope==='home'?'Home':'Shared');
}
function renderVaultMedia(x,host){
 const url=previewUrl(x),kind=mediaKind(x),stream=x.encrypted_vault_item?vaultViewerStreams.get(x.vault_item_id):null;
 host.classList.add('viewer-media-stage');
 host.classList.remove('viewer-media-error');
 if(!url||!kind){
  releaseViewerPlayer();
  if(x.encrypted_vault_item&&kind){
   const state=vaultViewerStreams.get(x.vault_item_id),video=kind==='video';
   if(state?.error){host.classList.add('viewer-media-error');host.classList.remove('viewer-media-loading');host.innerHTML=`<p class="viewer-text-status error">${esc(t('vault.mediaFailed'))}</p>`;return}
   const preparing=video?t('vault.videoPreparing'):t('vault.filePreparing');
   const buffering=video?(state?.doneBytes?t('vault.videoBuffering',state.doneBytes,Number(x.size)||0):preparing):(state?.doneBytes?t('vault.fileBuffering',state.doneBytes,Number(x.size)||0):preparing);
   const thumbnail=vaultThumbnailUrls.get(x.vault_item_id)||'';host.style.backgroundImage=thumbnail?`url("${thumbnail}")`:'';host.classList.add('viewer-media-loading');host.innerHTML=`<div class="vault-video-buffering"><strong>${esc(preparing)}</strong><progress data-vault-stream-progress="${esc(x.vault_item_id)}" max="${Math.max(1,Number(x.size)||1)}" value="${Math.max(0,Number(state?.doneBytes)||0)}"></progress><small data-vault-stream-status="${esc(x.vault_item_id)}">${esc(buffering)}</small></div>`;return;
  }
  host.innerHTML=`<p class="viewer-text-status error">${esc(t('preview.cannotRender'))}</p>`;return
 }
 if(kind==='image'){
  releaseViewerPlayer();
  if(viewerImage?.image.getAttribute('src')===url&&viewerImage.viewport.isConnected){mountViewerImage(host,viewerImage.image);return}
  const media=new Image();
  media.alt=x.name;
  media.className='viewer-image';
  host.classList.add('viewer-media-loading');
  const ready=()=>{if(!host.isConnected||!host.contains(media))return;host.classList.remove('viewer-media-loading','viewer-media-error')};
  const failed=()=>{if(!host.isConnected||!host.contains(media))return;host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')};
  media.addEventListener('load',ready,{once:true});
  media.addEventListener('error',failed,{once:true});
  media.src=url;
  host.style.backgroundImage='';
  host.replaceChildren(media);
  mountViewerImage(host,media);
  if(media.complete&&media.naturalWidth)ready();
  return;
 }
 // A range-backed stream behaves like an ordinary file, so the player can seek it
 // and no progress overlay is needed. A blob or MediaSource stream still reports.
 const ranged=!!vaultViewerUrls.get(x.vault_item_id)?.swToken;
 host.style.backgroundImage='';
 host.classList.remove('viewer-media-loading');
 const poster=kind==='video'?vaultThumbnailUrls.get(x.vault_item_id)||'':'';
 const player=mountViewerPlayer(host,kind,url,x,{preload:(ranged||stream)?'auto':'metadata',poster});
 if(kind==='audio')host.classList.remove('viewer-media-stage');
 if(stream){
  stream.media=player.media;
  player.status(t('vault.videoPreparing'),'',Math.max(0,stream.doneBytes||0),Math.max(1,Number(x.size)||1));
  // The overlay describes decryption, not playback, so it retires as soon as the
  // element has enough data to play.
  player.media.addEventListener('canplay',()=>player.clearStatus(),{once:true});
 }else if(ranged){
  const record=vaultViewerUrls.get(x.vault_item_id),media=player.media;
  if(media.readyState<2)player.status(t(kind==='video'?'vault.videoPreparing':'vault.filePreparing'),'',0,0);else player.clearStatus();
  if(!record.bound){
   record.bound=true;
   const ready=()=>{if(host.contains(media)&&media.readyState>=2)player.clearStatus()};
   media.addEventListener('loadeddata',ready);media.addEventListener('canplay',ready);
   media.addEventListener('play',()=>{record.playing=true});media.addEventListener('pause',()=>{record.playing=false});
   if(record.resume){
    const resume=record.resume;record.resume=null;
    const restore=()=>{if(!host.contains(media))return;media.muted=resume.muted;media.volume=resume.volume;media.playbackRate=resume.rate;if(resume.time>0)media.currentTime=Number.isFinite(media.duration)?Math.min(resume.time,Math.max(0,media.duration-.05)):resume.time;if(resume.playing)media.play().catch(()=>{})};
    if(media.readyState>=1)restore();else media.addEventListener('loadedmetadata',restore,{once:true});
   }
   media.addEventListener('error',()=>{void recoverVaultRangePlayer(x,host,player,record)},{once:true});
  }
 }else player.clearStatus();
 if(!ranged)player.media.addEventListener('error',()=>{host.classList.add('viewer-media-error');player.fail(t('vault.mediaFailed'))},{once:true});
}
function renderViewer(){
 const {rows,index}=viewerNeighbours();
 // A member browsed out of an archive is not in the folder listing, so it is held
 // separately and takes precedence while it is open.
 const secureCurrent=vaultViewerEntry?.encrypted_vault_item&&vaultViewerEntry.path===viewerPath?vaultViewerEntry:null;
 const x=viewerMember||secureCurrent||rows[index]||items.find(item=>item.path===viewerPath);
 if(!x){closeViewer();return}
 const commentsAvailable=!me?.guest&&!viewerMember&&!x.encrypted_vault_item&&!x.encrypted_vault_archive_member;
 if(viewerTab==='comments'&&!commentsAvailable)viewerTab='details';
 $('#viewerTitle').textContent=x.name;
 const host=$('#viewerBody');
 if(viewerImage&&(viewerTab!=='preview'||viewerImagePath!==x.path))releaseViewerImage();
 $('#viewer').classList.toggle('viewer-details',viewerTab==='details'||viewerTab==='comments');
 host.className='viewer-body'+(viewerTab==='details'?' viewer-body-details':viewerTab==='comments'?' viewer-body-comments':'');
 host.classList.remove('viewer-media-stage','viewer-media-loading','viewer-media-error','viewer-pptx-stage','viewer-player-stage');
 // A stage that is about to hold something other than media must not keep a live
 // player: it would keep decoding audio behind a details panel.
 const playableNow=viewerTab==='preview'&&['video','audio'].includes(mediaKind(x)||'')&&!!previewUrl(x);
 if(!playableNow){releaseViewerPlayer();$('#viewer').classList.remove('viewer-player-active')}
 if(viewerTab==='details'||!securePptxViewable(x))releaseVaultPptx();
 const secureDocumentPending=viewerTab==='preview'&&x.encrypted_vault_item&&!mediaKind(x)&&!vaultViewerUrls.has(x.vault_item_id)&&
  (pdfViewable(x)||textViewable(x)||securePptxViewable(x));
 if(viewerTab==='comments'){
  releasePdf();releaseHwpPreview();releaseVaultPptx();host.style.backgroundImage='';loadViewerComments(x,host);
 }else if(secureDocumentPending){
  releasePdf();
  releaseHwpPreview();
  releaseVaultPptx();
  renderVaultDecrypting(x,host);
 }else if(viewerTab!=='details'&&x.encrypted_vault_item&&mediaKind(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  renderVaultMedia(x,host);
 }else if(viewerTab!=='details'&&directImageViewable(x)){
  releasePdf();
  releaseHwpPreview();
  const image=cachedImage(x);
  image.className='viewer-image';
  image.alt=x.name;
  // Do not show a small thumbnail and then resize to the original. The original
  // stays hidden until its load event, while the stage keeps a fixed viewport box.
  host.classList.add('viewer-media-stage');
  const ready=image.complete&&image.naturalWidth>0;
  host.classList.toggle('viewer-media-loading',!ready);
  image.classList.toggle('viewer-loading',!ready);
  if(!ready){
   image.addEventListener('load',()=>{
    if(!host.isConnected||!host.contains(image))return;
    image.classList.remove('viewer-loading');
    host.classList.remove('viewer-media-loading','viewer-media-error');
   },{once:true});
   image.addEventListener('error',()=>{
    if(!host.isConnected||!host.contains(image))return;
    image.classList.remove('viewer-loading');
    host.classList.remove('viewer-media-loading');
    host.classList.add('viewer-media-error');
   },{once:true});
  }
  host.style.backgroundImage='';
  if(viewerImage?.image!==image||!viewerImage.viewport.isConnected)host.replaceChildren(image);
 }else if(viewerTab!=='details'&&pdfViewable(x)){
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(pdfSession?.entry?.path!==x.path||pdfSession?.entry?.revision!==x.revision||!host.querySelector('.viewer-pdf'))loadPdfPreview(x,host);
 }else if(viewerTab!=='details'&&securePptxViewable(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(vaultPptxSession?.entry?.path!==x.path||!host.querySelector('.pptx-preview-host'))loadVaultPptxPreview(x,host);
 }else if(viewerTab!=='details'&&['video','audio'].includes(mediaKind(x)||'')){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  renderDirectMedia(x,host);
 }else if(viewerTab!=='details'&&convertedKind(x)==='pdf'){
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(pdfSession?.entry?.path!==x.path||pdfSession?.entry?.revision!==x.revision||!host.querySelector('.viewer-pdf'))
   loadConvertedDocument(x,host);
 }else if(viewerTab!=='details'&&convertedKind(x)==='image'){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(viewerImage&&viewerImagePath===x.path&&viewerImage.viewport.isConnected)mountViewerImage(host,viewerImage.image);
  else loadConvertedImage(x,host);
 }else if(viewerTab!=='details'&&archiveListable(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  // Re-rendering must not reset the level a person has navigated to.
  if(archiveState?.container?.path!==x.path||!host.querySelector('.archive-preview'))
   loadArchiveListing(x,host,archiveState?.container?.path===x.path?archiveState.inner:'');
 }else if(viewerTab!=='details'&&textViewable(x)){
  host.style.backgroundImage='';
  releasePdf();
  releaseHwpPreview();
  loadTextPreview(x,host);
 }else if(viewerTab!=='details'&&hwpViewable(x)){
  releasePdf();
  host.style.backgroundImage='';
  if(hwpPreview?.entry?.path!==x.path||hwpPreview?.entry?.revision!==x.revision||!host.querySelector('.hwp-preview'))
   loadHwpPreview(x,host);
 }else{
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  host.innerHTML=viewerTab==='details'?viewerDetails(x):viewerMedia(x);
 }
 if(viewerTab==='preview'){const image=host.querySelector('img.viewer-image');if(image)mountViewerImage(host,image)}
 $('#viewerCount').textContent=rows.length>1&&index>=0?t('viewer.position',index+1,rows.length):'';
 for(const button of $$('.viewer-tab')){button.setAttribute('aria-selected',String(button.dataset.viewerTab===viewerTab));if(button.dataset.viewerTab==='comments')button.classList.toggle('hidden',!commentsAvailable)}
 // The media cap is the viewport minus the header and its padding.
 const head=$('.viewer-head');
 const chrome=(head?Math.ceil(head.getBoundingClientRect().height):56)+Math.ceil(parseFloat(getComputedStyle($('#viewerBody')).paddingTop||'0'))*2;
 document.documentElement.style.setProperty('--viewer-chrome',chrome+'px');
 $('#viewerEdit').classList.toggle('hidden',viewerTab!=='preview'||!!viewerMember||!officeEditable(x));
 // Browsing an archive listing has no prev/next, so the arrows step aside.
 const browsing=viewerTab!=='details'&&!viewerMember&&archiveListable(x);
 $('#viewerPrev').classList.toggle('hidden',browsing);
 $('#viewerNext').classList.toggle('hidden',browsing);
 $('#viewerPrev').disabled=index<=0;
 $('#viewerNext').disabled=index<0||index>=rows.length-1;
 if(viewerTab==='preview')prefetchNeighbours();
}
// Fetched rather than embedded: an <object> would offer a download prompt for text,
// and the size cap keeps a stray multi-megabyte log from freezing the tab.
let textPreviewToken=0;
async function loadTextPreview(x,host){
 const token=++textPreviewToken;
 const generation=sessionGeneration;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 if(x.size>TEXT_VIEW_MAX){
  host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.tooLargeText',fmt(TEXT_VIEW_MAX)))}</p>`;
  return;
 }
 try{
  const response=await request(previewUrl(x),{method:'GET'});
  const body=await response.text();
  if(token!==textPreviewToken||generation!==sessionGeneration)return;
  host.innerHTML=`<pre class="viewer-text" tabindex="0">${esc(body)}</pre>`;
 }catch(error){
  if(token!==textPreviewToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(error.message)}</p>`;
 }
}
// HWP preview runs in its own same-origin page because the app shell intentionally
// does not allow WebAssembly evaluation in its global CSP. The iframe is read-only;
// the viewer's pencil button is the only route to the editing page.
let hwpPreview=null;
function releaseHwpPreview(){hwpPreview=null}
function loadHwpPreview(x,host){
 hwpPreview={entry:x};
 const revision=x.revision||x.modified||0;
 const url='/assets/hwp-preview.html?scope='+encodeURIComponent(scope)+'&path='+encodeURIComponent(x.path)+'&rev='+encodeURIComponent(revision)+'&asset='+encodeURIComponent('20260902-r184-hwp-preview-wasm-cache');
 host.innerHTML=`<iframe class="hwp-preview-frame" title="${esc(x.name)} 미리보기" src="${url}"></iframe>`;
}
function documentUrl(x){
 const revision=x.revision||x.modified||0;
 return `/api/v2/files/document?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&v=${encodeURIComponent(revision)}`;
}
// pdf.js fetches the URL itself and reports every failure as a parse error, so the
// conversion is requested here first: a refusal from the sidecar keeps its own wording.
async function loadConvertedDocument(x,host){
 const token=++convertedToken,generation=sessionGeneration;
 releasePdf();
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.converting'))}</p>`;
 try{
  await request(documentUrl(x),{method:'GET'});
 }catch(error){
  if(token!==convertedToken||generation!==sessionGeneration)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
  return;
 }
 if(token!==convertedToken||generation!==sessionGeneration)return;
 loadPdfPreview(x,host,documentUrl(x));
}
// A converted still: the sidecar flattens PSD layers and demosaics RAW to one JPEG.
let convertedToken=0;
async function loadConvertedImage(x,host){
 const token=++convertedToken,generation=sessionGeneration;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.converting'))}</p>`;
 try{
  // Ask for the derivative first so a refusal renders as a sentence, and the
  // second request for the same URL is a cache hit.
  await request(documentUrl(x),{method:'GET'});
  if(token!==convertedToken||generation!==sessionGeneration||viewerPath!==x.path||viewerTab!=='preview'||$('#viewer').classList.contains('hidden'))return;
  const image=new Image();
  image.className='viewer-image';
  image.alt=x.name;
  image.decoding='async';
  image.loading='eager';
  try{image.fetchPriority='high'}catch{}
  image.src=documentUrl(x);
  host.classList.add('viewer-media-stage');
  host.classList.add('viewer-media-loading');
  image.addEventListener('load',()=>{
   if(!host.isConnected||!host.contains(image))return;
   image.classList.remove('viewer-loading');
   host.classList.remove('viewer-media-loading');
  },{once:true});
  image.addEventListener('error',()=>{
   if(!host.isConnected||!host.contains(image))return;
   host.classList.remove('viewer-media-loading');
   host.classList.add('viewer-media-error');
  },{once:true});
  image.classList.add('viewer-loading');
  host.replaceChildren(image);
  mountViewerImage(host,image);
  if(image.complete&&image.naturalWidth){image.classList.remove('viewer-loading');host.classList.remove('viewer-media-loading')}
 }catch(error){
  if(token!==convertedToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
 }
}
// An archive is browsed inside the viewer, one level at a time, the way a folder
// works. Nothing is unpacked: a listing is metadata and a file is read on demand.
let archiveToken=0,archiveState=null,archiveLevelRows=[];
// A row from an archive listing, shaped like a file entry so the viewer, the
// details tab and the type checks all treat it the same way.
function archiveEntryOf(row){
 return {name:row.name,path:row.path,directory:!!row.directory,size:row.size||0,
         modified:row.modified||0,container:archiveState?.container?.path||'',
         type:row.type||'',tags:[],favorite:false};
}
async function loadArchiveListing(x,host,inner=''){
 const token=++archiveToken,generation=sessionGeneration;
 archiveState={container:x,inner,host,scope};
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.readingArchive'))}</p>`;
 try{
  const data=await json(`/api/v2/files/archive-list?scope=${encodeURIComponent(scope)}`
   +`&path=${encodeURIComponent(x.path)}&inner=${encodeURIComponent(inner)}`,
   {sessionGeneration:generation});
  if(token!==archiveToken||generation!==sessionGeneration)return;
  archiveState={container:x,inner:data.inner||'',host,scope,total:Number(data.total)||0};
  archiveLevelRows=Array.isArray(data.entries)?data.entries:[];
  renderArchiveLevel(host,archiveLevelRows);
 }catch(error){
  if(token!==archiveToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
 }
}
function archiveStep(inner){
 const state=archiveState;
 if(!state)return;
 loadArchiveListing(state.container,state.host,inner);
}
// A member opens in the same viewer. It carries `container` so every read routes
// through the member endpoint rather than a storage path.
function archiveOpenMember(row){
 const state=archiveState;
 if(!state)return;
 const entry=archiveEntryOf(row);
 if(inlineViewable(entry)){openArchiveMember(entry);return}
 location.href=archiveMemberUrl(state.container.path,row.path,true);
}
function renderArchiveLevel(host,entries){
 const state=archiveState;
 const inner=state?.inner||'';
 const parts=inner?inner.split('/'):[];
 const trail=`<button class="archive-crumb" data-archive-step="">`
  +`<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-archive"/></svg>${esc(state?.container.name||'')}</button>`
  +parts.map((part,index)=>`<span>/</span><button class="archive-crumb" `
   +`data-archive-step="${esc(parts.slice(0,index+1).join('/'))}">${esc(part)}</button>`).join('');
 const rows=entries.map(entry=>{
  const size=entry.directory?t('files.entryCount',entry.entries||0):fmt(entry.size||0);
  const stamp=entry.modified?dateTime(entry.modified):'';
  return `<tr class="${entry.directory?'archive-folder':'archive-file'}">`
   +`<td><button class="archive-open" data-archive-path="${esc(entry.path)}" `
   +`data-archive-directory="${entry.directory?'1':'0'}">`
   +`<svg viewBox="0 0 24 24" class="archive-icon" aria-hidden="true"><use href="#${entry.directory?'i-folder':'i-file'}"/></svg>`
   +`<span>${esc(entry.name)}</span></button></td>`
   +`<td>${esc(size)}</td><td class="archive-when">${esc(stamp)}</td>`
   +`<td>${entry.directory?'':`<button class="icon-button archive-get" `
    +`data-archive-get="${esc(entry.path)}" data-tip-key="menu.download">`
    +`<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-download"/></svg></button>`}</td></tr>`;
 }).join('');
 host.innerHTML=`<div class="archive-preview">`
  +`<div class="archive-trail" aria-label="${esc(t('nav.breadcrumb'))}">${trail}</div>`
  +(entries.length
    ?`<table class="archive-table"><thead><tr><th>${esc(t('detail.name'))}</th>`
     +`<th>${esc(t('detail.size'))}</th><th>${esc(t('col.modified'))}</th><th></th></tr></thead>`
     +`<tbody>${rows}</tbody></table>`
    :`<p class="viewer-text-status muted">${esc(t('preview.archiveEmpty'))}</p>`)
  +(state?.total?`<p class="archive-preview-count">${esc(t('preview.archiveCount',state.total))}</p>`:'')
  +`</div>`;
 for(const button of host.querySelectorAll('[data-archive-step]'))
  button.onclick=()=>archiveStep(button.dataset.archiveStep);
 for(const button of host.querySelectorAll('[data-archive-path]'))
  button.onclick=()=>{
   const target=entries.find(entry=>entry.path===button.dataset.archivePath);
   if(!target)return;
   if(target.directory)archiveStep(target.path);
   else archiveOpenMember(target);
  };
 for(const button of host.querySelectorAll('[data-archive-get]'))
  button.onclick=()=>{
   const container=archiveState?.container?.path;
   if(container)location.href=archiveMemberUrl(container,button.dataset.archiveGet,true);
  };
 applyTips(host);
}
// The backend reports why a preview is missing; each reason has its own wording.
function previewError(error){
 const known={'preview-disabled':'preview.disabled','preview-unavailable':'preview.backendDown',
              'preview-timeout':'preview.timeout','unsupported-media':'preview.unsupported',
              'media-too-large':'preview.tooLarge','preview-source-too-large':'preview.tooLarge',
              'preview-unsupported':'preview.cannotRender'};
 const key=known[error&&error.code];
 return key?t(key):(error&&error.message)||t('preview.cannotRender');
}
// PDF is rendered in-page with pdf.js. The plugin path is not usable here: our own
// X-Frame-Options/frame-ancestors headers block the browser's PDF viewer inside a
// same-origin <object>, and relaxing them would weaken clickjacking protection.
const PDF_VENDOR='/assets/vendor/pdfjs/';
// Zoom bounds are relative to the fit scale so a small page still zooms in and a
// poster-sized one still zooms out.
const PDF_ZOOM_HEADROOM=4;
// Pages beyond this distance from the viewport keep their placeholder and are
// released, so a 500-page scan does not hold 500 canvases.
const PDF_RENDER_MARGIN=1;
let pdfModule=null,pdfModulePromise=null;
async function pdfLibrary(){
 if(pdfModule)return pdfModule;
 if(!pdfModulePromise)pdfModulePromise=import(PDF_VENDOR+'pdf.mjs').then(module=>{
  module.GlobalWorkerOptions.workerSrc=PDF_VENDOR+'pdf.worker.mjs';
  pdfModule=module;
  return module;
 }).catch(error=>{pdfModulePromise=null;throw error});
 return pdfModulePromise;
}
let pdfSession=null,pdfToken=0;
// A slide deck in fullscreen behaves like a presentation: one whole slide fills the
// display and the arrows step between them, rather than a continuous scroll.
function presenting(){
 return viewerFullscreenActive()&&!!pdfSession?.landscape;
}
function releasePdf(){
 pdfToken++;
 const session=pdfSession;
 pdfSession=null;
 if(session){
  session.observer?.disconnect();
  for(const page of session.pages||[])page.render?.cancel?.();
  session.task?.cancel?.();
  session.document?.cleanup?.();
  session.document?.destroy?.();
 }
}
async function loadPdfPreview(x,host,sourceUrl){
 const token=++pdfToken,generation=sessionGeneration;
 releasePdf();
 pdfToken=token;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 let library;
 try{library=await pdfLibrary()}
 catch{
  if(token!==pdfToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(t('preview.pdfUnavailable'))}</p>`;
  return;
 }
 if(token!==pdfToken||generation!==sessionGeneration)return;
 let document_,task;
 try{
  task=library.getDocument({url:sourceUrl||previewUrl(x),cMapUrl:PDF_VENDOR+'cmaps/',cMapPacked:true,
                            standardFontDataUrl:PDF_VENDOR+'standard_fonts/',
                            withCredentials:true,isEvalSupported:false});
  document_=await task.promise;
 }catch(error){
  if(token!==pdfToken)return;
  const message=error&&error.name==='PasswordException'?t('preview.pdfLocked'):t('preview.pdfFailed');
  host.innerHTML=`<p class="viewer-text-status error">${esc(message)}</p>`;
  return;
 }
 if(token!==pdfToken||generation!==sessionGeneration){document_.destroy?.();return}
 host.innerHTML='<div class="viewer-pdf"><div class="pdf-pages" id="pdfPages" tabindex="0"></div>'+
  '<div class="pdf-bar">'+
  `<span class="pdf-count" id="pdfCount"></span>`+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="out" data-tip-key="viewer.zoomOut">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-out"/></svg></button>'+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="fit" data-tip-key="viewer.zoomFit">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-fit"/></svg></button>'+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="in" data-tip-key="viewer.zoomIn">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-in"/></svg></button>'+
  '<button class="icon-button pdf-fullscreen" data-tip-key="viewer.fullscreen">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-expand"/></svg></button></div></div>';
 const scroller=$('#pdfPages');
 pdfSession={task,document:document_,entry:x,zoom:'fit',fitted:1,host,scroller,pages:[],
             observer:null,landscape:false};
 await layoutPdfPages();
 bindPdfControls(host);
 applyTips(host);
}
// Every page gets a placeholder sized from its own viewport, so the scrollbar is
// correct before a single page has been rasterised.
async function layoutPdfPages(){
 const session=pdfSession;
 if(!session?.document)return;
 const token=pdfToken;
 const {document:document_,scroller}=session;
 const room=scroller.clientWidth-28||760;
 const first=await document_.getPage(1);
 if(token!==pdfToken||session!==pdfSession)return;
 const base=first.getViewport({scale:1});
 const frameHeight=scroller.clientHeight-28||900;
 const landscape=base.width>base.height;
 session.landscape=landscape;
 // Presentation mode shows one whole slide at a time, so it fits both axes. Normal
 // reading lets a landscape page use the full width and scroll.
 session.fitted=(landscape&&!presenting())
  ?room/base.width
  :Math.min(room/base.width,frameHeight/base.height);
 const scale=session.zoom==='fit'?session.fitted:session.zoom;
 session.observer?.disconnect();
 session.pages=[];
 const fragment=document.createDocumentFragment();
 for(let number=1;number<=document_.numPages;number++){
  const holder=document.createElement('div');
  holder.className='pdf-page';
  holder.dataset.pdfPage=String(number);
  // The first page's ratio is a good enough estimate until the page itself loads.
  holder.style.width=Math.round(base.width*scale)+'px';
  holder.style.height=Math.round(base.height*scale)+'px';
  fragment.append(holder);
  session.pages.push({number,holder,rendered:false,render:null,scale:0});
 }
 scroller.replaceChildren(fragment);
 // Snap scrolling is what makes a wheel flick or a swipe land on one whole slide.
 scroller.classList.toggle('pdf-presenting',presenting());
 if(typeof IntersectionObserver==='function'){
  const observer=new IntersectionObserver(entries=>{
   for(const entry of entries){
    const number=Number(entry.target.dataset.pdfPage);
    const page=session.pages[number-1];
    if(!page)continue;
    if(entry.isIntersecting)drawPdfPage(page);
   }
   reportPdfPosition();
  },{root:scroller,rootMargin:`${Math.round(frameHeight*PDF_RENDER_MARGIN)}px 0px`});
  for(const page of session.pages)observer.observe(page.holder);
  session.observer=observer;
 }else{
  // Older WebViews still get lazy PDF rendering through the scroll position.
  const renderNearby=()=>{
   const margin=frameHeight*PDF_RENDER_MARGIN,top=scroller.scrollTop-margin,bottom=scroller.scrollTop+scroller.clientHeight+margin;
   for(const page of session.pages){const pageTop=page.holder.offsetTop,pageBottom=pageTop+page.holder.offsetHeight;if(pageBottom>=top&&pageTop<=bottom)drawPdfPage(page)}
   reportPdfPosition();
  };
  scroller.addEventListener('scroll',renderNearby,{passive:true});session.observer={disconnect:()=>scroller.removeEventListener('scroll',renderNearby)};renderNearby();
 }
 reportPdfPosition();
}
function bindPdfControls(host){
 for(const button of host.querySelectorAll('.pdf-zoom'))
  button.onclick=()=>zoomPdf(button.dataset.pdfZoom);
 const expand=host.querySelector('.pdf-fullscreen');
 if(expand)expand.onclick=()=>toggleViewerFullscreen();
 const scroller=host.querySelector('.pdf-pages');
 if(scroller)scroller.addEventListener('scroll',()=>{
  clearTimeout(pdfSession?.positionTimer);
  if(pdfSession)pdfSession.positionTimer=setTimeout(reportPdfPosition,90);
 });
}
// Which page fills the viewport right now, and how to move to a neighbour.
function currentPdfPage(){
 const session=pdfSession;
 if(!session?.document)return 1;
 const {scroller}=session;
 const middle=scroller.scrollTop+scroller.clientHeight/2;
 let current=1;
 for(const page of session.pages){
  if(page.holder.offsetTop<=middle)current=page.number;
  else break;
 }
 return current;
}
function stepPdfSlide(delta){
 const session=pdfSession;
 if(!session?.document)return false;
 const next=session.pages[currentPdfPage()-1+delta];
 if(!next)return false;
 next.holder.scrollIntoView({block:'start',behavior:'smooth'});
 return true;
}
// The label follows the page nearest the middle of the scroller.
function reportPdfPosition(){
 const session=pdfSession;
 const label=$('#pdfCount');
 if(!session?.document||!label)return;
 label.textContent=t('viewer.position',currentPdfPage(),session.document.numPages);
}
function zoomPdf(mode){
 const session=pdfSession;
 if(!session?.document)return;
 if(mode==='fit')session.zoom='fit';
 else{
  const fitted=session.fitted||1;
  const upper=Math.min(PDF_ZOOM_HEADROOM*Math.max(fitted,1),12);
  const lower=Math.max(0.1,Math.min(fitted,1)*0.25);
  const current=typeof session.zoom==='number'?session.zoom:fitted;
  session.zoom=Math.min(upper,Math.max(lower,current*(mode==='in'?1.25:0.8)));
 }
 // Hold the reading position across a zoom change.
 const {scroller}=session;
 const anchor=scroller.scrollHeight?scroller.scrollTop/scroller.scrollHeight:0;
 layoutPdfPages().then(()=>{
  if(pdfSession===session)scroller.scrollTop=anchor*scroller.scrollHeight;
 });
}
// One canvas plus a selectable text layer per page, drawn only when in view.
async function drawPdfPage(entry){
 const session=pdfSession;
 if(!session?.document||entry.rendered)return;
 const token=pdfToken;
 const scale=session.zoom==='fit'?session.fitted:session.zoom;
 if(entry.scale===scale)return;
 entry.rendered=true;
 let page;
 try{page=await session.document.getPage(entry.number)}
 catch{entry.rendered=false;return}
 if(token!==pdfToken||session!==pdfSession)return;
 const ratio=Math.min(window.devicePixelRatio||1,2);
 const viewport=page.getViewport({scale});
 entry.holder.style.width=Math.round(viewport.width)+'px';
 entry.holder.style.height=Math.round(viewport.height)+'px';
 const canvas=document.createElement('canvas');
 canvas.className='pdf-canvas';
 canvas.width=Math.floor(viewport.width*ratio);
 canvas.height=Math.floor(viewport.height*ratio);
 canvas.style.width=Math.round(viewport.width)+'px';
 canvas.style.height=Math.round(viewport.height)+'px';
 canvas.setAttribute('role','img');
 canvas.setAttribute('aria-label',t('preview.pdfPage',entry.number,session.document.numPages));
 const task=page.render({canvasContext:canvas.getContext('2d',{alpha:false}),
                         viewport:page.getViewport({scale:scale*ratio})});
 entry.render=task;
 try{await task.promise}
 catch(error){
  entry.rendered=false;
  if(error?.name!=='RenderingCancelledException')return;
  return;
 }
 if(token!==pdfToken||session!==pdfSession)return;
 entry.holder.replaceChildren(canvas);
 entry.scale=scale;
 // The text layer is what makes a converted document selectable and searchable.
 try{
  const library=await pdfLibrary();
  if(token!==pdfToken||session!==pdfSession)return;
  const layer=document.createElement('div');
  layer.className='textLayer';
  const text=new library.TextLayer({textContentSource:page.streamTextContent(),
                                    container:layer,viewport});
  await text.render();
  if(token!==pdfToken||session!==pdfSession)return;
  layer.style.setProperty('--total-scale-factor',String(scale));
  entry.holder.append(layer);
 }catch{/* selection is a bonus; the rendered page still stands on its own */}
}
async function stepViewer(delta){
 // While presenting, the arrows advance the slide rather than leaving the deck.
 if(presenting()&&stepPdfSlide(delta))return;
 const {rows,index}=viewerNeighbours();
 const next=rows[index+delta];
 if(!next)return;
 if(next.encrypted_vault_item){await openVaultListItem(next);return}
 if(viewerMember)viewerMember=next;
 viewerPath=next.path;
 renderViewer();
}
// A file taken out of an archive, shown in the same viewer. Closing it returns to
// the listing it came from rather than to the folder.
let viewerMember=null,viewerReturn=null,viewerReturnFocus=null;
function focusIfVisible(node){
 if(!node||!node.isConnected||node.hidden||node.getAttribute('aria-hidden')==='true')return false;
 const style=getComputedStyle(node);if(style.display==='none'||style.visibility==='hidden')return false;
 try{node.focus({preventScroll:true});return document.activeElement===node}catch{return false}
}
function focusableIn(root){
 return [...root.querySelectorAll('button:not([disabled]),[href],input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])')].filter(node=>{const style=getComputedStyle(node);return !node.hidden&&style.display!=='none'&&style.visibility!=='hidden'})
}
function trapFocus(root,event){
 if(event.key!=='Tab')return;
 const nodes=focusableIn(root);if(!nodes.length){event.preventDefault();return}
 const current=document.activeElement,index=nodes.indexOf(current);
 if(event.shiftKey?(index<=0||current===root):(index===nodes.length-1||!root.contains(current))){event.preventDefault();focusIfVisible(event.shiftKey?nodes[nodes.length-1]:nodes[0])}
}
function openArchiveMember(entry){
 viewerMember=entry;
 viewerReturn={container:archiveState?.container,inner:archiveState?.inner||''};
 viewerPath=entry.path;viewerTab='preview';
 renderViewer();
 $('#viewerClose').focus();
}
function setViewerScrollLock(locked){
 // One owner for the page scroll lock. It used to be set in openViewer and
 // cleared in closeViewer, but closeViewer returns early when an archive
 // member hands control back to its parent listing, and a later leak of that
 // path left body.viewer-open behind with overflow:hidden still applied --
 // the page then refused to scroll until reload.
 const open=locked&&!document.getElementById('viewer')?.classList.contains('hidden');
 document.body.classList.toggle('viewer-open',!!open);
 if(!open)document.body.classList.remove('viewer-maximised');
}
function openViewer(x,initialTab='preview'){
 if($('#viewer').classList.contains('hidden')){
  const active=document.activeElement;
  viewerReturnFocus=active&&active!==document.body&&!$('#viewer').contains(active)?active:null;
 }
 viewerMember=null;viewerReturn=null;
 if(x?.encrypted_vault_item)vaultViewerEntry=x;
 else vaultViewerEntry=null;
 if(archiveState?.container?.path!==x.path)archiveState=null;
 viewerPath=x.path;viewerTab=initialTab;
 $('#viewer').classList.remove('hidden');
 setViewerScrollLock(true);
 showViewerChrome();
 renderViewer();
 prefetchNeighbours();
 $('#viewerClose').focus();
}
function showViewerChrome(){
 const viewer=$('#viewer');
 if(!viewer)return;
 viewer.classList.remove('viewer-chrome-hidden');
 viewer.classList.add('viewer-chrome-on');
 // Handing the timer back to the player keeps a single owner of the idle state,
 // so the header cannot linger after the control bar has gone.
 if(viewerPlayer)viewerPlayer.showChrome();
 else if(viewerChromeTimer){clearTimeout(viewerChromeTimer);viewerChromeTimer=0}
}
let viewerChromeTimer=0;
// A phone has no hover, so the chrome is a deliberate state: a tap in the middle
// brings it in and the next tap, or a short idle while playing, takes it away.
function toggleViewerChrome(){
 const viewer=$('#viewer');
 if(!viewer)return;
 if(viewer.classList.contains('viewer-chrome-on')){
  viewer.classList.remove('viewer-chrome-on');
  viewer.classList.add('viewer-chrome-hidden');
  viewerPlayer?.hideChrome();
 }else showViewerChrome();
}
function closeViewer(){
 releaseViewerImage();
 vaultViewerOpenSequence++;viewerCommentsToken++;
 // Resume deferred thumbnail jobs after the synchronous close/lock has settled.
 Promise.resolve().then(()=>{if(vaultKey&&!vaultPlaybackBusy()){vaultThumbnailSession?.pump();startVaultUploadThumbnailDrain()}});
 // A member returns to the archive listing it was opened from; only then does the
 // second close leave the viewer entirely.
 if(viewerMember&&viewerReturn?.container){
  const back=viewerReturn;
  viewerMember=null;viewerReturn=null;
  releasePdf();
  releaseViewerPlayer();
  viewerPath=back.container.path;
  loadArchiveListing(back.container,$('#viewerBody'),back.inner);
  $('#viewerTitle').textContent=back.container.name;
  for(const button of $$('.viewer-tab'))
   button.setAttribute('aria-selected',String(button.dataset.viewerTab==='preview'));
  viewerTab='preview';
  $('#viewerPrev').disabled=true;$('#viewerNext').disabled=true;
  $('#viewerPrev').classList.add('hidden');$('#viewerNext').classList.add('hidden');
  $('#viewerCount').textContent='';
  focusIfVisible($('#viewerClose'));
  return;
 }
 viewerMember=null;viewerReturn=null;
 releasePdf();
 releaseHwpPreview();
 releaseVaultPptx();
 releaseViewerPlayer();
 if(document.fullscreenElement&&document.exitFullscreen)document.exitFullscreen().catch(()=>{});
 else if(document.webkitFullscreenElement&&document.webkitExitFullscreen)document.webkitExitFullscreen();
 document.body.classList.remove('viewer-maximised');
 $('#viewer').classList.add('hidden');
 $('#viewer').classList.remove('viewer-details','viewer-player-active','viewer-chrome-on','viewer-chrome-hidden','viewer-edge-left-on','viewer-edge-right-on');
 setViewerScrollLock(false);
 $('#viewerBody').replaceChildren();
 $('#viewerBody').style.backgroundImage='';
 $('#viewerPrev').classList.remove('hidden');$('#viewerNext').classList.remove('hidden');
 viewerCache.clear();
 archiveLevelRows=[];
 const secureItemId=vaultViewerEntry?.vault_item_id||vaultItemIdFromPath(viewerPath),stream=vaultViewerStreams.get(secureItemId),secureViewer=vaultViewerUrls.get(secureItemId);
 if(stream){stopVaultViewerStream(stream);vaultViewerStreams.delete(secureItemId)}
 if(secureViewer){releaseVaultViewerUrl(secureViewer);vaultViewerUrls.delete(secureItemId)}
 vaultViewerEntry=null;
 viewerPath='';
 const restore=viewerReturnFocus;viewerReturnFocus=null;
 queueMicrotask(()=>{if(!focusIfVisible(restore))focusIfVisible($('#filesPage:not(.hidden) #fileList [data-path]'))});
}
function showDetails(x){
 if(!x.directory&&inlineViewable(x)){openViewer(x,'details');return}
 modal(`<h2 id="modalTitle">${esc(x.name)}</h2>${viewerDetails(x)}`);
}
// Real fullscreen, so a slide deck or a scan fills the display. The API is only
// available from a user gesture, and Safari on iPhone may refuse it, so a failure
// falls back to a maximised in-page layout instead of showing an error.
function viewerFullscreenActive(){
 return !!(document.fullscreenElement||document.webkitFullscreenElement)||document.body.classList.contains('viewer-maximised');
}
async function toggleViewerFullscreen(){
 const shell=$('#viewer');
 if(!shell)return;
 if(viewerFullscreenActive()){
  if(document.fullscreenElement&&document.exitFullscreen)await document.exitFullscreen().catch(()=>{});
  else if(document.webkitFullscreenElement&&document.webkitExitFullscreen)document.webkitExitFullscreen();
  document.body.classList.remove('viewer-maximised');
 }else{
  const request=shell.requestFullscreen||shell.webkitRequestFullscreen;
  try{
   if(!request)throw Error('fullscreen-unavailable');
   try{await request.call(shell,{navigationUI:'hide'})}
   catch{await request.call(shell)}
  }catch{document.body.classList.add('viewer-maximised')}
 }
 syncFullscreenIcons();
}
function syncFullscreenIcons(){
 const active=viewerFullscreenActive();
 const viewer=$('#viewer');
 if(viewer)viewer.classList.toggle('viewer-fullscreen-active',active);
 viewerPlayer?.syncFullscreen();
 for(const button of $$('.pdf-fullscreen,#viewerFullscreen')){
  setIcon(button,active?'i-collapse':'i-expand');
  setTip(button,active?'viewer.exitFullscreen':'viewer.fullscreen');
  button.setAttribute('aria-pressed',String(active));
 }
 // A fullscreen change alters the available room, so the pages need remeasuring.
 if(pdfSession?.document)layoutPdfPages();
 // Either direction changes what is on screen, so the chrome announces itself and
 // then retires on the usual timer instead of leaving the user hunting for a way out.
 showViewerChrome();
}
document.addEventListener('fullscreenchange',syncFullscreenIcons);
document.addEventListener('webkitfullscreenchange',syncFullscreenIcons);
function bindViewer(){
 if(!$('#viewer'))return;
 const tabs=$('.viewer-tabs');if(tabs&&!tabs.querySelector('[data-viewer-tab="comments"]')){const button=document.createElement('button');button.className='viewer-tab';button.type='button';button.dataset.viewerTab='comments';button.setAttribute('role','tab');button.setAttribute('aria-selected','false');button.dataset.i18n='viewer.comments';button.textContent=t('viewer.comments');tabs.append(button)}
 const viewer=$('#viewer');
 $('#viewerClose').onclick=closeViewer;
 $('#viewerPrev').onclick=()=>stepViewer(-1);
 $('#viewerNext').onclick=()=>stepViewer(1);
 $('#viewerFullscreen').onclick=toggleViewerFullscreen;
 $('#viewerEdit').onclick=()=>{
  const x=viewerMember||items.find(item=>item.path===viewerPath);
  if(x)openOffice(x);
 };
$('#viewerDownload').onclick=()=>{
  if(viewerMember){location.href=previewUrl(viewerMember,'download');return}
  if(vaultViewerEntry?.encrypted_vault_archive_member){const stored=vaultViewerUrls.get(vaultViewerEntry.vault_item_id);if(stored){const link=document.createElement('a');link.href=stored.url;link.download=vaultViewerEntry.name.split(/[\\/]/).pop()||'secure-file';document.body.append(link);link.click();link.remove()}return}
  const x=items.find(item=>item.path===viewerPath);
  if(x?.encrypted_vault_item){
   const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id);
   if(item)downloadVaultItem(item);
   return;
  }
  if(x)location.href=previewUrl(x,'download');
 };
 for(const button of $$('.viewer-tab'))button.onclick=()=>{viewerTab=button.dataset.viewerTab;showViewerChrome();renderViewer()};
 // Hover zones, not an always-visible arrow pair: nothing overlaps the picture
 // until the pointer actually reaches the left or right margin of the stage.
 const shell=viewer.querySelector('.viewer-shell');
 if(shell&&!shell.querySelector('.viewer-edge')){
  for(const side of ['left','right']){
   const zone=document.createElement('div');
   zone.className='viewer-edge viewer-edge-'+side;
   zone.setAttribute('aria-hidden','true');
   zone.addEventListener('pointerenter',event=>{
    if(event.pointerType==='touch')return;
    viewer.classList.add('viewer-edge-'+side+'-on');
   });
   zone.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-'+side+'-on'));
   // The zone sits above the stage, so a click inside it must still step, otherwise
   // the margin would become a dead strip.
   zone.addEventListener('click',event=>{
    if(event.target!==zone)return;
    const button=$(side==='left'?'#viewerPrev':'#viewerNext');
    if(button&&!button.disabled&&!button.classList.contains('hidden'))stepViewer(side==='left'?-1:1);
   });
   const nav=$(side==='left'?'#viewerPrev':'#viewerNext');
   shell.insertBefore(zone,nav);
  }
 }
 for(const button of ['#viewerPrev','#viewerNext']){
  const nav=$(button);
  if(!nav)continue;
  // Keeping the arrow visible while the pointer is on it prevents the flicker of
  // leaving the zone and entering the button.
  const side=button==='#viewerPrev'?'left':'right';
  nav.addEventListener('pointerenter',()=>viewer.classList.add('viewer-edge-'+side+'-on'));
  nav.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-'+side+'-on'));
 }
 viewer.addEventListener('pointermove',event=>{if(event.pointerType!=='touch')showViewerChrome()},{passive:true});
 viewer.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-left-on','viewer-edge-right-on'));
 viewer.addEventListener('focusin',showViewerChrome);
 viewer.addEventListener('click',event=>{
  if(event.target===viewer){closeViewer();return}
  // With a player on stage the player owns the tap: it decides between showing the
  // chrome, toggling playback and a double-tap seek.
  if(viewerPlayer&&event.target.closest('.sp-player'))return;
  // A still image has no player, so the stage itself carries the toggle on touch.
  if(matchMedia('(hover:none)').matches&&event.target.closest('.viewer-media-stage')){toggleViewerChrome();return}
  showViewerChrome();
 });
 viewer.addEventListener('touchstart',event=>{
  if(viewerPlayer&&event.target.closest('.sp-player'))return;
  showViewerChrome();
 },{passive:true});
 document.addEventListener('keydown',event=>{
  if($('#viewer').classList.contains('hidden')||event.defaultPrevented||$('#modal')?.open)return;
  if(event.key==='Tab'){trapFocus(viewer,event);return}
  const target=event.target;if(target instanceof HTMLInputElement||target instanceof HTMLTextAreaElement||target instanceof HTMLSelectElement||target?.isContentEditable){if(event.key!=='Escape')return}
  if(event.ctrlKey||event.metaKey||event.altKey)return;
  if(event.key===' '&&target?.closest?.('button,[role=button]'))return;
  if(viewerImage?.handleKey(event))return;
  if(event.key==='Escape'){
   if(document.fullscreenElement&&document.exitFullscreen){event.preventDefault();document.exitFullscreen().catch(()=>{});return}
   if(document.webkitFullscreenElement&&document.webkitExitFullscreen){event.preventDefault();document.webkitExitFullscreen();return}
   if(document.body.classList.contains('viewer-maximised')){event.preventDefault();document.body.classList.remove('viewer-maximised');syncFullscreenIcons();return}
   event.preventDefault();closeViewer()
  }
  else if(event.key==='ArrowLeft'){event.preventDefault();if(viewerPlayer){viewerPlayer.nudge(-10);viewerPlayer.showChrome()}else stepViewer(-1)}
  else if(event.key==='ArrowRight'){event.preventDefault();if(viewerPlayer){viewerPlayer.nudge(10);viewerPlayer.showChrome()}else stepViewer(1)}
  // With a player on stage the file-stepping shortcut moves to the bracket keys, so
  // scrubbing and browsing never compete for the same arrow.
  else if(event.key==='['||event.key==='PageUp'&&viewerPlayer){event.preventDefault();stepViewer(-1)}
  else if(event.key===']'||event.key==='PageDown'&&viewerPlayer){event.preventDefault();stepViewer(1)}
  else if(event.key==='>'&&viewerPlayer){event.preventDefault();viewerPlayer.cycleRate(1)}
  else if(event.key==='<'&&viewerPlayer){event.preventDefault();viewerPlayer.cycleRate(-1)}
  else if(event.key.toLowerCase()==='k'&&viewerPlayer){event.preventDefault();viewerPlayer.toggle();viewerPlayer.showChrome()}
  else if(event.key.toLowerCase()==='m'&&viewerPlayer){event.preventDefault();viewerPlayer.media.muted=!viewerPlayer.media.muted;viewerPlayer.showChrome()}
  else if(event.key==='j'&&viewerPlayer){event.preventDefault();viewerPlayer.nudge(-10)}
  else if(event.key==='l'&&viewerPlayer){event.preventDefault();viewerPlayer.nudge(10)}
  else if(event.key===' '||event.key==='PageDown'){if(viewerPlayer){event.preventDefault();viewerPlayer.toggle();viewerPlayer.showChrome()}else if(pdfSession?.document){event.preventDefault();stepPdfSlide(1)}}
  else if(event.key==='PageUp'){if(pdfSession?.document){event.preventDefault();stepPdfSlide(-1)}}
  else if(event.key.toLowerCase()==='f'){event.preventDefault();toggleViewerFullscreen()}
  else if(event.key.toLowerCase()==='i'){event.preventDefault();viewerTab=viewerTab==='details'?'preview':'details';renderViewer()}
 });
}
bindViewer();
let modalReturnFocus=null;
function modal(html){
 const dialog=$('#modal');
 if(!dialog.open){const active=document.activeElement;modalReturnFocus=active&&active!==document.body&&!dialog.contains(active)?active:null}
 $('#modalBody').innerHTML=html;
 if(!dialog.open)dialog.showModal();
 window.ShNASUX?.enter(dialog,'dialog');
 if(window.ShNASUX)window.ShNASUX.focusDialog(dialog,$('#modalBody'));
 else queueMicrotask(()=>{if(!dialog.open)return;const body=$('#modalBody');const first=body.querySelector('[autofocus]:not([disabled])')||body.querySelector('input:not([disabled]):not([type="hidden"]),select:not([disabled]),textarea:not([disabled]),button:not([disabled])')||$('#closeModal');focusIfVisible(first)})
}
const modalDialog=$('#modal');
modalDialog?.addEventListener('keydown',event=>{if(event.key==='Tab')trapFocus(modalDialog,event)});
modalDialog?.addEventListener('close',()=>{if(modalDialog.open)return;const restore=modalReturnFocus;modalReturnFocus=null;queueMicrotask(()=>{if(!modalDialog.open&&modalReturnFocus===null)focusIfVisible(restore)})});
let draggedPaths=[],draggedVaultPaths=[],vaultDragRenderPending=false,vaultDragBrowsePath="";
// Internal drag and drop: move rows into a folder row, or up via the breadcrumb.
function bindRowDrag(row,entry){
 row.addEventListener('dragstart',event=>{
  if(scopeAccess()==='read'){event.preventDefault();return}
  draggedPaths=selected.has(entry.path)?[...selected]:[entry.path];
  event.dataTransfer.effectAllowed='move';
  event.dataTransfer.setData('application/x-shnas-paths',JSON.stringify(draggedPaths));
  event.dataTransfer.setData('text/plain',entry.name);
  row.classList.add('dragging');
 });
 row.addEventListener('dragend',()=>{row.classList.remove('dragging');clearDropTargets();draggedPaths=[]});
 if(!entry.directory)return;
 row.addEventListener('dragover',event=>{
  if(!isInternalDrag(event)||!canDropInto(entry.path))return;
  event.preventDefault();event.stopPropagation();
  event.dataTransfer.dropEffect='move';
  row.classList.add('drop-target');
 });
 row.addEventListener('dragleave',()=>row.classList.remove('drop-target'));
 row.addEventListener('drop',event=>{
  if(!isInternalDrag(event)||!canDropInto(entry.path))return;
  event.preventDefault();event.stopPropagation();
  row.classList.remove('drop-target');
  moveDragged(entry.path);
 });
}
function isInternalDrag(event){
 return [...(event.dataTransfer?.types||[])].includes('application/x-shnas-paths');
}
function isVaultInternalDrag(event){
 return draggedVaultPaths.length>0||[...(event.dataTransfer?.types||[])].includes('application/x-shnas-vault-entries');
}
function restoreVaultDraggedPaths(event){
 if(draggedVaultPaths.length)return;
 try{const values=JSON.parse(event.dataTransfer?.getData('application/x-shnas-vault-entries')||'[]');if(Array.isArray(values))draggedVaultPaths=values.filter(value=>typeof value==='string')}
 catch{}
}
function vaultDraggedEntries(){
 return draggedVaultPaths.map(value=>items.find(item=>item.path===value)).filter(entry=>entry&&(entry.encrypted_vault_item||entry.encrypted_vault_folder));
}
function bindVaultRowDrag(row,entry){
 row.addEventListener('dragstart',event=>{
  const candidates=selected.has(entry.path)?[...selected].map(value=>items.find(item=>item.path===value)).filter(Boolean):[entry];
  if(!candidates.length||candidates.some(value=>!(value.encrypted_vault_item||value.encrypted_vault_folder)||value.vault_id!==entry.vault_id)){event.preventDefault();return}
  draggedVaultPaths=candidates.map(value=>value.path);vaultDragBrowsePath=path;
  event.dataTransfer.effectAllowed='move';
  event.dataTransfer.setData('application/x-shnas-vault-entries',JSON.stringify(draggedVaultPaths));
  event.dataTransfer.setData('text/plain',entry.name);
  row.classList.add('dragging');
 });
 row.addEventListener('dragend',()=>{row.classList.remove('dragging');clearDropTargets();draggedVaultPaths=[];if(vaultDragRenderPending){vaultDragRenderPending=false;renderFiles()}else if(gallery&&vaultGalleryVirtualState)renderVaultGalleryWindow(vaultGalleryVirtualState,true);else if(secureFileVirtualMode())secureFileVirtualWindow(fileRenderToken,true)});
 if(!entry.encrypted_vault_folder)return;
 const destination=vaultFolderSubpath(entry.path);
 row.addEventListener('dragover',event=>{
  if(!isVaultInternalDrag(event)||!canDropVaultInto(destination))return;
  event.preventDefault();event.stopPropagation();event.dataTransfer.dropEffect='move';row.classList.add('drop-target');
 });
 row.addEventListener('dragleave',()=>row.classList.remove('drop-target'));
 row.addEventListener('drop',event=>{
  restoreVaultDraggedPaths(event);if(!isVaultInternalDrag(event)||!canDropVaultInto(destination))return;
  event.preventDefault();event.stopPropagation();row.classList.remove('drop-target');void moveVaultDragged(destination);
 });
}
function canDropVaultInto(destination){
 const clean=vaultLogicalPath(destination),entries=vaultDraggedEntries();if(!entries.length||!vaultMeta||entries.some(entry=>entry.vault_id!==vaultMeta.id))return false;
 let changed=false;
 for(const entry of entries){
  if(entry.encrypted_vault_folder){const source=vaultLogicalPath(vaultFolderSubpath(entry.path));if(!source||clean===source||clean.startsWith(source+'/'))return false;if(vaultJoinMovePath(clean,source)!==source)changed=true;continue}
  const meta=vaultNames.get(entry.vault_item_id),name=vaultLogicalPath(meta?.name||'');if(!name){changed=true;continue}const slash=name.lastIndexOf('/'),parent=slash<0?'':name.slice(0,slash);if(parent!==clean)changed=true;
 }
 return changed;
}
async function moveVaultDragged(destination){
 const paths=[...draggedVaultPaths];draggedVaultPaths=[];if(!paths.length)return;
 const entries=paths.map(value=>items.find(item=>item.path===value)).filter(entry=>entry&&(entry.encrypted_vault_item||entry.encrypted_vault_folder));if(!entries.length)return;
 try{await moveVaultEntriesWithinFolder(entries,destination);selected.clear();syncSelectionUi()}
 catch(error){toast(error.message,true)}
 finally{clearDropTargets()}
}
// Pick a destination from the folder tree instead of typing a path by hand.
function folderPicker(mode,paths){
 if(!paths.length)return;
 let current='';
 const blocked=destination=>paths.some(p=>p===destination||destination.startsWith(p+'/'));
 const endpoint=mode==='copy'?'/api/v2/files/copy':'/api/v2/files/move';
 modal(`<h2 id="modalTitle">${esc(t(mode==='copy'?'picker.copyTitle':'picker.moveTitle'))}</h2>`
  +`<p class="muted">${esc(t('picker.subtitle',paths.length))}</p>`
  +`<nav id="pickerCrumbs" class="picker-crumbs" aria-label="${esc(t('picker.breadcrumb'))}"></nav>`
  +`<div id="pickerList" class="picker-list" role="listbox" aria-label="${esc(t('picker.folders'))}"></div>`
  +`<p id="pickerStatus" class="muted" role="status"></p>`
  +`<div class="modal-actions"><button id="pickerConfirm" class="lime">${esc(t('picker.confirm'))}</button></div>`);
 const listNode=$('#pickerList'),statusNode=$('#pickerStatus');
 const rootLabel=()=>{const folder=teamFolders.find(f=>'team:'+f.id===scope);return folder?folder.name:(scope==='home'?'Home':'Shared')};
 const drawCrumbs=()=>{
  const parts=current?current.split('/'):[];
  const trail=[{label:rootLabel(),target:''}]
   .concat(parts.map((part,i)=>({label:part,target:parts.slice(0,i+1).join('/')})));
  $('#pickerCrumbs').innerHTML=trail.map((crumb,i)=>
   `${i?'<span aria-hidden="true">/</span>':''}<button type="button" data-crumb="${esc(crumb.target)}">${esc(crumb.label)}</button>`).join('');
  for(const button of $$('#pickerCrumbs button'))button.onclick=()=>browse(button.dataset.crumb);
 };
 const browse=async next=>{
  current=next;drawCrumbs();
  statusNode.textContent=t('picker.loading');
  try{
   const d=await json(`/api/v2/files/list?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(current)}`);
   const folders=(d.items||[]).filter(item=>item.directory);
   listNode.innerHTML=folders.length?folders.map(folder=>
    `<button type="button" class="picker-row" data-open="${esc(folder.path)}" ${blocked(folder.path)?'disabled':''}>`
    +`<span class="type folder" aria-hidden="true">${fileIconSvg('folder')}</span><b>${esc(folder.name)}</b></button>`).join(''):'';
   statusNode.textContent=folders.length?t('picker.here',rootLabel(),current):t('picker.empty');
   for(const button of $$('#pickerList [data-open]'))button.onclick=()=>browse(button.dataset.open);
  }catch(e){listNode.replaceChildren();statusNode.textContent=e.message}
 };
 $('#pickerConfirm').onclick=async()=>{
  if(blocked(current)){toast(t('error.invalid-destination'),true);return}
  const failed=[];
  for(const path of paths){
   try{if(me?.guest&&mode==='copy')throw Error(t('guest.folderForbidden'));const password=await guestFilePasswordFor(path);if(me?.guest&&!password)return;await post(endpoint,guestFileMutationBody({scope,path,destination:current},password),{headers:guestFileRequestHeaders(password)})}catch(e){failed.push(`${path}: ${e.message}`)}
  }
  $('#modal').close();
  toast(failed.length?failed.join(' / '):t('toast.done'),!!failed.length);
  loadFiles();loadQuota();
 };
 browse('');
}
function canDropInto(destination){
 if(!draggedPaths.length)return false;
 // Refuse a folder dropped onto itself or into its own subtree.
 return !draggedPaths.some(path=>path===destination||destination.startsWith(path+'/'));
}
function clearDropTargets(){
 for(const node of $$('.drop-target'))node.classList.remove('drop-target');
}
async function moveDragged(destination){
 const paths=[...draggedPaths];
 draggedPaths=[];
 if(!paths.length)return;
 const failed=[];
 for(const path of paths){
  try{const password=await guestFilePasswordFor(path);if(me?.guest&&!password)return;await post('/api/v2/files/move',guestFileMutationBody({scope,path,destination},password),{headers:guestFileRequestHeaders(password)});}
  catch(error){failed.push(error.message)}
 }
 selected.clear();
 loadFiles();loadQuota();
 if(failed.length)toast(failed[0],true);
 else toast(t('drag.moved',paths.length));
}
function renamedPath(oldPath,name){
 const slash=oldPath.lastIndexOf('/');
 return slash<0?name:oldPath.slice(0,slash+1)+name;
}
function applyLocalRename(entry,name){
 const current=items.find(item=>item.path===entry.path);
 if(!current)return;
 const nextPath=renamedPath(entry.path,name);
 if(selected.delete(entry.path))selected.add(nextPath);
 if(lastPicked===entry.path)lastPicked=nextPath;
 current.path=nextPath;
 current.name=name;
 renderFiles();
}
function vaultSubfolderItemIds(entry){
 const prefix=vaultLogicalPath(vaultFolderSubpath(entry?.path||''));
 return (vaultMeta?.items||[]).filter(item=>{
  const name=vaultLogicalPath(vaultNames.get(item.id)?.name||'');
  return name===prefix||name.startsWith(prefix+'/');
 }).map(item=>item.id);
}
function applyLocalVaultSubfolderDelete(entry,deletedIds=[]){
 const ids=new Set(deletedIds),prefix=vaultLogicalPath(vaultFolderSubpath(entry?.path||''));
 if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(item=>!ids.has(item.id));
 for(const id of ids){vaultNames.delete(id);selected.delete(vaultItemPath(entry.vault_id,id))}
 const remaining=vaultSubfolderItemIds(entry).length>0;
 items=items.filter(item=>{
  if(item.encrypted_vault_item&&ids.has(item.vault_item_id))return false;
  return !(item.encrypted_vault_folder&&item.path===entry.path&&!remaining);
 });
 selected.delete(entry.path);
 renderFiles();
}
function applyLocalDelete(entry){
 if(!entry)return;
 if(entry.encrypted_vault_folder){applyLocalVaultSubfolderDelete(entry,vaultSubfolderItemIds(entry));return}
 if(entry.encrypted_vault_item){
  const itemId=entry.vault_item_id;
  if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(item=>item.id!==itemId);
  vaultNames.delete(itemId);selected.delete(entry.path);
  items=items.filter(item=>item.vault_item_id!==itemId);
  renderFiles();return;
 }
 const target=String(entry.path||''),directory=!!entry.directory;
 items=items.filter(item=>item.path!==target&&!(directory&&String(item.path||'').startsWith(target+'/')));
 for(const value of [...selected])if(value===target||(directory&&value.startsWith(target+'/')))selected.delete(value);
 if(fileListPaged){
  const removed=1;
  fileListTotal=Math.max(items.length,fileListTotal-removed);
  if(entry.directory)fileListFolders=Math.max(0,fileListFolders-1);
 }
 renderFiles();
}
async function renameFile(entry,name,headers={}){
 const password=headers['X-SHNAS-Guest-File-Password']||headers['x-shnas-guest-file-password']||'';
 await post('/api/v2/files/rename',guestFileMutationBody({scope,path:entry.path,name},password),{headers});
 // Render the acknowledged mutation before the follow-up list request. This is
 // important for team folders, where another in-flight list can otherwise leave
 // the old row visible until a manual refresh.
 applyLocalRename(entry,name);
}
function closeRowMenu(restoreFocus=true){
 const open=$('#rowMenu');
 if(!open)return;
 const owner=open.dataset.owner&&document.querySelector(`[data-menu-for="${open.dataset.owner}"]`);
 open.remove();
 if(owner)owner.setAttribute('aria-expanded','false');
 if(restoreFocus)focusIfVisible(owner);
}
document.addEventListener('click',event=>{
 const menu=$('#rowMenu');
 if(!menu)return;
 if(!menu.contains(event.target)&&!event.target.closest('[data-menu-for]'))closeRowMenu();
});
document.addEventListener('click',event=>{
 if(!me?.guest||!activeActionFile||!$('#rowMenu'))return;
 const button=event.target.closest('#delete,#rename');
 if(!button)return;
 event.preventDefault();event.stopImmediatePropagation();
 const file=activeActionFile;closeRowMenu();
 if(button.id==='rename'){
  promptForm(t('menu.rename'),file.name,async value=>{const password=await guestFilePasswordFor(file.name);if(!password)return;await renameFile(file,value,guestFileRequestHeaders(password))});
  return;
 }
 (async()=>{if(!confirm(t('confirm.trash')))return;const password=await guestFilePasswordFor(file.name);if(!password)return;try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(file.path)}`,{method:'DELETE',headers:guestFileRequestHeaders(password)});applyLocalDelete(file);toast(t('toast.trashed'));void loadFiles();void loadQuota()}catch(error){toast(error.message,true)}})();
},true);
document.addEventListener('click',event=>{
 if(!me?.guest||!event.target.closest('#deleteSelected'))return;
 event.preventDefault();event.stopImmediatePropagation();const paths=[...selected];if(!paths.length)return;
 (async()=>{if(!confirm(t('confirm.trashMany',paths.length)))return;const failed=[];for(const target of paths){const password=await guestFilePasswordFor(target);if(!password)return;try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(target)}`,{method:'DELETE',headers:guestFileRequestHeaders(password)});const entry=items.find(item=>item.path===target);if(entry)applyLocalDelete(entry)}catch(error){failed.push(`${target}: ${error.message}`)}}selected.clear();void loadFiles();void loadQuota();toast(failed.length?failed.join(' / '):t('toast.trashedMany'),!!failed.length)})();
},true);
document.addEventListener('keydown',event=>{if(event.key==='Escape')closeRowMenu()});
window.addEventListener('resize',()=>closeRowMenu(false));
document.addEventListener('scroll',()=>closeRowMenu(false),true);
// Row actions open next to the trigger, the way a file manager behaves.
function rowMenu(html,anchor){
 closeRowMenu(false);
 const menu=document.createElement('div');
 menu.id='rowMenu';
 menu.className='row-menu';
 menu.setAttribute('role','menu');
 menu.innerHTML=html;
 document.body.append(menu);
 if(anchor){
  const key=String(Date.now())+Math.random().toString(16).slice(2);
  anchor.dataset.menuFor=key;anchor.setAttribute('aria-expanded','true');
  menu.dataset.owner=key;
  const box=anchor.getBoundingClientRect(),size=menu.getBoundingClientRect();
  const left=Math.min(Math.max(8,box.right-size.width),window.innerWidth-size.width-8);
  const below=box.bottom+6,above=box.top-size.height-6;
  const top=below+size.height<=window.innerHeight-8?below:Math.max(8,above);
  menu.style.left=Math.round(left)+'px';
  menu.style.top=Math.round(top)+'px';
 }
 const menuButtons=[...menu.querySelectorAll('button')];
 menuButtons.forEach(button=>{
  button.setAttribute('role','menuitem');
  if(!button.hasAttribute('tabindex'))button.tabIndex=0;
  const existing=button.onclick;
  button.addEventListener('click',()=>{if(!button.dataset.keepOpen&&button.id!=='delete')closeRowMenu()});
  void existing;
 });
 menu.addEventListener('keydown',event=>{
  if(event.key==='Escape'){event.preventDefault();closeRowMenu();return}
  if(!['ArrowDown','ArrowUp','Home','End'].includes(event.key))return;
  const enabled=menuButtons.filter(button=>!button.disabled&&!button.hidden);
  if(!enabled.length)return;
  event.preventDefault();const index=enabled.indexOf(document.activeElement);
  const next=event.key==='Home'?0:event.key==='End'?enabled.length-1:(index+(event.key==='ArrowUp'?-1:1)+enabled.length)%enabled.length;
  focusIfVisible(enabled[next]);
 });
 focusIfVisible(menuButtons.find(button=>!button.disabled&&!button.hidden));
 return menu;
}
let activeActionFile=null;
async function renameVaultFolder(entry,name){
 try{await post(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}/rename`,{v:1,name});closeRowMenu();toast(t('vault.renamed'));await loadVaultSummary({summary:true});loadFiles()}
 catch(error){toast(error.message,true)}
}
async function deleteVaultFolder(entry){
 if(!confirm(t('vault.confirmFolderDelete',entry.name)))return;
 closeRowMenu();
 const folder=vaultFolders.find(value=>value.id===entry.vault_id);
 if(!await verifyVaultPassphrase(folder)){toast(t('vault.deletePasswordCancelled'),true);return}
 try{
  await request(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}`,{method:'DELETE'});
  applyLocalDelete(entry);
  const active=vaultSessionId===entry.vault_id;
  if(active){vaultKey=null;vaultMeta=null;vaultSessionId='';clearVaultMetadataMemory();vaultPageStates.delete(entry.vault_id);path='';syncRoute(true);}
  toast(t('vault.deleted'));await loadVaultSummary({summary:true});await loadFiles();await loadQuota();
 }
 catch(error){toast(error.message,true)}
}
async function deleteVaultSubfolder(entry){
 if(!entry?.encrypted_vault_folder||!vaultKey||!vaultMeta)return;
 const ids=new Set(vaultSubfolderItemIds(entry)),itemsToDelete=(vaultMeta.items||[]).filter(item=>ids.has(item.id));
 if(!itemsToDelete.length){applyLocalVaultSubfolderDelete(entry,[]);toast(t('vault.empty'));return}
 if(!confirm(t('vault.confirmSubfolderDelete',entry.name,itemsToDelete.length)))return;
 closeRowMenu();toast(t('vault.deleting'));
 let failed=0,deleted=[];
 for(const item of itemsToDelete){
  try{await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE'});deleted.push(item.id)}
  catch{failed++}
 }
 applyLocalVaultSubfolderDelete(entry,deleted);
 await refreshVault();await loadQuota();
 toast(failed?t('toast.partial',itemsToDelete.length-failed,failed):t('vault.subfolderDeleted',itemsToDelete.length),!!failed);
}
function actions(x,anchor){
 activeActionFile=x;
 if(x.encrypted_vault_item){
  const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id);
  const known=vaultNames.get(item?.id)||{tags:x.tags||[],favorite:!!x.favorite};
  const extract=/\.zip$/i.test(x.name||'')?`<button id="extract">${esc(t('menu.extract'))}</button>`:'';
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="rename">${esc(t('menu.rename'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="copy">${esc(t('menu.copy'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="metadata">${esc(t(known.favorite?'menu.favoriteOff':'menu.favoriteOn'))}</button><button id="tags">${esc(t('menu.tags'))}</button><button id="download">${esc(t('menu.download'))}</button>${extract}<button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,value=>renameVaultItem(x,value));
  $('#move').onclick=()=>vaultTargetPicker('move',[x]);
  $('#copy').onclick=()=>vaultTargetPicker('copy',[x]);
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#metadata').onclick=()=>saveVaultItemLabels(x,known.tags||[],!known.favorite).catch(error=>toast(error.message,true));
  $('#tags').onclick=()=>promptForm(t('prompt.tags'),(known.tags||[]).join(', '),value=>saveVaultItemLabels(x,value.split(',').map(tag=>tag.trim()).filter(Boolean),!!known.favorite));
  $('#download').onclick=()=>downloadVaultItem(item);
  if($('#extract'))$('#extract').onclick=()=>extractVaultArchive(item,x);
  $('#delete').onclick=()=>deleteVaultItem(item);
  return;
 }
 if(x.encrypted_vault){
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="rename">${esc(t('menu.rename'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,async value=>renameVaultFolder(x,value));
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#delete').onclick=()=>deleteVaultFolder(x);
  return;
 }
 if(x.encrypted_vault_folder){
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="open">${esc(t('action.open'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#open').onclick=()=>{closeRowMenu();path=x.path;syncRoute(true);loadFiles()};
  $('#move').onclick=()=>vaultTargetPicker('move',[x]);
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#delete').onclick=()=>deleteVaultSubfolder(x);
  return;
 }
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="rename">${esc(t('menu.rename'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="copy">${esc(t('menu.copy'))}</button><button id="details">${esc(t('viewer.details'))}</button>${x.directory?`<button id="download">${esc(t('menu.download'))}</button><button id="request">${esc(t('menu.fileRequest'))}</button>`:`<button id="metadata">${esc(t(x.favorite?'menu.favoriteOff':'menu.favoriteOn'))}</button><button id="tags">${esc(t('menu.tags'))}</button><button id="versions">${esc(t('menu.versions'))}</button><button id="share">${esc(t('menu.share'))}</button><button id="download">${esc(t('menu.download'))}</button>${officeEditable(x)?`<button id="office">${esc(t('menu.edit'))}</button>`:''}${/\.zip$/i.test(x.name)?`<button id="extract">${esc(t('menu.extract'))}</button>`:''}`}<button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);$('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,async v=>{const password=await guestFilePasswordFor(x.path);if(me?.guest&&!password)return;await renameFile(x,v,guestFileRequestHeaders(password))});$('#details').onclick=()=>{closeRowMenu();showDetails(x)};if($('#request'))$('#request').onclick=()=>shareForm(x,true);$('#move').onclick=()=>folderPicker('move',[x.path]);$('#copy').onclick=()=>folderPicker('copy',[x.path]);if($('#metadata'))$('#metadata').onclick=()=>saveMetadata(x,x.tags||[],!x.favorite);if($('#tags'))$('#tags').onclick=()=>promptForm(t('prompt.tags'),(x.tags||[]).join(', '),v=>saveMetadata(x,v.split(',').map(tag=>tag.trim()).filter(Boolean),!!x.favorite));if($('#download'))$('#download').onclick=async()=>{closeRowMenu();try{if(x.directory){toast(t('download.preparingFolder'));await downloadArchive([x.path],x.name)}else await startFileDownload(scope,x.path,x.name)}catch(e){toast(e.message,true)}};if($('#office'))$('#office').onclick=()=>openOffice(x);if($('#versions'))$('#versions').onclick=()=>versionHistory(x);if($('#share'))$('#share').onclick=()=>shareForm(x);if($('#extract'))$('#extract').onclick=async()=>{closeRowMenu();toast(t('extract.running'));try{const d=await post('/api/v2/files/extract',{v:1,scope,path:x.path});toast(t('extract.done',d.entries));void loadFiles();void loadQuota()}catch(e){toast(e.message,true)}};$('#delete').onclick=async()=>{if(!confirm(t('confirm.trash')))return;const password=await guestFilePasswordFor(x.path);if(me?.guest&&!password)return;const button=$('#delete');button.disabled=true;button.textContent=t('toast.deleting');toast(t('toast.deleting'));try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}`,{method:'DELETE',headers:guestFileRequestHeaders(password)});applyLocalDelete(x);closeRowMenu();toast(t('toast.trashed'));void loadFiles();void loadQuota()}catch(e){button.disabled=false;button.textContent=t('menu.trash');toast(e.message,true)}}}
const PDF_IMAGE_EXTENSIONS=['jpg','jpeg','png','webp','gif','bmp','tif','tiff','heic','heif','avif'];
const PDF_DOCUMENT_EXTENSIONS=['doc','docx','odt','rtf','xls','xlsx','ods','csv','ppt','pptx','odp','txt','md','html','htm','svg','epub','eml'];
const PDF_SINGLE_OPERATIONS=['split','remove_pages','organize','rotate','crop','compress','repair','ocr','page_numbers','watermark','protect','unlock','sanitize','flatten','remove_blanks','redact_text','pdf_to_images','pdf_to_word','pdf_to_presentation','pdf_to_excel','pdf_to_markdown','pdf_to_pdfa','extract_images'];
function extensionOf(name){const match=String(name||'').toLowerCase().match(/\.([a-z0-9]+)$/);return match?match[1]:''}
function availablePdfTools(entries){
 if(!entries.length||entries.length>100||entries.some(entry=>entry.directory))return [];
 const extensions=entries.map(entry=>extensionOf(entry.name));
 if(extensions.every(value=>value==='pdf'))return entries.length===1?PDF_SINGLE_OPERATIONS.slice():['merge'];
 if(extensions.every(value=>PDF_IMAGE_EXTENSIONS.includes(value)))return ['images_to_pdf'];
 if(entries.length===1&&PDF_DOCUMENT_EXTENSIONS.includes(extensions[0]))return ['file_to_pdf'];
 return [];
}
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
const baseFileActions=actions;
actions=function(entry,anchor){
 baseFileActions(entry,anchor);
 if(me?.guest||scopeAccess()==='read'||entry.encrypted_vault_item||!availablePdfTools([entry]).length)return;
 const menu=$('#rowMenu .row-menu-items'),danger=menu?.querySelector('.danger');if(!menu)return;
 const button=document.createElement('button');button.id='pdfDocumentTools';button.textContent=t('pdf.menu');
 menu.insertBefore(button,danger||null);button.onclick=()=>openPdfTools([entry]);
};
const pdfSelectionButton=document.createElement('button');
pdfSelectionButton.id='pdfToolsSelected';pdfSelectionButton.className='icon-button hidden';pdfSelectionButton.title=t('pdf.selectionTip');pdfSelectionButton.setAttribute('aria-label',t('pdf.selectionTip'));pdfSelectionButton.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-auto"/></svg>';
$('#selectionActions')?.insertBefore(pdfSelectionButton,$('#downloadSelected'));
pdfSelectionButton.onclick=()=>{const byPath=new Map(items.map(entry=>[entry.path,entry]));openPdfTools([...selected].map(value=>byPath.get(value)).filter(Boolean))};
const baseSyncSelectionUi=syncSelectionUi;
syncSelectionUi=function(){baseSyncSelectionUi();const byPath=new Map(items.map(entry=>[entry.path,entry]));const entries=[...selected].map(value=>byPath.get(value)).filter(Boolean);pdfSelectionButton.classList.toggle('hidden',me?.guest||scopeAccess()==='read'||!availablePdfTools(entries).length)};
async function saveMetadata(x,tags,favorite){try{await json(`/api/v2/files/${encodeURIComponent(x.path)}`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({scope,tags,favorite})});$('#modal').close();toast(t('toast.metadataSaved'));loadFiles()}catch(e){toast(e.message,true)}}
function promptForm(title,value,action){modal(`<h2 id="modalTitle">${title}</h2><form class="form" id="prompt"><label>${esc(t('prompt.value'))}<input value="${esc(value)}" required autofocus></label><button class="lime">${esc(t('action.confirm'))}</button></form>`);$('#prompt').onsubmit=async e=>{e.preventDefault();try{await action(e.target.querySelector('input').value);$('#modal').close();toast(t('toast.done'));loadFiles();loadQuota()}catch(err){toast(err.message+(err.requestId?` (${err.requestId})`:''),true)}}}
function guestFileRequestHeaders(password){return me?.guest&&password?{'X-SHNAS-Guest-File-Password':password}:{} }
function guestFileMutationBody(body,password){return me?.guest&&password?{...body,guest_file_password:password}:body}
function guestFilePasswordForm(name,creating=false,folder=false){return new Promise(resolve=>{const folderCreate=creating&&folder,title=folderCreate?'guest.folderPasswordCreateTitle':creating?'guest.filePasswordCreateTitle':'guest.filePasswordTitle',hint=folderCreate?'guest.folderPasswordCreateHint':creating?'guest.filePasswordCreateHint':'guest.filePasswordHint',label=folderCreate?'guest.folderPassword':'guest.filePassword',action=creating?'guest.filePasswordCreate':'guest.filePasswordSet';modal(`<h2 id="modalTitle">${esc(t(title))}</h2><p id="guestFilePasswordHint" class="muted">${esc(t(hint,name))}</p><form id="guestFilePasswordForm" class="form"><label>${esc(t(label))}<input name="password" inputmode="numeric" autocomplete="new-password" pattern="[0-9]{4}" maxlength="4" aria-describedby="guestFilePasswordHint guestFilePasswordStatus" required></label><p id="guestFilePasswordStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="guestFilePasswordCancel">${esc(t('guest.filePasswordCancel'))}</button><button class="lime">${esc(t(action))}</button></div></form>`);const dialog=$('#modal'),form=$('#guestFilePasswordForm'),status=$('#guestFilePasswordStatus');let settled=false;const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};const onClose=()=>{if(!settled){settled=true;resolve(null)}};dialog.addEventListener('close',onClose);form.onsubmit=e=>{e.preventDefault();const value=e.target.password.value.trim();if(!/^\d{4}$/.test(value)){status.textContent=t('guest.filePasswordInvalid');return}finish(value)};$('#guestFilePasswordCancel').onclick=()=>finish(null);form.password.focus()})}
async function guestFilePasswordFor(name){return me?.guest?await guestFilePasswordForm(name):''}
function dateTime(seconds){return seconds?new Date(seconds*1000).toLocaleString(locale==='ko'?'ko-KR':'en-US'):'—'}
async function versionHistory(x){
 const requestedScope=scope,requestedSession=sessionGeneration,requestedPath=x.path;
 modal(`<h2 id="modalTitle">${esc(x.name)} · ${esc(t('version.title'))}</h2><p id="lifecycleStatus" class="muted" role="status">${esc(t('version.loading'))}</p><div id="lifecycleItems" class="lifecycle-list"></div>`);
 const list=$('#lifecycleItems'),status=$('#lifecycleStatus');
 const current=()=>requestedSession===sessionGeneration&&requestedScope===scope&&list.isConnected&&status.isConnected;
 try{
  const d=await json(`/api/v2/versions?scope=${encodeURIComponent(requestedScope)}&path=${encodeURIComponent(requestedPath)}`);
  if(!current())return;
  const versions=(d.versions||[]).filter(v=>v.path===requestedPath);
  status.textContent=versions.length?t('version.count',versions.length):t('version.none');
  list.innerHTML=versions.map(v=>`<article class="lifecycle-row"><div><b>${esc(v.path||x.name)}</b><small>${dateTime(v.created)} · ${v.mutable?esc(t('version.retainedSize'))+' ':''}${fmt(v.size||0)}</small>${v.mutable?`<small>${esc(t('version.retained'))}</small>`:''}</div><button data-version="${esc(v.id)}">${esc(t('version.restore'))}</button></article>`).join('');
  list.querySelectorAll('[data-version]').forEach(button=>button.onclick=async()=>{
   if(!current()||!confirm(t('version.confirm')))return;
   try{await post('/api/v2/versions/restore',{scope:requestedScope,path:requestedPath,id:button.dataset.version});if(!current())return;$('#modal').close();toast(t('version.restored'));loadFiles();loadQuota()}catch(error){if(current())toast(error.message,true)}
  });
 }catch(error){if(current())status.textContent=t('version.loadFailed',error.message)}
}
function shareForm(x,uploadOnly=false){const title=uploadOnly?t('request.title'):t('menu.share');modal(`<h2 id="modalTitle">${esc(x.name)} · ${esc(title)}</h2><form id="shareForm" class="form"><label>${esc(t('share.expires'))} <input name="expires" type="datetime-local"></label><label>${esc(uploadOnly?t('request.password'):t('share.password'))} <input name="password" type="password" autocomplete="new-password" maxlength="1024"></label>${uploadOnly?'':`<label>${esc(t('share.maxDownloads'))} <input name="maxDownloads" type="number" min="0" max="100000" value="0"></label>`}<p class="muted">${esc(uploadOnly?t('request.subtitle'):t('share.hint'))}</p><button class="lime">${esc(uploadOnly?t('menu.fileRequest'):t('share.create'))}</button></form><p id="shareStatus" class="muted" role="status"></p><div id="shareItems" class="lifecycle-list"></div>`);const capabilityPath=s=>routeUrl(s.url||`${s.upload_only?'/r/':'/s/'}${s.id}`,/^\/[sr]\/[A-Za-z0-9_-]+$/);const copyShare=async share=>{const path=capabilityPath(share);if(!path){$('#shareStatus').textContent=t('error.badResponse',title);return}const link=location.origin+path;try{await navigator.clipboard.writeText(link);$('#shareStatus').textContent=t('share.copied')}catch{$('#shareStatus').textContent=t('share.linkIs',link)}};const render=shares=>{$('#shareItems').innerHTML=shares.map((s,i)=>`<article class="lifecycle-row"><div><b>${esc(t(s.revoked?'share.stateRevoked':s.upload_only?'share.stateUpload':'share.stateActive'))}</b><small>${s.expires?esc(t('security.expires',dateTime(s.expires))):esc(t('share.noExpiry'))}${s.password_protected?' · '+esc(t('share.protected')):''}${s.max_downloads&&!s.upload_only?' · '+esc(t('share.downloadsUsed',s.download_count||0,s.max_downloads)):''}</small></div><button data-copy-share="${i}" ${s.revoked?'disabled':''}>${esc(t('share.copy'))}</button><button data-revoke-share="${esc(s.id)}" ${s.revoked?'disabled':''}>${esc(t('security.revokeAction'))}</button></article>`).join('');$$('[data-copy-share]').forEach(b=>b.onclick=()=>copyShare(shares[+b.dataset.copyShare]));$$('[data-revoke-share]').forEach(b=>b.onclick=async()=>{try{await request(`/api/v2/shares/${encodeURIComponent(b.dataset.revokeShare)}`,{method:'DELETE'});toast(t('share.revoked'));loadShares()}catch(e){toast(e.message,true)}})};const loadShares=async()=>{try{const d=await json(`/api/v2/shares?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}`);render(d.shares||[])}catch(e){$('#shareStatus').textContent=t('share.loadFailed',e.message)}};$('#shareForm').onsubmit=async e=>{e.preventDefault();const expires=e.target.expires.value;try{const d=await post('/api/v2/shares',{scope,path:x.path,expires:expires?Math.floor(new Date(expires).getTime()/1000):0,password:e.target.password.value,upload_only:uploadOnly,max_downloads:uploadOnly?0:Number(e.target.maxDownloads?.value)||0});if(!capabilityPath(d))throw Error(t('error.badResponse',title));$('#shareStatus').textContent=t(uploadOnly?'request.created':'share.created');render([d]);loadShares()}catch(err){$('#shareStatus').textContent=t('share.createFailed',err.message)}};loadShares()}
// Trashed entries keep their original name, so the glyph follows the extension.
function trashGlyph(name){
 const lower=name.toLowerCase();
 if(/\.(mp4|mov|webm|mkv|avi)$/.test(lower))return '\u25d2';
 if(/\.pdf$/.test(lower))return '\u25a4';
 if(/\.(mp3|wav|flac|m4a|ogg)$/.test(lower))return '\u266a';
 if(/\.(zip|tar|gz|7z|rar)$/.test(lower))return '\u25a5';
 return '\u25c7';
}
function renderTrashScopes(){
 if(currentPage==='trash'&&scope==='shared'&&!me?.guest){scope='home';path='';selected.clear()}
 let host=$('#trashScopes');
 if(!host){
  const page=$('#trashPage');
  if(!page)return;
  const block=document.createElement('div');
  block.className='trash-scope-block';
  const label=document.createElement('p');
  label.className='kicker';
  label.dataset.i18n='trash.scopeLabel';
  label.textContent=t('trash.scopeLabel');
  host=document.createElement('div');
  host.id='trashScopes';host.className='scope-tabs';host.setAttribute('role','tablist');
  host.dataset.i18nLabel='trash.scopeLabel';host.setAttribute('aria-label',t('trash.scopeLabel'));
  block.append(label,host);
  page.querySelector('.admin-top')?.after(block);
 }
 host.replaceChildren();
 const options=[];
 if(!me?.guest)options.push(['home','Home']);
 for(const folder of teamFolders)options.push(['team:'+folder.id,folder.name]);
 for(const [value,label] of options){
  const button=document.createElement('button');
  button.type='button';button.dataset.scope=value;button.setAttribute('role','tab');
  button.setAttribute('aria-selected',String(scope===value));button.tabIndex=scope===value?0:-1;
  button.textContent=label;
  button.onclick=()=>selectScope(value,true);
  host.append(button);
 }
}
async function loadTrash(){const status=$('#trashStatus'),error=$('#trashError');status.textContent=t('trash.loading');status.classList.remove('hidden');error.classList.add('hidden');try{const d=await json(`/api/v2/trash?scope=${encodeURIComponent(scope)}`),rows=d.trash||[];$('#trashList').innerHTML=rows.map(x=>{
 const name=x.path.split('/').pop()||x.path;
 const folder=x.path.split('/').slice(0,-1).join('/');
 const expires=Number(x.expires)||0;
 const expiryText=expires?(expires<=Math.floor(Date.now()/1000)?t('trash.expiryPast'):`${t('trash.expiryAt',dateTime(expires))} · ${t('trash.expiryIn',remainingLabel(expires))}`):t('expiry.none');
 const image=/\.(jpe?g|png|webp|gif|bmp|avif)$/i.test(name);
 const url=`/api/v2/trash/${encodeURIComponent(x.id)}/preview?scope=${encodeURIComponent(scope)}`;
 const thumb=image
  ?`<button class="trash-thumb" data-trash-view="${esc(x.id)}" data-trash-name="${esc(name)}" aria-label="${esc(t('item.open',name))}"><img loading="lazy" alt="" src="${url}"></button>`
  :`<span class="trash-thumb trash-glyph" aria-hidden="true">${trashGlyph(name)}</span>`;
 return `<article class="lifecycle-row trash-row">${thumb}<div><b title="${esc(x.path)}">${esc(name)}</b>`
  +`<small>${folder?esc(folder)+' · ':''}${esc(dateTime(x.created))} · ${esc(fmt(x.size||0))}</small>`
  +`<small class="trash-expiry" title="${esc(expires?dateTime(expires):t('expiry.none'))}">${esc(expiryText)}</small></div>`
  +`<button data-restore-trash="${esc(x.id)}">${esc(t('trash.restore'))}</button>`
  +`<button data-purge-trash="${esc(x.id)}" class="danger">${esc(t('trash.purge'))}</button></article>`;
}).join('');
for(const button of $$('[data-trash-view]'))button.onclick=()=>{
 const name=button.dataset.trashName;
 modal(`<h2 id="modalTitle">${esc(name)}</h2>`
  +`<img class="preview-media" alt="${esc(name)}" src="/api/v2/trash/${encodeURIComponent(button.dataset.trashView)}/preview?scope=${encodeURIComponent(scope)}">`);
};$('#trashEmpty').classList.toggle('hidden',!!rows.length);$('#emptyTrash').hidden=!rows.length;$$('[data-restore-trash]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/trash/restore',{scope,id:b.dataset.restoreTrash});toast(t('trash.restored'));loadTrash();loadFiles();loadQuota()}catch(e){toast(e.message,true)}});$$('[data-purge-trash]').forEach(b=>b.onclick=async()=>{if(!confirm(t('trash.confirmPurge')))return;try{await request(`/api/v2/trash/${encodeURIComponent(b.dataset.purgeTrash)}?scope=${encodeURIComponent(scope)}`,{method:'DELETE'});toast(t('trash.purged'));loadTrash();loadQuota()}catch(e){toast(e.message,true)}});status.classList.add('hidden')}catch(e){status.classList.add('hidden');error.textContent=t('trash.loadFailed',e.message);error.classList.remove('hidden')}}
$('#refreshTrash').onclick=loadTrash;
$('#emptyTrash').onclick=async()=>{
 if(!confirm(t('trash.confirmEmpty')))return;
 try{
  const d=await request(`/api/v2/trash?scope=${encodeURIComponent(scope)}`,{method:'DELETE'});
  const body=await d.json();
  toast(body.failed?t('trash.emptiedPartly',body.purged,body.failed):t('trash.emptied',body.purged),!!body.failed);
  loadTrash();loadQuota();
 }catch(e){toast(e.message,true)}
};
// Folder uploads can legitimately contain hundreds or thousands of files. Do
// not silently truncate the persisted queue to a small tail.
const QUEUE_KEY='shnas-upload-metadata-v2',RESUME_LIMIT=2000,CHUNK_BYTES=8*1024*1024;
let queueSaveTimer=0,queueSavePending=false;
function saveQueueNow(){
 try{
  if(privacyMode){sessionStorage.removeItem(QUEUE_KEY);return}
  const resumable=uploads.filter(u=>!['done','expired','revoked'].includes(u.status)&&!u.terminal).slice(-RESUME_LIMIT).map(u=>u.kind==='vault'
   ?{kind:'vault',name:u.name,size:u.size,type:u.type,scope:'vault',path:u.path,key:u.key||'',itemId:u.itemId||'',vaultId:u.vaultId||u.targetFolder?.id||'',fingerprint:u.fingerprint||'',lastModified:u.lastModified||0,offset:u.offset||0,expires:u.expires||0,status:u.status,error:u.error||'',needsFile:true}
   :{kind:'file',name:u.name,size:u.size,type:u.type,scope:u.scope,path:u.path,id:u.id||'',key:u.key||'',url:u.url||'',offset:u.offset||0,expires:u.expires||0,partSize:u.partSize||0,partParallel:u.partParallel||1,status:u.status,error:u.error||'',completionPending:!!u.completionPending,needsFile:true});
  sessionStorage.setItem(QUEUE_KEY,JSON.stringify(resumable));
 }catch{}
}
// Progress can redraw several times per second for a large folder.  Persisting
// the complete queue on every chunk makes the main thread spend more time
// serialising JSON than updating the progress bar, so coalesce writes briefly.
function saveQueue(){
 queueSavePending=true;
 if(queueSaveTimer)return;
 queueSaveTimer=setTimeout(()=>{queueSaveTimer=0;if(queueSavePending){queueSavePending=false;saveQueueNow()}},250);
}
window.addEventListener('pagehide',()=>{if(queueSaveTimer){clearTimeout(queueSaveTimer);queueSaveTimer=0}if(queueSavePending){queueSavePending=false;saveQueueNow()}});
async function restoreQueue(){
 try{
  const saved=JSON.parse(sessionStorage.getItem(QUEUE_KEY)||'[]');if(!Array.isArray(saved))return;
  const restored=[];
  for(const u of saved.slice(-RESUME_LIMIT)){
   if(typeof u.name!=='string'||!Number.isSafeInteger(u.size)||typeof u.scope!=='string'||typeof u.path!=='string'||['done','expired','revoked'].includes(u.status))continue;
   if(u.kind==='vault'){
    const vaultId=typeof u.vaultId==='string'&&u.vaultId?u.vaultId:vaultFolderId(u.path);
    if(!vaultId||!u.itemId||typeof u.fingerprint!=='string'||!u.fingerprint)continue;
    const restoredFailed=u.status==='failed'||u.status==='cleanup';
    restored.push({...u,kind:'vault',vaultId,generation:sessionGeneration,file:null,targetFolder:null,targetKey:null,controller:null,terminal:false,needsFile:true,
     status:restoredFailed?'failed':'needsFile',percent:u.size?Math.floor((u.offset||0)/u.size*100):0,speedBps:0,speedUpdatedAt:0,error:u.status==='cleanup'?t('upload.err.cleanupPending'):restoredFailed&&u.error?u.error:t('upload.err.vaultLocked')});
    continue;
   }
   const record=!privacyMode&&u.key?await offlineRead('uploads',u.key):null,
    file=record?.file&&typeof record.file.slice==='function'&&Number.isSafeInteger(record.file.size)?record.file:null;
   if((typeof u.url!=='string'&&u.url!=null)||(u.completionPending!=null&&typeof u.completionPending!=='boolean'))continue;
   const completionPending=!!u.completionPending,restoredFailed=u.status==='failed'||u.status==='cleanup';
   if(!completionPending&&!file&&!(typeof u.id==='string'&&u.id&&(u.offset||0)>0))continue;
   restored.push({...u,kind:'file',url:u.url||'',partSize:Number.isSafeInteger(u.partSize)?u.partSize:0,partParallel:Number.isSafeInteger(u.partParallel)?u.partParallel:1,completionPending,generation:sessionGeneration,file,needsFile:!file&&!completionPending,
    status:restoredFailed?'failed':completionPending?'pending':file?'queued':'needsFile',percent:completionPending?100:(u.size?Math.floor((u.offset||0)/u.size*100):0),
    speedBps:0,speedUpdatedAt:0,error:u.status==='cleanup'?t('upload.err.cleanupPending'):restoredFailed&&u.error?u.error:completionPending?t('upload.err.checkResult'):file?'':t('upload.err.interrupted')});
  }
  uploads=restored;
  if(uploads.some(u=>['queued','uploading','retrying','verifying','fetching','paused','offline','pending'].includes(u.status)))setUploadPanelDismissed(false);
  else if(uploads.some(u=>['failed','needsFile'].includes(u.status)))setUploadPanelDismissed(true);
  if(uploads.length){renderUploads();pumpUploads()}else sessionStorage.removeItem(QUEUE_KEY);
 }catch{sessionStorage.removeItem(QUEUE_KEY)}
}
$('#newFolder').onclick=()=>promptForm(t('prompt.newFolder'),'',name=>post('/api/v2/files/mkdir',{scope,path,name}));$('#fileInput').onchange=defaultFileUpload;$('#mediaInput').onchange=defaultFileUpload;$('#folderInput').onchange=defaultFileUpload;$('#mobileUpload').onclick=()=>$('#fileInput').click();
// The transfer panel docks bottom-right. Individual rows keep their own
// retry/pause controls, while the header can resume every retryable row.
const UPLOAD_SETTLED=new Set(['done','expired','revoked']);
const UPLOAD_BUSY=new Set(['queued','uploading','verifying','retrying','fetching']);
const UPLOAD_FAILURE_STATES=new Set(['failed','needsFile','mismatch','expired']);
function uploadAction(u){
 if(u?.canceling)return '';
 if(u.kind==='vault'){
  if(u.status==='uploading'||u.status==='fetching')return 'pause';
  if(u.terminal||UPLOAD_SETTLED.has(u.status)||['retrying','verifying'].includes(u.status))return '';
  return 'retry';
 }
 if(u.status==='uploading'||u.status==='fetching')return 'pause';
 if(u.terminal||UPLOAD_SETTLED.has(u.status))return '';
 if(u.completionPending)return 'check';
 if(UPLOAD_BUSY.has(u.status))return '';
 return 'retry';
}
const UPLOAD_RESUMABLE_STATES=new Set(['paused','offline','failed','resumable']);
function uploadCanResume(u){
 if(!u||u.terminal||UPLOAD_SETTLED.has(u.status))return false;
 if(u.nativeId)return ['paused','offline','failed','queued'].includes(u.status);
 return !!u.file&&UPLOAD_RESUMABLE_STATES.has(u.status);
}
function resumeAllUploads(){
 let resumed=0,failed=0,nativeRows=uploads.filter(u=>u.nativeId&&!u.terminal&&!UPLOAD_SETTLED.has(u.status));
 const nativeBridge=window.ShNASAndroid;
 if(nativeRows.length&&typeof nativeBridge?.resumeAllUploads==='function'){
  try{
   if(!nativeBridge.resumeAllUploads())throw Error(t('upload.err.network'));
   for(const u of nativeRows){if(uploadCanResume(u)){u.status='queued';u.error='';u.speedBps=0;resumed++}}
  }catch{failed++}
 }else{
  for(const u of nativeRows){
   if(!uploadCanResume(u)||typeof nativeBridge?.resumeUpload!=='function')continue;
   try{if(!nativeBridge.resumeUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='queued';u.error='';u.speedBps=0;resumed++}catch{failed++}
  }
 }
 for(const u of uploads){
  if(u.nativeId||!uploadCanResume(u))continue;
  u.paused=false;u.status='queued';u.error='';resumed++;
 }
 renderUploads();pumpUploads();
 if(failed)toast(t('upload.err.network'),true);
 return resumed;
}
function startUploadEntry(u){return u?.kind==='vault'?startVaultUploadJob(u):startUpload(u)}
function uploadCleanupWait(ms){return new Promise(resolve=>setTimeout(resolve,ms))}
async function deleteBrowserUploadRemote(u){
 const missing=new Set(['upload-session-not-found','vault-item-not-found']);
 if(u.kind==='vault'&&!u.itemId)return true;
 if(u.kind!=='vault'&&!u.id){
  // The create response may have been lost after the server committed the
  // session. Recover its id by the same idempotency key before declaring the
  // local queue row deleted; otherwise the server-side reservation can keep
  // quota-exceeded alive until the maintenance sweep.
  if(!u.key)return true;
  try{
   const found=await uploadJson(`/api/v2/uploads/resumable?idempotency_key=${encodeURIComponent(u.key)}`);
   if(!found||found.v!==1||typeof found.found!=='boolean')throw Error(t('upload.err.badStatus'));
   if(!found.found)return true;
   if(typeof found.id!=='string'||!found.id)throw Error(t('upload.err.badStatus'));
   u.id=found.id;u.url=typeof found.upload_url==='string'?found.upload_url:'';
   if(found.state==='complete')return true;
  }catch(error){u.cleanupError=error;return false}
 }
 for(let attempt=0;attempt<3;attempt++){
  try{
   if(u.kind==='vault')await request(`/api/v2/vault/items/${encodeURIComponent(u.itemId)}`,{method:'DELETE'});
   else await uploadRequest(`/api/v2/uploads/resumable/${encodeURIComponent(u.id)}`,{method:'DELETE'});
   return true;
  }catch(error){
   if(missing.has(error?.code))return true;
   if(attempt===2){u.cleanupError=error;return false}
   await uploadCleanupWait(400*(attempt+1));
  }
 }
 return false;
}
async function cancelUpload(index){
 const u=uploads[index];
 if(!u)return false;
 if(u.nativeId){
  try{
   const id=String(u.nativeId),failed=UPLOAD_FAILURE_STATES.has(u.status),bridge=window.ShNASAndroid;
   if(failed){if(typeof bridge?.removeFailedUpload!=='function'||!bridge.removeFailedUpload(id))throw Error(t('upload.err.network'));window.__shnasForgetNativeUpload?.(id)}
   else{if(typeof bridge?.cancelUpload!=='function'||!bridge.cancelUpload(id))throw Error(t('upload.err.network'));window.__shnasDismissNativeUpload?.(id)}
   u.status='revoked';u.error=t('upload.err.revoked');u.speedBps=0;uploads=uploads.filter(item=>item!==u);renderUploads();loadQuota()
  }
  catch(error){toast(error.message,true);return false}
  return true;
 }
 u.canceling=true;u.terminal=false;u.controller?.abort();u.status='cleanup';u.error='';u.speedBps=0;u.speedUpdatedAt=0;renderUploads();
 if(!await deleteBrowserUploadRemote(u)){
  u.canceling=false;u.terminal=false;u.status='failed';u.error=t('upload.err.cleanupPending');saveQueue();renderUploads();syncVaultUploadProgress();return false;
 }
 u.canceling=false;u.terminal=true;forgetUpload(u);
 const position=uploads.indexOf(u);if(position>=0)uploads.splice(position,1);
 renderUploads();pumpUploads();loadQuota();syncVaultUploadProgress();
 return true;
}
async function clearFailedUploads(){
 const visible=uploads.filter(u=>UPLOAD_FAILURE_STATES.has(u.status)),visibleNative=visible.filter(u=>u.nativeId).length;
 const nativeTotal=Math.max(0,Number(window.__shnasNativeFailedCount)||0),hiddenNative=Math.max(0,nativeTotal-visibleNative),total=visible.length+hiddenNative;
 if(!total){syncUploadFailedShortcut();return}
 if(!confirm(t('upload.clearFailedConfirm',total)))return;
 let removed=0;
 let pending=0;
 const nativeBridge=window.ShNASAndroid;
 if((hiddenNative||visibleNative)&&typeof nativeBridge?.clearFailedUploads==='function'){
  const count=Number(nativeBridge.clearFailedUploads());
  if(Number.isFinite(count)&&count>=0){removed+=count;window.__shnasForgetNativeUploads?.()}
 }
 for(const job of visible.filter(u=>!u.nativeId)){
  const index=uploads.indexOf(job);if(index<0)continue;
  if(await cancelUpload(index))removed++;else pending++;
 }
 renderUploads();
 if(removed)toast(t('upload.failedCleared',removed));
 if(pending)toast(t('upload.err.cleanupPending'),true);
}
async function cancelAllUploads(){
 const indexes=uploads.map((u,index)=>({u,index})).filter(({u})=>u&&!u.terminal&&!UPLOAD_SETTLED.has(u.status)).map(({index})=>index);
 if(!indexes.length)return;
 if(!confirm(t('upload.cancelAllConfirm')))return;
 let failed=0;
 for(const index of indexes.sort((a,b)=>b-a)){try{if(!await cancelUpload(index))failed++}catch{failed++}}
 renderUploads();loadQuota();toast(failed?t('upload.err.network'):t('upload.cancelledAll'),failed>0);
}
function syncUploadFailedShortcut(){
 const button=$('#uploadFailedShortcut');if(!button)return;
 const visible=uploads.filter(u=>UPLOAD_FAILURE_STATES.has(u.status)),nativeVisible=visible.filter(u=>u.nativeId).length,nativeTotal=Math.max(0,Number(window.__shnasNativeFailedCount)||0),count=visible.length+Math.max(0,nativeTotal-nativeVisible),panelVisible=!!uploads.length&&!uploadPanelDismissed,show=count>0&&!panelVisible;
 button.hidden=!show;button.classList.toggle('hidden',!show);
 if(show){button.textContent=t('upload.failedShortcut',count);button.setAttribute('aria-label',button.textContent)}
}
function uploadSummary(){
 const total=uploads.length;
 const done=uploads.filter(u=>u.status==='done').length;
 const failed=uploads.filter(u=>['failed','mismatch','expired','revoked','needsFile'].includes(u.status)).length;
 if(failed)return t('upload.summaryFailed',done,total,failed);
 return done>=total?t('upload.summaryDone',total):t('upload.summaryProgress',done,total);
}
const UPLOAD_SPEED_STALE_MS=20000;
let uploadMetricsTimer=0;
const UPLOAD_BATCH_SPEED_STALE_MS=30000,UPLOAD_BATCH_SPEED_ALPHA=.2;
const uploadBatchSpeedStates=new Map();
function confirmedUploadBytes(u){
 const size=Math.max(0,Number(u?.size)||0),offset=Math.max(0,Number(u?.offset)||0);
 return u?.status==='done'?size:Math.min(size,offset);
}
function currentUploadSpeed(u){
 const speed=Number(u?.speedBps)||0,updated=Number(u?.speedUpdatedAt)||0;
 return u?.status==='uploading'&&speed>0&&Date.now()-updated<=UPLOAD_SPEED_STALE_MS?speed:0;
}
function uploadTimeText(seconds){
 const total=Math.max(1,Math.ceil(Number(seconds)||0));
 if(total<60)return t('upload.timeSeconds',total);
 const minutes=Math.ceil(total/60);
 if(minutes<60)return t('upload.timeMinutes',minutes);
 const hours=Math.floor(minutes/60),rest=minutes%60;
 return t('upload.timeHours',hours,rest);
}
function uploadBatchSpeed(key,sentBytes,busy,complete){
 const now=performance.now();let state=uploadBatchSpeedStates.get(key);
 if(!state){state={busy:!!busy,sentBytes,at:now,lastProgressAt:now,speedBps:0};uploadBatchSpeedStates.set(key,state)}
 if(complete){state.busy=false;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now;state.speedBps=0;return 0}
 if(sentBytes<state.sentBytes){state={busy:!!busy,sentBytes,at:now,lastProgressAt:now,speedBps:0};uploadBatchSpeedStates.set(key,state);return 0}
 const elapsed=Math.max(.001,(now-state.at)/1000),delta=sentBytes-state.sentBytes;
 if(delta>0&&elapsed>=.2){const instant=delta/elapsed;state.speedBps=state.speedBps?state.speedBps*(1-UPLOAD_BATCH_SPEED_ALPHA)+instant*UPLOAD_BATCH_SPEED_ALPHA:instant;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now}
 else if(now-state.lastProgressAt>UPLOAD_BATCH_SPEED_STALE_MS){state.speedBps=0;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now}
 state.busy=!!busy;return state.speedBps;
}
function uploadQueueMetrics(source=uploads,key='all'){
 let totalBytes=0,sentBytes=0;
 for(const u of source){totalBytes+=Math.max(0,Number(u.size)||0);sentBytes+=confirmedUploadBytes(u)}
 const native=source.filter(u=>!!u.nativeId),browser=source.filter(u=>!u.nativeId),remainingBytes=Math.max(0,totalBytes-sentBytes),remainingFiles=source.filter(u=>!['done','failed','expired','revoked'].includes(u.status)).length,active=source.some(u=>u.status==='uploading'),busy=source.some(u=>UPLOAD_BUSY.has(u.status)),complete=!!source.length&&source.every(u=>u.status==='done');
 const nativeSent=native.reduce((sum,u)=>sum+confirmedUploadBytes(u),0),browserSent=browser.reduce((sum,u)=>sum+confirmedUploadBytes(u),0),nativeBusy=native.some(u=>UPLOAD_BUSY.has(u.status)),browserBusy=browser.some(u=>UPLOAD_BUSY.has(u.status)),nativeComplete=!!native.length&&native.every(u=>u.status==='done'),browserComplete=!!browser.length&&browser.every(u=>u.status==='done');
 const nativeHasQueueSpeed=native.some(u=>Object.hasOwn(u,'overallSpeedBps')),nativeReportedSpeed=nativeHasQueueSpeed?Math.max(...native.map(u=>Math.max(0,Number(u.overallSpeedBps)||0))):0,nativeSpeed=native.length?(nativeHasQueueSpeed?nativeReportedSpeed:uploadBatchSpeed(`${key}:native`,nativeSent,nativeBusy,nativeComplete)):0,browserSpeed=browser.length?uploadBatchSpeed(`${key}:browser`,browserSent,browserBusy,browserComplete):0,speedBps=nativeSpeed+browserSpeed;
 const percent=totalBytes>0?Math.min(100,Math.floor(sentBytes*100/totalBytes)):(complete?100:0);
 return {totalBytes,sentBytes,remainingBytes,remainingFiles,percent,speedBps,etaSeconds:speedBps>0&&remainingBytes>0?remainingBytes/speedBps:0,active,complete};
}
function uploadMetricsText(metrics=uploadQueueMetrics()){
 const transferred=t('upload.transferred',fmt(metrics.sentBytes),fmt(metrics.totalBytes));
 if(metrics.complete||!metrics.remainingBytes)return `${t('upload.overallProgress',metrics.percent,0)} · ${transferred}`;
 const progress=t('upload.overallProgress',metrics.percent,metrics.remainingFiles);
 if(metrics.speedBps>0)return `${progress} · ${t('upload.speed',fmt(metrics.speedBps))} · ${t('upload.overallEta',uploadTimeText(metrics.etaSeconds))} · ${transferred}`;
 return `${progress} · ${t(metrics.active?'upload.speedWaiting':'upload.waiting')} · ${transferred}`;
}
function uploadFileMetricsText(u){
 const transferred=t('upload.transferred',fmt(confirmedUploadBytes(u)),fmt(Math.max(0,Number(u.size)||0)));
 const speed=currentUploadSpeed(u),remaining=Math.max(0,(Number(u.size)||0)-confirmedUploadBytes(u));
 if(speed>0&&remaining>0)return `${t('upload.speed',fmt(speed))} · ${transferred}`;
 if(u.status==='uploading')return `${t('upload.speedWaiting')} · ${transferred}`;
 return transferred;
}
function syncUploadMetricsTimer(){
 const running=uploads.some(u=>UPLOAD_BUSY.has(u.status));
 if(running&&!uploadMetricsTimer)uploadMetricsTimer=setInterval(refreshUploadMetrics,1000);
 else if(!running&&uploadMetricsTimer){clearInterval(uploadMetricsTimer);uploadMetricsTimer=0}
}
function refreshUploadProgress(u){
 const index=uploads.indexOf(u),row=index<0?null:$(`#uploadQueue [data-upload-index="${index}"]`);
 if(row){
  const progress=row.querySelector('progress'),percent=row.querySelector('.upload-percent'),metrics=row.querySelector('.upload-file-metrics');
  if(progress)progress.value=Number(u.percent)||0;
  if(percent)percent.textContent=`${Number(u.percent)||0}%`;
  if(metrics)metrics.textContent=uploadFileMetricsText(u);
 }
 refreshUploadMetrics();saveQueue();
}
function refreshUploadMetrics(){
 if(!uploads.length){syncUploadMetricsTimer();return}
 const metrics=uploadQueueMetrics(),summary=uploadSummary(),detail=uploadMetricsText(metrics);
 const summaryNode=$('#uploadPanelSummary'),metricsNode=$('#uploadPanelMetrics'),summaryButton=$('#uploadPanelSummaryButton');
 if(summaryNode)summaryNode.textContent=summary;
 if(metricsNode)metricsNode.textContent=detail;
 if(summaryButton){
  const expanded=summaryButton.getAttribute('aria-expanded')==='true';
  summaryButton.setAttribute('aria-label',`${summary} · ${detail} · ${t(expanded?'upload.hideDetails':'upload.details')}`);
 }
 for(const row of $$('#uploadQueue .upload-row[data-state="uploading"]')){
  const index=Number(row.dataset.uploadIndex),u=uploads[index],node=row.querySelector('.upload-file-metrics');
  if(u&&node)node.textContent=uploadFileMetricsText(u);
 }
 syncMobileUploadStatus(metrics);syncUploadMetricsTimer();
}
function syncVaultMobileProgress(){
 $('#secureUploadProgress')?.classList.add('hidden');
}
function syncMobileUploadStatus(){
 $('#mobileUploadStatus')?.classList.add('hidden');
}
function syncVaultUploadProgress(){
 const jobs=uploads.filter(u=>u.kind==='vault'),activeJob=jobs.find(u=>['uploading','retrying','verifying'].includes(u.status))||jobs.find(u=>!UPLOAD_SETTLED.has(u.status));
 const total=jobs.length,completed=jobs.filter(u=>u.status==='done').length,current=activeJob?.percent||0,metrics=uploadQueueMetrics(jobs,'vault');
 vaultUploadProgress={active:!!activeJob,total,completed,current,currentName:activeJob?.name||''};
 $('#vaultUploadProgress')?.classList.add('hidden');
 $('#secureUploadProgress')?.classList.add('hidden');
 syncMobileUploadStatus();
}
function setUploadPanelExpanded(expanded){
 const panel=$('#uploadPanel'),toggle=$('#uploadPanelToggle'),summaryButton=$('#uploadPanelSummaryButton');
 if(!panel)return;
 panel.classList.toggle('collapsed',!expanded);
 toggle?.setAttribute('aria-expanded',String(expanded));
 summaryButton?.setAttribute('aria-expanded',String(expanded));
 if(toggle)setTip('#uploadPanelToggle',expanded?'upload.collapse':'upload.expand');
 requestAnimationFrame(()=>{
  const height=uploads.length?Math.ceil(panel.getBoundingClientRect().height):0;
  document.documentElement.style.setProperty('--upload-panel-height',height+'px');
 });
 refreshUploadMetrics();
}
function uploadRenderIndexes(){
 return uploads.map((_,index)=>index).sort((left,right)=>{
  const a=uploads[left],b=uploads[right];
  if(a?.nativeId&&b?.nativeId){const delta=(Number(a.nativeOrder)||0)-(Number(b.nativeOrder)||0);if(delta)return delta}
  return left-right;
 });
}
function uploadStateGlyph(status){
 const failed=['failed','mismatch','expired','revoked','needsFile'].includes(status),done=status==='done',paused=['paused','offline'].includes(status),verify=['verifying','retrying','pending','cleanup'].includes(status);
 const icon=done?'i-check':failed?'i-close':paused?'i-recent':verify?'i-refresh':'i-upload';
 return `<span class="upload-state-glyph" aria-hidden="true"><svg viewBox="0 0 24 24"><use href="#${icon}"/></svg></span>`;
}
function renderUploads(){
 const panel=$('#uploadPanel'),queue=$('#uploadQueue');if(!queue)return;
 panel.classList.toggle('hidden',!uploads.length||uploadPanelDismissed);document.body.classList.toggle('uploads-open',!!uploads.length&&!uploadPanelDismissed);
 const resumeAll=$('#uploadPanelResumeAll');
 if(resumeAll){const available=uploads.some(uploadCanResume);resumeAll.disabled=!available;resumeAll.setAttribute('aria-disabled',String(!available));resumeAll.setAttribute('aria-label',t('upload.resumeAll'))}
 const clearFailed=$('#uploadPanelClearFailed');
 if(clearFailed){const available=uploads.some(u=>UPLOAD_FAILURE_STATES.has(u.status))||(Number(window.__shnasNativeFailedCount)||0)>0;clearFailed.hidden=!available;clearFailed.disabled=!available;clearFailed.setAttribute('aria-label',t('upload.clearFailed'))}
 const cancelAll=$('#uploadPanelCancelAll');
 if(cancelAll){const available=uploads.some(u=>u&&!u.terminal&&!UPLOAD_SETTLED.has(u.status));cancelAll.hidden=!available;cancelAll.disabled=!available;cancelAll.textContent=t('upload.cancelAll');cancelAll.setAttribute('aria-label',t('upload.cancelAll'))}
 queue.innerHTML=uploadRenderIndexes().map(i=>{const u=uploads[i];
  const action=uploadAction(u),label=action==='pause'?t('upload.action.pause'):action==='check'?t('upload.action.check'):(u.status==='paused'||u.status==='offline'?t('upload.action.resume'):t('upload.action.retry')),name=u.file?.name||u.name,kind=u.kind==='vault'?`${t('upload.vault')} · `:'',cancellable=!u.canceling&&!u.terminal&&!UPLOAD_SETTLED.has(u.status);
  return `<article class="upload-row" data-upload-index="${i}" data-kind="${u.kind==='vault'?'vault':'file'}" data-state="${esc(u.status)}">`
   +uploadStateGlyph(u.status)
   +`<b title="${esc(name)}">${esc(name)}</b>`
   +`<span class="upload-state" role="status">${esc(kind+t('upload.state.'+u.status))}${u.error?`: ${esc(u.error)}`:''}</span>`
   +`<progress max="100" value="${u.percent||0}" aria-label="${esc(t('upload.progress',name))}">${u.percent||0}%</progress>`
   +`<span class="upload-percent">${u.percent||0}%</span>`
   +`<small class="upload-file-metrics">${esc(uploadFileMetricsText(u))}</small>`
   +(action?`<button data-${action}="${i}" class="icon-text">${esc(label)}</button>`:'<span class="upload-action-spacer"></span>')
   +(cancellable?`<button data-cancel="${i}" class="icon-button upload-cancel" data-tip="${esc(t('upload.action.cancel'))}" aria-label="${esc(t('upload.action.cancel'))}"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-close"/></svg></button>`:'')+'</article>';
 }).join('');
 for(const button of $$('[data-pause]'))button.onclick=()=>{const u=uploads[+button.dataset.pause];if(!u)return;if(u.nativeId){try{if(typeof ShNASAndroid?.pauseUpload!=='function'||!ShNASAndroid.pauseUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='paused';u.speedBps=0;u.error='';renderUploads()}catch(error){toast(error.message,true)}return}u.paused=true;u.controller?.abort()};
 for(const button of $$('[data-retry],[data-check],[data-resume]'))button.onclick=()=>{const index=+(button.dataset.retry??button.dataset.check??button.dataset.resume),u=uploads[index];if(!u)return;if(u.nativeId){try{if(!ShNASAndroid.resumeUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='queued';u.error='';renderUploads()}catch(error){toast(error.message,true)}return}startUploadEntry(u)};
 for(const button of $$('[data-cancel]'))button.onclick=()=>cancelUpload(+button.dataset.cancel);
 requestAnimationFrame(()=>{const height=uploads.length?Math.ceil(panel.getBoundingClientRect().height):0;document.documentElement.style.setProperty('--upload-panel-height',height+'px')});
 refreshUploadMetrics();syncVaultUploadProgress();saveQueue();syncUploadFailedShortcut();
}
function bindUploadPanel(){
 const panel=$('#uploadPanel'),toggle=$('#uploadPanelToggle'),summaryButton=$('#uploadPanelSummaryButton'),resumeAll=$('#uploadPanelResumeAll'),clearFailed=$('#uploadPanelClearFailed'),shortcut=$('#uploadFailedShortcut');
 if(!panel||!toggle)return;
 const controls=panel.querySelector('.upload-panel-controls');
 if(controls&&!$('#uploadPanelCancelAll')){const button=document.createElement('button');button.id='uploadPanelCancelAll';button.className='upload-panel-resume';button.type='button';controls.insertBefore(button,toggle);button.onclick=cancelAllUploads}
 const togglePanel=()=>setUploadPanelExpanded(panel.classList.contains('collapsed'));
 toggle.onclick=togglePanel;
 if(summaryButton)summaryButton.onclick=togglePanel;
 if(resumeAll)resumeAll.onclick=resumeAllUploads;
 if(clearFailed)clearFailed.onclick=clearFailedUploads;
 if(shortcut)shortcut.onclick=()=>{setUploadPanelDismissed(false);setUploadPanelExpanded(true);window.__shnasRevealNativeFailedUploads?.();renderUploads()};
 $('#uploadPanelClose').onclick=()=>{
  setUploadPanelDismissed(true);
  window.__shnasDismissNativeUploads?.();
  uploads=uploads.filter(u=>!u.terminal&&!UPLOAD_SETTLED.has(u.status));
  renderUploads();
 };
}
bindUploadPanel();
let uploadPickerActive=false,uploadPickerTimer=0;
const uploadInputIntents=new WeakMap();
function finishUploadPicker(){uploadPickerActive=false;if(uploadPickerTimer){clearTimeout(uploadPickerTimer);uploadPickerTimer=0}}
function markUploadPicker(){uploadPickerActive=true;if(uploadPickerTimer)clearTimeout(uploadPickerTimer);uploadPickerTimer=setTimeout(finishUploadPicker,30000)}
function captureUploadIntent(forceVault=false){
 const generation=sessionGeneration,ownerId=me?.id||'';
 if(forceVault||vaultBrowsePath()){const folder=vaultMeta,key=vaultKey;return {kind:'vault',folder,key,generation,ownerId}}
 return {kind:'file',scope,path,generation,ownerId,retain:retainSeconds};
}
// Context is captured before a native picker or any asynchronous preflight.
// Navigation may change the current folder, but never the chosen destination.
function uploadContextCurrent(context){
 return !!me&&!!context&&context.generation===sessionGeneration&&context.ownerId===me.id;
}
function vaultUploadContext(folder,key){return {kind:'vault',folder,key,generation:sessionGeneration,ownerId:me?.id||''}}
function vaultUploadContextCurrent(context){
 return uploadContextCurrent(context)&&!!context.key&&context.key===vaultKey&&!!context.folder?.id&&context.folder.id===vaultMeta?.id;
}
function armUploadInput(input,forceVault=false,intent=null){if(!input)return input;uploadInputIntents.set(input,intent||captureUploadIntent(forceVault));markUploadPicker();return input}
function takeUploadIntent(input,forceVault=false){const intent=uploadInputIntents.get(input)||captureUploadIntent(forceVault);uploadInputIntents.delete(input);finishUploadPicker();return intent}
// Mobile browsers may offer the photo library for a generic file input. Keep
// the upload intent explicit so files and folders are not accidentally routed
// through the media picker.
function openMobileUploadMenu(anchor){
 const folderAction=`<button type="button" id="mobileUploadFolder">${esc(t('tip.uploadFolder'))}</button>`;
 rowMenu(`<p class="row-menu-title">${esc(t('action.upload'))}</p><div class="row-menu-items"><button type="button" id="mobileUploadFiles">${esc(t('tip.upload'))}</button>${folderAction}<button type="button" id="mobileUploadMedia">${esc(t('tip.uploadMedia'))}</button></div>`,anchor);
 const trigger=selector=>{closeRowMenu();armUploadInput($(selector))?.click()};
 $('#mobileUploadFiles').onclick=()=>trigger('#fileInput');
 $('#mobileUploadFolder')?.addEventListener('click',()=>openFolderUploadChooser());
 $('#mobileUploadMedia').onclick=()=>trigger('#mediaInput');
}
function openMobileUploadChooser(anchor){
 if(window.matchMedia?.('(max-width:768px)').matches){openMobileUploadMenu(anchor);return}
 armUploadInput($('#fileInput'))?.click();
}
const mobileFileUploadLabel=$('#fileInput')?.closest('label');
mobileFileUploadLabel?.addEventListener('click',event=>{
 if(!window.matchMedia?.('(max-width:768px)').matches||event.target instanceof HTMLInputElement)return;
 event.preventDefault();event.stopPropagation();openMobileUploadMenu(mobileFileUploadLabel);
});
$('#mobileUpload').onclick=()=>openMobileUploadChooser($('#mobileUpload'));
for(const input of [$('#fileInput'),$('#mediaInput'),$('#folderInput')])input?.addEventListener('click',event=>armUploadInput(event.currentTarget));
function defaultFileUpload(e){const intent=takeUploadIntent(e.target),files=[...e.target.files];e.target.value='';uploadSelectedFiles(files,false,intent)}
function uploadDestinationPath(file,destination){const relative=file.webkitRelativePath||'';if(!relative||!relative.includes('/'))return destination.path;const parent=relative.split('/').slice(0,-1).join('/');return destination.path?destination.path+'/'+parent:parent}
function uploadConflictKey(rawPath,name){return `${rawPath}\u0000${name}`}
function uploadConflictDto(value){return exactDto(value,['conflicts'])&&Array.isArray(value.conflicts)&&value.conflicts.every(item=>item&&Object.keys(item).length===3&&typeof item.path==='string'&&typeof item.name==='string'&&['file','directory','symlink'].includes(item.kind))}
function uploadConflictResolutionDto(value){return exactDto(value,['resolved','missing'])&&Number.isSafeInteger(value.resolved)&&value.resolved>=0&&Number.isSafeInteger(value.missing)&&value.missing>=0}
async function findUploadConflicts(files,destination){
 const entries=files.map(file=>({path:uploadDestinationPath(file,destination),name:file.name}));
 const value=await post('/api/v2/uploads/conflicts',{v:1,scope:destination.scope,entries},{sessionGeneration:destination.generation});
 if(!uploadConflictDto(value))throw Error(t('upload.duplicateFailed'));
 const unique=new Map();for(const item of value.conflicts)unique.set(uploadConflictKey(item.path,item.name),item);
 return {entries,conflicts:[...unique.values()]};
}
function chooseUploadConflictPolicy(conflicts,canOverwrite){
 return new Promise(resolve=>{
  const sample=conflicts.slice(0,12).map(item=>`<li>${esc(item.path?item.path+'/'+item.name:item.name)}${item.kind==='directory'?` · ${esc(t('item.folder'))}`:''}</li>`).join('');
  const more=conflicts.length>12?`<li>${esc(t('upload.duplicateMore',conflicts.length-12))}</li>`:'';
  modal(`<h2 id="modalTitle">${esc(t('upload.duplicateTitle'))}</h2><p>${esc(t('upload.duplicateSummary',conflicts.length))}</p><p class="muted">${esc(t('upload.duplicateHint'))}</p><ul class="upload-conflict-list">${sample}${more}</ul><div class="modal-actions">${canOverwrite?`<button type="button" id="uploadDuplicateOverwrite" class="lime">${esc(t('upload.overwriteAll'))}</button>`:''}<button type="button" id="uploadDuplicateSkip">${esc(t('upload.skipAll'))}</button><button type="button" id="uploadDuplicateCancel">${esc(t('upload.duplicateCancel'))}</button></div>`);
  const dialog=$('#modal');let settled=false;
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  const onClose=()=>finish(null);dialog.addEventListener('close',onClose);
  $('#uploadDuplicateOverwrite')?.addEventListener('click',()=>finish('overwrite'));$('#uploadDuplicateSkip')?.addEventListener('click',()=>finish('skip'));$('#uploadDuplicateCancel')?.addEventListener('click',()=>finish(null));
 });
}
async function prepareNormalUpload(files,destination){
 const current=()=>uploadContextCurrent(destination);
 if(!current())return null;
 let checked;
 try{checked=await findUploadConflicts(files,destination)}
 catch(error){if(current())toast(error.message||t('upload.duplicateFailed'),true);return null}
 if(!current())return null;
 if(!checked.conflicts.length)return {files,destination};
 const policy=await chooseUploadConflictPolicy(checked.conflicts,!me.guest);
 if(!current()||!['skip','overwrite'].includes(policy))return null;
 const conflicts=new Set(checked.conflicts.map(item=>uploadConflictKey(item.path,item.name)));
 if(policy==='skip'){
  const remaining=files.filter(file=>!conflicts.has(uploadConflictKey(uploadDestinationPath(file,destination),file.name)));
  toast(t('upload.skipped',files.length-remaining.length));return remaining.length?{files:remaining,destination}:null;
 }
 try{
  const value=await post('/api/v2/uploads/conflicts/resolve',{v:1,scope:destination.scope,policy:'overwrite',entries:checked.conflicts.map(item=>({path:item.path,name:item.name}))},{sessionGeneration:destination.generation});
  if(!current())return null;
  if(!uploadConflictResolutionDto(value))throw Error(t('upload.overwriteFailed'));
 }catch(error){if(current())toast(error.message||t('upload.overwriteFailed'),true);return null}
 return {files,destination};
}
async function uploadSelectedFiles(files,forceVault=false,intent=null){
 const list=[...files].filter(file=>file&&typeof file.slice==='function');if(!list.length)return;
 const target=intent||captureUploadIntent(forceVault);
 if(!uploadContextCurrent(target))return;
 if(target.kind==='vault'){
  if(!vaultUploadContextCurrent(target)){toast(t('vault.wrongPassphrase'),true);return}
  try{
   await queueVaultUploads(list,target.folder,target.key,target);
   if(vaultUploadContextCurrent(target)&&vaultBrowsePath()&&target.folder.id===vaultFolderId())loadFiles();
  }catch(error){if(vaultUploadContextCurrent(target))toast(error.message||t('upload.duplicateFailed'),true)}
  return;
 }
 if(forceVault){toast(t('vault.wrongPassphrase'),true);return}
 await upload(list,target);
}
async function readDirectoryFiles(directory,prefix='',files=[]){for await(const entry of directory.values()){const relative=prefix+entry.name;if(entry.kind==='directory'){await readDirectoryFiles(entry,relative+'/',files);continue}if(entry.kind!=='file')continue;let file=await entry.getFile();try{Object.defineProperty(file,'webkitRelativePath',{value:relative,configurable:true})}catch{try{const copy=new File([file],file.name,{type:file.type,lastModified:file.lastModified});Object.defineProperty(copy,'webkitRelativePath',{value:relative,configurable:true});file=copy}catch{}}files.push(file)}return files}
async function openFolderUploadChooser(forceVault=false){const fallback=forceVault?'#vaultFolderInput':'#folderInput',intent=captureUploadIntent(forceVault);closeRowMenu();if(typeof window.showDirectoryPicker!=='function'){toast(t('upload.folderPickerUnsupported'),true);armUploadInput($(fallback),forceVault,intent)?.click();return}markUploadPicker();try{const directory=await window.showDirectoryPicker({mode:'read'}),files=await readDirectoryFiles(directory,directory.name+'/');if(!files.length){toast(t('upload.folderEmpty'),true);return}uploadSelectedFiles(files,forceVault,intent)}catch(error){if(error?.name==='AbortError')return;toast(t('upload.folderPickerFailed'),true)}finally{finishUploadPicker()}}
function secureFileUpload(e){const intent=takeUploadIntent(e.target,true),files=[...e.target.files];e.target.value='';uploadSelectedFiles(files,true,intent)}
const folderUploadLabel=$('#folderInput')?.closest('label');
folderUploadLabel?.addEventListener('click',event=>{if(event.target instanceof HTMLInputElement)return;event.preventDefault();event.stopPropagation();openFolderUploadChooser()});
// Without the original file we can still finish an upload the server already holds.
async function resolveWithoutFile(u){
 if(!u.id||!u.url){u.status='failed';u.error=t('upload.err.noHandle');renderUploads();return}
 u.status='verifying';u.error='';renderUploads();
 try{
  const status=await uploadStatus(u);
  if(['expired','revoked'].includes(status.state)){terminalUpload(u,status.state);return}
  if(status.state==='complete'){completeUpload(u);return}
  u.offset=status.received_bytes;
  u.percent=u.size?Math.floor(u.offset/u.size*100):100;
  if(u.offset>=u.size){u.completionPending=true;await startUpload(u);return}
  u.status='failed';u.error=t('upload.err.noHandle');
 }catch(e){u.status='failed';u.error=e.message}
 finally{renderUploads();pumpUploads()}
}
function uploadStatusUrl(id,parts=false){return `/api/v2/uploads/resumable/${encodeURIComponent(id)}${parts?'?parts=1':''}`}
const UPLOAD_STATES=new Set(['created','uploading','complete','expired','revoked']);
function uploadStatusDto(d,u){
 const base=d&&d.id===u.id&&Number.isSafeInteger(d.received_bytes)&&d.total_bytes===u.size&&Number.isSafeInteger(d.expires)&&d.expires>0&&d.received_bytes>=0&&d.received_bytes<=u.size&&UPLOAD_STATES.has(d.state);
 if(!base)return false;
 if(Object.hasOwn(d,'part_size'))return exactDto(d,['id','received_bytes','total_bytes','state','expires','part_size','received_parts'])&&Number.isSafeInteger(d.part_size)&&d.part_size>=0&&Array.isArray(d.received_parts)&&d.received_parts.every(index=>Number.isSafeInteger(index)&&index>=0);
 return exactDto(d,['id','received_bytes','total_bytes','state','expires']);
}
function terminalUpload(u,state){forgetUpload(u);u.terminal=true;u.file=null;u.needsFile=false;u.completionPending=false;u.status=state==='expired'?'expired':'revoked';u.error=t(state==='expired'?'upload.err.expired':'upload.err.revoked')}
function completeUpload(u){forgetUpload(u);u.percent=100;u.offset=u.size;u.speedBps=0;u.speedUpdatedAt=0;u.status='done';u.error='';u.file=null;u.guestFilePassword='';u.needsFile=false;u.completionPending=false;scheduleUploadBatchRefresh()}
async function uploadStatus(u){const d=await uploadJson(uploadStatusUrl(u.id,!!u.partSize));if(!uploadStatusDto(d,u))throw Error(t('upload.err.badStatus'));u.expires=d.expires;if(Object.hasOwn(d,'part_size')){u.partSize=d.part_size;u.receivedParts=d.received_parts||[]}return d}
async function syncUploadOffset(u){const status=await uploadStatus(u);u.offset=status.received_bytes;u.percent=u.size?Math.floor(u.offset/u.size*100):100;return status}
function pendingCompletion(u,message=''){u.completionPending=true;u.needsFile=false;u.status='pending';u.error=message||t('upload.err.publishing')}
const MIB=1024*1024;
function uploadTransportPlan(file){
 const connection=navigator.connection||{},mobile=matchMedia('(max-width:768px)').matches,memory=Number(navigator.deviceMemory)||0,downlink=Number(connection.downlink)||0,saveData=!!connection.saveData;
 let partSize=8*MIB,parallel=2;
 if(!mobile&&!saveData&&(memory===0||memory>=8)){partSize=16*MIB;parallel=3}
 if(!mobile&&!saveData&&file.size>=1024*MIB&&downlink>=80&&(memory===0||memory>=8)){partSize=32*MIB;parallel=3}
 if(file.size<=partSize)parallel=1;
 return {partSize,parallel};
}
const UPLOAD_CREATE_RETRY_LIMIT=8,UPLOAD_CREATE_TRANSIENT_STATUS=new Set([408,425,429,500,502,503,504,520,521,522,523,524]);
function uploadCreateRetryable(error){return !navigator.onLine||error?.networkFailure||error?.code==='operation-failed'||UPLOAD_CREATE_TRANSIENT_STATUS.has(Number(error?.status||0))}
async function createUploadSession(u,body){
 for(let attempt=0;;attempt++){
  try{return await uploadPost('/api/v2/uploads/resumable',body,{signal:u.controller.signal})}
  catch(error){
   if(error?.name==='AbortError'||attempt>=UPLOAD_CREATE_RETRY_LIMIT||!uploadCreateRetryable(error))throw error;
   u.status='retrying';u.error=t('upload.err.retrying',attempt+1);renderUploads();
   await new Promise(resolve=>setTimeout(resolve,Math.min(12000,500*2**attempt)));
   u.status='uploading';u.error='';renderUploads();
  }
 }
}
function parallelUploadRetryable(error){return uploadCreateRetryable(error)||!error?.code||['upload-part-busy','upload-session-not-ready'].includes(error.code)}
async function uploadParallelParts(u,status){
 const partSize=Number(status.part_size),partCount=Math.ceil(u.size/partSize),received=new Set(status.received_parts||[]),missing=[];
 for(let index=0;index<partCount;index++)if(!received.has(index))missing.push(index);
 let completed=status.received_bytes||0,cursor=0;const started=performance.now(),startedBytes=completed;
 u.offset=completed;u.percent=u.size?Math.floor(completed/u.size*100):100;refreshUploadProgress(u);
 async function sendPart(index){
  const start=index*partSize,end=Math.min(u.size,start+partSize);let attempt=0;
  for(;;){
   if(u.controller?.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
   const slice=await readSlice(u,u.file,start,end);
   try{
    await uploadRequest(`${u.url}?part=${index}`,{method:'PUT',body:slice,signal:u.controller.signal,headers:{'Content-Type':'application/octet-stream','Content-Range':`bytes ${start}-${end-1}/${u.size}`}});
    if(!received.has(index)){received.add(index);completed+=end-start}
    const elapsed=Math.max(.05,(performance.now()-started)/1000);u.speedBps=Math.max(0,completed-startedBytes)/elapsed;u.speedUpdatedAt=Date.now();u.offset=completed;u.percent=u.size?Math.floor(completed/u.size*100):100;refreshUploadProgress(u);return;
   }catch(error){
    if(error?.name==='AbortError')throw error;
    if(++attempt>8||!parallelUploadRetryable(error))throw error;
    u.status='retrying';u.error=t('upload.err.retrying',attempt);renderUploads();await new Promise(resolve=>setTimeout(resolve,Math.min(12000,500*2**(attempt-1))));u.status='uploading';u.error='';renderUploads();
   }
  }
 }
 async function worker(){for(;;){const position=cursor++;if(position>=missing.length)return;await sendPart(missing[position])}}
 const workers=Array.from({length:Math.min(Math.max(1,u.partParallel||2),missing.length)},()=>worker()),results=await Promise.allSettled(workers),failed=results.find(result=>result.status==='rejected');
 if(failed)throw failed.reason;u.offset=u.size;u.percent=100;refreshUploadProgress(u);
}
async function finalizeUploadSession(u){
 const timeout=setTimeout(()=>{u.finalizationTimedOut=true;u.controller?.abort()},15000);let completed;
 try{completed=await uploadPost('/api/v2/uploads/resumable/complete',{v:1,id:u.id},{signal:u.controller.signal})}finally{clearTimeout(timeout)}
 if(!exactDto(completed,['id','state','path'])||completed.id!==u.id||completed.state!=='complete'||typeof completed.path!=='string')throw Error(t('upload.err.badComplete'));
 return completed;
}
async function startUpload(u){
 if(!u||u.generation!==sessionGeneration||u.terminal)return;
 if(!u.file&&!u.completionPending){await resolveWithoutFile(u);return}
 if(!navigator.onLine){u.status='offline';u.error=t('upload.err.offline');renderUploads();return}
 u.controller?.abort();u.controller=new AbortController();u.paused=false;u.finalizationTimedOut=false;u.speedBps=0;u.speedUpdatedAt=0;u.status=u.completionPending?'verifying':'uploading';u.error='';renderUploads();
 try{
  if(!u.id){
   if(!await materialiseFile(u))return;
   const plan=uploadTransportPlan(u.file);u.partSize=plan.partSize;u.partParallel=plan.parallel;u.key||=crypto.randomUUID();
   const body={v:1,scope:u.scope,path:u.path,name:u.name,total_bytes:u.size,idempotency_key:u.key,part_size:u.partSize};
   if(u.scope==='shared'&&u.retain)body.retain_seconds=u.retain;if(me?.guest&&u.scope==='shared')body.guest_file_password=u.guestFilePassword;
   const d=await createUploadSession(u,body);
   if(!exactDto(d,['id','expires','upload_url'])||typeof d.id!=='string'||!d.id||!routeUrl(d.upload_url,/^\/api\/v2\/uploads\/resumable\/[A-Za-z0-9_-]{20,128}$/)||!Number.isSafeInteger(d.expires)||d.expires<=0)throw Error(t('upload.err.badCreate'));
   u.id=d.id;u.url=d.upload_url;u.expires=d.expires;saveQueue();
  }
  if(!u.url)throw Error(t('upload.err.noUrl'));
  let status=await syncUploadOffset(u),conflicts=0;
  if(['expired','revoked'].includes(status.state)){terminalUpload(u,status.state);return}
  if(status.state==='complete'){completeUpload(u);return}
  if(u.completionPending&&u.offset<u.size){u.completionPending=false;u.needsFile=!u.file;u.status=u.file?'resumable':'needsFile';u.error=t('upload.err.incomplete');return}
  if(Number(status.part_size)>0){
   if(!u.file&&u.offset<u.size){u.needsFile=true;u.status='needsFile';return}
   await uploadParallelParts(u,status);status=await syncUploadOffset(u);
  }else{
   while(status.state!=='complete'&&u.offset<u.size){
    if(!u.file){u.needsFile=true;u.status='needsFile';return}
    const start=u.offset,end=Math.min(start+CHUNK_BYTES,u.size);let slice;
    try{slice=await readSlice(u,u.file,start,end)}catch(readError){if(readError.name==='AbortError')throw readError;u.status='failed';u.error=readError instanceof SliceStalled?readError.message:t('upload.err.unreadable');return}
    try{
     const chunkStarted=performance.now(),d=await uploadJson(u.url,{method:'PUT',body:slice,signal:u.controller.signal,sessionGeneration:u.generation,headers:{'Content-Type':'application/octet-stream','Content-Range':`bytes ${start}-${end-1}/${u.size}`}});
     if(!uploadStatusDto(d,u)||d.received_bytes<=start||d.state!=='uploading')throw Error(t('upload.err.badOffset'));
     const elapsed=Math.max(.05,(performance.now()-chunkStarted)/1000),confirmed=d.received_bytes-start,instantSpeed=confirmed/elapsed;u.speedBps=u.speedBps?u.speedBps*.65+instantSpeed*.35:instantSpeed;u.speedUpdatedAt=Date.now();u.expires=d.expires;u.offset=d.received_bytes;u.percent=u.size?Math.floor(u.offset/u.size*100):100;refreshUploadProgress(u);status=d;
     if(['expired','revoked'].includes(status.state)){terminalUpload(u,status.state);return}if(status.state==='complete'){completeUpload(u);return}conflicts=0;
    }catch(e){
     if(!['invalid-content-range','upload-offset-conflict','upload-lease-conflict'].includes(e.code))throw e;if(++conflicts>8)throw Error(t('upload.err.conflict'));
     if(e.code==='upload-lease-conflict'){u.status='retrying';u.error=t('upload.err.retrying',conflicts);renderUploads();await new Promise(resolve=>setTimeout(resolve,Math.min(15000,1000*2**(conflicts-1))))}status=await syncUploadOffset(u);
    }
   }
  }
  if(status.state!=='complete'){
   if(u.offset!==u.size)throw Error(t('upload.err.notComplete'));await finalizeUploadSession(u);
  }
  completeUpload(u);
 }catch(e){
  if(u.canceling){u.status='cleanup';u.error=''}else if(e.name==='AbortError'&&u.finalizationTimedOut)pendingCompletion(u,t('upload.err.finalizeTimeout'));else if(e.name==='AbortError')u.status=u.paused?'paused':'offline';else if(u.offset===u.size&&(!navigator.onLine||e.networkFailure||['upload-session-not-ready','upload-lease-conflict'].includes(e.code)))pendingCompletion(u);else if(!navigator.onLine){u.status='offline';u.error=t('upload.err.network')}else if(e.networkFailure){u.status='retrying';u.error=t('upload.err.network');setTimeout(()=>{if(u.status==='retrying'&&u.generation===sessionGeneration&&!u.terminal&&!u.canceling){u.status='queued';u.error='';renderUploads();pumpUploads()}},1000)}else{u.status='failed';u.error=e.message+(e.requestId?` (${e.requestId})`:'')}
 }finally{u.controller=null;u.finalizationTimedOut=false;renderUploads();pumpUploads()}
}
const SLICE_READ_BUDGET_MS=180000;
class SliceStalled extends Error{}
// Reading one byte is enough to make iOS start the iCloud download; waiting for it
// to finish here is what lets the photo upload straight from the picker.
async function materialiseFile(u){
 const deadline=Date.now()+SLICE_READ_BUDGET_MS;
 let wait=350,announced=false;
 for(;;){
  if(u.controller?.signal.aborted)return false;
  let ready=false;
  try{
   const probe=await u.file.slice(0,Math.min(u.file.size,1)).arrayBuffer();
   ready=u.file.size===0||probe.byteLength===1;
  }catch{ready=false}
  if(ready){
   // The placeholder can report a different length than the original, so trust
   // the handle only after it is readable.
   if(u.file.size!==u.size){u.size=u.file.size;u.offset=0}
   if(announced){u.status='uploading';u.error='';renderUploads()}
   return true;
  }
  if(Date.now()>=deadline){u.status='failed';u.error=t('upload.err.icloudTimeout');renderUploads();return false}
  if(!announced){announced=true;u.status='fetching';u.error=t('upload.err.icloud');renderUploads()}
  await new Promise(resolve=>setTimeout(resolve,wait));
  wait=Math.min(3000,Math.round(wait*1.6));
 }
}
// iOS keeps iCloud photos off-device under "Optimize iPhone Storage". Picking one
// starts a download, and until it lands every read either throws or returns a
// short buffer. Waiting through that here is what makes the photo upload directly
// instead of forcing the user to open Photos and download it first.
async function readSlice(u,file,start,end){
 const deadline=Date.now()+SLICE_READ_BUDGET_MS;
 let wait=350,announced=false;
 for(;;){
  try{
   const buffer=await file.slice(start,end).arrayBuffer();
   if(buffer.byteLength===end-start){
    if(announced){u.status='uploading';u.error='';renderUploads()}
    return buffer;
   }
  }catch(error){
   // NotReadableError and NotFoundError are exactly what a pending iCloud
   // download looks like; anything else is a real failure.
   if(!['NotReadableError','NotFoundError','SecurityError'].includes(error.name)&&Date.now()>=deadline)throw error;
  }
  if(Date.now()>=deadline)throw new SliceStalled(t('upload.err.icloudTimeout'));
  if(!announced){announced=true;u.status='fetching';u.error=t('upload.err.icloud');renderUploads()}
  if(u.controller?.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
  await new Promise(resolve=>setTimeout(resolve,wait));
  wait=Math.min(3000,Math.round(wait*1.6));
 }
}
function queueUploads(files,passwords=new Map(),destination=null){
 const snapshot=destination||{scope,path,generation:sessionGeneration,ownerId:me?.id||'',retain:retainSeconds};if(!uploadContextCurrent(snapshot))return;const wasEmpty=!uploads.length;uploadPanelDismissed=false;
 setUploadPanelDismissed(false);
 const folderPath=file=>uploadDestinationPath(file,snapshot);
 const added=files.map(file=>({file,name:file.name,size:file.size,type:file.type,...snapshot,path:folderPath(file),id:'',key:crypto.randomUUID(),partSize:0,partParallel:1,receivedParts:[],offset:0,percent:0,speedBps:0,speedUpdatedAt:0,status:'queued',error:'',retain:(snapshot.scope==='shared'?snapshot.retain:0),guestFilePassword:passwords.get(file)||'',completionPending:false,needsFile:false}));
 uploads.push(...added);added.forEach(persistUpload);
 if(wasEmpty)setUploadPanelExpanded(true);
 renderUploads();pumpUploads();
}
function guestUploadPasswordGroups(files){
 const groups=[],folders=new Map();
 for(const file of files){
  const relative=typeof file.webkitRelativePath==='string'?file.webkitRelativePath:'',parts=relative.split('/').filter(Boolean),folderName=parts.length>1?parts[0]:'';
  if(!folderName){groups.push({name:file.name,folder:false,files:[file]});continue}
  let group=folders.get(folderName);if(!group){group={name:folderName,folder:true,files:[]};folders.set(folderName,group);groups.push(group)}group.files.push(file);
 }
 return groups;
}
async function collectGuestUploadPasswords(files){
 const passwords=new Map();
 for(const group of guestUploadPasswordGroups(files)){const password=await guestFilePasswordForm(group.name,true,group.folder);if(password===null)return null;for(const file of group.files)passwords.set(file,password)}
 return passwords;
}
async function upload(files,destination=null){
 const list=[...files];destination=destination||{kind:'file',scope,path,generation:sessionGeneration,ownerId:me?.id||'',retain:retainSeconds};
 if(!list.length||!uploadContextCurrent(destination))return;
 const prepared=await prepareNormalUpload(list,destination);
 if(!uploadContextCurrent(destination)||!prepared?.files?.length)return;
 const selected=prepared.files;
 if(!me.guest){queueUploads(selected,new Map(),prepared.destination);return}
 const passwords=await collectGuestUploadPasswords(selected);
 if(!uploadContextCurrent(destination)||!passwords)return;
 queueUploads(selected,passwords,prepared.destination);
}
// Small, one-part files use one slot. Parallel/large files use two, preserving
// the previous maximum of three concurrent high-bandwidth transfers.
const UPLOAD_CONCURRENCY=6,UPLOAD_BATCH_REFRESH_MS=1000;
let uploadBatchRefreshTimer=0,uploadBatchRefreshPending=false;
function normalUploadQueueBusy(){return uploads.some(u=>u.kind!=='vault'&&['queued','uploading','verifying','fetching','retrying'].includes(u.status))}
function scheduleUploadBatchRefresh(immediate=false){uploadBatchRefreshPending=true;if(uploadBatchRefreshTimer&&!immediate)return;if(uploadBatchRefreshTimer)clearTimeout(uploadBatchRefreshTimer);uploadBatchRefreshTimer=setTimeout(()=>{uploadBatchRefreshTimer=0;if(!uploadBatchRefreshPending)return;uploadBatchRefreshPending=false;if(currentPage==='files'){loadFiles();loadQuota()}},immediate?100:UPLOAD_BATCH_REFRESH_MS)}
function uploadConcurrencyCost(u){
 if(u?.kind==='vault'||!u?.file)return 1;
 return uploadTransportPlan(u.file).parallel>1?2:1;
}
function pumpUploads(){
 let active=uploads.filter(x=>['uploading','verifying','fetching','retrying'].includes(x.status)).reduce((slots,x)=>slots+uploadConcurrencyCost(x),0),vaultActive=uploads.filter(x=>x.kind==='vault'&&['uploading','verifying','retrying'].includes(x.status)).length;
 for(const u of uploads){
  if(active>=UPLOAD_CONCURRENCY)break;if(u.status!=='queued'||u.generation!==sessionGeneration||!u.file)continue;
  const cost=uploadConcurrencyCost(u);if(active+cost>UPLOAD_CONCURRENCY)break;
  if(u.kind==='vault'){if(vaultActive>=VAULT_UPLOAD_FILE_CONCURRENCY)continue;vaultActive++;active+=cost;startVaultUploadJob(u)}else{active+=cost;startUpload(u)}
 }
 if(!normalUploadQueueBusy()&&uploadBatchRefreshPending)scheduleUploadBatchRefresh(true);
 if(!vaultUploadQueueBusy()){if(vaultBatchRefreshFolders.size)scheduleVaultBatchRefresh('',true);startVaultUploadThumbnailDrain()}
}
function resumeUploadsAfterOnline(){
 for(const u of uploads){
  if(u.generation!==sessionGeneration||u.terminal||!u.file)continue;
  if(u.status==='offline'){u.status='queued';u.error=''}
 }
 renderUploads();pumpUploads();
}
function navigateHome(){lockVault(false);scope='home';path='';selected.clear();$('#search').value='';setPage('files');$$('[data-scope]').forEach(x=>x.setAttribute('aria-selected',String(x.dataset.scope==='home')));$('#scopeLabel').textContent='PRIVATE VAULT';syncRoute();loadFiles();loadQuota()}
function scopeAccess(){if(!scope.startsWith('team:'))return 'write';const folder=teamFolders.find(f=>'team:'+f.id===scope);return folder?folder.access:'write'}function applyScopeAccess(){syncRetentionBar();const readOnly=scopeAccess()==='read';for(const id of ['#newFolder','#deleteSelected'])$(id)?.classList.toggle('hidden',readOnly);for(const node of $$('.upload'))node.classList.toggle('hidden',readOnly||!capabilities.resumable_upload);$('#readOnlyBadge')?.classList.toggle('hidden',!readOnly);if(typeof syncPersona4Frame==='function')syncPersona4Frame()}function selectScope(next,focus=false){scope=next;path='';selected.clear();$$('[data-scope]').forEach(x=>{const active=x.dataset.scope===scope;x.setAttribute('aria-selected',String(active));x.tabIndex=active?0:-1});$('#fileList').setAttribute('aria-labelledby',scope.startsWith('team:')?'fileHeading':`scope-${scope}`);const folder=teamFolders.find(f=>'team:'+f.id===scope);$('#scopeLabel').textContent=folder?folder.name.toUpperCase():(scope==='home'?'PRIVATE VAULT':'SHARED ARCHIVE');applyScopeAccess();if(currentPage==='trash')renderTrashScopes();if(focus)$(`[data-scope="${scope}"]`)?.focus();syncRoute(true);if(currentPage==='trash')loadTrash();else{loadFiles();loadQuota()}}function bindScopeTabs(){$$('[data-scope]').forEach(b=>{b.onclick=()=>selectScope(b.dataset.scope);b.onkeydown=e=>{if(e.key==='Enter'||e.key===' '){e.preventDefault();selectScope(e.currentTarget.dataset.scope,true);return}if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;e.preventDefault();const tabs=$$('#scopeTabs [data-scope]'),index=tabs.indexOf(e.currentTarget),target=e.key==='Home'?0:e.key==='End'?tabs.length-1:(index+(e.key==='ArrowRight'?1:tabs.length-1))%tabs.length;selectScope(tabs[target].dataset.scope,true)}})}bindScopeTabs();$('#emptyUpload')?.addEventListener('click',()=>$('#fileInput')?.click());$('#emptyNewFolderAction')?.addEventListener('click',()=>$('#newFolder')?.click());$('#refreshFiles')?.addEventListener('click',()=>{const button=$('#refreshFiles');button.disabled=true;button.setAttribute('aria-busy','true');Promise.allSettled([loadFiles(),loadQuota()]).finally(()=>{button.disabled=false;button.removeAttribute('aria-busy')})});$('#search').oninput=()=>{clearTimeout(searchTimer);searchTimer=setTimeout(headerSearch,280)};
function setPage(page){const previousPage=currentPage;const admin=page==='admin',trash=page==='trash',settings=page==='settings',calendar=page==='calendar',contacts=page==='contacts';if(admin&&me?.role!=='admin')return;if(me?.guest&&page!=='files')return;if(calendar&&!capabilities.calendar)return;if(contacts&&!capabilities.contacts)return;if(page!=='files')lockVault(false);$('#filesPage').classList.toggle('hidden',page!=='files');$('#trashPage').classList.toggle('hidden',!trash);$('#adminPage').classList.toggle('hidden',!admin);$('#settingsPage').classList.toggle('hidden',!settings);$('#calendarPage')?.classList.toggle('hidden',!calendar);$('#contactsPage')?.classList.toggle('hidden',!contacts);currentPage=page;$('#title').dataset.i18n='page.'+page;$('#title').textContent=t('page.'+page);syncDocumentTitle();$$('[data-page]').forEach(x=>{const active=x.dataset.page===page;x.classList.toggle('active',active);x.setAttribute('aria-current',active?'page':'false')});if(admin){loadUsers();loadDashboard();loadAudit();loadSignups();loadPasswordResets();loadGroups();loadBackups();loadMonitor();loadDisks();loadPools();loadFeatures();loadGuestAccess();loadSharedQuota();loadRetention();loadAdvisor();loadOidcAdmin();loadLdapAdmin();loadApps();loadAntivirus()}if(trash){renderTrashScopes();loadTrash()}if(calendar)loadCalendar();if(contacts)loadContacts();if(settings){loadSettings();if(!me?.guest){loadSecurity();loadSnapshots();loadMyTeams();loadActivity()}}$$('.files-only').forEach(node=>node.classList.toggle('hidden',page!=='files'));syncRetentionBar();if(page!=='files')$('#inspector')?.classList.add('hidden');else if(!me?.guest&&localStorage.getItem(CAPACITY_KEY)==='1')$('#inspector')?.classList.remove('hidden');setDrawer(false);syncRoute();syncVaultHomeAction();if(previousPage!==page)window.ShNASUX?.enter($('#'+page+'Page'))}
$$('[data-page]').forEach(b=>b.onclick=()=>setPage(b.dataset.page));$('#home').onclick=navigateHome;
async function loadUsers(){const generation=sessionGeneration;try{const d=await json('/api/v2/admin/users',{sessionGeneration:generation});if(generation!==sessionGeneration||$('#adminPage').classList.contains('hidden'))return;const users=d.users||[];$('#users').innerHTML=users.length?users.map(u=>`<article class="user"><div><b>${esc(u.username)}</b><small>${esc(u.id)}</small></div><div>${esc(u.role)}</div><div>${esc(quotaBytesToGb(u.quota_bytes))} GB</div><div>${esc(u.state)}</div><button data-user="${esc(u.id)}">${esc(t('admin.manage'))}</button></article>`).join(''):`<div class="empty">${esc(t('admin.noUsers'))}</div>`;$$('[data-user]').forEach(b=>b.onclick=()=>userActions(users.find(u=>u.id===b.dataset.user)))}catch(e){if(generation===sessionGeneration)toast(e.message,true)}}
$('#closeModal').onclick=()=>$('#modal').close();
// Only a genuine click that starts on the backdrop closes the dialog. A text
// selection in an input can finish over the backdrop, so checking click.target
// alone would close the quota/permission form while the user is selecting text.
let modalPointerTarget=null;
function modalPointOutside(event){const dialog=$('#modal'),r=dialog.getBoundingClientRect();return event.target===dialog&&Number.isFinite(event.clientX)&&Number.isFinite(event.clientY)&&(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom)}
$('#modal').addEventListener('pointerdown',event=>{modalPointerTarget=modalPointOutside(event)?event.target:null});
$('#modal').addEventListener('pointercancel',()=>{modalPointerTarget=null});
$('#modal').addEventListener('click',event=>{
 if(modalPointerTarget===$('#modal')&&modalPointOutside(event))$('#modal').close();
 modalPointerTarget=null;
});
const drawerMedia=matchMedia('(max-width:768px)');function setDrawer(open){const mobile=drawerMedia.matches,rail=$('#rail'),shown=mobile&&open;if(shown)drawerFocus=document.activeElement;rail.classList.toggle('open',shown);rail.inert=mobile&&!shown;rail.setAttribute('aria-hidden',String(mobile&&!shown));$('#menu').setAttribute('aria-expanded',String(shown));$('#menu').setAttribute('aria-label',t(shown?'tip.menuClose':'tip.menu'));const scrim=$('#scrim');if(scrim){scrim.hidden=!shown;scrim.classList.toggle('open',shown)}document.body.classList.toggle('drawer-open',shown);if(shown)rail.querySelector('button')?.focus();else if(drawerFocus){drawerFocus.focus();drawerFocus=null}}$('#menu').onclick=()=>setDrawer(!$('#rail').classList.contains('open'));$('#scrim').onclick=()=>setDrawer(false);drawerMedia.addEventListener('change',()=>setDrawer(false));document.addEventListener('keydown',e=>{if(e.key==='Escape'&&drawerMedia.matches)setDrawer(false)});setDrawer(false);$('#viewToggle').onclick=()=>{grid=!grid;$('#fileList').classList.toggle('grid',grid);$('#viewToggle').setAttribute('aria-pressed',String(grid));setIcon('#viewToggle',grid?'i-list':'i-grid');setTip('#viewToggle',grid?'tip.listView':'tip.gridView');if(vaultBrowsePath())renderFiles()};async function signOut(){const generation=sessionGeneration;try{await post('/api/v2/logout',{}, {sessionGeneration:generation})}catch(e){if(generation===sessionGeneration)toast(e.message,true)}finally{if(generation===sessionGeneration){showLogin();toast(t('toast.signedOut'))}}}
// The header avatar carries identity plus the few account-level commands.
let mentionUnread=0,mentionRefreshPromise=null;
function mentionScope(namespace){if(namespace==='shared'||namespace?.startsWith('team:'))return namespace;if(namespace===`home:${me?.id}`)return 'home';return ''}
async function refreshMentionCount(){
 if(!me||me.guest||mentionRefreshPromise)return mentionRefreshPromise;
 mentionRefreshPromise=json('/api/v2/mentions?unread=1&limit=1').then(data=>{mentionUnread=Number(data.unread)||0;const button=$('#accountMenu');if(button){let badge=button.querySelector('.account-mention-badge');if(mentionUnread&&!badge){badge=document.createElement('span');badge.className='account-mention-badge';button.append(badge)}if(badge){badge.textContent=mentionUnread>99?'99+':String(mentionUnread);badge.classList.toggle('hidden',!mentionUnread)}}}).catch(()=>{}).finally(()=>{mentionRefreshPromise=null});return mentionRefreshPromise;
}
async function openMentionInbox(){
 modal(`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><p class="muted">${esc(t('comments.loading'))}</p>`);
 try{
  const data=await json('/api/v2/mentions?unread=1&limit=100'),items=data.mentions||[];mentionUnread=Number(data.unread)||0;
  $('#modalBody').innerHTML=`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><div class="mention-inbox">${items.map(item=>`<article><header><b>@${esc(item.author?.username||t('label.unknown'))}</b><time>${esc(commentTime(item.comment_created))}</time></header><p>${esc(item.body||'').replace(/\n/g,'<br>')}</p><small>${esc(item.path)}</small><button type="button" data-mention-open="${esc(item.comment_id)}" data-mention-scope="${esc(item.scope_namespace)}" data-mention-path="${esc(item.path)}">${esc(t('mentions.open'))}</button></article>`).join('')||`<p class="muted">${esc(t('mentions.empty'))}</p>`}</div>${items.length?`<div class="modal-actions"><button id="mentionsMarkAll" type="button">${esc(t('mentions.markAll'))}</button></div>`:''}`;
  for(const button of $$('#modalBody [data-mention-open]'))button.onclick=async()=>{await post('/api/v2/mentions/read',{v:1,comment_id:button.dataset.mentionOpen}).catch(()=>{});const next=mentionScope(button.dataset.mentionScope);if(next){$('#modal').close();setPage('files');selectScope(next);path=button.dataset.mentionPath.split('/').slice(0,-1).join('/');syncRoute(true);loadFiles()}refreshMentionCount()};
  if($('#mentionsMarkAll'))$('#mentionsMarkAll').onclick=async()=>{await post('/api/v2/mentions/read',{v:1});mentionUnread=0;$('#modal').close();refreshMentionCount()};
 }catch(error){$('#modalBody').innerHTML=`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><p class="error">${esc(error.message)}</p>`}
}
function accountLabel(){return me?.profile?.display_name||me?.username||''}
function accountInitials(){
 const label=accountLabel().trim();
 if(!label)return '—';
 const words=label.split(/\s+/).filter(Boolean);
 const letters=words.length>1?words[0][0]+words[1][0]:label.slice(0,2);
 return letters.toLocaleUpperCase();
}
function renderAccountButton(){
 const button=$('#accountMenu');
 if(!button)return;
 $('#accountInitials').textContent=accountInitials();
 const label=accountLabel();
 button.dataset.tip=label?t('tip.accountOf',label):t('tip.account');
 button.setAttribute('aria-label',button.dataset.tip);
 if(!me?.guest)queueMicrotask(refreshMentionCount);
}
function openAccountMenu(anchor){
 const guest=!!me?.guest;
 const quota=(!guest&&me?.quota_bytes)?`${fmt(me.usage_bytes||0)} / ${fmt(me.quota_bytes)}`:'';
 rowMenu(`<p class="row-menu-title">${esc(guest?t('guest.title'):accountLabel())}${quota?` · ${esc(quota)}`:''}</p>`
  +`<div class="row-menu-items">`
  +(guest?'':`<button id="accountMentions">${esc(t('mentions.account',mentionUnread))}</button>`)
  +(guest?`<button id="accountLogin">${esc(t('action.login'))}</button>`:`<button id="accountSettings">${esc(t('account.settings'))}</button>`)
  +(guest?'':`<button id="accountPassword">${esc(t('settings.changePassword'))}</button>`)
  +(!guest&&me?.role==='admin'?`<button id="accountAdmin">${esc(t('page.admin'))}</button>`:'')
  +`<button id="accountSignOut" class="danger">${esc(t('action.logout'))}</button>`
  +`</div>`,anchor);
 if($('#accountSettings'))$('#accountSettings').onclick=()=>{closeRowMenu();setPage('settings')};
 if($('#accountLogin'))$('#accountLogin').onclick=()=>{closeRowMenu();void closeAnonymousSharedSession()};
 if($('#accountMentions'))$('#accountMentions').onclick=()=>{closeRowMenu();openMentionInbox()};
 if($('#accountPassword'))$('#accountPassword').onclick=()=>{closeRowMenu();openPasswordChange()};
 if($('#accountAdmin'))$('#accountAdmin').onclick=()=>{closeRowMenu();setPage('admin')};
 $('#accountSignOut').onclick=()=>{closeRowMenu();signOut()};
}
$('#accountMenu').onclick=event=>openAccountMenu(event.currentTarget);
async function refreshGuestOffer(){
 const button=$('#guestLogin');
 if(!button)return;
 try{
  const response=await fetch('/api/v2/security/policy',{cache:'no-store'});
  const d=await response.json();
  button.classList.toggle('hidden',!d.guest_access);
 }catch{button.classList.add('hidden')}
}
$('#guestLogin').onclick=async()=>{
 $('#loginError').textContent='';
 anonymousSharedOpening=true;
 try{
  const d=await post('/api/v2/guest',{});
  csrf=d.csrf;
  await boot();
 }catch(e){anonymousSharedOpening=false;$('#loginError').textContent=e.message}
};function showSignupGate(show){
 $('#loginForm').classList.toggle('hidden',show);
 $('#signupForm').classList.toggle('hidden',!show);
 $('#signupError').textContent='';
 $('#loginError').textContent='';
 if(show)$('#signupUsername').focus();else $('#username').focus();
}
let passwordPolicy=null;
async function loadPasswordPolicy(){
 if(passwordPolicy)return passwordPolicy;
 try{
  const response=await fetch('/api/v2/security/policy',{cache:'no-store'});
  if(response.ok)passwordPolicy=await response.json();
 }catch(e){passwordPolicy=null}
 return passwordPolicy;
}
function renderPolicyHint(selector){
 const hint=$(selector);
 if(!hint)return;
 loadPasswordPolicy().then(policy=>{
  if(policy&&policy.min_length)hint.textContent=t('password.requirement',policy.min_length,policy.classes);
 });
}
$('#showSignup').onclick=()=>{showSignupGate(true);renderPolicyHint('#signupPolicyHint')};
$('#showLoginFromSignup').onclick=()=>showSignupGate(false);
// The gate has four panels now, and exactly one is visible at a time. Toggling them
// individually drifted into states where two showed at once, so a single function owns
// which one is up.
function showGatePanel(name){
 const panels={login:'#loginForm',signup:'#signupForm',reset:'#resetRequestForm',redeem:'#resetRedeemForm'};
 Object.entries(panels).forEach(([key,selector])=>{
  const node=$(selector);if(node)node.classList.toggle('hidden',key!==name);
 });
 ['#loginError','#signupError','#resetRequestError','#resetRedeemError'].forEach(selector=>{
  const node=$(selector);if(node)node.textContent='';
 });
 const focus={login:'#username',signup:'#signupUsername',reset:'#resetUsername',redeem:'#redeemUsername'}[name];
 const target=focus?$(focus):null;if(target)target.focus();
}
const resetCta=$('#showReset');
if(resetCta)resetCta.onclick=()=>showGatePanel('reset');
const resetBack=$('#showLoginFromReset');
if(resetBack)resetBack.onclick=()=>showGatePanel('login');
const redeemBack=$('#showLoginFromRedeem');
if(redeemBack)redeemBack.onclick=()=>showGatePanel('login');
const redeemFromRequest=$('#showRedeemFromRequest');
if(redeemFromRequest)redeemFromRequest.onclick=()=>{showGatePanel('redeem');renderPolicyHint('#redeemPolicyHint')};
const resetRequestForm=$('#resetRequestForm');
if(resetRequestForm)resetRequestForm.onsubmit=async event=>{
 event.preventDefault();
 const error=$('#resetRequestError');
 if(error)error.textContent='';
 try{
  await post('/api/v2/password-reset/requests',{v:1,username:$('#resetUsername').value.trim(),reason:$('#resetReason').value.trim()});
  // Deliberately the same message whether or not the account exists: the server does
  // not disclose it, and the UI must not disclose it either.
  toast(t('reset.submitted'));
  showGatePanel('login');
 }catch(err){if(error)error.textContent=err.message}
};
const resetRedeemForm=$('#resetRedeemForm');
if(resetRedeemForm)resetRedeemForm.onsubmit=async event=>{
 event.preventDefault();
 const error=$('#resetRedeemError');
 if(error)error.textContent='';
 if($('#redeemPassword').value!==$('#redeemConfirm').value){if(error)error.textContent=t('signup.mismatch');return}
 try{
  await post('/api/v2/password-reset/redeem',{v:1,username:$('#redeemUsername').value.trim(),token:$('#redeemToken').value.trim(),new_password:$('#redeemPassword').value});
  $('#redeemToken').value='';$('#redeemPassword').value='';$('#redeemConfirm').value='';
  toast(t('reset.done'));
  showGatePanel('login');
 }catch(err){if(error)error.textContent=err.message}
};
$('#signupForm').onsubmit=async event=>{
 event.preventDefault();
 const username=$('#signupUsername').value.trim(),password=$('#signupPassword').value,confirm=$('#signupConfirm').value;
 if(password.length<8){$('#signupError').textContent=t('signup.tooShort');return}
 if(password!==confirm){$('#signupError').textContent=t('signup.mismatch');return}
 try{
  await post('/api/v2/signup',{v:1,username,password});
  $('#signupPassword').value='';$('#signupConfirm').value='';$('#signupUsername').value='';
  showSignupGate(false);
  toast(t('signup.submitted'));
 }catch(error){$('#signupError').textContent=error.message}
};
async function loadSignups(){
 const status=$('#signupStatus');
 try{
  const d=await json('/api/v2/admin/signups');
  const rows=Array.isArray(d.signups)?d.signups:[];
  rowList('#signupList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.username)}</b>`
   +`<small>${esc(t('admin.requestedAt'))} ${dateTime(x.requested)}</small></div>`
   +`<button class="lime" data-approve="${esc(x.id)}">${esc(t('admin.approve'))}</button>`
   +`<button class="quiet" data-reject="${esc(x.id)}">${esc(t('admin.reject'))}</button></article>`);
  $('#signupEmpty').classList.toggle('hidden',!!rows.length);
  if(status)status.textContent='';
  const decide=async(ident,decision)=>{
   try{
    await post('/api/v2/admin/signups/decide',{v:1,id:ident,decision});
    toast(t(decision==='approve'?'admin.signupApproved':'admin.signupRejected'));
    loadSignups();
    if(decision==='approve')loadUsers();
   }catch(error){toast(error.message,true)}
  };
  $$('[data-approve]').forEach(b=>b.onclick=()=>decide(b.dataset.approve,'approve'));
  $$('[data-reject]').forEach(b=>b.onclick=()=>decide(b.dataset.reject,'reject'));
 }catch(e){
  if(status)status.textContent=e.message;
  $('#signupEmpty').classList.add('hidden');
 }
}
async function loadPasswordResets(){
 const status=$('#resetStatus');
 if(!$('#resetList'))return;
 try{
  const d=await json('/api/v2/admin/password-resets');
  const rows=Array.isArray(d.password_resets)?d.password_resets:[];
  rowList('#resetList',rows,x=>{
   const approved=x.state==='approved';
   // An approved row is deliberately terminal here: the one-time token was shown at
   // approval and cannot be produced again, so offering the buttons would imply an
   // action that no longer exists.
   const meta=approved
    ?'<small>'+esc(t('admin.resetApprovedWaiting'))+' \u00b7 '+esc(dateTime(x.token_expires))+'</small>'
    :'<small>'+esc(t('admin.requestedAt'))+' '+esc(dateTime(x.requested))+(x.requested_ip?' \u00b7 '+esc(x.requested_ip):'')+'</small>';
   const reason=x.reason?'<small class="muted">'+esc(x.reason)+'</small>':'';
   const actions=approved
    ?'<span class="pill">'+esc(t('admin.resetApproved'))+'</span>'
    :'<button class="lime" data-reset-approve="'+esc(x.id)+'">'+esc(t('admin.approve'))+'</button>'
     +'<button class="quiet" data-reset-reject="'+esc(x.id)+'">'+esc(t('admin.reject'))+'</button>';
   return '<article class="lifecycle-row"><div><b>'+esc(x.username)+'</b>'+meta+reason+'</div>'+actions+'</article>';
  });
  $('#resetEmpty').classList.toggle('hidden',!!rows.length);
  if(status)status.textContent='';
  const decide=async(ident,approve)=>{
   try{
    const result=await post('/api/v2/admin/password-resets/'+encodeURIComponent(ident)+'/'+(approve?'approve':'reject'),{v:1});
    if(approve&&result&&result.token){
     // The token exists in exactly one place now: this dialog. Closing it without
     // copying means the request has to be rejected and raised again, so copy is the
     // primary action and the value stays selectable as a fallback.
     modal('<h2 id="modalTitle">'+esc(t('admin.resetTokenTitle'))+'</h2>'
      +'<p class="muted">'+esc(t('admin.resetTokenHint').replace('{user}',result.username||''))+'</p>'
      +'<p><input id="resetTokenValue" type="text" readonly value="'+esc(result.token)+'" style="width:100%"></p>'
      +'<div class="modal-actions"><button id="resetTokenCopy" class="lime" type="button">'+esc(t('admin.resetTokenCopy'))+'</button></div>');
     const field=$('#resetTokenValue');
     if(field)field.select();
     const copy=$('#resetTokenCopy');
     if(copy)copy.onclick=async()=>{
      try{await navigator.clipboard.writeText(result.token);toast(t('admin.resetTokenCopied'))}
      catch{if(field)field.select();toast(t('admin.resetTokenCopyManual'),true)}
     };
    }else{
     toast(t(approve?'admin.resetApprovedToast':'admin.resetRejectedToast'));
    }
    loadPasswordResets();
   }catch(error){toast(error.message,true)}
  };
  $$('[data-reset-approve]').forEach(b=>b.onclick=()=>decide(b.dataset.resetApprove,true));
  $$('[data-reset-reject]').forEach(b=>b.onclick=()=>decide(b.dataset.resetReject,false));
 }catch(e){
  if(status)status.textContent=e.message;
  const empty=$('#resetEmpty');if(empty)empty.classList.add('hidden');
 }
}
const CAPACITY_KEY='shnas-capacity-open';
function setCapacity(open){
 const panel=$('#inspector'),button=$('#capacityToggle');
 if(!panel||!button)return;
 panel.classList.toggle('hidden',!open);
 button.setAttribute('aria-pressed',String(open));
 localStorage.setItem(CAPACITY_KEY,open?'1':'0');
}
$('#capacityToggle').onclick=()=>setCapacity($('#inspector').classList.contains('hidden'));
$('#closeCapacity')?.addEventListener('click',()=>setCapacity(false));
setCapacity(localStorage.getItem(CAPACITY_KEY)==='1');
let teamFolders=[];
async function loadTeamFolders(){
 try{
  const d=await json('/api/v2/folders');
  teamFolders=Array.isArray(d.folders)?d.folders:[];
 }catch(e){teamFolders=[]}
 renderScopeTabs();
 renderTrashScopes();
}
function renderScopeTabs(){
 const tabs=$('#scopeTabs');
 if(!tabs)return;
 for(const stale of $$('#scopeTabs [data-team]'))stale.remove();
 for(const folder of teamFolders){
  const button=document.createElement('button');
  button.type='button';
  button.dataset.scope='team:'+folder.id;
  button.dataset.team=folder.id;
  button.setAttribute('role','tab');
  button.setAttribute('aria-controls','fileList');
  button.setAttribute('aria-selected',String(scope==='team:'+folder.id));
  button.tabIndex=scope==='team:'+folder.id?0:-1;
  button.textContent=folder.name;
  if(folder.access==='read')button.dataset.tip=t('scope.readOnly');
  tabs.append(button);
 }
 bindScopeTabs();
 if(typeof syncPersona4ConsoleScopes==='function')syncPersona4ConsoleScopes();
}
let adminUsers=[],adminGroups=[],backupTargets=[];
async function loadGroups(){
 const status=$('#groupStatus');
 try{
  const [groups,users]=await Promise.all([json('/api/v2/admin/groups'),json('/api/v2/admin/users')]);
  adminGroups=Array.isArray(groups.groups)?groups.groups:[];
  adminUsers=Array.isArray(users.users)?users.users:[];
  rowList('#groupList',adminGroups,g=>`<article class="lifecycle-row"><div><b>${esc(g.name)}</b>`
   +`<small>${esc(t('admin.memberCount',g.members.length))}</small></div>`
   +`<button data-members="${esc(g.id)}">${esc(t('admin.members'))}</button>`
   +`<button class="quiet danger" data-drop-group="${esc(g.id)}">${esc(t('admin.delete'))}</button></article>`);
  $('#groupEmpty').classList.toggle('hidden',!!adminGroups.length);
  if(status)status.textContent='';
  $$('[data-members]').forEach(b=>b.onclick=()=>openGroupMembers(b.dataset.members));
  $$('[data-drop-group]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/admin/groups/'+b.dataset.dropGroup,{method:'DELETE'});toast(t('admin.groupDeleted'));loadGroups();loadFolders()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}
function openGroupMembers(groupId){
 const group=adminGroups.find(g=>g.id===groupId);
 if(!group)return;
 modal(`<h2 id="modalTitle">${esc(group.name)}</h2><div id="memberList" class="lifecycle-list"></div>`);
 const render=()=>{
  rowList('#memberList',adminUsers,u=>`<article class="lifecycle-row"><div><b>${esc(u.username)}</b>`
   +`<small>${esc(t('role.'+(u.role==='admin'?'admin':'user')))}</small></div>`
   +`<button data-toggle-member="${esc(u.id)}" aria-pressed="${group.members.includes(u.id)}">`
   +`${esc(group.members.includes(u.id)?t('admin.remove'):t('admin.add'))}</button></article>`);
  $$('[data-toggle-member]').forEach(b=>b.onclick=async()=>{
   const uid=b.dataset.toggleMember,member=!group.members.includes(uid);
   try{
    await post('/api/v2/admin/groups/members',{v:1,group_id:groupId,user_id:uid,member});
    if(member)group.members.push(uid);else group.members=group.members.filter(x=>x!==uid);
    render();loadGroups();
   }catch(e){toast(e.message,true)}
  });
 };
 render();
}
let folderPools=[];
async function loadFolders(){
 const status=$('#folderStatus');
 try{
  const d=await json('/api/v2/admin/folders');
  const folders=Array.isArray(d.folders)?d.folders:[];
  // Remembered so the create dialog can offer pool placement without a
  // second round trip.
  folderPools=Array.isArray(d.pools)?d.pools:[];
  rowList('#folderList',folders,f=>`<article class="lifecycle-row"><div><b>${esc(f.name)}</b>`
   +`<small>${esc(t('admin.grantCount',f.grants.length))} · ${esc(folderCapacity(f))}</small></div>`
   +`<button data-grants="${esc(f.id)}">${esc(t('admin.access'))}</button>`
   +`<button data-admin-quota="${esc(f.id)}">${esc(t('folder.limit'))}</button></article>`);
  for(const button of $$('[data-admin-quota]'))button.onclick=()=>{
   const folder=folders.find(f=>f.id===button.dataset.adminQuota);
   if(folder)folderQuotaForm(folder,'/api/v2/admin/folders/quota',loadFolders);
  };
  $('#folderEmpty').classList.toggle('hidden',!!folders.length);
  if(status)status.textContent='';
  $$('[data-grants]').forEach(b=>b.onclick=()=>openFolderGrants(folders.find(f=>f.id===b.dataset.grants)));
 }catch(e){if(status)status.textContent=e.message}
}
function openFolderGrants(folder){
 if(!folder)return;
 const levels=['none','read','write','manage'];
 const current=(kind,id)=>{
  const grant=folder.grants.find(g=>g.subject_kind===kind&&g.subject_id===id);
  return grant?grant.access:'none';
 };
 const row=(kind,id,label,detail)=>`<article class="lifecycle-row"><div><b>${esc(label)}</b><small>${esc(detail)}</small></div>`
  +`<div class="segmented" role="radiogroup" aria-label="${esc(label)}">`
  +levels.map(level=>`<button type="button" role="radio" aria-checked="${current(kind,id)===level}" data-tip="${esc(t('access.hint.'+level))}"`
   +` data-grant-kind="${kind}" data-grant-id="${esc(id)}" data-grant-level="${level}">${esc(t('access.'+level))}</button>`).join('')
  +'</div></article>';
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2><p class="muted">${esc(t('access.legend'))}</p><div id="grantList" class="lifecycle-list">`
  +adminGroups.map(g=>row('group',g.id,g.name,t('admin.group'))).join('')
  +adminUsers.map(u=>row('user',u.id,u.username,t('admin.user'))).join('')
  +'</div>');
 $$('[data-grant-level]').forEach(b=>b.onclick=async()=>{
  const {grantKind,grantId,grantLevel}=b.dataset;
  try{
   await post('/api/v2/admin/folders/grant',{v:1,folder_id:folder.id,subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   folder.grants=folder.grants.filter(g=>!(g.subject_kind===grantKind&&g.subject_id===grantId));
   if(grantLevel!=='none')folder.grants.push({subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   for(const peer of $$(`[data-grant-kind="${grantKind}"][data-grant-id="${grantId}"]`))
    peer.setAttribute('aria-checked',String(peer===b));
   loadFolders();loadTeamFolders();
  }catch(e){toast(e.message,true)}
 });
}
// A folder's own ceiling, shown next to what it is already holding.
function folderCapacity(folder){
 const used=fmt(folder.usage_bytes||0);
 return folder.quota_bytes?`${used} / ${fmt(folder.quota_bytes)}`:t('folder.unlimitedUsage',used);
}
function folderQuotaForm(folder,endpoint,reload){
 const current=folder.quota_bytes?Math.round(folder.quota_bytes/1024**3*100)/100:0;
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2>`
  +`<p class="muted">${esc(t('folder.limitHint'))}</p>`
  +`<form id="folderQuotaForm" class="form"><label><span>${esc(t('folder.limitGb'))}</span>`
  +`<input name="gb" type="number" min="0" step="0.01" value="${current}" autofocus></label>`
  +`<p class="muted">${esc(t('folder.currentUsage',fmt(folder.usage_bytes||0)))}</p>`
  +`<button class="lime">${esc(t('action.save'))}</button></form><p id="folderQuotaError" class="error" role="alert"></p>`);
 $('#folderQuotaForm').onsubmit=async event=>{
  event.preventDefault();
  const gb=Number(event.currentTarget.gb.value);
  if(!Number.isFinite(gb)||gb<0){$('#folderQuotaError').textContent=t('error.invalid-folder-quota');return}
  try{
   await post(endpoint,{v:1,folder_id:folder.id,quota_bytes:Math.round(gb*1024**3)});
   $('#modal').close();
   toast(t('settings.saved'));
   reload();
  }catch(e){$('#folderQuotaError').textContent=e.message}
 };
}
function askName(title,submit){
 modal(`<h2 id="modalTitle">${esc(title)}</h2><form id="nameForm" class="form">`
  +`<label>${esc(t('admin.name'))}<input name="name" maxlength="64" required autocomplete="off"></label>`
  +`<button class="lime" type="submit">${esc(t('action.save'))}</button>`
  +`<p id="nameError" class="error" role="alert"></p></form>`);
 $('#nameForm').onsubmit=async event=>{
  event.preventDefault();
  const name=event.currentTarget.name.value.trim();
  if(!name)return;
  try{await submit(name);$('#modal').close()}
  catch(e){$('#nameError').textContent=e.message}
 };
}
$('#createGroup').onclick=()=>askName(t('admin.newGroup'),async name=>{
 await post('/api/v2/admin/groups',{v:1,name});toast(t('admin.groupCreated'));loadGroups();
});
// Team folders can live on the main disk or on an attached pool. The picker is
// only shown when a pool is actually available, so the common case keeps the
// one-field dialog.
function askFolderName(){
 const pools=folderPools||[];
 const options=["<option value=''>"+esc(t('pool.storageTargetMain'))+'</option>']
  .concat(pools.map(p=>'<option value="'+esc(p.id)+'">'+esc(p.name)+' (' +esc(fmt(p.usable_bytes||0))+ ')</option>')).join('');
 modal('<h2 id="modalTitle">'+esc(t('admin.newFolder'))+'</h2><form id="folderForm" class="form">'
  +'<label>'+esc(t('admin.name'))+'<input name="name" maxlength="64" required autocomplete="off" autofocus></label>'
  +(pools.length?'<label>'+esc(t('pool.storageTarget'))+'<select name="pool">'+options+'</select>'
    +'<small class="muted">'+esc(t('pool.storageTargetHint'))+'</small></label>':'')
  +'<button class="lime" type="submit">'+esc(t('action.save'))+'</button>'
  +'<p id="folderFormError" class="error" role="alert"></p></form>');
 const form=$('#folderForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const name=form.name.value.trim();
  if(!name)return;
  const pool=form.pool?form.pool.value:'';
  try{
   await post('/api/v2/admin/folders',pool?{v:1,name,pool}:{v:1,name});
   $('#modal').close();
   toast(t('admin.folderCreated'));
   loadFolders();loadTeamFolders();
  }catch(e){$('#folderFormError').textContent=e.message}
 };
}
$('#createFolder2').onclick=()=>askFolderName();
const SNAPSHOT_INTERVALS=[[3600,'backup.hourly'],[86400,'backup.daily'],[604800,'backup.weekly'],[2592000,'backup.monthly']];
function snapshotScopeName(id){
 if(id==='home')return t('page.files');
 if(id==='shared')return 'Shared';
 const folder=teamFolders.find(f=>'team:'+f.id===id);
 return folder?folder.name:id;
}
function snapshotRestorePathDialog(id){
 modal(`<h2 id="modalTitle">${esc(t('snapshot.partialRestore'))}</h2><form id="snapshotRestorePathForm" class="form">`
  +`<label>${esc(t('snapshot.restorePath'))}<input name="path" maxlength="1024" required autocomplete="off" placeholder="Documents/report.docx"></label>`
  +`<p class="muted">${esc(t('snapshot.restorePathHint'))}</p>`
  +`<button class="lime" type="submit">${esc(t('action.continue'))}</button>`
  +`<p id="snapshotRestorePathError" class="error" role="alert"></p></form>`);
 $('#snapshotRestorePathForm').onsubmit=async event=>{
  event.preventDefault();const path=event.currentTarget.path.value.trim();if(!path)return;
  if(!confirm(t('snapshot.confirmPartialRestore')))return;
  try{await post('/api/v2/snapshots/restore-path',{v:1,id,path});$('#modal').close();toast(t('snapshot.pathRestored'));loadSnapshots();if(currentPage==='files')loadFiles()}
  catch(e){$('#snapshotRestorePathError').textContent=e.message}
 };
}
async function loadSnapshots(){
 const status=$('#snapshotStatus');
 try{
  const d=await json('/api/v2/snapshots');
  const rows=Array.isArray(d.snapshots)?d.snapshots:[];
  const scopeName=snapshotScopeName;
  renderSnapshotSchedules(Array.isArray(d.schedules)?d.schedules:[]);
  rowList('#snapshotList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.label)}</b>`
   +`<small>${esc(scopeName(x.scope))} · ${dateTime(x.created)} · ${esc(t('snapshot.files',x.files))} · ${esc(fmt(x.bytes))}</small></div>`
   +`<button class="quiet" data-verify-snapshot="${esc(x.id)}">${esc(t('snapshot.verify'))}</button>`
   +`<button class="quiet" data-restore-path-snapshot="${esc(x.id)}">${esc(t('snapshot.partialRestore'))}</button>`
   +`<button data-restore-snapshot="${esc(x.id)}">${esc(t('snapshot.restore'))}</button>`
   +`<button class="quiet danger" data-drop-snapshot="${esc(x.id)}">${esc(t('admin.delete'))}</button></article>`);
  $('#snapshotEmpty').classList.toggle('hidden',!!rows.length);
  if(status){const health=d.health||{},backend=health.backend||{};status.textContent=health.invalid?t('snapshot.healthCritical'):health.legacy?t('snapshot.healthLegacy',health.legacy):backend.fallback?t('snapshot.healthFallback'):'';}
  $$('[data-verify-snapshot]').forEach(b=>b.onclick=async()=>{
   b.disabled=true;
   try{const d=await post('/api/v2/snapshots/verify',{v:1,id:b.dataset.verifySnapshot});const state=d.integrity?.status||'corrupt';toast(t(state==='ok'?'snapshot.verifiedOk':state==='legacy'?'snapshot.verifiedLegacy':'snapshot.verifiedCorrupt'),state==='corrupt')}
   catch(e){toast(e.message,true)}finally{b.disabled=false}
  });
  $$('[data-restore-path-snapshot]').forEach(b=>b.onclick=()=>snapshotRestorePathDialog(b.dataset.restorePathSnapshot));
  $$('[data-restore-snapshot]').forEach(b=>b.onclick=async()=>{
   if(!confirm(t('snapshot.confirmRestore')))return;
   b.disabled=true;
   try{
    await post('/api/v2/snapshots/restore',{v:1,id:b.dataset.restoreSnapshot});
    toast(t('snapshot.restored'));loadSnapshots();
    if(currentPage==='files')loadFiles();
   }catch(e){toast(e.message,true)}
   finally{b.disabled=false}
  });
  $$('[data-drop-snapshot]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/snapshots/'+b.dataset.dropSnapshot,{method:'DELETE'});toast(t('snapshot.deleted'));loadSnapshots()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}
$('#createSnapshot').onclick=()=>{
 if(scope==='shared'&&me?.role!=='admin'){toast(t('snapshot.sharedAdminOnly'),true);return}
 askName(t('snapshot.create'),async label=>{
  await post('/api/v2/snapshots',{v:1,scope,label});
  toast(t('snapshot.created'));loadSnapshots();
 });
};
function snapshotIntervalLabel(seconds){
 const match=SNAPSHOT_INTERVALS.find(([value])=>value===seconds);
 return match?t(match[1]):t('backup.everyHours',Math.round(seconds/3600));
}
// Scheduled snapshots are what makes rollback useful in practice: nobody
// remembers to capture a folder before the mistake that needs undoing.
function renderSnapshotSchedules(rows){
 const host=$('#snapshotScheduleList');
 if(!host)return;
 rowList('#snapshotScheduleList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(snapshotScopeName(x.scope))}</b>`
  +`<small>${esc(snapshotIntervalLabel(x.interval_seconds))} · ${esc(t('backup.keep',x.keep_count))}`
  +` · ${esc(x.last_state?t('backup.last',t('backup.state.'+x.last_state,x.last_state),dateTime(x.last_run)):t('snapshot.nextRun',dateTime(x.next_run)))}</small></div>`
  +`<button data-edit-snapshot-schedule="${esc(x.scope)}" data-interval="${x.interval_seconds}" data-keep="${x.keep_count}" data-enabled="${x.enabled}">${esc(t('snapshot.scheduleEdit'))}</button>`
  +`<button class="quiet danger" data-drop-snapshot-schedule="${esc(x.id)}">${esc(t('admin.delete'))}</button></article>`);
 $$('[data-edit-snapshot-schedule]').forEach(b=>b.onclick=()=>snapshotScheduleDialog({
  scope:b.dataset.editSnapshotSchedule,interval_seconds:Number(b.dataset.interval),
  keep_count:Number(b.dataset.keep),enabled:b.dataset.enabled==='true'}));
 $$('[data-drop-snapshot-schedule]').forEach(b=>b.onclick=async()=>{
  try{await request('/api/v2/snapshots/schedule/'+b.dataset.dropSnapshotSchedule,{method:'DELETE'});
   toast(t('snapshot.scheduleDeleted'));loadSnapshots()}
  catch(e){toast(e.message,true)}
 });
}
function snapshotScheduleDialog(existing){
 const current=existing||{scope,interval_seconds:86400,keep_count:7,enabled:true};
 const scopes=[['home',t('page.files')],...(me?.role==='admin'?[['shared','Shared']]:[]),...teamFolders.map(f=>['team:'+f.id,f.name])];
 modal(`<h2 id="modalTitle">${esc(t('snapshot.schedule'))}</h2><form id="snapshotScheduleForm" class="form">`
  +`<label>${esc(t('backup.scope'))}<select name="scope">`
  +scopes.map(([value,label])=>`<option value="${esc(value)}"${value===current.scope?' selected':''}>${esc(label)}</option>`).join('')+'</select></label>'
  +`<label>${esc(t('backup.interval'))}<select name="interval">`
  +SNAPSHOT_INTERVALS.map(([value,key])=>`<option value="${value}"${value===current.interval_seconds?' selected':''}>${esc(t(key))}</option>`).join('')+'</select></label>'
  +`<label>${esc(t('backup.keepLabel'))}<input name="keep" type="number" min="1" max="20" value="${current.keep_count}" required></label>`
  +`<label><input name="enabled" type="checkbox"${current.enabled?' checked':''}> ${esc(t('snapshot.scheduleEnabled'))}</label>`
  +`<button class="lime" type="submit">${esc(t('action.save'))}</button>`
  +`<p id="snapshotScheduleError" class="error" role="alert"></p></form>`);
 $('#snapshotScheduleForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget;
  try{
   await post('/api/v2/snapshots/schedule',{v:1,scope:form.scope.value,
    interval_seconds:Number(form.interval.value),keep_count:Number(form.keep.value),enabled:form.enabled.checked});
   $('#modal').close();toast(t('snapshot.scheduleSaved'));loadSnapshots();
  }catch(e){$('#snapshotScheduleError').textContent=e.message}
 };
}
$('#scheduleSnapshot').onclick=()=>snapshotScheduleDialog(null);
const BACKUP_INTERVALS=[[3600,'backup.hourly'],[86400,'backup.daily'],[604800,'backup.weekly'],[2592000,'backup.monthly']];
function ensureRestorePanel(){
 if($('#restoreList'))return;
 const anchor=$('#backupEmpty');
 if(!anchor)return;
 anchor.insertAdjacentHTML('afterend',`<div class="admin-top backup-restore-head"><div><h4 data-i18n="backup.restoreTitle">복구와 점검</h4><p class="muted" data-i18n="backup.restoreSubtitle">외부 백업을 검증하거나 현재 보관함으로 복구합니다.</p></div><button id="requestRestore" data-i18n="backup.restoreAction">복구 요청</button></div><div id="restoreList" class="lifecycle-list" aria-live="polite"></div><div id="restoreEmpty" class="empty hidden"><b data-i18n="backup.restoreEmpty">복구 요청이 없습니다.</b></div><div class="admin-top backup-restore-head"><div><h4 data-i18n="backup.drillTitle">복구 드릴</h4><p class="muted" data-i18n="backup.drillSubtitle">현재 보관함을 건드리지 않고 격리 공간에 실제 복구하여 RPO/RTO를 측정합니다.</p></div><button id="requestDrill" data-i18n="backup.drillAction">복구 드릴 요청</button></div><div id="drillList" class="lifecycle-list" aria-live="polite"></div><div id="drillEmpty" class="empty hidden"><b data-i18n="backup.drillEmpty">복구 드릴 기록이 없습니다.</b></div>`);
 applyLocale();
}
function backupTargetLabel(target){const m=String(target||'').match(/^rclone:\/\/([^/]+)/);if(!m)return target||'';const row=backupTargets.find(x=>x.name===m[1]);if(!row)return m[1];const kind=row.category==='google_drive'?'Google Drive':row.category==='nas'?'다른 NAS / 서버':row.category==='object'?'S3 / Object Storage':row.category==='local'?'외장·마운트 디스크':'rclone';return `${kind} · ${row.name}`}
function matchesEntireBackupScopeValue(scope){return scope==='system'||scope==='vaults'||scope==='home'||scope==='shared'||String(scope||'').startsWith('team:')}
let backupRefreshTimer=0;
const BACKUP_PROGRESS_REFRESH_MS=5000;
function activeBackupRun(schedule){return (Array.isArray(schedule?.runs)?schedule.runs:[]).find(run=>run.state==='running')||null}
function backupDurationLabel(seconds){if(!Number.isFinite(seconds)||seconds<0)return '';if(seconds>=86400)return `${(seconds/86400).toFixed(1)}일`;if(seconds>=3600)return `${(seconds/3600).toFixed(1)}시간`;if(seconds>=60)return `${Math.max(1,Math.round(seconds/60))}분`;return `${Math.max(1,Math.round(seconds))}초`}
function backupProgressModel(run){
 const p=run?.progress;if(!p)return {known:false,percent:null,fraction:0,label:'진행량 계산 중',metrics:'',eta:''};
 const phase=String(p.phase||''),labels={scanning:'스캔 중',preparing:'백업 준비 중',uploading:'업로드 중',verifying:'검증 중',finalizing:'마무리 중'},label=labels[phase]||'진행 중';
 const filesDone=Math.max(0,Number(p.files_done)||0),filesTotal=p.files_total!==null&&p.files_total!==undefined&&Number.isFinite(Number(p.files_total))?Math.max(0,Number(p.files_total)):null,bytesDone=Math.max(0,Number(p.bytes_done)||0),bytesTotal=p.bytes_total!==null&&p.bytes_total!==undefined&&Number.isFinite(Number(p.bytes_total))?Math.max(0,Number(p.bytes_total)):null;
 let phaseFraction=null,overall=0;
 if(phase==='preparing'){if(bytesTotal!==null)phaseFraction=bytesTotal===0?1:Math.min(1,bytesDone/bytesTotal);else if(filesTotal!==null)phaseFraction=filesTotal===0?1:Math.min(1,filesDone/filesTotal);overall=.05+.20*(phaseFraction??0)}
 else if(phase==='uploading'){if(bytesTotal!==null)phaseFraction=bytesTotal===0?1:Math.min(1,bytesDone/bytesTotal);else if(filesTotal!==null)phaseFraction=filesTotal===0?1:Math.min(1,filesDone/filesTotal);overall=.25+.70*(phaseFraction??0)}
 else if(phase==='verifying')overall=.97;else if(phase==='finalizing')overall=.99;else overall=0;
 const known=phase!=='scanning'&&(phaseFraction!==null||['verifying','finalizing'].includes(phase)),percent=known?Math.max(0,Math.min(99,Math.round(overall*100))):null;
 const pieces=[];if(phase==='uploading'&&bytesTotal!==null)pieces.push(`${fmt(bytesDone)} / ${fmt(bytesTotal)}`);if(filesTotal!==null)pieces.push(`${filesDone.toLocaleString()} / ${filesTotal.toLocaleString()} 파일`);
 let eta='';if(phase==='uploading'&&bytesTotal!==null&&bytesDone>0&&bytesDone<bytesTotal&&Number.isFinite(Number(run.started))){const elapsed=Math.max(1,(Number(p.updated)||Date.now()/1000)-Number(run.started)),speed=bytesDone/elapsed;if(speed>0){eta=backupDurationLabel((bytesTotal-bytesDone)/speed);pieces.push(`${fmt(speed)}/s`);if(eta)pieces.push(`예상 ${eta} 남음`)}}
 return {known,percent,fraction:known?overall:0,label,metrics:pieces.join(' · '),eta};
}
function backupProgressMarkup(run,compact=false){
 const model=backupProgressModel(run),value=model.percent===null?'':` value="${model.percent}"`;return `<div class="backup-progress${compact?' compact':''}" data-phase="${esc(run?.progress?.phase||'unknown')}"><div class="backup-progress-line"><span>${esc(model.label)}${model.percent===null?'':` · ${model.percent}%`}</span>${model.metrics?`<small>${esc(model.metrics)}</small>`:''}</div><progress max="100"${value} aria-label="${esc(model.label)}"></progress></div>`;
}
let recoveryLoadGeneration=0;
async function loadRecoveryEvidence(){
 if(me?.role!=='admin')return;
 const account=me,generation=++recoveryLoadGeneration;
 const current=()=>me===account&&me?.role==='admin'&&generation===recoveryLoadGeneration;
 const list=$('#backupList');if(!list)return;
 let panel=$('#recoveryEvidence');
 if(!panel){
  panel=document.createElement('section');panel.id='recoveryEvidence';panel.className='recovery-evidence';panel.setAttribute('aria-labelledby','recoveryEvidenceHeading');
  const ko=document.documentElement.lang.startsWith('ko');
  panel.innerHTML='<div class="admin-top"><h4 id="recoveryEvidenceHeading">'+(ko?'복구 검증 현황':'Recovery evidence')+'</h4><button type="button" id="refreshRecoveryEvidence">'+(ko?'새로 고침':'Refresh')+'</button></div><div id="recoveryEvidenceBody" aria-live="polite"></div>';
  list.before(panel);$('#refreshRecoveryEvidence').onclick=()=>loadRecoveryEvidence();
 }
 const body=$('#recoveryEvidenceBody');body.setAttribute('aria-busy','true');
 try{
  const value=await json('/api/v2/admin/recovery-evidence');
  if(!current())return;
  body.innerHTML=ShNASRecovery.markup(value,document.documentElement.lang);
 }catch(_){if(current())body.innerHTML=ShNASRecovery.markup(null,document.documentElement.lang);}
 finally{if(current())body.removeAttribute('aria-busy');}
}

async function loadBackups(refreshTargets=true){
 loadRecoveryEvidence();
 const status=$('#backupStatus');
 try{
  const [d,targetData]=await Promise.all([json('/api/v2/admin/backups'),refreshTargets?json('/api/v2/admin/backup-targets').catch(()=>({targets:backupTargets})):Promise.resolve({targets:backupTargets})]);
  backupTargets=Array.isArray(targetData.targets)?targetData.targets:backupTargets;
  ensureRestorePanel();
  const rows=Array.isArray(d.schedules)?d.schedules:[];
  const restores=Array.isArray(d.restores)?d.restores:[];
  const drills=Array.isArray(d.drills)?d.drills:[];
  const intervalLabel=seconds=>{
   const match=BACKUP_INTERVALS.find(([value])=>value===seconds);
   return match?t(match[1]):t('backup.everyHours',Math.round(seconds/3600));
  };
  const backupScopeLabel=x=>{if(x.scope==='system')return 'shNAS 시스템 설정';if(x.scope==='vaults')return '보안폴더';if(x.scope==='home'){const u=adminUsers.find(user=>user.id===x.source_owner_id);return `${u?.username||x.source_owner_id||'home'} · ${t('page.files')}`}if(x.scope==='shared')return 'Shared';if(x.scope?.startsWith('team:'))return teamFolders.find(folder=>'team:'+folder.id===x.scope)?.name||x.scope;return x.scope||''};
  const msLabel=value=>Number.isFinite(value)?(value>=1000?`${(value/1000).toFixed(value>=10000?1:2)}s`:`${value}ms`):'—';
  const secLabel=value=>Number.isFinite(value)?(value>=86400?`${(value/86400).toFixed(1)}d`:value>=3600?`${(value/3600).toFixed(1)}h`:value>=60?`${(value/60).toFixed(1)}m`:`${value}s`):'—';
  const latestSucceeded=x=>(Array.isArray(x.runs)?x.runs:[]).find(run=>run.state==='succeeded'&&!run.pruned&&run.snapshot_id);
  const bucketKey=x=>`${x.target}\u0000${x.interval_seconds}\u0000${x.keep_count}`;
  const buckets=new Map();
  rows.forEach(x=>{const key=bucketKey(x);if(!buckets.has(key))buckets.set(key,[]);buckets.get(key).push(x)});
  const memberToBundle=new Map();
  for(const [key,bucket] of buckets){
   const uniqueBySource=new Map();
   for(const x of bucket){const identity=`${x.scope}\u0000${x.source_owner_id||''}`;if(!uniqueBySource.has(identity))uniqueBySource.set(identity,x)}
   const unique=[...uniqueBySource.values()].filter(x=>x.last_state!=='source-owner-purged');
   if(!unique.some(x=>x.scope==='system')||!unique.some(x=>x.scope==='vaults')||!unique.some(x=>x.scope==='shared')||!unique.some(x=>x.scope==='home'))continue;
   const rank=x=>x.scope==='system'?0:x.scope==='vaults'?1:x.scope==='home'?2:x.scope==='shared'?3:x.scope?.startsWith('team:')?4:5;
   const members=unique.filter(x=>matchesEntireBackupScopeValue(x.scope)).sort((a,b)=>rank(a)-rank(b)||backupScopeLabel(a).localeCompare(backupScopeLabel(b)));
   if(members.length<4)continue;
   const bundle={kind:'bundle',key,members,target:members[0].target,interval_seconds:members[0].interval_seconds,keep_count:members[0].keep_count};
   members.forEach(member=>memberToBundle.set(member.id,bundle));
  }
  const backupViews=[],emittedBundles=new Set();
  for(const x of rows){const bundle=memberToBundle.get(x.id);if(bundle){if(!emittedBundles.has(bundle.key)){backupViews.push(bundle);emittedBundles.add(bundle.key)}}else backupViews.push({kind:'single',item:x})}
  rowList('#backupList',backupViews,view=>{
   if(view.kind==='bundle'){
    const members=view.members,ids=members.map(x=>x.id).join(','),allEnabled=members.every(x=>x.enabled),runningMembers=members.map(x=>[x,activeBackupRun(x)]).filter(([,run])=>run),anyRunning=runningMembers.length>0;
    const lastRuns=members.map(x=>Number(x.last_run)).filter(Number.isFinite),latestRun=lastRuns.length?Math.max(...lastRuns):null,failed=members.filter(x=>x.last_state==='failed').length,completed=members.filter(x=>x.last_state==='succeeded').length;
    const activeFractions=runningMembers.reduce((sum,[,run])=>sum+backupProgressModel(run).fraction,0),bundlePercent=Math.max(0,Math.min(100,Math.round(((completed+activeFractions)/Math.max(1,members.length))*100)));
    const activeModel=runningMembers.length===1?backupProgressModel(runningMembers[0][1]):null,bundleState=anyRunning?`진행 중 · ${completed} / ${members.length} 완료 · ${bundlePercent}%${activeModel?.eta?` · 예상 ${activeModel.eta} 남음`:''}`:failed?`${failed}개 항목 최근 백업 실패`:latestRun?`최근 실행 ${dateTime(latestRun)}`:t('backup.never');
    const details=members.map(x=>{const latest=latestSucceeded(x),running=activeBackupRun(x),state=x.last_state?`${t('backup.state.'+x.last_state,x.last_state)}${x.last_run?' · '+dateTime(x.last_run):''}`:t('backup.never');return `<div class="backup-bundle-item"><div class="backup-bundle-item-main"><span>${esc(backupScopeLabel(x))}</span><small>${esc(state)}${x.enabled?'':' · 일시 중지'}</small>${running?backupProgressMarkup(running,true):''}</div><div class="backup-bundle-item-actions">${latest?`<button data-verify-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">검증</button><button data-drill-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구 테스트</button>${['system','vaults'].includes(x.scope)?'':`<button data-restore-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구</button>`}`:''}</div></div>`}).join('');
    const bundleProgress=anyRunning?`<div class="backup-progress backup-bundle-progress"><div class="backup-progress-line"><span>${esc(bundleState)}</span></div><progress max="100" value="${bundlePercent}" aria-label="전체 NAS 보호 진행률 ${bundlePercent}%"></progress></div>`:'';
    return `<article class="lifecycle-row backup-bundle-row"><div class="backup-bundle-main"><b>전체 NAS 보호</b><small>${esc(backupTargetLabel(view.target))} · ${esc(intervalLabel(view.interval_seconds))} · ${esc(t('backup.keep',view.keep_count))} · 구성 ${members.length}개 · ${esc(bundleState)}</small>${bundleProgress}<details class="backup-bundle-details"><summary>세부 항목 ${members.length}개 보기</summary><div class="backup-bundle-items">${details}</div></details></div><div class="backup-bundle-actions"><button data-run-backup-bundle="${esc(ids)}"${allEnabled?'':' disabled'}>${esc(t('backup.runNow'))}</button><button data-toggle-backup-bundle="${esc(ids)}" aria-pressed="${allEnabled}">${esc(allEnabled?t('backup.pause'):t('backup.resume'))}</button><button class="quiet danger" data-drop-backup-bundle="${esc(ids)}"${anyRunning?' disabled':''}>${esc(t('admin.delete'))}</button></div></article>`;
   }
   const x=view.item,latest=latestSucceeded(x),running=activeBackupRun(x),sourceUnavailable=x.last_state==='source-owner-purged';return `<article class="lifecycle-row"><div><b>${esc(backupTargetLabel(x.target))}</b>`
    +`<small>${esc(backupScopeLabel(x))} · ${esc(intervalLabel(x.interval_seconds))} · ${esc(t('backup.keep',x.keep_count))}`
    +` · ${esc(x.last_state?t('backup.last',t('backup.state.'+x.last_state),dateTime(x.last_run)):t('backup.never'))}</small>${running?backupProgressMarkup(running):''}</div>`
    +`<button data-run-backup="${esc(x.id)}"${x.enabled&&!sourceUnavailable?'':' disabled'}>${esc(t('backup.runNow'))}</button>`
    +(latest?`<button data-verify-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">검증</button><button data-drill-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구 테스트</button>${['system','vaults'].includes(x.scope)?'':`<button data-restore-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구</button>`}`:'')
    +`<button data-toggle-backup="${esc(x.id)}" aria-pressed="${x.enabled}"${sourceUnavailable?' disabled':''}>${esc(x.enabled?t('backup.pause'):t('backup.resume'))}</button>`
    +`<button class="quiet danger" data-drop-backup="${esc(x.id)}">${esc(t('admin.delete'))}</button></article>`;
  });
  $('#backupEmpty').classList.toggle('hidden',!!rows.length);
  rowList('#restoreList',restores,x=>`<article class="lifecycle-row"><div><b>${esc(x.snapshot_id)}</b><small>${esc(x.target)} · ${esc(t('backup.restoreMode'))}: ${esc(x.mode==='verify'?t('backup.restoreVerify'):t('backup.restoreCommit'))} · ${esc(t('backup.restoreState.'+x.state,x.state))} · ${dateTime(x.created)}${x.detail?` · ${esc(x.detail)}`:''}</small></div></article>`);
  $('#restoreEmpty').classList.toggle('hidden',!!restores.length);
  rowList('#drillList',drills,x=>`<article class="lifecycle-row"><div><b>${esc(x.snapshot_id)}</b><small>${esc(x.target)} · ${esc(t('backup.restoreState.'+x.state,x.state))} · ${dateTime(x.created)}${Number.isFinite(x.rpo_seconds)?` · ${esc(t('backup.drillRpo',secLabel(x.rpo_seconds)))}`:''}${Number.isFinite(x.rto_ms)?` · ${esc(t('backup.drillRto',msLabel(x.rto_ms)))}`:''}${Number.isFinite(x.verify_ms)?` · ${esc(t('backup.drillVerify',msLabel(x.verify_ms)))}`:''}${Number.isFinite(x.restore_ms)?` · ${esc(t('backup.drillRestore',msLabel(x.restore_ms)))}`:''}${x.detail?` · ${esc(x.detail)}`:''}</small></div></article>`);
  $('#drillEmpty').classList.toggle('hidden',!!drills.length);
  if(status)status.textContent='';
  if(backupRefreshTimer){clearTimeout(backupRefreshTimer);backupRefreshTimer=0}if(currentPage==='admin'&&rows.some(x=>activeBackupRun(x)))backupRefreshTimer=setTimeout(()=>loadBackups(false),BACKUP_PROGRESS_REFRESH_MS);
  $$('[data-run-backup-bundle]').forEach(b=>b.onclick=async()=>{
   const ids=(b.dataset.runBackupBundle||'').split(',').filter(Boolean);b.disabled=true;
   try{for(const id of ids)await post('/api/v2/admin/backups/run',{v:1,id});toast('전체 NAS 백업을 실행 대기열에 넣었습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-toggle-backup-bundle]').forEach(b=>b.onclick=async()=>{
   const ids=(b.dataset.toggleBackupBundle||'').split(',').filter(Boolean),enabled=b.getAttribute('aria-pressed')!=='true';b.disabled=true;
   try{for(const id of ids)await post('/api/v2/admin/backups/toggle',{v:1,id,enabled});toast(enabled?'전체 NAS 백업을 재개했습니다':'전체 NAS 백업을 일시 중지했습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-drop-backup-bundle]').forEach(b=>b.onclick=async()=>{
   if(!confirm('전체 NAS 보호 예약을 삭제할까요?\n내부 예약만 삭제되고 이미 저장된 백업 데이터는 유지됩니다.'))return;
   const ids=(b.dataset.dropBackupBundle||'').split(',').filter(Boolean);b.disabled=true;
   try{for(const id of ids)await request('/api/v2/admin/backups/'+encodeURIComponent(id),{method:'DELETE'});toast('전체 NAS 보호 예약을 삭제했습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-run-backup]').forEach(b=>b.onclick=async()=>{
   try{await post('/api/v2/admin/backups/run',{v:1,id:b.dataset.runBackup});toast(t('backup.runQueued'));loadBackups()}
   catch(e){toast(e.message,true)}
  });
  $$('[data-verify-backup]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/admin/backups/restore',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot,mode:'verify'});toast('백업 검증을 시작했습니다');loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-drill-backup]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/admin/backups/drill',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot});toast('격리 복구 테스트를 시작했습니다');loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-restore-backup]').forEach(b=>b.onclick=async()=>{if(!confirm(t('backup.restoreConfirm')))return;try{await post('/api/v2/admin/backups/restore',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot,mode:'restore'});toast(t('backup.restoreQueued'));loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-toggle-backup]').forEach(b=>b.onclick=async()=>{
   const enabled=b.getAttribute('aria-pressed')!=='true';
   try{await post('/api/v2/admin/backups/toggle',{v:1,id:b.dataset.toggleBackup,enabled});loadBackups()}
   catch(e){toast(e.message,true)}
  });
  $$('[data-drop-backup]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/admin/backups/'+b.dataset.dropBackup,{method:'DELETE'});toast(t('backup.deleted'));loadBackups()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}
document.addEventListener('click',event=>{
 if(event.target.id!=='requestRestore')return;
 modal(`<h2 id="modalTitle">${esc(t('backup.restoreAction'))}</h2><form id="restoreRequestForm" class="form"><label>${esc(t('backup.restoreTarget'))}<input name="target" maxlength="255" required autocomplete="off" placeholder="disk:/backups"></label><label>${esc(t('backup.restoreSnapshot'))}<input name="snapshot_id" maxlength="128" pattern="[A-Za-z0-9._-]+" required autocomplete="off"></label><label>${esc(t('backup.restoreMode'))}<select name="mode"><option value="verify">${esc(t('backup.restoreVerify'))}</option><option value="restore">${esc(t('backup.restoreCommit'))}</option></select></label><p class="muted">${esc(t('backup.restoreVerifyHint'))}</p><button class="lime" type="submit">${esc(t('action.continue'))}</button><p id="restoreRequestError" class="error" role="alert"></p></form>`);
 $('#restoreRequestForm').onsubmit=async formEvent=>{
  formEvent.preventDefault();
  const form=formEvent.currentTarget;
  if(form.mode.value==='restore'&&!confirm(t('backup.restoreConfirm')))return;
  try{await post('/api/v2/admin/backups/restore',{v:1,target:form.target.value.trim(),snapshot_id:form.snapshot_id.value.trim(),mode:form.mode.value});$('#modal').close();toast(t('backup.restoreQueued'));loadBackups()}
  catch(error){$('#restoreRequestError').textContent=error.message}
 };
});
document.addEventListener('click',event=>{
 if(event.target.id!=='requestDrill')return;
 modal(`<h2 id="modalTitle">${esc(t('backup.drillAction'))}</h2><form id="drillRequestForm" class="form"><label>${esc(t('backup.restoreTarget'))}<input name="target" maxlength="255" required autocomplete="off" placeholder="disk:/backups"></label><label>${esc(t('backup.restoreSnapshot'))}<input name="snapshot_id" maxlength="128" pattern="[A-Za-z0-9._-]+" required autocomplete="off"></label><p class="muted">${esc(t('backup.drillSubtitle'))}</p><button class="lime" type="submit">${esc(t('action.continue'))}</button><p id="drillRequestError" class="error" role="alert"></p></form>`);
 $('#drillRequestForm').onsubmit=async formEvent=>{formEvent.preventDefault();const form=formEvent.currentTarget;try{await post('/api/v2/admin/backups/drill',{v:1,target:form.target.value.trim(),snapshot_id:form.snapshot_id.value.trim()});$('#modal').close();toast(t('backup.drillQueued'));loadBackups()}catch(error){$('#drillRequestError').textContent=error.message}};
});
async function refreshBackupTargetChoices(select){const d=await json('/api/v2/admin/backup-targets');backupTargets=Array.isArray(d.targets)?d.targets:[];select.innerHTML=backupTargets.length?backupTargets.map(x=>`<option value="${esc(x.target)}">${esc(backupTargetLabel(x.target))}${x.category==='google_drive'?' · 추천':''}</option>`).join(''):'<option value="" disabled selected>rclone remote가 없습니다</option>'}
function openBackupWizard(){
 const homeScopes=adminUsers.filter(u=>['active','password_change_required'].includes(u.state)).map(u=>['home:'+u.id,`${u.username} · ${t('page.files')}`]);
 const scopes=[['__all__','전체 NAS 보호 · 추천'],['system','shNAS 시스템 설정'],['vaults','보안폴더'],...(homeScopes.length?homeScopes:[['home',t('page.files')]]),['shared','Shared'],...teamFolders.map(f=>['team:'+f.id,f.name])];
 const targetOptions=backupTargets.length?backupTargets.map(x=>`<option value="${esc(x.target)}">${esc(backupTargetLabel(x.target))}${x.category==='google_drive'?' · 추천':''}</option>`).join(''):'<option value="" disabled selected>rclone remote가 없습니다</option>';
 modal(`<h2 id="modalTitle">백업 예약 만들기</h2><form id="backupForm" class="form"><label>백업 위치<select name="targetChoice" required>${targetOptions}</select></label><button id="refreshBackupTargets" type="button">rclone 목록 새로고침</button><p class="muted">Google Drive·다른 NAS·S3·외장디스크 연결은 서버의 rclone에서 관리합니다. shNAS는 설정된 remote를 자동으로 찾아 보여줍니다.</p><label>백업 폴더<input name="remotePath" value="shNAS-Backups" maxlength="240" required></label><label>${esc(t('backup.scope'))}<select name="scope">${scopes.map(([value,label])=>`<option value="${esc(value)}">${esc(label)}</option>`).join('')}</select></label><label>${esc(t('backup.interval'))}<select name="interval">${BACKUP_INTERVALS.map(([value,key])=>`<option value="${value}"${value===86400?' selected':''}>${esc(t(key))}</option>`).join('')}</select></label><label>${esc(t('backup.keepLabel'))}<input name="keep" type="number" min="1" max="365" value="7" required></label><p class="muted">저장하면 연결을 먼저 확인합니다. 백업은 암호화·증분 중복제거 형식이며 복구/검증 기능과 동일하게 연동됩니다.</p><button class="lime" type="submit">연결 확인 후 예약 만들기</button><p id="backupError" class="error" role="alert"></p></form>`);
 const form=$('#backupForm');$('#refreshBackupTargets').onclick=async()=>{try{await refreshBackupTargetChoices(form.targetChoice);toast('rclone 목록을 새로고쳤습니다')}catch(e){$('#backupError').textContent=e.message}};
 form.onsubmit=async event=>{event.preventDefault();const created=[];try{if(!form.targetChoice.value)throw new Error('rclone remote를 먼저 설정하세요');const match=String(form.targetChoice.value).match(/^rclone:\/\/([^/]+)/);if(!match)throw new Error('지원하지 않는 rclone remote입니다');const path=form.remotePath.value.trim().split('/').filter(Boolean).map(encodeURIComponent).join('/');const target=`rclone://${match[1]}/${path}`;await post('/api/v2/admin/backup-targets/probe',{v:1,target});let scopesToCreate=[form.scope.value];if(form.scope.value==='__all__'){scopesToCreate=['system','vaults',...homeScopes.map(([value])=>value),'shared',...teamFolders.map(folder=>'team:'+folder.id)]}for(const backupScope of [...new Set(scopesToCreate)]){const result=await post('/api/v2/admin/backups',{v:1,scope:backupScope,target,interval_seconds:Number(form.interval.value),keep_count:Number(form.keep.value)});if(result?.id)created.push(result.id)}$('#modal').close();toast(form.scope.value==='__all__'?'전체 NAS 보호 예약을 만들었습니다':t('backup.created'));loadBackups()}catch(e){for(const id of created.reverse()){try{await request('/api/v2/admin/backups/'+encodeURIComponent(id),{method:'DELETE'})}catch{}}$('#backupError').textContent=e.message}};
}
$('#createBackup').onclick=async()=>{if(!backupTargets.length)await loadBackups();openBackupWizard()};
// Save each selected file on its own, the way picking them one by one would.
// Folders cannot be written as a single file, so those still come down as a zip.
async function downloadOne(entry){
 await startFileDownload(scope,entry.path,entry.name);
 // Browsers drop rapid-fire downloads, so space them out.
 await new Promise(resolve=>setTimeout(resolve,350));
}
async function downloadArchive(paths,label){
 const response=await request('/api/v2/files/archive',{method:'POST',
  headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,scope,paths})});
 const blob=await response.blob();
 const url=URL.createObjectURL(blob),link=document.createElement('a');
 link.href=url;link.download=label+'.zip';
 document.body.append(link);link.click();link.remove();
 setTimeout(()=>URL.revokeObjectURL(url),10000);
}
$('#downloadSelected').onclick=async()=>{
 if(!selected.size)return toast(t('select.needed'),true);
 const chosen=items.filter(entry=>selected.has(entry.path));
 const files=chosen.filter(entry=>!entry.directory&&!entry.encrypted_vault_item);
 const secureFiles=chosen.filter(entry=>entry.encrypted_vault_item);
 const folders=chosen.filter(entry=>entry.directory&&!entry.encrypted_vault);
 const secureFolders=chosen.filter(entry=>entry.encrypted_vault);
 const scopeLabel=scope==='home'?'files':scope.replace(/[^A-Za-z0-9]+/g,'-');
 try{
  if(files.length||secureFiles.length){
   toast(t('download.starting',files.length+secureFiles.length));
   for(const entry of files){
    if(!selected.size)break;
    await downloadOne(entry);
   }
   for(const entry of secureFiles){
    if(!selected.size)break;
    const folder=vaultFolders.find(value=>value.id===entry.vault_id),item=folder?.items?.find(value=>value.id===entry.vault_item_id),key=folder?.id===vaultMeta?.id?vaultKey:await requestVaultKey(folder);
    if(item&&key)await downloadVaultItem(item,{key});
   }
  }
  if(folders.length)await downloadArchive(folders.map(entry=>entry.path),scopeLabel);
  for(const folderEntry of secureFolders){
   const folder=vaultFolders.find(value=>value.id===folderEntry.vault_id),key=folder?.id===vaultMeta?.id?vaultKey:await requestVaultKey(folder);
   if(folder&&key)await downloadVaultFolder(folder,key);
  }
  if(!files.length&&!secureFiles.length&&!folders.length&&!secureFolders.length)toast(t('select.needed'),true);
 }catch(e){toast(e.message,true)}
};
async function loadMonitor(){
 const status=$('#monitorStatus');
 try{
  const d=await json('/api/v2/admin/monitor');
  let o=null;
  try{o=await json('/api/v2/admin/observability')}catch(_){/* r90 fallback while the Phase 7 endpoint is not deployed */}
  const cards=[];
  if(Array.isArray(d.load)&&d.load.length)
   cards.push([t('monitor.load'),d.load.map(v=>v.toFixed(2)).join(' / '),t('monitor.loadHint',d.cpu_count)]);
  if(d.memory&&d.memory.total)
   cards.push([t('monitor.memory'),`${fmt(d.memory.used)} / ${fmt(d.memory.total)}`,
    t('monitor.memoryFree',fmt(d.memory.available))]);
  if(d.storage_health?.status){
   const state=String(d.storage_health.status||'unknown');
   cards.push([t('monitor.storageHealth'),t('disk.health.'+state),t('monitor.storageHealthHint'),state!=='ok']);
  }
  for(const volume of d.storage||[])
   cards.push([t('monitor.storage'),`${volume.percent}%`,
    t('monitor.storageFree',fmt(volume.free)),volume.warning]);
  if(typeof d.uptime==='number')
   cards.push([t('monitor.uptime'),t('monitor.days',Math.floor(d.uptime/86400)),
    t('monitor.hours',Math.floor(d.uptime%86400/3600))]);
  if(o&&typeof o==='object'){
   const opsState=String(o.status||'unknown'),age=Math.max(0,Number(o.server_age)||0),external=Boolean(o.alert_delivery?.external_webhook_configured);
   cards.push([t('monitor.opsStatus'),t('monitor.ops.'+opsState),t('monitor.opsHint',age,external?t('monitor.externalAlert'):t('monitor.localJournal')),opsState!=='ok'||Boolean(o.stale)]);
   const backup=o.database?.backups?.latest_run,activeBackups=Array.isArray(o.database?.backups?.active_schedules)?o.database.backups.active_schedules.length:0;
   cards.push([t('monitor.backup'),backup?t('backup.state.'+String(backup.state||'queued')):t('monitor.backupNone'),activeBackups?t('monitor.activeSchedules',activeBackups):t('monitor.backupNone'),Boolean(backup&&backup.state==='failed')]);
   const drill=o.database?.restore_drills?.latest;
   cards.push([t('monitor.drill'),drill?t('backup.state.'+String(drill.state||'queued')):t('monitor.drillNone'),drill&&Number.isFinite(Number(drill.rto_ms))?`RTO ${Number(drill.rto_ms)} ms`:t('monitor.drillNone'),Boolean(drill&&drill.state==='failed')]);
   const services=Array.isArray(o.services)?o.services:[],up=services.filter(s=>s&&s.present&&s.status==='running').length,restarts=services.reduce((n,s)=>n+(Number(s?.restart)||0),0);
   cards.push([t('monitor.services'),`${up}/${services.length}`,t('monitor.serviceSummary',up,services.length,restarts),up!==services.length||restarts>0]);
   const tlsDays=Number(o.tls?.days_remaining);
   if(Number.isFinite(tlsDays))cards.push([t('monitor.tls'),t('monitor.tlsDays',Math.max(0,Math.floor(tlsDays))),String(o.tls?.host||''),tlsDays<=30]);
   const leases=o.database?.leases||{},activeKeys=['worker_jobs_running','notification_running','backup_running','restore_active','drill_active','snapshot_creating','upload_active'],activeWork=activeKeys.reduce((n,k)=>n+(Number(leases[k])||0),0);
   cards.push([t('monitor.leases'),t('monitor.leaseCount',activeWork),o.database?.quick_check==='ok'?t('monitor.sqliteOk'):String(o.database?.quick_check||''),Number(leases.worker_jobs_expired||0)+Number(leases.notification_expired||0)+Number(leases.backup_expired||0)+Number(leases.upload_expired_lease||0)>0]);
  }
  $('#monitorGrid').innerHTML=cards.map(([label,value,hint,warn])=>
   `<article${warn?' class="warn"':''}><p class="kicker">${esc(label)}</p><strong>${esc(value)}</strong>`
   +`<p class="muted">${esc(hint)}</p></article>`).join('');
  const smart=Array.isArray(d.smart_alerts)?d.smart_alerts:[],ops=Array.isArray(o?.alerts)?o.alerts.slice():[];
  if(o?.stale)ops.push({key:'collector.stale',severity:'warning',kind:'collector',message:t('monitor.stale')});
  const alerts=[...smart.map(value=>({source:'smart',value})),...ops.map(value=>({source:'ops',value}))];
  rowList('#smartAlerts',alerts,item=>{
   if(item.source==='smart'){
    const a=item.value;
    return `<article class="lifecycle-row"><div><b>${esc(a.device)}</b><small>${esc((a.reasons||[]).map(r=>t('smart.'+r.code,r.value)).join(' · '))}</small></div>`
     +`<span class="badge warn-badge">${esc(t('monitor.warning'))}</span><span></span></article>`;
   }
   const a=item.value||{},critical=a.severity==='critical';
   return `<article class="lifecycle-row${critical?' warn':''}"><div><b>${esc(a.kind||t('monitor.opsAlert'))}</b><small>${esc(a.message||a.key||'')}</small></div>`
    +`<span class="badge warn-badge">${esc(critical?t('monitor.ops.critical'):t('monitor.warning'))}</span><span></span></article>`;
  });
  if(status)status.textContent=alerts.length?t('monitor.alertCount',alerts.length):t('monitor.healthy');
 }catch(e){if(status)status.textContent=e.message}
}
$('#refreshMonitor').onclick=loadMonitor;
// Disks are reported, not managed: partitioning and array rebuilds need host
// tooling and would put a destructive operation behind a web button.

// --- Storage pools -------------------------------------------------------
// Capacity is shown before the operator commits, because "how much space do I
// actually get" is the question a RAID level is really answering. Picking a
// level without that number is guesswork.
let poolSnapshot={pools:[],devices:[],intents:[],agent:{}};

// t() returns the key itself for unknown strings, so a bare
// t('pool.error.'+code) would print "pool.error.some-code" to the operator.
// Detect that passthrough and fall back to the raw server code, which is at
// least searchable, instead of a fake-looking translation key.
function poolError(code){
 const key='pool.error.'+code;
 const text=t(key);
 return text===key?code:text;
}
function poolLevelLabel(level){return t('pool.level.'+level)}

function poolCapacityPreview(level,sizes){
 if(!sizes.length)return null;
 const total=sizes.reduce((a,b)=>a+b,0),min=Math.min(...sizes),n=sizes.length;
 let usable=0;
 if(level==='linear')usable=total;
 else if(level==='raid0')usable=min*n;
 else if(level==='raid1')usable=min;
 else if(level==='raid5')usable=min*(n-1);
 else if(level==='raid6')usable=min*(n-2);
 else if(level==='raid10')usable=min*Math.floor(n/2);
 if(usable<0)usable=0;
 const wasted=level==='linear'?0:total-min*n;
 return {usable,raw:total,redundancy:Math.max(0,total-usable-wasted),wasted};
}

function poolMinDevices(level){
 return level==='raid5'?3:(level==='raid6'||level==='raid10')?4:2;
}

function poolLevelRedundant(level){return ['raid1','raid5','raid6','raid10'].includes(level)}

// Whether the signed-in admin will actually receive pool alerts. Resolved from
// the notification config rather than assumed, so the notice stays honest: an
// unreadable config is left as null and shows nothing.
let poolAlertsConfigured=null;
async function refreshPoolAlertConfig(){
  if(capabilities.notifications===false){poolAlertsConfigured=false;return}
  try{
    const config=await json('/api/v2/notifications/config');
    poolAlertsConfigured=config&&config.enabled===true&&!!config.provider&&!!config.provider.destination_env;
  }catch{
    poolAlertsConfigured=null;
  }
}
async function loadPools(){
 const status=$('#poolStatus');
 if(!status)return;
 status.textContent=t('pool.loading');
 if(poolAlertsConfigured===null)await refreshPoolAlertConfig();
 try{
  const d=await json('/api/v2/admin/storage/pools');
  poolSnapshot=d;
  const pools=Array.isArray(d.pools)?d.pools:[];
  const devices=Array.isArray(d.devices)?d.devices:[];
  const intents=Array.isArray(d.intents)?d.intents:[];
  const agent=d.agent&&typeof d.agent==='object'?d.agent:{};

  // A stale inventory means the device list cannot be trusted. Say so rather
  // than letting someone build an array from it.
  const warning=$('#poolAgentWarning');
  if(warning)warning.hidden=!agent.stale;
  // Redundancy only helps if someone finds out a disk died. Say so where the
  // pools are, not only in the account security tab, which nobody opens while
  // thinking about storage.
  const alertNotice=$('#poolAlertNotice');
  if(alertNotice)alertNotice.hidden=!pools.length||poolAlertsConfigured!==false;
  const createBtn=$('#createPool');
  if(createBtn)createBtn.disabled=Boolean(agent.stale);

  rowList('#poolList',pools,pool=>{
   const members=Array.isArray(pool.members)?pool.members:[];
   const failed=members.filter(m=>m.role==='failed').length;
   const spares=members.filter(m=>m.role==='spare').length;
   // Count data disks and standby disks separately. Lumping a hot spare into
   // the member count reads as if the pool were wider than it is, and hides the
   // one fact a spare exists to communicate: a rebuild can start unattended.
   const dataDisks=members.length-spares;
   const facts=[poolLevelLabel(pool.level),t('pool.memberCount',dataDisks)];
   if(pool.usable_bytes)facts.push(t('pool.usable',fmt(pool.usable_bytes)));
   if(pool.device)facts.push(pool.device);
   if(pool.mount_point)facts.push(pool.mount_point);
   facts.push(pool.fault_tolerance>0?t('pool.tolerates',pool.fault_tolerance):t('pool.noRedundancy'));
   if(spares)facts.push(t('pool.spareStandby',spares));
   // Health, not raw state: an array can report itself active while a dead disk
   // is still installed, and calling that "active" is how a replacement gets
   // postponed until the second disk goes.
   const health=pool.health||(pool.state==='degraded'?'needs-disk':'healthy');
   // The kernel names what it is doing (resync on a new array, recovery onto a
   // replacement, reshape during a grow). Showing it is what turns a scary
   // "degraded" into something the operator can just wait out.
   const rebuild=typeof pool.rebuild==='string'?pool.rebuild:null;
   const rebuildPct=typeof pool.rebuild_percent==='number'?pool.rebuild_percent:null;
   const needsOperator=pool.needs_operator===true;
   const bad=needsOperator||pool.state==='degraded'||pool.state==='failed';
   const memberChips=members.map(m=>
     '<span class="pool-chip'+(m.role==='failed'?' bad':'')+(m.role==='spare'?' standby':'')+'">'+esc(m.device.replace('/dev/',''))
     +'<small>'+esc(t('pool.role.'+m.role))+'</small></span>').join('');
   // Attaching is what turns a pool from raw capacity into somewhere files
   // actually land, so it leads the action row when unattached.
   const attachState=pool.attach_state||'detached';
   const actions=[];
   if(attachState==='detached'||attachState==='failed')
     actions.push('<button class="primary" data-pool-attach="'+esc(pool.id)+'">'+esc(t('pool.attach'))+'</button>');
   if(pool.can_grow)actions.push('<button data-pool-grow="'+esc(pool.id)+'">'+esc(t('pool.grow'))+'</button>');
   if(pool.can_spare)actions.push('<button data-pool-spare="'+esc(pool.id)+'" title="'+esc(t('pool.spareHint'))+'">'+esc(t('pool.spareTitle'))+'</button>');
   actions.push('<button data-pool-scrub="'+esc(pool.id)+'">'+esc(t('pool.scrub'))+'</button>');
   actions.push('<button data-pool-replace="'+esc(pool.id)+'">'+esc(t('pool.replace'))+'</button>');
   if(attachState==='visible'||attachState==='awaiting-restart')
     actions.push('<button data-pool-detach="'+esc(pool.id)+'">'+esc(t('pool.detach'))+'</button>');
   actions.push('<button class="danger" data-pool-delete="'+esc(pool.id)+'">'+esc(t('pool.delete'))+'</button>');
   const actionHtml=actions.join('');
   if(pool.attach_path)facts.push('/'+pool.attach_path);
   if(pool.team_folders)facts.push(t('pool.attachedFolders',pool.team_folders));
   // A mounted pool the running containers cannot see is the one state people
   // get stuck in, so name the fix inline instead of only flagging it.
   const restartNote=attachState==='awaiting-restart'
     ?'<small class="warn">'+esc(t('pool.restartNeeded'))+'</small>'
     +'<small class="mono">'+esc(t('pool.restartCmd'))+': sudo systemctl restart shnas.target</small>'
     :'';
   return '<article class="lifecycle-row pool-row'+(bad?' warn':'')+'"><div><b>'+esc(pool.name)+'</b>'
    +'<small>'+esc(facts.join(' · '))+'</small>'
    +(failed?'<small class="bad">'+esc(t('pool.failedMembers',failed))+'</small>':'')
    +(rebuild?'<small class="warn">'+esc(t('pool.syncing',t('pool.sync.'+rebuild),rebuildPct))+'</small>':'')
    +(!rebuild&&health==='rebuildable'?'<small class="warn">'+esc(t('pool.rebuilding'))+'</small>':'')
    +(!rebuild&&health==='needs-disk'&&!failed?'<small class="bad">'+esc(t('pool.needsDisk'))+'</small>':'')
    +restartNote
    +'<div class="pool-chips">'+memberChips+'</div>'
    +'<div class="card-actions">'+actionHtml+'</div></div>'
    +'<span>'+esc(t('pool.state.'+pool.state))+'</span>'
    +'<span class="pool-attach '+esc(attachState)+'">'+esc(t('pool.attach.'+attachState))+'</span></article>';
  });
  const empty=$('#poolEmpty');
  if(empty)empty.hidden=pools.length>0;

  // Show ineligible disks too, with the reason. Hiding them makes "why can't I
  // pick my disk" unanswerable from the UI.
  rowList('#poolDeviceList',devices,dev=>{
   const facts=[fmt(dev.size_bytes)];
   if(dev.system)facts.push(t('pool.reason.system'));
   else if(dev.pool_id)facts.push(t('pool.reason.claimed'));
   else if(dev.in_use)facts.push(t('pool.reason.inUse'));
   else facts.push(t('pool.reason.free'));
   return '<article class="lifecycle-row'+(dev.eligible?'':' muted-row')+'"><div><b>'+esc(dev.name)+'</b>'
    +'<small>'+esc(facts.join(' · '))+'</small></div>'
    +'<span>'+esc(t(dev.eligible?'pool.eligible':'pool.ineligible'))+'</span><span></span></article>';
  });

  // Pending work is surfaced with age: an intent that sits pending means the
  // host agent is not picking it up, which the operator needs to know.
  const active=intents.filter(i=>['pending','running','failed'].includes(i.state)).slice(0,8);
  rowList('#poolIntentList',active,intent=>{
   const age=intent.requested?Math.max(0,Math.floor(Date.now()/1000)-intent.requested):0;
   const facts=[t('pool.op.'+intent.operation),t('pool.intentAge',age)];
   if(intent.detail)facts.push(intent.detail.slice(0,160));
   const stuck=intent.state==='pending'&&age>90;
   return '<article class="lifecycle-row'+(intent.state==='failed'||stuck?' warn':'')+'"><div><b>'
    +esc(t('pool.intent.'+intent.state))+'</b><small>'+esc(facts.join(' · '))+'</small>'
    +(stuck?'<small class="bad">'+esc(t('pool.intentStuck'))+'</small>':'')+'</div>'
    +'<span></span><span></span></article>';
  });

  const parts=[t('pool.poolCount',pools.length),t('pool.eligibleCount',d.eligible_devices||0)];
  if(agent.age!=null)parts.push(t('pool.agentAge',agent.age));
  status.textContent=parts.join(' · ');
  status.classList.toggle('warn',Boolean(agent.stale)||pools.some(p=>p.state==='degraded'||p.state==='failed'));
 }catch(e){status.textContent=e.message}
}

function openPoolWizard(){
 const free=(poolSnapshot.devices||[]).filter(d=>d.eligible);
 if(free.length<2){toast(t('pool.needTwoDisks'));return}
 const levels=['raid1','raid5','raid6','raid10','raid0','linear'];
 const deviceRows=free.map(d=>
  '<label class="pool-pick"><input type="checkbox" name="device" value="'+esc(d.name)+'" data-size="'+d.size_bytes+'">'
  +'<span><b>'+esc(d.name)+'</b><small>'+esc(fmt(d.size_bytes))+'</small></span></label>').join('');
 const levelOptions=levels.map(l=>'<option value="'+l+'">'+esc(poolLevelLabel(l))+'</option>').join('');
 modal('<h2 id="modalTitle">'+esc(t('pool.wizardTitle'))+'</h2><form id="poolForm" class="form">'
  +'<label>'+esc(t('pool.name'))+'<input name="name" required autofocus pattern="[a-z0-9][a-z0-9_-]{0,31}" placeholder="tank"></label>'
  +'<p class="muted">'+esc(t('pool.nameHint'))+'</p>'
  +'<fieldset><legend>'+esc(t('pool.pickDisks'))+'</legend>'+deviceRows+'</fieldset>'
  +'<label>'+esc(t('pool.levelLabel'))+'<select name="level">'+levelOptions+'</select></label>'
  +'<label>'+esc(t('pool.filesystem'))+'<select name="filesystem"><option value="ext4">ext4</option><option value="xfs">xfs</option><option value="btrfs">btrfs</option></select></label>'
  +'<div id="poolPreview" class="pool-preview" aria-live="polite"></div>'
  +'<p id="poolFormError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit" class="lime">'+esc(t('pool.confirmCreate'))+'</button></div></form>');
 const form=$('#poolForm');
 const preview=$('#poolPreview');

 function selected(){return [...form.querySelectorAll('input[name=device]:checked')]}

 function refreshPreview(){
  const picks=selected();
  const sizes=picks.map(p=>Number(p.dataset.size)||0);
  const level=form.level.value;
  const need=poolMinDevices(level);
  if(picks.length<need){
   preview.innerHTML='<p class="muted">'+esc(t('pool.needMore',need-picks.length))+'</p>';
   return;
  }
  if(level==='raid10'&&picks.length%2!==0){
   preview.innerHTML='<p class="bad">'+esc(t('pool.needEven'))+'</p>';
   return;
  }
  const cap=poolCapacityPreview(level,sizes);
  if(!cap){preview.innerHTML='';return}
  const pct=cap.raw?Math.round(cap.usable/cap.raw*100):0;
  const bars='<div class="pool-bar"><span class="usable" style="width:'+pct+'%"></span>'
   +'<span class="redundancy" style="width:'+(cap.raw?Math.round(cap.redundancy/cap.raw*100):0)+'%"></span>'
   +'<span class="wasted" style="width:'+(cap.raw?Math.round(cap.wasted/cap.raw*100):0)+'%"></span></div>';
  const lines=['<b>'+esc(t('pool.usableBig',fmt(cap.usable)))+'</b>',
   '<small>'+esc(t('pool.rawTotal',fmt(cap.raw)))+'</small>',
   '<small>'+esc(t('pool.redundancyCost',fmt(cap.redundancy)))+'</small>'];
  if(cap.wasted>0)lines.push('<small class="warn-text">'+esc(t('pool.wastedWarn',fmt(cap.wasted)))+'</small>');
  lines.push('<small>'+esc(poolLevelRedundant(level)?t('pool.survives',level==='raid6'?2:1):t('pool.noRedundancyWarn'))+'</small>');
  preview.innerHTML=bars+lines.join('');
 }

 form.addEventListener('change',refreshPreview);
 refreshPreview();

 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolFormError');
  error.textContent='';
  const devices=selected().map(p=>p.value);
  try{
   await post('/api/v2/admin/storage/pools',{name:form.name.value.trim(),level:form.level.value,filesystem:form.filesystem.value,devices});
   $('#modal').close();
   toast(t('pool.createQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

$('#createPool')?.addEventListener('click',()=>{loadPools().then(openPoolWizard)});
$('#refreshPools')?.addEventListener('click',loadPools);

// Replacing a disk is the operation people reach for in a panic, so it is a
// single action: pick the dead member, pick the new disk, done.
function openPoolReplace(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 const free=(poolSnapshot.devices||[]).filter(d=>d.eligible);
 const members=(pool.members||[]);
 const memberOptions=members.map(m=>'<option value="'+esc(m.device)+'">'+esc(m.device)+' · '+esc(t('pool.role.'+m.role))+'</option>').join('');
 const freeOptions=free.length?free.map(d=>'<option value="'+esc(d.name)+'">'+esc(d.name)+' · '+esc(fmt(d.size_bytes))+'</option>').join(''):'<option value="" disabled selected>'+esc(t('pool.noFreeDisk'))+'</option>';
 modal('<h2 id="modalTitle">'+esc(t('pool.replaceTitle',pool.name))+'</h2><form id="poolReplaceForm" class="form">'
  +'<label>'+esc(t('pool.failMember'))+'<select name="member">'+memberOptions+'</select></label>'
  +'<label><input type="checkbox" name="markFailed"> '+esc(t('pool.markFailedFirst'))+'</label>'
  +'<label>'+esc(t('pool.newDisk'))+'<select name="replacement">'+freeOptions+'</select></label>'
  +'<p class="muted">'+esc(t('pool.rebuildHint'))+'</p>'
  +'<p id="poolReplaceError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit" class="lime">'+esc(t('pool.startRebuild'))+'</button></div></form>');
 const form=$('#poolReplaceForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolReplaceError');
  error.textContent='';
  try{
   if(form.markFailed.checked){
    await post('/api/v2/admin/storage/pools/fail-device',{pool:poolId,device:form.member.value});
    await post('/api/v2/admin/storage/pools/remove-device',{pool:poolId,device:form.member.value});
   }
   if(!form.replacement.value)throw new Error('storage-pool-device-required');
   await post('/api/v2/admin/storage/pools/add-spare',{pool:poolId,device:form.replacement.value});
   $('#modal').close();
   toast(t('pool.rebuildQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

// Expansion reshapes the array, which can run for hours and cannot be undone
// partway. The dialog therefore previews the resulting capacity through the
// server before offering the commit button.
function openPoolGrow(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 const free=(poolSnapshot.devices||[]).filter(d=>d.eligible);
 const options=free.map(d=>'<label class="pool-pick"><input type="checkbox" name="device" value="'+esc(d.name)+'"> '
   +esc(d.name)+' <small>'+esc(fmt(d.size_bytes))+'</small></label>').join('');
 modal('<h2 id="modalTitle">'+esc(t('pool.growTitle'))+'</h2><form id="poolGrowForm" class="form">'
  +'<p class="warn">'+esc(t('pool.growHint'))+'</p>'
  +(pool.state!=='active'?'<p class="bad">'+esc(t('pool.growDegradedWarn'))+'</p>':'')
  +(free.length?'<fieldset><legend>'+esc(t('pool.growPick'))+'</legend>'+options+'</fieldset>'
    :'<p class="bad">'+esc(t('pool.noFreeDisk'))+'</p>')
  +'<div id="poolGrowResult" class="pool-grow-result" hidden></div>'
  +'<p id="poolGrowError" class="bad" role="alert"></p>'
  +'<div class="card-actions">'
  +'<button type="button" id="poolGrowPreview">'+esc(t('pool.growPreview'))+'</button>'
  +'<button type="submit" class="primary" id="poolGrowApply" disabled>'+esc(t('pool.growApply'))+'</button>'
  +'</div></form>');
 const form=$('#poolGrowForm');
 const error=$('#poolGrowError');
 const result=$('#poolGrowResult');
 const apply=$('#poolGrowApply');
 const picked=()=>Array.from(form.querySelectorAll('input[name="device"]:checked')).map(i=>i.value);
 // Any change to the selection invalidates the preview, so the commit button
 // goes back to disabled rather than applying a stale plan.
 form.addEventListener('change',()=>{apply.disabled=true;result.hidden=true;error.textContent=''});
 $('#poolGrowPreview').onclick=async()=>{
  error.textContent='';result.hidden=true;apply.disabled=true;
  const devices=picked();
  if(!devices.length){error.textContent=t('pool.pickDisks');return}
  try{
   const d=await post('/api/v2/admin/storage/pools/grow-preview',{pool:poolId,devices});
   const plan=d.plan||{};
   result.innerHTML='<dl><dt>'+esc(t('pool.growBefore'))+'</dt><dd>'+esc(fmt((plan.before||{}).usable||0))+'</dd>'
    +'<dt>'+esc(t('pool.growAfter'))+'</dt><dd>'+esc(fmt((plan.after||{}).usable||0))+'</dd>'
    +'<dt>'+esc(t('pool.growGain'))+'</dt><dd class="good">+'+esc(fmt(plan.gained_bytes||0))+'</dd></dl>';
   if((plan.after||{}).wasted)result.innerHTML+='<small class="warn">'+esc(t('pool.wastedWarn',fmt(plan.after.wasted)))+'</small>';
   result.hidden=false;apply.disabled=false;
  }catch(e){error.textContent=poolError(e.message)}
 };
 form.onsubmit=async event=>{
  event.preventDefault();
  error.textContent='';
  try{
   await post('/api/v2/admin/storage/pools/grow',{pool:poolId,devices:picked()});
   $('#modal').close();
   toast(t('pool.growQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

// A hot spare idles until a member fails. Kept separate from expansion because
// the two look similar in the UI but do opposite things to capacity.
function openPoolSpare(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 const free=(poolSnapshot.devices||[]).filter(d=>d.eligible);
 const options=free.map(d=>'<option value="'+esc(d.name)+'">'+esc(d.name)+' ('+esc(fmt(d.size_bytes))+')</option>').join('');
 modal('<h2 id="modalTitle">'+esc(t('pool.spareTitle'))+'</h2><form id="poolSpareForm" class="form">'
  +'<p class="muted">'+esc(t('pool.spareHint'))+'</p>'
  +(free.length?'<label>'+esc(t('pool.newDisk'))+'<select name="device" required>'+options+'</select></label>'
    :'<p class="bad">'+esc(t('pool.noFreeDisk'))+'</p>')
  +'<p id="poolSpareError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit" class="primary"'+(free.length?'':' disabled')+'>'+esc(t('pool.spareTitle'))+'</button></div></form>');
 const form=$('#poolSpareForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolSpareError');
  error.textContent='';
  try{
   await post('/api/v2/admin/storage/pools/add-spare',{pool:poolId,device:form.device.value});
   $('#modal').close();
   toast(t('pool.rebuildQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}
// Attaching mounts the pool under teams/, which is where team folder storage
// paths resolve. Anything outside that prefix would hide server-managed trees.
function openPoolAttach(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 const suggested=pool.attach_path||('teams/'+pool.name);
 modal('<h2 id="modalTitle">'+esc(t('pool.attachTitle'))+'</h2><form id="poolAttachForm" class="form">'
  +'<p class="muted">'+esc(t('pool.attachPathHint'))+'</p>'
  +'<label>'+esc(t('pool.attachPath'))+'<input name="path" value="'+esc(suggested)+'" required autocomplete="off" autofocus></label>'
  +'<p id="poolAttachError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit" class="primary">'+esc(t('pool.attach'))+'</button></div></form>');
 const form=$('#poolAttachForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolAttachError');
  error.textContent='';
  try{
   await post('/api/v2/admin/storage/pools/attach',{pool:poolId,attach_path:form.path.value.trim()});
   $('#modal').close();
   toast(t('pool.attachQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

// Detaching leaves the data in place; it only stops serving it. Folders still
// pointing at the pool block it, since their files would silently vanish.
function openPoolDetach(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 modal('<h2 id="modalTitle">'+esc(t('pool.detachTitle'))+'</h2><form id="poolDetachForm" class="form">'
  +'<p class="warn">'+esc(t('pool.detachWarn'))+'</p>'
  +(pool.team_folders?'<p class="bad">'+esc(t('pool.detachBlocked'))+'</p>':'')
  +'<p id="poolDetachError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit"'+(pool.team_folders?' disabled':'')+'>'+esc(t('pool.detach'))+'</button></div></form>');
 const form=$('#poolDetachForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolDetachError');
  error.textContent='';
  try{
   await post('/api/v2/admin/storage/pools/detach',{pool:poolId});
   $('#modal').close();
   toast(t('pool.detachQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

// Deleting a pool destroys every byte on it, so the operator retypes the name.
function openPoolDelete(poolId){
 const pool=(poolSnapshot.pools||[]).find(p=>p.id===poolId);
 if(!pool)return;
 modal('<h2 id="modalTitle">'+esc(t('pool.deleteTitle',pool.name))+'</h2><form id="poolDeleteForm" class="form">'
  +'<p class="bad">'+esc(t('pool.deleteWarn',pool.name,fmt(pool.usable_bytes||0)))+'</p>'
  +'<label>'+esc(t('pool.typeName',pool.name))+'<input name="confirm" required autocomplete="off" autofocus></label>'
  +'<label><input type="checkbox" name="wipe"> '+esc(t('pool.wipeMembers'))+'</label>'
  +'<p id="poolDeleteError" class="bad" role="alert"></p>'
  +'<div class="card-actions"><button type="submit" class="danger">'+esc(t('pool.confirmDelete'))+'</button></div></form>');
 const form=$('#poolDeleteForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolDeleteError');
  error.textContent='';
  try{
   await post('/api/v2/admin/storage/pools/delete',{pool:poolId,confirm:form.confirm.value.trim(),wipe:form.wipe.checked});
   $('#modal').close();
   toast(t('pool.deleteQueued'));
   loadPools();
  }catch(e){error.textContent=poolError(e.message)}
 };
}

document.addEventListener('click',event=>{
 const scrub=event.target.closest('[data-pool-scrub]');
 if(scrub){
  post('/api/v2/admin/storage/pools/scrub',{pool:scrub.dataset.poolScrub})
   .then(()=>{toast(t('pool.scrubQueued'));loadPools()})
   .catch(e=>toast(poolError(e.message)));
  return;
 }
 const replace=event.target.closest('[data-pool-replace]');
 if(replace){openPoolReplace(replace.dataset.poolReplace);return}
 const grow=event.target.closest('[data-pool-grow]');
 if(grow){openPoolGrow(grow.dataset.poolGrow);return}
 const spare=event.target.closest('[data-pool-spare]');
 if(spare){openPoolSpare(spare.dataset.poolSpare);return}
 const attach=event.target.closest('[data-pool-attach]');
 if(attach){openPoolAttach(attach.dataset.poolAttach);return}
 const detach=event.target.closest('[data-pool-detach]');
 if(detach){openPoolDetach(detach.dataset.poolDetach);return}
 const del=event.target.closest('[data-pool-delete]');
 if(del){openPoolDelete(del.dataset.poolDelete)}
});

async function loadDisks(){
 const status=$('#diskStatus');
 if(!status)return;
 status.textContent=t('disk.loading');
 try{
  const d=await json('/api/v2/admin/disks');
  const health=d.health&&typeof d.health==='object'?d.health:{};
  const backend=d.backend&&typeof d.backend==='object'?d.backend:{};
  const integrity=d.integrity&&typeof d.integrity==='object'?d.integrity:{};
  const disks=Array.isArray(d.disks)?d.disks:[];
  if($('#observeDisks'))$('#observeDisks').hidden=Boolean(d.collector?.observed);
  rowList('#diskList',disks,disk=>{
   const facts=[t(disk.rotational?'disk.spinning':'disk.solid')];
   if(disk.removable)facts.push(t('disk.removable'));
   if(disk.read_only)facts.push(t('disk.readOnly'));
   if(disk.partitions?.length)facts.push(t('disk.partitionCount',disk.partitions.length));
   if(disk.io)facts.push(t('disk.traffic',fmt(disk.io.read_bytes),fmt(disk.io.write_bytes)));
   return `<article class="lifecycle-row"><div><b>${esc(disk.model||disk.name)}</b>`
    +`<small>${esc('/dev/'+disk.name)} · ${esc(facts.join(' · '))}</small></div>`
    +`<span>${esc(fmt(disk.size))}</span><span></span></article>`;
  });
  const arrays=Array.isArray(d.raid)?d.raid:[];
  rowList('#raidList',arrays,array=>{
   const parts=[t('disk.raidLevel',array.level)];
   if(array.total!=null)parts.push(t('disk.raidMembers',array.active,array.total));
   if(array.resync)parts.push(t('disk.raidResync',array.resync.action,array.resync.percent));
   return `<article class="lifecycle-row${array.degraded?' warn':''}"><div><b>${esc(array.name)}</b>`
    +`<small>${esc(parts.join(' · '))}</small></div>`
    +`<span>${esc(t(array.degraded?'disk.raidDegraded':'disk.raidHealthy'))}</span><span></span></article>`;
  });
  const volumes=Array.isArray(d.filesystems)?d.filesystems:[];
  rowList('#volumeList',volumes,volume=>{
   const ours=volume.device===d.data_device;
   const meta=[volume.filesystem.toUpperCase(),
               t('disk.usageOf',fmt(volume.used),fmt(volume.total)),
               t('monitor.storageFree',fmt(volume.free))];
   if(volume.inode_percent!=null)meta.push(t('disk.inodes',volume.inode_percent));
   if(volume.read_only)meta.push(t('disk.readOnly'));
   if(Number(volume.filesystem_errors)>0)meta.push(t('disk.fsErrors',Number(volume.filesystem_errors)));
   if(volume.status)meta.push(t('disk.health.'+volume.status));
   if(ours)meta.push(t('disk.holdsData'));
   const volumeWarn=volume.status==='warning'||volume.status==='critical';
   return `<article class="lifecycle-row${volumeWarn?' warn':''}"><div><b>${esc(volume.mount)}</b>`
    +`<small>${esc(volume.device)} · ${esc(meta.join(' · '))}</small></div>`
    +`<span>${esc(volume.percent+'%')}</span><span></span></article>`;
  });
  const reports=Array.isArray(d.smart)?d.smart:[];
  rowList('#smartList',reports,report=>{
   const facts=[];
   // A kernel-counter reading is labelled as such: it is not a SMART self-test.
   if(report.health)facts.push(t(report.source_kind==='kernel-counters'
    ?'disk.kernelHealth':'smart.smart-health',report.health));
   if(report.io_errors!=null)facts.push(t('disk.ioErrors',report.io_errors));
   if(report.temperature!=null)facts.push(t('smart.smart-temperature',report.temperature));
   if(report.reallocated_sectors!=null)facts.push(t('smart.smart-reallocated',report.reallocated_sectors));
   if(report.pending_sectors!=null)facts.push(t('smart.smart-pending',report.pending_sectors));
   if(report.media_errors!=null)facts.push(t('smart.smart-media',report.media_errors));
   if(report.percentage_used!=null)facts.push(t('smart.smart-wear',report.percentage_used));
   if(report.unsafe_shutdowns!=null)facts.push(t('smart.smart-unsafe',report.unsafe_shutdowns));
   if(report.power_on_hours!=null)facts.push(t('disk.powerOn',report.power_on_hours));
   if(report.device_state)facts.push(t('disk.deviceState',report.device_state));
   const warn=report.health&&!/^(passed|ok|healthy)$/i.test(String(report.health));
   return `<article class="lifecycle-row${warn?' warn':''}"><div><b>${esc(report.device)}</b>`
    +`<small>${esc(facts.join(' · ')||t('label.unknown'))}</small></div>`
    +`<span>${esc(dateTime(report.observed))}</span><span></span></article>`;
  });
  const state=String(health.status||'unknown');
  const reasonCount=Array.isArray(health.reasons)?health.reasons.length:0;
  const summary=[t('disk.health.'+state)];
  if(backend.profile)summary.push(t('disk.backend',backend.profile));
  if(d.data_device)summary.push(String(d.data_device));
  if(integrity.status)summary.push(t(integrity.status==='ok'?'disk.integrityOk':'disk.integrityFailed'));
  if(reasonCount)summary.push(t('disk.healthReasons',reasonCount));
  status.textContent=disks.length?summary.join(' · '):t('disk.none');
  status.classList.toggle('warn',state==='warning'||state==='critical');
 }catch(e){status.textContent=e.message}
}
$('#refreshDisks').onclick=loadDisks;
// Observing needs the SMART feature on; the button says so rather than failing quietly.
$('#observeDisks')?.addEventListener('click',async()=>{
 const status=$('#diskStatus');
 try{
  const d=await post('/api/v2/admin/disks/observe',{v:1});
  const devices=Array.isArray(d.devices)?d.devices:[];
  toast(devices.length?t('disk.observed',devices.length):t('disk.observedNone'));
  loadDisks();
 }catch(e){
  if(status)status.textContent=e.message;
  toast(e.message,true);
 }
});
let myGroups=[],directory=[];
async function loadMyTeams(){
 const folderStatus=$('#myFolderStatus'),groupStatus=$('#myGroupStatus');
 try{
  const [folders,groups,people]=await Promise.all([
   json('/api/v2/folders'),json('/api/v2/groups'),json('/api/v2/directory')]);
  teamFolders=Array.isArray(folders.folders)?folders.folders:[];
  myGroups=Array.isArray(groups.groups)?groups.groups:[];
  directory=Array.isArray(people.users)?people.users:[];
  renderScopeTabs();
  rowList('#myFolderList',teamFolders,f=>`<article class="lifecycle-row"><div><b>${esc(f.name)}</b>`
   +`<small>${esc(t('access.'+f.access))} · ${esc(folderCapacity(f))}${f.manageable&&f.grants?' · '+esc(t('team.shareCount',f.grants.length)):''}</small></div>`
   +(f.manageable?`<button data-share-folder="${esc(f.id)}">${esc(t('team.share'))}</button>`
                 +`<button data-folder-quota="${esc(f.id)}">${esc(t('folder.limit'))}</button>`
                 +`<button class="quiet danger" data-drop-folder="${esc(f.id)}">${esc(t('admin.delete'))}</button>`
                 :'<span></span><span></span>')+'</article>');
  for(const button of $$('[data-folder-quota]'))button.onclick=()=>{
   const folder=teamFolders.find(f=>f.id===button.dataset.folderQuota);
   if(folder)folderQuotaForm(folder,'/api/v2/folders/quota',loadMyTeams);
  };
  $('#myFolderEmpty').classList.toggle('hidden',!!teamFolders.length);
  rowList('#myGroupList',myGroups,g=>`<article class="lifecycle-row"><div><b>${esc(g.name)}</b>`
   +`<small>${esc(t('admin.memberCount',g.members.length))}</small></div>`
   +(g.manageable?`<button data-my-members="${esc(g.id)}">${esc(t('admin.members'))}</button>`
                 +`<button class="quiet danger" data-drop-my-group="${esc(g.id)}">${esc(t('admin.delete'))}</button>`
                 :'<span></span><span></span>')+'</article>');
  $('#myGroupEmpty').classList.toggle('hidden',!!myGroups.length);
  if(folderStatus)folderStatus.textContent='';
  if(groupStatus)groupStatus.textContent='';
  $$('[data-share-folder]').forEach(b=>b.onclick=()=>openFolderSharing(teamFolders.find(f=>f.id===b.dataset.shareFolder)));
  $$('[data-my-members]').forEach(b=>b.onclick=()=>openMyGroupMembers(myGroups.find(g=>g.id===b.dataset.myMembers)));
  $$('[data-drop-folder]').forEach(b=>b.onclick=()=>confirmFolderDelete(b.dataset.dropFolder));
  $$('[data-drop-my-group]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/groups/'+b.dataset.dropMyGroup,{method:'DELETE'});toast(t('admin.groupDeleted'));loadMyTeams()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){
  if(folderStatus)folderStatus.textContent=e.message;
  if(groupStatus)groupStatus.textContent=e.message;
 }
}
async function confirmFolderDelete(folderId){
 const folder=teamFolders.find(f=>f.id===folderId);
 const name=folder?folder.name:'';
 const drop=async force=>{
  await request('/api/v2/folders/'+folderId+(force?'?force=1':''),{method:'DELETE'});
  toast(t('team.folderDeleted'));loadMyTeams();
  if(scope==='team:'+folderId){scope='home';path='';syncRoute();loadFiles();loadQuota()}
 };
 // Deleting a shared folder affects everyone it was shared with, so always ask first.
 modal(`<h2 id="modalTitle">${esc(t('team.deleteTitle'))}</h2>`
  +`<p>${esc(t('team.deleteWarning',name))}</p>`
  +`<div class="modal-actions"><button id="confirmFolderDrop" class="danger">${esc(t('admin.delete'))}</button>`
  +`<button id="cancelFolderDrop">${esc(t('action.cancel'))}</button></div>`
  +`<p id="folderDropError" class="error" role="alert"></p>`);
 $('#cancelFolderDrop').onclick=()=>$('#modal').close();
 $('#confirmFolderDrop').onclick=async()=>{
  try{await drop(false);$('#modal').close()}
  catch(error){
   if(error.code!=='folder-not-empty'){$('#folderDropError').textContent=error.message;return}
   // A second, explicit confirmation is required to discard the contents.
   $('#folderDropError').textContent=t('team.confirmForce');
   const again=$('#confirmFolderDrop');
   again.textContent=t('team.deleteEverything');
   again.onclick=async()=>{
    try{await drop(true);$('#modal').close()}
    catch(final){$('#folderDropError').textContent=final.message}
   };
  }
 };
}
function openFolderSharing(folder){
 if(!folder)return;
 const levels=['none','read','write','manage'];
 const current=(kind,id)=>{
  const grant=(folder.grants||[]).find(g=>g.subject_kind===kind&&g.subject_id===id);
  return grant?grant.access:'none';
 };
 const row=(kind,id,label,detail)=>`<article class="lifecycle-row"><div><b>${esc(label)}</b><small>${esc(detail)}</small></div>`
  +`<div class="segmented" role="radiogroup" aria-label="${esc(label)}">`
  +levels.map(level=>`<button type="button" role="radio" aria-checked="${current(kind,id)===level}" data-tip="${esc(t('access.hint.'+level))}"`
   +` data-grant-kind="${kind}" data-grant-id="${esc(id)}" data-grant-level="${level}">${esc(t('access.'+level))}</button>`).join('')
  +'</div></article>';
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2><p class="muted">${esc(t('access.legend'))}</p><div class="lifecycle-list">`
  +myGroups.map(g=>row('group',g.id,g.name,t('admin.group'))).join('')
  +directory.filter(u=>u.id!==me?.id).map(u=>row('user',u.id,u.username,t('admin.user'))).join('')
  +'</div>');
 $$('[data-grant-level]').forEach(b=>b.onclick=async()=>{
  const {grantKind,grantId,grantLevel}=b.dataset;
  try{
   await post('/api/v2/folders/grant',{v:1,folder_id:folder.id,subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   folder.grants=(folder.grants||[]).filter(g=>!(g.subject_kind===grantKind&&g.subject_id===grantId));
   if(grantLevel!=='none')folder.grants.push({subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   for(const peer of $$(`[data-grant-kind="${grantKind}"][data-grant-id="${grantId}"]`))
    peer.setAttribute('aria-checked',String(peer===b));
   loadMyTeams();
  }catch(e){toast(e.message,true)}
 });
}
function openMyGroupMembers(group){
 if(!group)return;
 modal(`<h2 id="modalTitle">${esc(group.name)}</h2><div id="myMemberList" class="lifecycle-list"></div>`);
 const render=()=>{
  rowList('#myMemberList',directory.filter(u=>u.id!==me?.id),u=>`<article class="lifecycle-row"><div><b>${esc(u.username)}</b></div>`
   +`<button data-toggle-my-member="${esc(u.id)}" aria-pressed="${group.members.includes(u.id)}">`
   +`${esc(group.members.includes(u.id)?t('admin.remove'):t('admin.add'))}</button><span></span></article>`);
  $$('[data-toggle-my-member]').forEach(b=>b.onclick=async()=>{
   const uid=b.dataset.toggleMyMember,member=!group.members.includes(uid);
   try{
    await post('/api/v2/groups/members',{v:1,group_id:group.id,user_id:uid,member});
    if(member)group.members.push(uid);else group.members=group.members.filter(x=>x!==uid);
    render();loadMyTeams();
   }catch(e){toast(e.message,true)}
  });
 };
 render();
}
$('#createMyFolder').onclick=()=>askName(t('team.newFolder'),async name=>{
 await post('/api/v2/folders',{v:1,name});toast(t('team.folderCreated'));loadMyTeams();
});
$('#createMyGroup').onclick=()=>askName(t('team.newGroup'),async name=>{
 await post('/api/v2/groups',{v:1,name});toast(t('admin.groupCreated'));loadMyTeams();
});
$('#settingsPassword').onclick=openPasswordChange;
$('#refreshActivity').onclick=loadActivity;
$('#refreshFeatures').onclick=loadFeatures;
// Retention keeps the appliance budget honest: without it, deleted files and old
// versions quietly consume the quota forever.
async function loadSharedQuota(){
 const form=$('#sharedQuotaForm');if(!form)return;
 try{const d=await json('/api/v2/admin/shared-quota');const quota=Math.max(0,Number(d.quota_bytes)||0),used=Math.max(0,Number(d.used)||0),free=Math.max(0,Number(d.upload_free_bytes)||0),reserved=Math.max(0,Number(d.reserved_bytes)||0);form.quota_gb.value=quota?quotaBytesToGb(quota):'0';$('#sharedQuotaStatus').textContent=quota?t('sharedQuota.status',fmt(used),fmt(quota),fmt(free),reserved?fmt(reserved):''):t('sharedQuota.unlimitedStatus',fmt(used),reserved?fmt(reserved):'')}catch(e){$('#sharedQuotaStatus').textContent=e.message}
}
$('#sharedQuotaForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,gb=Number(String(form.quota_gb.value??'').trim()),status=$('#sharedQuotaStatus'),submit=form.querySelector('button[type="submit"]');if(!Number.isFinite(gb)||gb<0){status.textContent=t('sharedQuota.invalid');return}const bytes=gb===0?0:Math.round(gb*BYTES_PER_GB/1024)*1024;if(!Number.isSafeInteger(bytes)||bytes>(2**50)){status.textContent=t('sharedQuota.invalid');return}submit.disabled=true;try{await post('/api/v2/admin/shared-quota',{v:1,quota_bytes:bytes});await loadSharedQuota();if(scope==='shared')void loadQuota();toast(t('sharedQuota.saved'))}catch(e){status.textContent=e.message}finally{submit.disabled=false}};

async function loadRetention(){
 const form=$('#retentionForm');
 if(!form)return;
 try{
  const d=await json('/api/v2/admin/retention');
  form.trash_days.value=d.policy.trash_days;
  form.version_keep.value=d.policy.version_keep;
  form.version_days.value=d.policy.version_days;
  $('#retentionStatus').textContent=t('retention.usage',
   t('files.entryCount',d.trash.entries),fmt(d.trash.bytes),
   t('files.entryCount',d.versions.entries),fmt(d.versions.bytes));
 }catch(e){$('#retentionStatus').textContent=e.message}
}
$('#retentionForm').onsubmit=async event=>{
 event.preventDefault();
 const form=event.currentTarget;
 try{
  await post('/api/v2/admin/retention',{v:1,
   trash_days:Number(form.trash_days.value),
   version_keep:Number(form.version_keep.value),
   version_days:Number(form.version_days.value)});
  toast(t('settings.saved'));
  loadRetention();
 }catch(e){toast(e.message,true)}
};
$('#retentionRun').onclick=async()=>{
 if(!confirm(t('retention.confirmRun')))return;
 try{
  const d=await post('/api/v2/admin/retention/run',{v:1});
  toast(t('retention.swept',d.trash_removed,d.versions_removed));
  loadRetention();loadQuota();
 }catch(e){toast(e.message,true)}
};
// The advisor states a finding and where to fix it; it never changes settings on
// its own, because every remedy has a tradeoff the operator should choose.
async function loadAdvisor(){
 const status=$('#advisorStatus');
 if(!status)return;
 try{
  const d=await json('/api/v2/admin/security-advisor');
  const rows=Array.isArray(d.findings)?d.findings:[];
  status.textContent=t('advisor.score',d.score,d.counts?.critical||0,d.counts?.warning||0);
  rowList('#advisorList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(t('advisor.code.'+x.code))}</b>`
   +`<small>${esc(t('advisor.severity.'+x.severity))}${advisorDetail(x)}</small>`
   +`<small class="muted">${esc(t('advisor.fix.'+x.code))}</small></div></article>`);
  $('#advisorClear').classList.toggle('hidden',!!rows.length);
 }catch(e){status.textContent=e.message}
}
function advisorDetail(finding){
 const d=finding.detail||{};
 const parts=[];
 if(Array.isArray(d.accounts)&&d.accounts.length)parts.push(d.accounts.join(', '));
 else if(typeof d.accounts==='number')parts.push(t('advisor.accountCount',d.accounts));
 if(typeof d.count==='number'&&!Array.isArray(d.accounts))parts.push(t('advisor.itemCount',d.count));
 if(typeof d.days==='number')parts.push(t('advisor.days',d.days));
 return parts.length?' · '+esc(parts.join(' · ')):'';
}
$('#refreshAdvisor').onclick=loadAdvisor;
async function loadGuestAccess(){
 const button=$('#guestToggle');
 if(!button)return;
 try{
  const d=await json('/api/v2/shared/policy');
  applyGuestButton(d.guest_access);
  $('#guestStatus').textContent='';
 }catch(e){$('#guestStatus').textContent=e.message}
}
function applyGuestButton(enabled){
 const button=$('#guestToggle');
 button.setAttribute('aria-pressed',String(enabled));
 button.textContent=t(enabled?'feature.on':'feature.off');
}
$('#guestToggle').onclick=async()=>{
 const next=$('#guestToggle').getAttribute('aria-pressed')!=='true';
 if(next&&!confirm(t('guest.confirmEnable')))return;
 try{
  await post('/api/v2/admin/guest',{v:1,enabled:next});
  applyGuestButton(next);
  toast(t(next?'guest.enabled':'guest.disabled'));
 }catch(e){toast(e.message,true)}
};
// Drop files or whole folders anywhere on the window, the way a cloud drive does.
(function dropZone(){
 const overlay=$('#dropOverlay');
 let depth=0;
 let localDrag=0;
 document.addEventListener('dragstart',()=>{localDrag++},true);
 document.addEventListener('dragend',()=>{localDrag=Math.max(0,localDrag-1)},true);
 // Only a drag that began outside the document can be an upload.
 const hasFiles=event=>!localDrag&&[...(event.dataTransfer?.types||[])].includes('Files');
 const show=on=>{if(overlay)overlay.classList.toggle('active',on)};
 const clear=()=>{depth=0;show(false)};
 // A directory drop only exposes its tree through the entry API.
 const readEntry=(entry,prefix)=>new Promise(resolve=>{
  if(entry.isFile){
   entry.file(file=>{
    try{Object.defineProperty(file,'webkitRelativePath',{value:prefix+file.name})}catch(e){}
    resolve([file]);
   },()=>resolve([]));
   return;
  }
  if(!entry.isDirectory){resolve([]);return}
  const reader=entry.createReader(),found=[];
  const step=()=>reader.readEntries(async batch=>{
   if(!batch.length){
    const nested=await Promise.all(found.map(child=>readEntry(child,prefix+entry.name+'/')));
    resolve(nested.flat());
    return;
   }
   found.push(...batch);
   step();
  },()=>resolve([]));
  step();
 });
 const collect=async transfer=>{
  const items=[...(transfer.items||[])];
  const entries=items.map(item=>item.webkitGetAsEntry?.()).filter(Boolean);
  if(entries.length){
   const trees=await Promise.all(entries.map(entry=>readEntry(entry,'')));
   const files=trees.flat();
   if(files.length)return files;
  }
  return [...(transfer.files||[])];
 };
 window.addEventListener('dragenter',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();depth++;
  if(currentPage==='files'&&scopeAccess()!=='read'&&capabilities.resumable_upload)show(true);
 });
 window.addEventListener('dragover',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();
  event.dataTransfer.dropEffect=capabilities.resumable_upload?'copy':'none';
 });
 window.addEventListener('dragleave',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  if(--depth<=0)clear();
 });
 window.addEventListener('drop',async event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();clear();
  if(currentPage!=='files'){setPage('files')}
  if(!capabilities.resumable_upload){toast(t('toast.uploadDisabled'),true);return}
  if(scopeAccess()==='read'){toast(t('scope.readOnly'),true);return}
  const files=await collect(event.dataTransfer);
  if(files.length)upload(files);
 });
 window.addEventListener('dragend',clear);
 window.addEventListener('blur',clear);
})();
// Keyboard shortcuts stay out of text fields so typing is never intercepted.
document.addEventListener('keydown',e=>{
 if(e.defaultPrevented||e.altKey||e.metaKey||e.ctrlKey)return;
 const target=e.target;
 if(target instanceof HTMLElement&&(target.isContentEditable||['INPUT','SELECT','TEXTAREA'].includes(target.tagName)))return;
 if($('#app').classList.contains('hidden')||$('#modal').open)return;
 const shortcuts={'/':()=>{setPage('files');$('#search').focus()},
  g:()=>$('#galleryToggle').click(),v:()=>$('#viewToggle').click(),
  n:()=>$('#newFolder').click(),u:()=>$('#fileInput').click(),
  s:()=>{ascending=!ascending;renderFiles()},',':()=>setPage('settings')};
 const action=shortcuts[e.key.toLowerCase()]??shortcuts[e.key];
 if(!action)return;
 if(me?.guest&&['g',',','/'].includes(e.key.toLowerCase()))return;
 e.preventDefault();action();
});
document.addEventListener('visibilitychange',()=>{if(!privacyMode)return;if(document.hidden){if(uploadPickerActive)return;lockVault(false,{preserveUploads:true});return}if(uploadPickerActive)setTimeout(finishUploadPicker,250)});
window.addEventListener('pageshow',event=>{if(event.persisted&&me?.guest)void closeAnonymousSharedSession()});
// Changing scope is also leaving the secure-folder session. Clear the key before
// the normal list request starts, so the previous encrypted rows cannot win a race.
const shnasSelectScope=selectScope;
selectScope=function(next,focus=false){if(vaultBrowsePath())lockVault(false);return shnasSelectScope(next,focus)};
const shnasSignOut=signOut;
signOut=function(){anonymousSharedOpening=false;return shnasSignOut()};
const persona4SetPage=setPage;
setPage=function(page){
 if(me?.guest&&page!=='files')page='files';
 persona4SetPage(page);
 if(page!=='files')delete $('#title').dataset.p4OriginalI18n;
 syncPersona4Frame();
};
ensurePersona4Frame();
document.addEventListener('shnas:locale',()=>{syncSort();setTheme(preferredTheme());setCustomTheme(preferredCustomTheme());const title=$('#title');if(title?.dataset.i18n)title.textContent=t(title.dataset.i18n);syncDocumentTitle();if(items.length)renderFiles();else $('#count').textContent=t('count.items',0);if(currentPage==='settings'&&!$('#settingsPage').classList.contains('hidden'))loadSettings();syncPersona4Frame();});applyLocale();renderPolicyHint('#signupPolicyHint');syncSort();setTheme(preferredTheme());setCustomTheme(preferredCustomTheme());window.addEventListener('online',()=>{$('#offline').classList.add('hidden');boot();resumeUploadsAfterOnline()});window.addEventListener('offline',()=>$('#offline').classList.remove('hidden'));initOidcLogin();initLdapLogin();boot();
function clearTotpHandoff(){if(!totpHandoffActive||$('#modal').open)return;totpHandoffActive=false;const enrollmentId=totpEnrollmentId;totpEnrollmentId='';const secret=$('#totpSecret');if(secret)secret.value='';$('#modalBody').replaceChildren();if(enrollmentId)post('/api/v2/security/totp/cancel',{enrollment_id:enrollmentId}).catch(()=>{}).then(()=>{if(!$('#settingsPage').classList.contains('hidden'))loadSecurity()})}
$('#modal').addEventListener('close',clearTotpHandoff);
$('#modal').addEventListener('close',()=>{if(vaultDialogSession){clearVaultModalRender();vaultDialogSession=false;lockVault(false);vaultSessionId='';vaultMeta=null}});
// A service-worker update must never reload the page behind an active upload.
// The new worker can take control immediately; the current document continues
// with its in-memory vault key and upload controllers, and the new shell is
// picked up on the next deliberate navigation/reload.
if('serviceWorker'in navigator){
 const serviceWorkerUrl='/assets/sw.js?v=20260920-qa15-vault';
 navigator.serviceWorker.register(serviceWorkerUrl,{scope:'/',updateViaCache:'none'}).then(reg=>{
  const activateWaiting=worker=>{if(!worker)return;worker.postMessage({type:'SKIP_WAITING'});worker.postMessage('SKIP_WAITING');setTimeout(()=>{if(worker.state==='installed')worker.postMessage({type:'SKIP_WAITING'})},250)};
  activateWaiting(reg.waiting);
  reg.addEventListener('updatefound',()=>{
   const worker=reg.installing;
   worker?.addEventListener('statechange',()=>{if(worker.state==='installed')activateWaiting(worker)});
  });
  navigator.serviceWorker.ready.then(current=>activateWaiting(current.waiting)).catch(()=>{});
  reg.update().then(()=>activateWaiting(reg.waiting)).catch(()=>{});
 }).catch(()=>{});
}
$('#galleryToggle').onclick=()=>{gallery=!gallery;$('#galleryToggle').setAttribute('aria-pressed',String(gallery));setIcon('#galleryToggle',gallery?'i-list':'i-gallery');setTip('#galleryToggle',gallery?'tip.listView':'tip.gallery');if(gallery)loadGallery();else{$('#fileList').className='file-list';renderFiles()}};
$('#deleteSelected').onclick=async()=>{
 if(!selected.size)return toast(t('select.needed'),true);
 const targets=[...selected];if(!confirm(t('confirm.trashMany',targets.length)))return;
 toast(t('toast.deleting'));const generation=sessionGeneration,failed=[];
 for(const p of targets){
  try{
   const entry=items.find(item=>item.path===p);if(!entry)continue;
   if(entry.encrypted_vault_item){
    const item=vaultMeta?.items?.find(value=>value.id===entry.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
    await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
   }else if(entry.encrypted_vault){
    const folder=vaultFolders.find(value=>value.id===entry.vault_id);if(!await verifyVaultPassphrase(folder)){failed.push(`${p}: ${t('vault.deletePasswordCancelled')}`);continue}
    await request(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
    if(vaultSessionId===entry.vault_id){vaultKey=null;vaultMeta=null;vaultSessionId='';clearVaultMetadataMemory();vaultPageStates.delete(entry.vault_id);path='';syncRoute(true)}
   }else if(entry.encrypted_vault_folder){
    const ids=vaultSubfolderItemIds(entry),deleted=[];for(const id of ids){try{await request(`/api/v2/vault/items/${encodeURIComponent(id)}`,{method:'DELETE',sessionGeneration:generation});deleted.push(id)}catch(error){failed.push(`${p}: ${error.message}`)}}
    applyLocalVaultSubfolderDelete(entry,deleted);
   }else{
    await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(p)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
   }
  }catch(e){if(generation!==sessionGeneration)return;failed.push(`${p}: ${e.message}`)}
 }
 if(generation===sessionGeneration){selected.clear();toast(failed.length?t('toast.partial',targets.length-failed.length,failed.length):t('toast.trashedMany'),!!failed.length);await loadVaultSummary({summary:true});await loadFiles();await loadQuota()}
};
 $('#moveSelected').onclick=()=>{if(!selected.size)return toast(t('select.needed'),true);const entries=[...selected].map(value=>items.find(item=>item.path===value)).filter(Boolean),secureEntries=entries.filter(entry=>entry.encrypted_vault_item||entry.encrypted_vault_folder);if(entries.some(entry=>entry.encrypted_vault)||secureEntries.length&&secureEntries.length!==entries.length)return toast(t('vault.moveUnavailable'),true);if(secureEntries.length)return vaultTargetPicker('move',secureEntries);folderPicker('move',[...selected])};
function userActions(u){const self=u.id===me?.id;modal(`<h2 id="modalTitle">${esc(u.username)}</h2><form id="quotaForm" class="form"><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="${esc(quotaBytesToGb(u.quota_bytes))}" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.saveQuota'))}</button></form>${self?'':`<form id="stateForm" class="form"><label>${esc(t('admin.state'))}<select name="state"><option value="active">active</option><option value="disabled">disabled</option></select></label><button>${esc(t('admin.changeState'))}</button></form><button id="retire" class="danger">${esc(t('admin.retire'))}</button><button id="purge" class="danger">${esc(t('admin.purge'))}</button>`}`);$('#quotaForm').onsubmit=async e=>{e.preventDefault();const bytes=quotaGbToBytes(e.target.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post(`/api/v2/admin/users/${u.id}/quota`,{quota_bytes:bytes});loadUsers();toast(t('admin.quotaSaved'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}};if(!self){$('#stateForm').state.value=['active','disabled'].includes(u.state)?u.state:'disabled';$('#stateForm').onsubmit=async e=>{e.preventDefault();try{await post(`/api/v2/admin/users/${u.id}/state`,{state:e.target.state.value});$('#modal').close();loadUsers();toast(t('admin.stateChanged'))}catch(err){toast(err.message,true)}};$('#retire').onclick=async()=>{if(confirm(t('admin.confirmRetire')))try{await request(`/api/v2/admin/users/${u.id}`,{method:'DELETE'});$('#modal').close();loadUsers()}catch(e){toast(e.message,true)}}}
 if($('#purge'))$('#purge').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.purge'))}</h2>`+`<p>${esc(t('admin.purgeWarning',u.username))}</p>`+`<form id="purgeForm" class="form"><label>${esc(t('admin.purgeConfirm'))}`+`<input name="confirm" autocomplete="off" required></label>`+`<button class="danger" type="submit">${esc(t('admin.purge'))}</button>`+`<p id="purgeError" class="error" role="alert"></p></form>`);$('#purgeForm').onsubmit=async event=>{event.preventDefault();if(event.currentTarget.confirm.value.trim()!==u.username){$('#purgeError').textContent=t('admin.purgeMismatch');return}try{await request('/api/v2/admin/users/'+encodeURIComponent(u.id)+'/purge',{method:'DELETE'});$('#modal').close();toast(t('admin.purged'));loadUsers();loadGroups();loadFolders()}catch(error){$('#purgeError').textContent=error.message}};};
}
$('#createUser').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.createUser'))}</h2><form id="createForm" class="form"><label>${esc(t('field.username'))}<input name="username" required></label><label>${esc(t('admin.tempPassword'))}<input name="password" type="password" minlength="8" required></label><label>${esc(t('admin.role'))}<select name="role"><option value="user">user</option><option value="admin">admin</option></select></label><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="100" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.create'))}</button></form>`);$('#createForm').onsubmit=async e=>{e.preventDefault();const f=e.target,bytes=quotaGbToBytes(f.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post('/api/v2/admin/users',{username:f.username.value,password:f.password.value,role:f.role.value,quota_bytes:bytes});$('#modal').close();loadUsers();toast(t('admin.userCreated'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}}};
function rowList(target,rows,render){$(target).innerHTML=rows.map(render).join('')}
// Feature flags decide whether uploads, the gallery and WebDAV are reachable.
async function loadFeatures(){
 const status=$('#featureStatus');
 if(!status)return;
 status.textContent=t('feature.loading');
 try{
  const d=await json('/api/v2/admin/features');
  const rows=Array.isArray(d.features)?d.features:[];
  rowList('#featureList',rows,f=>`<article class="lifecycle-row"><div><b>${esc(t('feature.name.'+f.name))}</b>`
   +`<small>${esc(t('feature.detail.'+f.name))}${f.needs_worker?` · ${esc(t('feature.needsWorker'))}`:''}</small></div>`
   +`<button data-feature="${esc(f.name)}" aria-pressed="${f.enabled}">${esc(t(f.enabled?'feature.on':'feature.off'))}</button><span></span></article>`);
  for(const button of $$('[data-feature]'))button.onclick=async()=>{
   const next=button.getAttribute('aria-pressed')!=='true';
   try{
    await post('/api/v2/admin/features',{v:1,name:button.dataset.feature,enabled:next});
    toast(t(next?'feature.enabled':'feature.disabled',t('feature.name.'+button.dataset.feature)));
    loadFeatures();boot();
   }catch(e){toast(e.message,true)}
  };
  status.textContent='';
 }catch(e){$('#featureList').replaceChildren();status.textContent=e.message}
}
// Audit actions are dotted codes; fall back to the code when no phrase exists.
function actionLabel(action){const key='audit.'+action;const label=t(key);return label===key?action:label}
async function loadActivity(){
 const status=$('#activityStatus');
 if(!status)return;
 status.textContent=t('activity.loading');
 try{
  const d=await json('/api/v2/me/activity?limit=25');
  const rows=Array.isArray(d.events)?d.events:[];
  rowList('#activityList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(actionLabel(x.action))}</b><small>${esc(dateTime(x.created))}${x.path?` · ${esc(x.path)}`:''}</small></div></article>`);
  $('#activityEmpty').classList.toggle('hidden',!!rows.length);
  status.textContent='';
 }catch(e){$('#activityList').replaceChildren();$('#activityEmpty').classList.add('hidden');status.textContent=e.message}
}
function query(params){return new URLSearchParams(Object.entries(params).filter(([,v])=>v!==''&&v!==false&&v!=null)).toString()}
// Search lives inside the archive view: results replace the list, and clearing
// the query returns to the folder the user was browsing.
function searchSourceLabel(entry){
 const seen=new Set(),labels=[];
 for(const source of Array.isArray(entry.source_locations)?entry.source_locations:[]){
  let label='';
  if(Number.isSafeInteger(source.page)&&source.page>0)label=`${t(source.page_kind==='rendered'?'search.renderedPageLabel':source.page_kind==='image'?'search.imageFrameLabel':'search.pageLabel')} ${source.page}`;
  else if(Number.isSafeInteger(source.section)&&source.section>0&&Number.isSafeInteger(source.paragraph)&&source.paragraph>0)label=`${t('search.sectionLabel')} ${source.section} · ${t('search.paragraphLabel')} ${source.paragraph}`;
  if(label&&!seen.has(label)){seen.add(label);labels.push(label)}
 }
 return labels.slice(0,3).join(' / ');
}
function searchExclusionLabel(entry){
 const code=String(entry.reason||'');
 if(['source-too-large','document-budget-exceeded'].includes(code))return t('search.reason.budget');
 if(['ocr-extract-failed','ocr-disabled','document-encrypted','document-format-unsupported','document-invalid','extract-timeout','extractor-unavailable'].includes(code))return t('search.reason.'+code);
 if(!code&&entry.truncated)return t('search.reason.partial');
 if(!code&&entry.metadata?.warnings?.includes('ocr-disabled'))return t('search.reason.ocr-disabled');
 return t('search.reason.failed');
}
async function openSearchPolicy(params){
 const requestedScope=scope,generation=sessionGeneration;
 try{
  const policy=await json(`/api/v2/search/policy?${query({scope:requestedScope})}`);
  if(generation!==sessionGeneration||scope!==requestedScope||!searchActive)return;
  const languages=[['kor+eng','search.ocrKoreanEnglish'],['eng+kor','search.ocrEnglishKorean'],['kor','search.ocrKorean'],['eng','search.ocrEnglish']];
  if(typeof policy.ocr_enabled!=='boolean'||!Number.isSafeInteger(policy.version)||!languages.some(([id])=>id===policy.languages))throw Error(t('error.badResponse',t('search.ocrSettings')));
  const label=$$('[data-scope]').find(button=>button.dataset.scope===requestedScope)?.textContent?.trim()||t('search.indexTitle');
  modal(`<h2 id="modalTitle">${esc(t('search.ocrSettings'))}</h2><p><strong>${esc(label)}</strong></p><p>${esc(t('search.ocrHint'))}</p><form id="searchOcrForm"><label><input type="checkbox" name="enabled" ${policy.ocr_enabled?'checked':''} ${policy.can_manage?'':'disabled'}> ${esc(t('search.ocrLabel'))}</label><label>${esc(t('search.ocrLanguage'))}<select name="languages" ${policy.can_manage?'':'disabled'}>${languages.map(([id,key])=>`<option value="${id}" ${id===policy.languages?'selected':''}>${esc(t(key))}</option>`).join('')}</select></label><div class="modal-actions">${policy.can_manage?`<button class="lime" type="submit">${esc(t('action.save'))}</button>`:''}</div><p id="searchOcrStatus" role="alert"></p></form>`);
  $('#searchOcrForm').onsubmit=async event=>{
   event.preventDefault();const form=event.currentTarget,status=$('#searchOcrStatus'),button=form.querySelector('button[type="submit"]');
   if(scope!==requestedScope||generation!==sessionGeneration){status.textContent=t('search.ocrScopeChanged');return}
   if(!policy.can_manage)return;button.disabled=true;
   try{await post('/api/v2/search/policy',{v:1,scope:requestedScope,ocr_enabled:form.elements.enabled.checked,languages:form.elements.languages.value,policy_version:policy.version});if(generation!==sessionGeneration)return;$('#modal').close();toast(t('search.ocrSaved'));if(scope===requestedScope&&searchActive)loadSearch(params)}
   catch(error){status.textContent=String(error.message).includes('search-policy-changed')?t('search.ocrPolicyChanged'):error.message;button.disabled=false}
  };
 }catch(error){if(generation===sessionGeneration&&scope===requestedScope)toast(error.message,true)}
}
function renderSearchReport(report,params){
 $('#searchIndexReport')?.remove();if(!report||typeof report!=='object')return;
 const panel=document.createElement('section');panel.id='searchIndexReport';panel.className='notice search-index-report';panel.setAttribute('aria-label',t('search.indexTitle'));
 const counts=['ready','queued','pending','empty','failed','too_large','encrypted','unsupported','ocr_disabled'].filter(state=>Number.isSafeInteger(report.states?.[state])&&report.states[state]>0).map(state=>`${t('search.state.'+state)} ${report.states[state].toLocaleString()}`).join(' · ');
 const exclusions=Array.isArray(report.exclusions)?report.exclusions.slice(0,50):[];
 panel.innerHTML=`<div><strong>${esc(t('search.indexTitle'))}</strong><p>${esc(counts)}</p>${report.capabilities?.converter_configured===false?`<p>${esc(t('search.extractorUnavailable'))}</p>`:''}</div><div class="modal-actions"><button type="button" data-search-ocr>${esc(t('search.ocrSettings'))}</button><button type="button" data-search-refresh>${esc(t('search.indexUpdated'))}</button></div>${exclusions.length?`<details><summary>${esc(t('search.exclusions'))}</summary><p class="muted">${esc(t('search.exclusionsLimit'))}</p><ul>${exclusions.map(entry=>`<li><b>${esc(entry.path||'')}</b> — ${esc(searchExclusionLabel(entry))}</li>`).join('')}</ul></details>`:''}`;
 $('#searchStatus').after(panel);panel.querySelector('[data-search-ocr]').onclick=()=>openSearchPolicy(params);panel.querySelector('[data-search-refresh]').onclick=()=>loadSearch(params);
}
let searchRequestGeneration=0;
let searchActive=false;
function exitSearch(){
 if(!searchActive)return;
 searchActive=false;searchRequestGeneration++;$('#searchIndexReport')?.remove();
 $('#searchResults').classList.add('hidden');
 $('#searchResults').replaceChildren();
 $('#searchEmpty').classList.add('hidden');
 $('#searchStatus').textContent='';
 $('#fileList').classList.remove('hidden');
 renderFiles();
}
function loadVaultSearch(params={},kind='search'){
 searchRequestGeneration++;$('#searchIndexReport')?.remove();
 const status=$('#searchStatus');searchActive=true;$('#fileList').classList.add('hidden');$('#empty').classList.add('hidden');$('#searchResults').classList.remove('hidden');$('#searchEmpty').classList.add('hidden');
 const term=String(params.q||'').trim().toLocaleLowerCase(locale==='ko'?'ko-KR':'en-US'),tag=String(params.tag||'').trim(),favorite=!!params.favorite;
 let rows=items.filter(entry=>entry.encrypted_vault_item&&(!term||`${entry.name} ${(entry.tags||[]).join(' ')}`.toLocaleLowerCase(locale==='ko'?'ko-KR':'en-US').includes(term))&&(!tag||(entry.tags||[]).includes(tag))&&(!favorite||entry.favorite));
 if(kind==='recent')rows=rows.slice().sort((a,b)=>(Number(b.modified)||0)-(Number(a.modified)||0));
 if(kind==='favorites')rows=rows.filter(entry=>entry.favorite);
 rowList('#searchResults',rows,entry=>`<article class="lifecycle-row search-result-row"><span class="search-result-icon type ${kindKey(entry)}" aria-hidden="true">${fileIconSvg(kindKey(entry)==='other'?'file':kindKey(entry))}</span><div><b>${esc(entry.name||t('label.noName'))}</b><small>${esc((entry.tags||[]).join(', ')||t('label.noPath'))} · ${esc(fmt(entry.size||0))}</small></div><button data-search-vault="${esc(entry.vault_item_id)}">${esc(t('action.open'))}</button></article>`);
 $('#searchEmpty').classList.toggle('hidden',!!rows.length);status.textContent=rows.length?t('search.resultCount',rows.length):t('search.emptyTitle');
 for(const button of $$('[data-search-vault]'))button.onclick=()=>{const entry=rows.find(value=>value.vault_item_id===button.dataset.searchVault);if(entry)openVaultListItem(entry)};
}
async function loadSearch(params={}){
 if(vaultBrowsePath()){loadVaultSearch(params);return}
 const requestedScope=scope,generation=sessionGeneration,request=++searchRequestGeneration;
 $('#searchIndexReport')?.remove();
 const status=$('#searchStatus');
 searchActive=true;
 $('#fileList').classList.add('hidden');
 $('#empty').classList.add('hidden');
 $('#searchResults').classList.remove('hidden');
 status.textContent=t('search.running');
 $('#searchEmpty').classList.add('hidden');
 try{
  const d=await json(`/api/v2/search?${query({scope,limit:100,...params})}`);
  if(request!==searchRequestGeneration||scope!==requestedScope||generation!==sessionGeneration||!searchActive)return;
  const rows=Array.isArray(d.items)?d.items:null;
  if(!rows)throw Error(t('error.badResponse',t('page.search')));
  rowList('#searchResults',rows,x=>`<article class="lifecycle-row search-result-row"><span class="search-result-icon type ${x.directory?'folder':kindKey(x)}" aria-hidden="true">${fileIconSvg(x.directory?'folder':(kindKey(x)==='other'?'file':kindKey(x)))}</span><div><b>${esc(x.name||x.path||t('label.noName'))}</b><small>${esc(x.path||t('label.noPath'))}</small>${x.match_kind==='fulltext'&&x.snippet?`<small class="search-snippet"><span>${esc(t('search.contentMatch'))}</span>${esc(x.snippet)}</small>`:''}${searchSourceLabel(x)?`<small>${esc(searchSourceLabel(x))}</small>`:''}</div><button data-search-open="${esc(x.path)}">${esc(t('action.open'))}</button></article>`);
  renderSearchReport(d.fulltext,params);
  $('#searchEmpty').classList.toggle('hidden',!!rows.length);
  status.textContent=rows.length?t('search.resultCount',rows.length):t('search.emptyTitle');
  for(const button of $$('[data-search-open]'))button.onclick=()=>{
   path=button.dataset.searchOpen.split('/').slice(0,-1).join('/');syncRoute();
   $('#search').value='';
   exitSearch();
   loadFiles();loadQuota();
  };
 }catch(e){
  if(request!==searchRequestGeneration||scope!==requestedScope||generation!==sessionGeneration||!searchActive)return;
  status.textContent=t('search.loadFailed',e.message);
  $('#searchResults').replaceChildren();
  $('#searchEmpty').classList.add('hidden');
 }
}
function headerSearch(){
 const term=$('#search').value.trim();
 if(!term){exitSearch();return}
 loadSearch({q:term});
}
let searchTimer=0;
$('#searchForm').onsubmit=e=>{e.preventDefault();const f=e.target;loadSearch({q:f.q.value.trim(),tag:f.tag.value.trim(),favorite:f.favorite.checked})};
$('#searchClear').onclick=()=>{$('#searchForm').reset();$('#search').value='';exitSearch()};
async function loadMetadataView(kind){if(vaultBrowsePath()){loadVaultSearch({},kind);return}const endpoints={recent:`/api/v2/recent?${query({scope,limit:100})}`,favorites:`/api/v2/search?${query({scope,favorite:true,limit:100})}`,dashboard:`/api/v2/dashboard?${query({scope})}`};try{const d=await json(endpoints[kind]),rows=kind==='dashboard'?d.recent:d.items;if(!Array.isArray(rows))throw Error(t('error.badResponse',t('files.heading')));items=rows;path='';syncRoute();$('#fileHeading').textContent=t(kind==='recent'?'tip.recent':kind==='favorites'?'tip.favorites':'view.dashboardRecent');renderFiles();if(kind==='dashboard'&&d.storage){const {used,total}=d.storage;$('#count').textContent=`${t('view.recentCount',rows.length)} · ${fmt(used)} / ${fmt(total)}`}}catch(e){toast(e.message,true)}}// Duplicate finder: the scan is server-side because hashing in the browser would
// mean downloading every candidate first.
async function showVaultDuplicates(){
 modal(`<h2 id="modalTitle">${esc(t('dup.title'))}</h2><p id="dupStatus" class="muted" role="status">${esc(t('dup.scanning'))}</p><div id="dupList" class="lifecycle-list"></div>`);
 try{
  const groups=new Map();
  for(const entry of items.filter(value=>value.encrypted_vault_item)){
   const item=vaultMeta?.items?.find(value=>value.id===entry.vault_item_id),meta=vaultNames.get(item?.id);if(!item||!meta)continue;
   const data=await readVaultPlainFile(item,meta),digest=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',await data.blob.arrayBuffer())));if(!groups.has(digest))groups.set(digest,[]);groups.get(digest).push({entry,item,meta});
  }
  const duplicateGroups=[...groups.values()].filter(group=>group.length>1),status=$('#dupStatus');if(status)status.textContent=duplicateGroups.length?t('dup.summary',duplicateGroups.length,fmt(duplicateGroups.reduce((sum,group)=>sum+(group.length-1)*(group[0].entry.size||0),0))):t('dup.none');
  $('#dupList').innerHTML=duplicateGroups.map((group,index)=>`<article class="lifecycle-row"><div><b>${esc(group[0].entry.name)}</b><small>${esc(t('dup.copies',group.length))} · ${esc(fmt(group[0].entry.size||0))}</small><small class="muted">${group.map(value=>esc(value.entry.name)).join(' · ')}</small></div><button class="quiet danger" data-vault-dup-group="${index}">${esc(t('dup.keepOldest'))}</button></article>`).join('');
  $$('[data-vault-dup-group]').forEach(button=>button.onclick=async()=>{const group=duplicateGroups[Number(button.dataset.vaultDupGroup)];if(!group||!confirm(t('dup.confirm',group.length-1)))return;button.disabled=true;for(const value of group.slice().sort((a,b)=>(a.item.created||0)-(b.item.created||0)).slice(1)){try{await request(`/api/v2/vault/items/${encodeURIComponent(value.item.id)}`,{method:'DELETE'});vaultNames.delete(value.item.id)}catch(error){toast(error.message,true);break}}await refreshVault();loadFiles();showVaultDuplicates()});
 }catch(error){const status=$('#dupStatus');if(status)status.textContent=error.message}
}
async function showDuplicates(){
 if(vaultBrowsePath()){await showVaultDuplicates();return}
 modal(`<h2 id="modalTitle">${esc(t('dup.title'))}</h2><p id="dupStatus" class="muted" role="status">${esc(t('dup.scanning'))}</p><div id="dupList" class="lifecycle-list"></div>`);
 try{
  const d=await json(`/api/v2/files/duplicates?scope=${encodeURIComponent(scope)}`);
  const groups=Array.isArray(d.groups)?d.groups:[];
  const status=$('#dupStatus');
  if(status)status.textContent=groups.length?t('dup.summary',groups.length,fmt(d.reclaimable||0)):t('dup.none');
  $('#dupList').innerHTML=groups.map((g,i)=>`<article class="lifecycle-row"><div><b>${esc(g.paths[0].split('/').pop())}</b>`
   +`<small>${esc(t('dup.copies',g.count))} · ${esc(fmt(g.size))} · ${esc(t('dup.reclaim',fmt(g.reclaimable)))}</small>`
   +`<small class="muted">${g.paths.map(p=>esc(p)).join(' · ')}</small></div>`
   +`<button class="quiet danger" data-dup-group="${i}">${esc(t('dup.keepOldest'))}</button></article>`).join('');
  $$('[data-dup-group]').forEach(b=>b.onclick=async()=>{
   const group=groups[+b.dataset.dupGroup];
   if(!group||!confirm(t('dup.confirm',group.count-1)))return;
   b.disabled=true;
   let removed=0;
   for(const target of group.paths.slice(1)){
    try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(target)}`,{method:'DELETE'});removed++}
    catch(e){toast(e.message,true);break}
   }
   toast(t('dup.removed',removed));showDuplicates();loadFiles();loadQuota();
  });
 }catch(e){const status=$('#dupStatus');if(status)status.textContent=e.message}
}
$('#showDuplicates').onclick=showDuplicates;
// On a phone the view switchers live behind one button so the toolbar keeps a
// single, scannable row instead of eight competing icons.
$('#toolsMenu')?.addEventListener('click',event=>{
 const newFolder=$('#newFolder'),folderInput=$('#folderInput'),folderUpload=folderInput?.closest('.upload');
 const galleryButton=$('#galleryToggle'),viewButton=$('#viewToggle'),capacityButton=$('#capacityToggle'),refreshButton=$('#refreshFiles');
 const showNewFolder=!!newFolder&&!newFolder.classList.contains('hidden'),showFolderUpload=!!folderUpload&&!folderUpload.classList.contains('hidden');
 const showGallery=!!galleryButton&&!galleryButton.classList.contains('hidden');
 const gridLabel=viewButton?.getAttribute('aria-pressed')==='true'?'tip.listView':'tip.gridView';
 const galleryLabel=galleryButton?.getAttribute('aria-pressed')==='true'?'tip.listView':'tip.gallery';
 rowMenu(`<p class="row-menu-title">${esc(t('tip.moreTools'))}</p><div class="row-menu-items">`
  +`<button id="toolDashboard">${esc(t('tip.dashboard'))}</button>`
  +`<button id="toolRecent">${esc(t('tip.recent'))}</button>`
  +`<button id="toolFavorites">${esc(t('tip.favorites'))}</button>`
  +`<button id="toolDuplicates">${esc(t('tip.duplicates'))}</button>`
  +(showGallery?`<button id="toolGallery">${esc(t(galleryLabel))}</button>`:'')
  +`<button id="toolGrid">${esc(t(gridLabel))}</button>`
  +`<button id="toolCapacity">${esc(t('tip.capacity'))}</button>`
  +`<button id="toolRefresh">${esc(t('tip.refresh'))}</button>`
  +`<button id="toolSearch">${esc(t('search.advanced'))}</button>`
  +(showNewFolder?`<button id="toolNewFolder">${esc(t('tip.newFolder'))}</button>`:'')
  +(showFolderUpload?`<button id="toolUploadFolder">${esc(t('tip.uploadFolder'))}</button>`:'')
  +`</div>`,event.currentTarget);
 $('#toolDashboard').onclick=()=>{closeRowMenu();loadMetadataView('dashboard')};
 $('#toolRecent').onclick=()=>{closeRowMenu();loadMetadataView('recent')};
 $('#toolFavorites').onclick=()=>{closeRowMenu();loadMetadataView('favorites')};
 $('#toolDuplicates').onclick=()=>{closeRowMenu();showDuplicates()};
 $('#toolGallery')?.addEventListener('click',()=>{closeRowMenu();galleryButton?.click()});
 $('#toolGrid').onclick=()=>{closeRowMenu();viewButton?.click()};
 $('#toolCapacity').onclick=()=>{closeRowMenu();capacityButton?.click()};
 $('#toolRefresh').onclick=()=>{closeRowMenu();refreshButton?.click()};
 $('#toolSearch').onclick=()=>{closeRowMenu();const panel=$('#searchPanel');if(panel){panel.open=true;panel.querySelector('input')?.focus()}};
 $('#toolNewFolder')?.addEventListener('click',()=>{closeRowMenu();newFolder?.click()});
 $('#toolUploadFolder')?.addEventListener('click',()=>{folderInput?.click();closeRowMenu()});
});
$('#showDashboard').onclick=()=>loadMetadataView('dashboard');$('#showRecent').onclick=()=>loadMetadataView('recent');$('#showFavorites').onclick=()=>loadMetadataView('favorites');
function notificationStateText(config){if(!config.enabled)return t('notify.off');const p=config.provider;if(p.kind==='email')return t('notify.usingEmail',p.email_to);if(p.kind==='web_push')return t('notify.usingPush');return t('notify.using',p.destination_env)}
function notificationConfigDto(d){if(!exactDto(d,['enabled','provider'])||typeof d.enabled!=='boolean'||!d.provider)return false;const p=d.provider;if(p.kind==='webhook')return Object.keys(p).length===2&&typeof p.destination_env==='string';if(p.kind==='email')return Object.keys(p).length===8&&typeof p.email_to==='string'&&typeof p.smtp_host==='string'&&Number.isInteger(p.smtp_port)&&typeof p.smtp_security==='string'&&typeof p.smtp_from==='string'&&typeof p.smtp_username_env==='string'&&typeof p.smtp_password_env==='string';if(p.kind==='web_push')return Object.keys(p).length===1;return false}
// Minimal QR encoder (byte mode, version 1-10, level M). An authenticator needs a
// scannable code and pulling a library in for one screen is not worth the weight.
const QR_ECC_M={1:[10,1],2:[16,1],3:[26,1],4:[18,2],5:[24,2],6:[16,4],7:[18,4],8:[22,4],9:[22,5],10:[26,5]},
 QR_TOTAL={1:26,2:44,3:70,4:100,5:134,6:172,7:196,8:242,9:292,10:346},
 QR_ALIGN={1:[],2:[6,18],3:[6,22],4:[6,26],5:[6,30],6:[6,34],7:[6,22,38],8:[6,24,42],9:[6,26,46],10:[6,28,50]};
function qrGf(){const exp=new Uint8Array(512),log=new Uint8Array(256);let x=1;for(let i=0;i<255;i++){exp[i]=x;log[x]=i;x<<=1;if(x&256)x^=0x11d}for(let i=255;i<512;i++)exp[i]=exp[i-255];return{exp,log}}
const QR_GF=qrGf();
function qrMul(a,b){return a&&b?QR_GF.exp[QR_GF.log[a]+QR_GF.log[b]]:0}
function qrGenerator(degree){let poly=[1];for(let i=0;i<degree;i++){const next=new Array(poly.length+1).fill(0);for(let j=0;j<poly.length;j++){next[j]^=qrMul(poly[j],1);next[j+1]^=qrMul(poly[j],QR_GF.exp[i])}poly=next}return poly}
function qrRemainder(data,degree){const gen=qrGenerator(degree),rest=new Array(degree).fill(0);for(const byte of data){const factor=byte^rest[0];rest.shift();rest.push(0);for(let i=0;i<degree;i++)rest[i]^=qrMul(gen[i+1],factor)}return rest}
function qrCapacity(version){const [eccPerBlock,blocks]=QR_ECC_M[version];return QR_TOTAL[version]-eccPerBlock*blocks}
function qrEncodeData(text,version){const bytes=new TextEncoder().encode(text),bits=[],push=(value,length)=>{for(let i=length-1;i>=0;i--)bits.push((value>>i)&1)};
 push(4,4);push(bytes.length,version<10?8:16);for(const byte of bytes)push(byte,8);
 const capacityBits=qrCapacity(version)*8;if(bits.length>capacityBits)return null;
 for(let i=0;i<4&&bits.length<capacityBits;i++)bits.push(0);
 while(bits.length%8)bits.push(0);
 const data=[];for(let i=0;i<bits.length;i+=8)data.push(parseInt(bits.slice(i,i+8).join(''),2));
 for(let pad=0;data.length<qrCapacity(version);pad++)data.push(pad%2?0x11:0xec);
 const [eccPerBlock,blocks]=QR_ECC_M[version],shortLength=Math.floor(data.length/blocks),longBlocks=data.length%blocks,groups=[],eccGroups=[];
 let cursor=0;
 for(let b=0;b<blocks;b++){const length=shortLength+(b>=blocks-longBlocks?1:0),chunk=data.slice(cursor,cursor+length);cursor+=length;groups.push(chunk);eccGroups.push(qrRemainder(chunk,eccPerBlock))}
 const out=[],longest=shortLength+(longBlocks?1:0);
 for(let i=0;i<longest;i++)for(const group of groups)if(i<group.length)out.push(group[i]);
 for(let i=0;i<eccPerBlock;i++)for(const group of eccGroups)out.push(group[i]);
 return out}
function qrFormatBits(mask){let value=(0<<3)|mask,rest=value<<10;for(let i=0;i<5;i++)if(rest&(1<<(14-i)))rest^=0x537<<(4-i);return((value<<10)|(rest&0x3ff))^0x5412}
function qrVersionBits(version){let rest=version<<12;for(let i=0;i<6;i++)if(rest&(1<<(17-i)))rest^=0x1f25<<(5-i);return(version<<12)|(rest&0xfff)}
function qrMatrix(text){let version=1;while(version<=10&&new TextEncoder().encode(text).length+(version<10?2:3)>qrCapacity(version))version++;
 if(version>10)return null;
 const codewords=qrEncodeData(text,version);if(!codewords)return null;
 const size=version*4+17,grid=Array.from({length:size},()=>new Array(size).fill(null)),
  finder=(row,col)=>{for(let r=-1;r<8;r++)for(let c=-1;c<8;c++){const y=row+r,x=col+c;if(y<0||x<0||y>=size||x>=size)continue;const edge=Math.max(Math.abs(r-3),Math.abs(c-3));grid[y][x]=edge!==2&&edge!==4?1:0}};
 finder(0,0);finder(0,size-7);finder(size-7,0);
 for(const row of QR_ALIGN[version])for(const col of QR_ALIGN[version]){if(grid[row][col]!==null)continue;for(let r=-2;r<=2;r++)for(let c=-2;c<=2;c++)grid[row+r][col+c]=Math.max(Math.abs(r),Math.abs(c))!==1?1:0}
 for(let i=8;i<size-8;i++){if(grid[6][i]===null)grid[6][i]=i%2?0:1;if(grid[i][6]===null)grid[i][6]=i%2?0:1}
 grid[size-8][8]=1;
 const reserve=(y,x)=>{if(grid[y][x]===null)grid[y][x]=2};
 for(let i=0;i<9;i++){reserve(8,i);reserve(i,8)}
 for(let i=0;i<8;i++){reserve(8,size-1-i);reserve(size-1-i,8)}
 if(version>=7)for(let i=0;i<18;i++){reserve(Math.floor(i/3),size-11+(i%3));reserve(size-11+(i%3),Math.floor(i/3))}
 const mask=0,bitAt=index=>(codewords[index>>3]>>(7-(index&7)))&1;let bit=0,upward=true;
 for(let col=size-1;col>0;col-=2){if(col===6)col--;
  for(let step=0;step<size;step++){const row=upward?size-1-step:step;
   for(const x of [col,col-1]){if(grid[row][x]!==null)continue;
    let value=bit<codewords.length*8?bitAt(bit++):0;
    if(((row+x)%2)===0)value^=1;
    grid[row][x]=value}}
  upward=!upward}
 const format=qrFormatBits(mask),bitOf=index=>(format>>(14-index))&1;
 for(let i=0;i<6;i++)grid[8][i]=bitOf(i);
 grid[8][7]=bitOf(6);grid[8][8]=bitOf(7);grid[7][8]=bitOf(8);
 for(let i=9;i<15;i++)grid[14-i][8]=bitOf(i);
 for(let i=0;i<7;i++)grid[size-1-i][8]=bitOf(i);
 for(let i=7;i<15;i++)grid[8][size-15+i]=bitOf(i);
 if(version>=7){const info=qrVersionBits(version);for(let i=0;i<18;i++){const b=(info>>i)&1;grid[Math.floor(i/3)][size-11+(i%3)]=b;grid[size-11+(i%3)][Math.floor(i/3)]=b}}
 return grid.map(row=>row.map(cell=>cell===1?1:0))}
function qrDataUri(text){const grid=qrMatrix(text);if(!grid)return '';const size=grid.length,quiet=4,span=size+quiet*2,parts=[];
 for(let y=0;y<size;y++){let x=0;while(x<size){if(!grid[y][x]){x++;continue}let run=0;while(x+run<size&&grid[y][x+run])run++;parts.push(`M${x+quiet} ${y+quiet}h${run}v1h-${run}z`);x+=run}}
 const svg=`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${span} ${span}" shape-rendering="crispEdges"><rect width="${span}" height="${span}" fill="#ffffff"/><path fill="#101010" d="${parts.join('')}"/></svg>`;
 return 'data:image/svg+xml;base64,'+btoa(svg)}
function stepUpBase64ToBytes(value){const raw=atob(String(value).replace(/-/g,'+').replace(/_/g,'/'));return Uint8Array.from(raw,c=>c.charCodeAt(0))}
function stepUpBytesToBase64(value){return btoa(String.fromCharCode(...new Uint8Array(value))).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'')}
async function stepUpPasskey(purpose,target,signal){
 if(signal?.aborted)throw new DOMException('Cancelled','AbortError');
 if(typeof ShNASAndroid!=='undefined'&&typeof ShNASAndroid.beginPasskeyReauthentication==='function'){
  return new Promise((resolve,reject)=>{
   const requestId=crypto.randomUUID(),timeout=setTimeout(()=>finish(null,new Error(t('error.passkey-challenge-invalid'))),300000);
   const cleanup=()=>{clearTimeout(timeout);window.removeEventListener('shnas:android-step-up',onResult);signal?.removeEventListener('abort',onAbort)};
   const finish=(value,error)=>{cleanup();error?reject(error):resolve(value)};
   const onAbort=()=>{try{ShNASAndroid.cancelPasskeyReauthentication?.(requestId)}catch(_){}finish(null,new DOMException('Cancelled','AbortError'))};
   const onResult=event=>{const detail=event.detail||{};if(detail.request_id!==requestId)return;if(detail.error){const error=Error(t('error.'+detail.error));error.code=detail.error;finish(null,error)}else finish(detail.proof,null)};
   window.addEventListener('shnas:android-step-up',onResult);signal?.addEventListener('abort',onAbort,{once:true});
   try{if(!ShNASAndroid.beginPasskeyReauthentication(JSON.stringify({csrf,user:me?.username||'',guest:!!me?.guest,purpose,target,request_id:requestId})))finish(null,Error(t('error.step-up-method-unavailable')))}catch(error){finish(null,error)}
  });
 }
 if(!window.PublicKeyCredential||!navigator.credentials?.get)throw Error(t('error.step-up-method-unavailable'));
 const start=await post('/api/v2/passkeys/reauth/start',{v:1,purpose,target},{signal});
 const options={...start.options,challenge:stepUpBase64ToBytes(start.options.challenge),allowCredentials:(start.options.allowCredentials||[]).map(item=>({...item,id:stepUpBase64ToBytes(item.id)}))};
 const credential=await navigator.credentials.get({publicKey:options,signal});
 if(!credential)throw Error(t('error.passkey-verification-failed'));
 const response=credential.response;
 return post('/api/v2/passkeys/reauth/finish',{v:1,challenge_id:start.challenge_id,credential:{id:credential.id,rawId:stepUpBytesToBase64(credential.rawId),type:credential.type,response:{authenticatorData:stepUpBytesToBase64(response.authenticatorData),clientDataJSON:stepUpBytesToBase64(response.clientDataJSON),signature:stepUpBytesToBase64(response.signature),userHandle:response.userHandle?stepUpBytesToBase64(response.userHandle):null},extensions:credential.getClientExtensionResults()}},{signal});
}
let stepUpPendingAbort=null;
async function requestStepUp(purpose,target='',options={}){
 const generation=sessionGeneration,controller=new AbortController(),external=options.signal;
 stepUpPendingAbort?.();
 let cancel=()=>controller.abort();stepUpPendingAbort=cancel;
 const onExternal=()=>cancel();external?.addEventListener('abort',onExternal,{once:true});
 try{
  if(external?.aborted)controller.abort();
  if(controller.signal.aborted)throw new DOMException('Cancelled','AbortError');
  const methods=await json('/api/v2/security/reauth/methods',{signal:controller.signal});
  if(controller.signal.aborted||generation!==sessionGeneration)throw new DOMException('Cancelled','AbortError');
  if(methods.v!==1||typeof methods.totp!=='boolean'||typeof methods.passkey!=='boolean'||typeof methods.existing_factor_required!=='boolean')throw Error(t('error.badResponse',t('stepup.title')));
  return await new Promise((resolve,reject)=>{
   let settled=false,observer=null;
  modal(`<h2 id="modalTitle">${esc(t('stepup.title'))}</h2><p class="muted">${esc(t('stepup.hint'))}</p>${['totp-enroll','totp-disable','passkey-register','passkey-revoke','admin-totp-reset'].includes(purpose)?`<p class="muted">${esc(t('stepup.impact'))}</p>`:''}${methods.federated?`<p class="muted">${esc(t('stepup.federated'))}</p>`:''}<form id="stepUpForm" class="form">${methods.totp?`<label>${esc(t('stepup.totp'))}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required autofocus></label>`:!methods.existing_factor_required?`<label>${esc(t('stepup.password'))}<input name="current_password" type="password" autocomplete="current-password" required autofocus></label>`:''}${methods.totp||!methods.existing_factor_required?`<button type="submit" class="lime">${esc(t('stepup.confirm'))}</button>`:''}${methods.passkey?`<button type="button" id="stepUpPasskey">${esc(t('stepup.passkey'))}</button>`:''}<button type="button" id="stepUpCancel">${esc(t('upload.action.cancel'))}</button><p id="stepUpStatus" class="error" role="alert"></p></form>`);
   const dialog=$('#modal'),form=$('#stepUpForm'),status=$('#stepUpStatus');
   const owns=()=>dialog.querySelector('#stepUpForm')===form;
   const cleanup=()=>{observer?.disconnect();dialog.removeEventListener('close',onClose);for(const input of form.querySelectorAll('input'))input.value=''};
   cancel=()=>{if(settled)return;settled=true;controller.abort();const owned=owns();cleanup();if(owned&&dialog.open)dialog.close();reject(new DOMException('Cancelled','AbortError'))};
   stepUpPendingAbort=cancel;
   const onClose=()=>{if(dialog.open&&owns())return;cancel()};
   dialog.addEventListener('close',onClose);
   observer=new MutationObserver(()=>{if(!owns())cancel()});observer.observe($('#modalBody'),{childList:true});
   $('#stepUpCancel').onclick=cancel;
   const verify=async mode=>{
    if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
    for(const button of form.querySelectorAll('button:not(#stepUpCancel)'))button.disabled=true;status.textContent=t('stepup.working');
    try{
     const value=mode==='passkey'?await stepUpPasskey(purpose,target,controller.signal):await post('/api/v2/security/reauth',{v:1,purpose,target,method:methods.totp?'totp':'password',code:form.elements.code?.value?.trim()||'',current_password:form.elements.current_password?.value||''},{signal:controller.signal});
     if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
     if(!exactEnvelope(value,['v','step_up_token','purpose','target','expires'])||value.v!==1||value.purpose!==purpose||(target&&value.target!==target)||!Number.isInteger(value.expires)||typeof value.step_up_token!=='string'||!/^[A-Za-z0-9_-]{32,128}$/.test(value.step_up_token))throw Error(t('error.badResponse',t('stepup.title')));
     settled=true;cleanup();status.textContent='';if(options.closeOnSuccess===true&&owns()&&generation===sessionGeneration&&dialog.open)dialog.close();resolve(value.step_up_token);
    }catch(error){if(settled)return;if(error.name==='AbortError'||!owns()||generation!==sessionGeneration){cancel();return}status.textContent=error.name==='NotAllowedError'?t('error.passkey-verification-failed'):error.message;for(const button of form.querySelectorAll('button'))button.disabled=false}
   };
   form.onsubmit=event=>{event.preventDefault();verify('code')};
   if($('#stepUpPasskey'))$('#stepUpPasskey').onclick=()=>verify('passkey');
  });
 }finally{external?.removeEventListener('abort',onExternal);if(stepUpPendingAbort===cancel)stepUpPendingAbort=null}
}
function securityStatusDto(d){return exactEnvelope(d,['totp_enabled','totp_pending','totp_available','recovery_unused','recovery_total'])&&typeof d.totp_enabled==='boolean'&&typeof d.totp_pending==='boolean'&&typeof d.totp_available==='boolean'&&Number.isInteger(d.recovery_unused)&&Number.isInteger(d.recovery_total)&&d.recovery_unused>=0&&d.recovery_total>=d.recovery_unused}
function totpSetupDto(d){if(!exactEnvelope(d,['secret','otpauth_uri','enrollment_id'])||typeof d.enrollment_id!=='string'||!/^[A-Za-z0-9_-]{20,128}$/.test(d.enrollment_id)||typeof d.secret!=='string'||!/^[A-Z2-7]{16,128}$/.test(d.secret)||typeof d.otpauth_uri!=='string')return false;try{const uri=new URL(d.otpauth_uri);return uri.protocol==='otpauth:'&&uri.hostname==='totp'&&uri.pathname.length>1&&uri.searchParams.get('secret')===d.secret&&uri.searchParams.get('issuer')==='shNAS'}catch{return false}}
function recoveryDto(d,fields=['recovery_codes']){return exactEnvelope(d,fields)&&Array.isArray(d.recovery_codes)&&d.recovery_codes.length>0&&d.recovery_codes.every(code=>typeof code==='string'&&code.length>0)}
function showRecoveryCodes(codes){modal(`<h2 id="modalTitle">${esc(t('security.recovery'))}</h2><p class="muted">${esc(t('security.recoveryOnce'))}</p><pre id="transientCodes" class="recovery-codes"></pre>`);$('#transientCodes').textContent=codes.join('\n')}
function showTotpSetup(uri,secret,enrollmentId){modal(`<h2 id="modalTitle">${esc(t('totp.setupTitle'))}</h2><p class="muted">${esc(t('totp.setupHint'))}</p><div class="totp-handoff"><figure class="totp-qr"><img id="totpQr" alt="${esc(t('totp.qrAlt'))}" width="212" height="212"><figcaption class="muted">${esc(t('totp.qrHint'))}</figcaption></figure><a id="totpAppLink" class="button-link lime">${esc(t('totp.openApp'))}</a><label>${esc(t('totp.secret'))}<input id="totpSecret" readonly autocomplete="off" spellcheck="false"></label><button id="copyTotpSecret" type="button">${esc(t('totp.copySecret'))}</button></div><form id="totpVerify" class="form"><label>${esc(t('totp.code'))}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required autofocus></label><button class="lime">${esc(t('totp.verify'))}</button></form>`);totpHandoffActive=true;totpEnrollmentId=enrollmentId;$('#totpAppLink').href=uri;$('#totpSecret').value=secret;const qr=qrDataUri(uri),qrImage=$('#totpQr');if(qr)qrImage.src=qr;else qrImage.closest('.totp-qr').classList.add('hidden');$('#copyTotpSecret').onclick=async()=>{try{await navigator.clipboard.writeText(secret);toast(t('totp.secretCopied'))}catch{toast(t('totp.secretCopyFailed'),true)}}}
async function revokeAccess(kind,id){
 if(!confirm(t(kind==='session'?'security.confirmRevokeSession':'security.confirmRevokeDevice')))return;
 try{await request(`/api/v2/${kind==='session'?'sessions':'devices'}/${encodeURIComponent(id)}`,{method:'DELETE'});toast(t('security.revoked'));loadSecurity()}catch(e){toast(e.message,true)}
}
async function loadSecurity(){const status=$('#securityStatus'),renderRows=(target,empty,rows,label,kind)=>{if(!Array.isArray(rows))throw Error(t('error.badResponse',label));rowList(target,rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.label||x.id||t('security.unnamed'))}</b><small>${dateTime(x.last_seen||x.created)}${x.expires?` · ${esc(t('security.expires',dateTime(x.expires)))}`:''}${x.revoked?` · ${esc(t('security.revoked'))}`:''}</small></div>${x.revoked?'':`<button data-revoke-${kind}="${esc(x.id)}" class="danger">${esc(t('security.revokeAction'))}</button>`}</article>`);for(const button of $$(`[data-revoke-${kind}]`))button.onclick=()=>revokeAccess(kind,button.dataset[kind==='session'?'revokeSession':'revokeDevice']);$(empty).classList.toggle('hidden',!!rows.length)};$('#totpState').after($('#totpStatus'));$('#sessionsList').before($('#sessionsStatus'));$('#devicesList').before($('#devicesStatus'));status.classList.add('hidden');$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);const results=await Promise.allSettled([json('/api/v2/security/status'),json('/api/v2/sessions'),json('/api/v2/devices'),capabilities.notifications?json('/api/v2/notifications/config'):Promise.resolve(null)]);const [security,sessions,devices,notifications]=results;if(security.status==='fulfilled'){try{const d=security.value;if(!securityStatusDto(d))throw Error(t('error.badResponse',t('security.totp')));const enabled=d.totp_enabled,available=capabilities.totp&&d.totp_available;$('#totpState').textContent=!available?t('totp.unavailable'):enabled?t('totp.enabled'):d.totp_pending?t('totp.pending'):t('totp.disabled');$('#totpEnroll').classList.toggle('hidden',!available);$('#totpEnroll').textContent=d.totp_pending?t('security.totpRestart'):enabled?t('stepup.replaceTotp'):t('security.totpSetup');$('#totpResume').classList.toggle('hidden',!available||!d.totp_pending);$('#totpDisable').classList.toggle('hidden',!enabled||!available);$('#recoveryCard').classList.toggle('hidden',!enabled||!available);$('#recoveryRemaining').textContent=enabled?t('security.recoveryRemaining',d.recovery_unused,d.recovery_total):'';$('#recoveryRemaining').classList.toggle('warn',enabled&&d.recovery_unused<=2);$('#totpStatus').textContent=''}catch(e){$('#totpStatus').textContent=t('security.totpFailed',e.message)}}else $('#totpStatus').textContent=t('security.totpFailed',security.reason.message);if(sessions.status==='fulfilled'){try{renderRows('#sessionsList','#sessionsEmpty',sessions.value.sessions,t('security.sessions'),'session');$('#sessionsStatus').textContent=''}catch(e){$('#sessionsStatus').textContent=t('security.sessionsFailed',e.message)}}else $('#sessionsStatus').textContent=t('security.sessionsFailed',sessions.reason.message);if(devices.status==='fulfilled'){try{renderRows('#devicesList','#devicesEmpty',devices.value.devices,t('security.devices'),'device');$('#devicesStatus').textContent=''}catch(e){$('#devicesStatus').textContent=t('security.devicesFailed',e.message)}}else $('#devicesStatus').textContent=t('security.devicesFailed',devices.reason.message);if(capabilities.notifications){if(notifications.status==='fulfilled'&&notificationConfigDto(notifications.value)){$('#notificationState').textContent=notificationStateText(notifications.value)}else{$('#notificationState').textContent=t('notify.unavailable')}}}
loadSecurity=async function(){
 const status=$('#securityStatus');
 const renderRows=(target,empty,rows,kind)=>{
  if(!Array.isArray(rows))throw Error(t('error.badResponse',kind==='session'?t('security.sessions'):t('security.devices')));
  rowList(target,rows,x=>{
   const current=x.current?` · ${esc(t('device.thisDevice'))}`:'';
   const label=kind==='session'?(x.device_label||t('device.unknown')):(x.label||t('device.unknown'));
   const last=x.device_last_seen||x.last_seen||x.created;
   const extra=kind==='device'?t('device.sessions',Number(x.session_count||0)):(x.device_id?t('device.id',String(x.device_id).slice(0,12)):t('device.unknown'));
   return `<article class="lifecycle-row"><div><b>${esc(label)}${current}</b><small>${esc(extra)} · ${esc(t('device.lastSeen',dateTime(last)))}${kind==='device'?` · ${esc(t('device.created',dateTime(x.created)))}`:''}${x.expires?` · ${esc(t('security.expires',dateTime(x.expires)))}`:''}${x.revoked?` · ${esc(t('device.revoked'))}`:''}</small></div>${x.revoked?'':`<button data-revoke-${kind}="${esc(x.id)}" class="danger">${esc(t('security.revokeAction'))}</button>`}</article>`;
  });
  for(const button of $$(`[data-revoke-${kind}]`))button.onclick=()=>revokeAccess(kind,button.dataset[kind==='session'?'revokeSession':'revokeDevice']);
  $(empty).classList.toggle('hidden',!!rows.length);
 };
 $('#totpState').after($('#totpStatus'));$('#sessionsList').before($('#sessionsStatus'));$('#devicesList').before($('#devicesStatus'));status.classList.add('hidden');$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);
 const results=await Promise.allSettled([json('/api/v2/security/status'),json('/api/v2/sessions'),json('/api/v2/devices'),capabilities.notifications?json('/api/v2/notifications/config'):Promise.resolve(null)]);const [security,sessions,devices,notifications]=results;
 if(security.status==='fulfilled'){try{const d=security.value;if(!securityStatusDto(d))throw Error(t('error.badResponse',t('security.totp')));const enabled=d.totp_enabled,available=capabilities.totp&&d.totp_available;$('#totpState').textContent=!available?t('totp.unavailable'):enabled?t('totp.enabled'):d.totp_pending?t('totp.pending'):t('totp.disabled');$('#totpEnroll').classList.toggle('hidden',!available);$('#totpEnroll').textContent=d.totp_pending?t('security.totpRestart'):enabled?t('stepup.replaceTotp'):t('security.totpSetup');$('#totpResume').classList.toggle('hidden',!available||!d.totp_pending);$('#totpDisable').classList.toggle('hidden',!enabled||!available);$('#recoveryCard').classList.toggle('hidden',!enabled||!available);$('#recoveryRemaining').textContent=enabled?t('security.recoveryRemaining',d.recovery_unused,d.recovery_total):'';$('#recoveryRemaining').classList.toggle('warn',enabled&&d.recovery_unused<=2);$('#totpStatus').textContent=''}catch(error){$('#totpStatus').textContent=t('security.totpFailed',error.message)}}else $('#totpStatus').textContent=t('security.totpFailed',security.reason.message);
 if(sessions.status==='fulfilled'){try{renderRows('#sessionsList','#sessionsEmpty',sessions.value.sessions,'session');$('#sessionsStatus').textContent=''}catch(error){$('#sessionsStatus').textContent=t('security.sessionsFailed',error.message)}}else $('#sessionsStatus').textContent=t('security.sessionsFailed',sessions.reason.message);
 if(devices.status==='fulfilled'){try{renderRows('#devicesList','#devicesEmpty',devices.value.devices,'device');$('#devicesStatus').textContent=''}catch(error){$('#devicesStatus').textContent=t('security.devicesFailed',error.message)}}else $('#devicesStatus').textContent=t('security.devicesFailed',devices.reason.message);
 if(capabilities.notifications){if(notifications.status==='fulfilled'&&notificationConfigDto(notifications.value))$('#notificationState').textContent=notificationStateText(notifications.value);else $('#notificationState').textContent=t('notify.unavailable')}
};
$('#refreshSecurity').onclick=loadSecurity;
$('#totpEnroll').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-enroll');const d=await post('/api/v2/security/totp/enroll',{step_up_token:proof});if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=async e=>{e.preventDefault();try{const result=await post('/api/v2/security/totp/confirm',{code:e.target.code.value,enrollment_id:d.enrollment_id});if(!recoveryDto(result,['enabled','recovery_codes'])||result.enabled!==true)throw Error(t('error.badResponse',t('security.recovery')));totpHandoffActive=false;totpEnrollmentId='';$('#modal').close();loadSecurity();showRecoveryCodes(result.recovery_codes);toast(t('totp.activated'))}catch(err){toast(err.message,true)}}}catch(e){toast(e.message,true)}};
$('#totpResume').onclick=async()=>{try{const d=await json('/api/v2/security/totp/pending');if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=async e=>{e.preventDefault();try{const result=await post('/api/v2/security/totp/confirm',{code:e.target.code.value,enrollment_id:d.enrollment_id});if(!recoveryDto(result,['enabled','recovery_codes'])||result.enabled!==true)throw Error(t('error.badResponse',t('security.recovery')));totpHandoffActive=false;totpEnrollmentId='';$('#modal').close();loadSecurity();showRecoveryCodes(result.recovery_codes);toast(t('totp.activated'))}catch(error){toast(error.message,true)}}}catch(error){toast(error.message,true)}};
$('#totpDisable').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-disable');const d=await post('/api/v2/security/totp/disable',{step_up_token:proof});if(!exactEnvelope(d,['enabled'])||d.enabled!==false)throw Error(t('error.badResponse',t('security.totp')));$('#modal').close();loadSecurity();toast(t('totp.disabled2'))}catch(error){if(error.name!=='AbortError')toast(error.message,true)}};
$('#recoveryCodes').onclick=async()=>{if(!capabilities.totp)return;try{const d=await post('/api/v2/security/recovery/regenerate',{});if(!recoveryDto(d))throw Error(t('error.badResponse',t('security.recovery')));showRecoveryCodes(d.recovery_codes)}catch(e){toast(e.message,true)}};
// Web push, browser side.
//
// The VAPID public key has to reach pushManager.subscribe as raw bytes, not
// base64, so it is decoded here. Browsers hand out unpadded URL-safe base64,
// which atob cannot read directly.
function pushKeyBytes(value){const normalized=String(value).replace(/-/g,"+").replace(/_/g,"/");const padded=normalized+"=".repeat((4-normalized.length%4)%4);const raw=atob(padded);const out=new Uint8Array(raw.length);for(let i=0;i<raw.length;i+=1)out[i]=raw.charCodeAt(i);return out}
function pushSupported(){return "serviceWorker" in navigator&&"PushManager" in window&&"Notification" in window}
// Register this browser. Returns a message key on failure so the caller can
// show one toast rather than each step inventing its own wording.
async function pushSubscribe(){if(!pushSupported())return "notify.pushUnsupported";let key;try{const d=await json("/api/v2/notifications/push/key");if(!d||d.configured!==true||typeof d.public_key!=="string"||!d.public_key)return "notify.pushNotConfigured";key=d.public_key}catch(e){return "notify.pushNotConfigured"}const permission=await Notification.requestPermission();if(permission!=="granted")return "notify.pushDenied";const registration=await navigator.serviceWorker.ready;let subscription=await registration.pushManager.getSubscription();
// A subscription made against a different application key cannot be reused,
// and re-subscribing with a new key silently fails on some browsers, so the
// stale one is dropped first.
if(subscription){const existing=subscription.options&&subscription.options.applicationServerKey;const wanted=pushKeyBytes(key);const same=existing&&new Uint8Array(existing).every((b,i)=>b===wanted[i])&&new Uint8Array(existing).length===wanted.length;if(!same){try{await subscription.unsubscribe()}catch(e){}subscription=null}}
if(!subscription)subscription=await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:pushKeyBytes(key)});const raw=subscription.toJSON();if(!raw||!raw.endpoint||!raw.keys||!raw.keys.p256dh||!raw.keys.auth)return "notify.pushUnsupported";await json("/api/v2/notifications/push/subscribe",{method:"POST",body:{v:1,endpoint:raw.endpoint,keys:{p256dh:raw.keys.p256dh,auth:raw.keys.auth},label:pushLabel()}});return ""}
// A short, human label so a person can tell their phone from their laptop in
// the list. Deliberately coarse: the full user agent string is fingerprinting.
function pushLabel(){const ua=navigator.userAgent||"";const platform=/Android/i.test(ua)?"Android":/iPhone|iPad|iPod/i.test(ua)?"iOS":/Macintosh/i.test(ua)?"macOS":/Windows/i.test(ua)?"Windows":/Linux/i.test(ua)?"Linux":"";const browser=/Edg\//.test(ua)?"Edge":/OPR\//.test(ua)?"Opera":/Chrome\//.test(ua)?"Chrome":/Firefox\//.test(ua)?"Firefox":/Safari\//.test(ua)?"Safari":"";return [browser,platform].filter(Boolean).join(" ")||"Browser"}
async function pushUnsubscribe(){const body={v:1};if(pushSupported()){try{const registration=await navigator.serviceWorker.ready;const subscription=await registration.pushManager.getSubscription();if(subscription){body.endpoint=subscription.endpoint;try{await subscription.unsubscribe()}catch(e){}}}catch(e){}}if(!body.endpoint)return false;await json("/api/v2/notifications/push/unsubscribe",{method:"POST",body});return true}

$('#notificationSettings').onclick=async()=>{if(!capabilities.notifications)return;try{const current=await json('/api/v2/notifications/config');if(!notificationConfigDto(current))throw Error(t('error.badResponse',t('security.notifications')));const p=current.provider,isEmail=p.kind==='email';const envPattern='[A-Z_][A-Z0-9_]{0,127}';modal('<h2 id="modalTitle">'+esc(t('security.notificationSettings'))+'</h2>'+'<form id="notificationForm" class="form">'+'<label><input name="enabled" type="checkbox"> '+esc(t('notify.enable'))+'</label>'+'<label>'+esc(t('notify.channel'))+'<select name="channel">'+'<option value="webhook">'+esc(t('notify.channelWebhook'))+'</option>'+'<option value="email">'+esc(t('notify.channelEmail'))+'</option>'+'<option value="web_push">'+esc(t('notify.channelPush'))+'</option>'+'</select></label>'+'<div id="notifyWebhookFields">'+'<label>'+esc(t('notify.destinationEnv'))+'<input name="destinationEnv" autocomplete="off" pattern="'+envPattern+'"></label>'+'<p class="muted">'+esc(t('notify.hint'))+'</p></div>'+'<div id="notifyEmailFields">'+'<label>'+esc(t('notify.emailTo'))+'<input name="emailTo" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpHost'))+'<input name="smtpHost" autocomplete="off" spellcheck="false"></label>'+'<label>'+esc(t('notify.smtpSecurity'))+'<select name="smtpSecurity">'+'<option value="starttls">'+esc(t('notify.securityStarttls'))+'</option>'+'<option value="implicit_tls">'+esc(t('notify.securityImplicit'))+'</option>'+'</select></label>'+'<label>'+esc(t('notify.smtpPort'))+'<input name="smtpPort" type="number" min="1" max="65535" inputmode="numeric"></label>'+'<label>'+esc(t('notify.smtpFrom'))+'<input name="smtpFrom" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpUsernameEnv'))+'<input name="smtpUsernameEnv" autocomplete="off" pattern="'+envPattern+'"></label>'+'<label>'+esc(t('notify.smtpPasswordEnv'))+'<input name="smtpPasswordEnv" autocomplete="off" pattern="'+envPattern+'"></label>'+'<p class="muted">'+esc(t('notify.emailHint'))+'</p></div>'+'<div id="notifyPushFields">'+'<p class="muted">'+esc(t('notify.pushHint'))+'</p>'+'<p id="notifyPushState" class="muted"></p>'+'<div class="row">'+'<button type="button" id="notifyPushEnable">'+esc(t('notify.pushSubscribe'))+'</button>'+'<button type="button" id="notifyPushRemove">'+esc(t('notify.pushUnsubscribe'))+'</button>'+'<button type="button" id="notifyPushTest">'+esc(t('notify.pushTest'))+'</button>'+'</div></div>'+'<button class="lime">'+esc(t('action.save'))+'</button></form>');const form=$('#notificationForm');form.enabled.checked=current.enabled;form.channel.value=isEmail?'email':'webhook';form.destinationEnv.value=isEmail?'':p.destination_env;form.emailTo.value=isEmail?p.email_to:'';form.smtpHost.value=isEmail?p.smtp_host:'';form.smtpPort.value=isEmail?String(p.smtp_port):'587';form.smtpSecurity.value=isEmail&&p.smtp_security==='implicit_tls'?'implicit_tls':'starttls';form.smtpFrom.value=isEmail?p.smtp_from:'';form.smtpUsernameEnv.value=isEmail?p.smtp_username_env:'';form.smtpPasswordEnv.value=isEmail?p.smtp_password_env:'';const refreshPushState=async()=>{const target=$('#notifyPushState');if(!target)return;try{const d=await json('/api/v2/notifications/push/subscriptions');const rows=Array.isArray(d.subscriptions)?d.subscriptions:[];target.textContent=rows.length?t('notify.pushDevices',rows.length)+' · '+rows.map(x=>x.label||t('label.unknown')).join(', '):t('notify.pushNone')}catch(e){target.textContent=t('notify.pushNone')}};const syncFields=()=>{const channel=form.channel.value,email=channel==='email',push=channel==='web_push';$('#notifyWebhookFields').classList.toggle('hidden',email||push);$('#notifyEmailFields').classList.toggle('hidden',!email);$('#notifyPushFields').classList.toggle('hidden',!push);if(push)refreshPushState()};form.channel.onchange=syncFields;syncFields();$('#notifyPushEnable').onclick=async()=>{try{const problem=await pushSubscribe();if(problem){toast(t(problem),true);return}toast(t('notify.pushSubscribed'));refreshPushState()}catch(e){toast(e.message,true)}};$('#notifyPushRemove').onclick=async()=>{try{const removed=await pushUnsubscribe();toast(removed?t('notify.pushRemoved'):t('notify.pushNone'),!removed);refreshPushState()}catch(e){toast(e.message,true)}};$('#notifyPushTest').onclick=async()=>{try{await json('/api/v2/notifications/push/test',{method:'POST',body:{v:1}});toast(t('notify.pushTestQueued'))}catch(e){toast(e.message,true)}};form.onsubmit=async e=>{e.preventDefault();const enabled=form.enabled.checked,channel=form.channel.value;let provider;if(channel==='email'){const email_to=form.emailTo.value.trim(),smtp_host=form.smtpHost.value.trim(),smtp_from=form.smtpFrom.value.trim();const smtp_username_env=form.smtpUsernameEnv.value.trim(),smtp_password_env=form.smtpPasswordEnv.value.trim();const smtp_port=Number(form.smtpPort.value)||587;if(enabled){if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(email_to)){toast(t('notify.badEmail'),true);return}if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(smtp_from)){toast(t('notify.badEmail'),true);return}if(!smtp_host){toast(t('notify.badHost'),true);return}if(!new RegExp('^'+envPattern+'$').test(smtp_username_env)||!new RegExp('^'+envPattern+'$').test(smtp_password_env)){toast(t('notify.badEnv'),true);return}}provider={kind:'email',email_to,smtp_host,smtp_port,smtp_security:form.smtpSecurity.value,smtp_from,smtp_username_env,smtp_password_env}}else if(channel==='web_push'){provider={kind:'web_push'}}else{const destination_env=form.destinationEnv.value.trim();if(enabled&&!new RegExp('^'+envPattern+'$').test(destination_env)){toast(t('notify.badEnv'),true);return}provider={kind:'webhook',destination_env:enabled?destination_env:''}}try{const saved=await post('/api/v2/notifications/config',{v:1,enabled,provider});if(!notificationConfigDto(saved))throw Error(t('error.badResponse',t('security.notifications')));$('#modal').close();loadSecurity();toast(t('notify.saved'))}catch(error){toast(error.message,true)}}}catch(e){toast(e.message,true)}};
async function loadDashboard(){try{const d=await json('/api/v2/admin/system'),storage=d.storage;if(!storage||!Number.isFinite(storage.total)||!Number.isFinite(storage.used)||!Number.isFinite(storage.free)||!Number.isInteger(d.users))throw Error(t('error.badResponse',t('monitor.title')));const cards=[[t('dash.used'),`${fmt(storage.used)} / ${fmt(storage.total)}`],[t('dash.free'),fmt(storage.free)],[t('dash.users'),String(d.users)]];$('#systemDashboard').innerHTML=cards.map(([k,v])=>`<article><p class="kicker">${esc(k)}</p><strong>${esc(v)}</strong></article>`).join('')}catch(e){$('#systemDashboard').innerHTML=`<p class="muted">${esc(t('monitor.loadFailed',e.message))}</p>`}}
async function loadAudit(){const status=$('#auditStatus');status.textContent=t('audit.loading');try{const d=await json('/api/v2/audit?limit=100'),rows=d.events;if(!Array.isArray(rows))throw Error(t('error.badResponse',t('audit.title')));rowList('#auditList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(actionLabel(x.action)||t('audit.unknownAction'))}</b><small>${dateTime(x.created)} · ${esc(x.actor_id||t('label.unknown'))} ${x.path?`· ${esc(x.path)}`:''}</small></div></article>`);status.textContent=rows.length?t('audit.count',rows.length):'기록이 없습니다.'}catch(e){status.textContent=t('audit.loadFailed',e.message)}}$('#exportAudit').onclick=()=>{location.href='/api/v2/audit.csv?limit=100'};
// Calendar and Contacts (schema61 CalDAV/CardDAV surface).
// Both views stay hidden until the server reports the opt-in PIM capability.
Object.assign(STRINGS.ko,{
 'calendar.agenda':'선택한 날짜','calendar.more':n=>`외 ${n}개`,'calendar.addOnDate':date=>`${date}에 일정 추가`,'calendar.selectDate':(date,count)=>`${date} 선택 · 일정 ${count}개`,'calendar.dayCount':n=>`${n}개`,'calendar.localProvider':'shNAS','calendar.navigation':'달력 이동','calendar.emptyTitle':'이 날은 일정이 없습니다.','calendar.emptyBody':'새 일정을 추가하거나 다른 날짜를 선택하세요.','calendar.count':n=>`이번 달 ${n}개`,
 'contacts.view':'상세','contacts.details':'연락처 상세','contacts.emailAction':'이메일 보내기','contacts.callAction':'전화 걸기',
 'contacts.noResultsTitle':'검색 결과가 없습니다.','contacts.noResultsBody':'다른 이름, 이메일 또는 전화번호로 검색해 보세요.',
 'googleCalendar.title':'Google Calendar','googleCalendar.notInstalled':'앱스토어에서 Google Calendar 앱을 설치하면 이 달력과 동기화할 수 있습니다.','googleCalendar.disabled':'관리자가 Google Calendar 앱을 중지했습니다.','googleCalendar.adminSetup':'Google OAuth 설정이 필요합니다. 관리자가 Client ID와 Client Secret을 서버에 설정해야 합니다.','googleCalendar.notConnected':'Google 계정을 연결하면 Google 달력이 여기에 나타납니다.','googleCalendar.connect':'Google 계정 연결','googleCalendar.disconnect':'연결 해제','googleCalendar.sync':'지금 동기화','googleCalendar.syncing':'동기화 중…','googleCalendar.connected':'Google 계정이 연결되었습니다.','googleCalendar.disconnected':'Google Calendar 연결을 해제했습니다.','googleCalendar.calendars':n=>`Google 달력 ${n}개`,'googleCalendar.pending':n=>`동기화 대기 ${n}개`,'googleCalendar.synced':'Google Calendar 동기화를 실행했습니다.','googleCalendar.lastSync':value=>`마지막 동기화 ${value}`,'googleCalendar.readOnly':'Google에서 읽기 전용으로 공유된 달력입니다.','googleCalendar.provider':'Google','googleCalendar.oauthDenied':'Google 계정 연결이 취소되었습니다.','googleCalendar.oauthError':'Google 계정 연결을 완료하지 못했습니다.','googleCalendar.adminRedirect':value=>`OAuth 리디렉션 URI: ${value}`,'googleCalendar.confirmDisconnect':'Google Calendar 연결을 해제할까요? shNAS에 미러링된 Google 일정도 제거됩니다.','googleCalendar.details':'일정 상세','googleCalendar.readOnlyShort':'읽기 전용'
});
Object.assign(STRINGS.en,{
 'calendar.agenda':'Selected date','calendar.more':n=>`+${n} more`,'calendar.addOnDate':date=>`Add an event on ${date}`,'calendar.selectDate':(date,count)=>`Select ${date} · ${count} event${count===1?'':'s'}`,'calendar.dayCount':n=>`${n} event${n===1?'':'s'}`,'calendar.localProvider':'shNAS','calendar.navigation':'Calendar navigation','calendar.emptyTitle':'No events on this day.','calendar.emptyBody':'Add an event or select another date.','calendar.count':n=>`${n} this month`,
 'contacts.view':'Details','contacts.details':'Contact details','contacts.emailAction':'Send email','contacts.callAction':'Call',
 'contacts.noResultsTitle':'No matching contacts.','contacts.noResultsBody':'Try another name, email address, or phone number.',
 'googleCalendar.title':'Google Calendar','googleCalendar.notInstalled':'Install the Google Calendar app from the App Store to sync this calendar.','googleCalendar.disabled':'An administrator has disabled the Google Calendar app.','googleCalendar.adminSetup':'Google OAuth setup is required. An administrator must configure the Client ID and Client Secret on the server.','googleCalendar.notConnected':'Connect a Google account to show its calendars here.','googleCalendar.connect':'Connect Google account','googleCalendar.disconnect':'Disconnect','googleCalendar.sync':'Sync now','googleCalendar.syncing':'Syncing…','googleCalendar.connected':'Google account connected.','googleCalendar.disconnected':'Google Calendar disconnected.','googleCalendar.calendars':n=>`${n} Google calendars`,'googleCalendar.pending':n=>`${n} pending sync`,'googleCalendar.synced':'Google Calendar sync completed.','googleCalendar.lastSync':value=>`Last sync ${value}`,'googleCalendar.readOnly':'This calendar is shared as read-only by Google.','googleCalendar.provider':'Google','googleCalendar.oauthDenied':'Google account connection was cancelled.','googleCalendar.oauthError':'Could not complete the Google account connection.','googleCalendar.adminRedirect':value=>`OAuth redirect URI: ${value}`,'googleCalendar.confirmDisconnect':'Disconnect Google Calendar? Google events mirrored into shNAS will also be removed.','googleCalendar.details':'Event details','googleCalendar.readOnlyShort':'Read only'
});
let pimCalendars=[],pimAddressBooks=[],pimEvents=[],pimContacts=[],calendarLoadGeneration=0,calendarAbort=null,contactsLoadGeneration=0,contactsAbort=null;
let calendarCollectionId='',contactsCollectionId='',contactQuery='',contactSearchTimer=null;
let calendarAnchor=startOfMonth(new Date()),calendarSelectedDateKey=localDateKey(new Date());
function startOfMonth(date){return new Date(date.getFullYear(),date.getMonth(),1,0,0,0,0)}
function addMonths(date,delta){return new Date(date.getFullYear(),date.getMonth()+delta,1,0,0,0,0)}
function addDays(date,delta){const next=new Date(date);next.setDate(next.getDate()+delta);return next}
function localDateKey(date){const pad=value=>String(value).padStart(2,'0');return date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())}
function utcDateKey(seconds){if(seconds===null||seconds===undefined)return '';const date=new Date(seconds*1000),pad=value=>String(value).padStart(2,'0');return date.getUTCFullYear()+'-'+pad(date.getUTCMonth()+1)+'-'+pad(date.getUTCDate())}
function dateFromKey(key){const parts=String(key||'').split('-').map(Number);return parts.length===3&&parts.every(Number.isFinite)?new Date(parts[0],parts[1]-1,parts[2],0,0,0,0):null}
function utcDateEpoch(key){const parts=String(key||'').split('-').map(Number);if(parts.length!==3||!parts.every(Number.isFinite))return null;const value=Date.UTC(parts[0],parts[1]-1,parts[2],0,0,0,0);return Number.isFinite(value)?Math.floor(value/1000):null}
function pimGuest(){return !!me?.guest}
function syncPimNavigation(){
 const calendarOn=!!capabilities.calendar&&!pimGuest(),contactsOn=!!capabilities.contacts&&!pimGuest();
 for(const node of [$('#calendarNav'),$('#calendarBottom')])node?.classList.toggle('hidden',!calendarOn);
 $('#contactsNav')?.classList.toggle('hidden',!contactsOn);
 if(!calendarOn&&currentPage==='calendar')setPage('files');
 if(!contactsOn&&currentPage==='contacts')setPage('files');
}
function pimLocale(){return document.documentElement.lang==='en'?'en-US':'ko-KR'}
function pimRangeLabel(anchor){try{return new Intl.DateTimeFormat(pimLocale(),{year:'numeric',month:'long'}).format(anchor)}catch{return anchor.getFullYear()+'-'+String(anchor.getMonth()+1).padStart(2,'0')}}
function pimDateLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{year:'numeric',month:'long',day:'numeric'}).format(date)}catch{return localDateKey(date)}}
function pimAllDayLabel(event){
 const start=utcDateKey(event.start),rawEnd=utcDateKey(event.end);if(!start)return t('label.unknown');
 let end=start;if(rawEnd&&event.end>event.start){const final=new Date((event.end-86400)*1000);end=utcDateKey(Math.floor(final.getTime()/1000))||start}
 const format=key=>{const parts=key.split('-').map(Number),date=new Date(Date.UTC(parts[0],parts[1]-1,parts[2]));try{return new Intl.DateTimeFormat(pimLocale(),{month:'short',day:'numeric',timeZone:'UTC'}).format(date)}catch{return key}};
 return start===end?`${format(start)} · ${t('calendar.allDay')}`:`${format(start)} - ${format(end)} · ${t('calendar.allDay')}`;
}
function pimEventTime(event){
 if(event.all_day)return pimAllDayLabel(event);
 if(event.start===null||event.start===undefined)return t('label.unknown');
 const start=new Date(event.start*1000),startText=start.toLocaleString(pimLocale(),{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'});
 if(event.end===null||event.end===undefined)return startText;
 const end=new Date(event.end*1000),sameDay=start.toDateString()===end.toDateString();
 const endText=end.toLocaleString(pimLocale(),sameDay?{hour:'2-digit',minute:'2-digit'}:{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'});
 return startText+' - '+endText;
}
function pimLocalInput(seconds){
 const date=seconds===null||seconds===undefined?new Date():new Date(seconds*1000),pad=value=>String(value).padStart(2,'0');
 return date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())+'T'+pad(date.getHours())+':'+pad(date.getMinutes());
}
function pimAllDayInput(seconds,inclusiveEnd=false,startSeconds=null){
 if(seconds===null||seconds===undefined)return localDateKey(new Date());
 let value=seconds;if(inclusiveEnd&&startSeconds!==null&&seconds>startSeconds)value-=86400;
 return utcDateKey(value);
}
function pimEpoch(value){const parsed=Date.parse(value);return Number.isFinite(parsed)?Math.floor(parsed/1000):null}
function pimSelect(node,collections,selectedId){
 if(!node)return selectedId;const target=collections.some(item=>item.id===selectedId)?selectedId:(collections[0]?.id||'');
 node.replaceChildren(...collections.map(item=>{const option=document.createElement('option');option.value=item.id;const google=item.source==='google',readOnly=google&&item.writable===false;option.textContent=(item.display_name||item.slug)+(google?' · '+t('googleCalendar.provider'):'')+(readOnly?' · '+t('googleCalendar.readOnlyShort'):'');option.selected=item.id===target;if(google)option.dataset.source='google';return option}));
 node.disabled=collections.length<2;return target;
}
function selectedCalendar(){return pimCalendars.find(item=>item.id===calendarCollectionId)||null}
function calendarWritable(){return selectedCalendar()?.writable!==false}
function calendarGoogle(){return selectedCalendar()?.source==='google'}
async function pimCollections(kind,signal){const data=await json('/api/v2/pim/collections?kind='+encodeURIComponent(kind),signal?{signal}:{});return Array.isArray(data.collections)?data.collections.filter(item=>item&&typeof item.id==='string'):[]}
function pimFail(errorNode,statusNode,message){if(statusNode)statusNode.textContent='';if(!errorNode)return;errorNode.textContent=message;errorNode.classList.remove('hidden')}
function pimClearError(errorNode){errorNode?.classList.add('hidden')}
function calendarGridWindow(anchor){const first=startOfMonth(anchor),start=addDays(first,-first.getDay()),end=addDays(start,42);return{start,end}}
function calendarMonthWindow(anchor){return{start:startOfMonth(anchor),end:addMonths(anchor,1)}}
function calendarEventOnDate(event,date){
 const key=localDateKey(date);
 if(event.all_day){const start=utcDateKey(event.start),end=utcDateKey(event.end);return !!start&&key>=start&&(!end||key<end||(end===start&&key===start))}
 if(event.start===null||event.start===undefined)return false;
 const dayStart=Math.floor(new Date(date.getFullYear(),date.getMonth(),date.getDate()).getTime()/1000),dayEnd=Math.floor(addDays(new Date(date.getFullYear(),date.getMonth(),date.getDate()),1).getTime()/1000);
 const start=Number(event.start),end=event.end===null||event.end===undefined?start:Number(event.end);
 return end===start?(start>=dayStart&&start<dayEnd):(start<dayEnd&&end>dayStart);
}
function calendarEventInMonth(event){const range=calendarMonthWindow(calendarAnchor);return calendarEventOnDate(event,range.start)||calendarEventOnDate(event,addDays(range.end,-1))||(event.start!==null&&event.start!==undefined&&event.start>=Math.floor(range.start.getTime()/1000)&&event.start<Math.floor(range.end.getTime()/1000))}
function calendarEventClock(event){if(event.all_day)return t('calendar.allDay');if(event.start===null||event.start===undefined)return '';return new Date(event.start*1000).toLocaleTimeString(pimLocale(),{hour:'2-digit',minute:'2-digit'})}
function calendarEventSort(a,b){return(Number(a.start??0)-Number(b.start??0))||String(a.title||'').localeCompare(String(b.title||''),pimLocale())}
function calendarEventBuckets(range){
 const indexByKey=new Map();for(let index=0;index<42;index++)indexByKey.set(localDateKey(addDays(range.start,index)),index);
 const buckets=new Map();
 for(const event of pimEvents){
  let startKey,endKey;
  if(event.all_day){startKey=utcDateKey(event.start);endKey=utcDateKey(event.end??event.start);if(endKey&&endKey!==startKey){const endDate=new Date((Number(event.end)-86400)*1000);endKey=utcDateKey(Math.floor(endDate.getTime()/1000))||startKey}}
  else if(event.start!==null&&event.start!==undefined){startKey=localDateKey(new Date(Number(event.start)*1000));const endSeconds=event.end===null||event.end===undefined?Number(event.start):Number(event.end);endKey=localDateKey(new Date(Math.max(Number(event.start),endSeconds-1)*1000))}
  if(!startKey)continue;
  const startDate=dateFromKey(startKey),endDate=dateFromKey(endKey||startKey);if(!startDate||!endDate)continue;
  const firstDate=startDate<range.start?range.start:startDate,lastDate=endDate>addDays(range.start,41)?addDays(range.start,41):endDate;
  for(let date=new Date(firstDate);date<=lastDate&&date-firstDate<370*86400000;date=addDays(date,1)){const index=indexByKey.get(localDateKey(date));if(index===undefined)continue;const key=localDateKey(date);if(!buckets.has(key))buckets.set(key,[]);buckets.get(key).push(event)}
 }
 for(const events of buckets.values())events.sort(calendarEventSort);return buckets;
}
function calendarMonthDayLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{month:'long',day:'numeric'}).format(date)}catch{return localDateKey(date)}}
function calendarWeekdayLabel(date){try{return new Intl.DateTimeFormat(pimLocale(),{weekday:'long'}).format(date)}catch{return ''}}
function calendarEnsureSelection(){
 const selected=dateFromKey(calendarSelectedDateKey),sameMonth=selected&&selected.getFullYear()===calendarAnchor.getFullYear()&&selected.getMonth()===calendarAnchor.getMonth();
 if(sameMonth)return selected;
 const today=new Date(),target=today.getFullYear()===calendarAnchor.getFullYear()&&today.getMonth()===calendarAnchor.getMonth()?today:calendarAnchor;
 calendarSelectedDateKey=localDateKey(target);return target;
}
function calendarFocusSelected(){requestAnimationFrame(()=>document.querySelector('#calendarGrid [data-calendar-select="'+calendarSelectedDateKey+'"]')?.focus())}
function selectCalendarDate(key,focus=false){
 const date=dateFromKey(key);if(!date)return;calendarSelectedDateKey=key;
 if(date.getFullYear()!==calendarAnchor.getFullYear()||date.getMonth()!==calendarAnchor.getMonth()){calendarAnchor=startOfMonth(date);loadCalendar().then(()=>{if(focus)calendarFocusSelected()});return}
 renderCalendar();if(focus)calendarFocusSelected();
}
function calendarDateKeydown(event,key){
 let delta=null;if(event.key==='ArrowLeft')delta=-1;else if(event.key==='ArrowRight')delta=1;else if(event.key==='ArrowUp')delta=-7;else if(event.key==='ArrowDown')delta=7;else if(event.key==='Home')delta=-(dateFromKey(key)?.getDay()||0);else if(event.key==='End')delta=6-(dateFromKey(key)?.getDay()||0);else return;
 event.preventDefault();const date=dateFromKey(key);if(date)selectCalendarDate(localDateKey(addDays(date,delta)),true);
}
function renderCalendarWeekdays(){
 const host=$('#calendarWeekdays');if(!host)return;const base=new Date(2026,7,30),fmt=new Intl.DateTimeFormat(pimLocale(),{weekday:'short'});
 host.innerHTML=Array.from({length:7},(_,index)=>'<div class="calendar-weekday" role="columnheader">'+esc(fmt.format(addDays(base,index)))+'</div>').join('');
}
function googleCalendarBusy(button,busy,label=''){
 if(!button)return;button.disabled=!!busy;button.setAttribute('aria-busy',String(!!busy));if(label)button.textContent=label;
}
function googleCalendarOauthResult(){
 const params=new URLSearchParams(location.search),result=params.get('google_calendar');if(!result)return;
 if(result==='connected')toast(t('googleCalendar.connected'));else if(result==='denied')toast(t('googleCalendar.oauthDenied'),true);else if(result==='error')toast(t('googleCalendar.oauthError'),true);
 params.delete('google_calendar');const query=params.toString();history.replaceState(history.state,'',location.pathname+(query?'?'+query:''));
}
async function loadGoogleCalendarStatus(){
 const card=$('#googleCalendarCard'),status=$('#googleCalendarStatus'),meta=$('#googleCalendarMeta'),connect=$('#googleCalendarConnect'),sync=$('#googleCalendarSync'),disconnect=$('#googleCalendarDisconnect');if(!card||!status)return;
 [connect,sync,disconnect].forEach(button=>button?.classList.add('hidden'));meta.replaceChildren();status.textContent=t('calendar.loading');
 try{
  const data=await json('/api/v2/integrations/google-calendar/status');
  if(data?.v!==1)throw Error(t('error.badResponse',t('googleCalendar.title')));
  if(!data.app_installed){status.textContent=t(data.app_state==='disabled'?'googleCalendar.disabled':'googleCalendar.notInstalled');return}
  if(!data.configured){status.textContent=t('googleCalendar.adminSetup');if(data.redirect_uri){const note=document.createElement('span');note.className='pim-integration-badge';note.textContent=t('googleCalendar.adminRedirect',data.redirect_uri);note.title=note.textContent;meta.append(note)}return}
  if(!data.connected){status.textContent=t('googleCalendar.notConnected');connect.textContent=t('googleCalendar.connect');connect.classList.remove('hidden');return}
  status.textContent=data.account?.label||t('googleCalendar.connected');const badge=document.createElement('span');badge.className='pim-integration-badge';badge.textContent=t('googleCalendar.calendars',Array.isArray(data.calendars)?data.calendars.length:0);meta.append(badge);
  if(Number(data.account?.last_sync)>0){const last=document.createElement('span');last.className='pim-integration-badge';last.textContent=t('googleCalendar.lastSync',dateTime(data.account.last_sync));meta.append(last)}
  if(Number(data.outbox?.pending)>0){const pending=document.createElement('span');pending.className='pim-integration-badge';pending.textContent=t('googleCalendar.pending',Number(data.outbox.pending));meta.append(pending)}
  if(data.account?.last_error||data.outbox?.last_error){const error=document.createElement('span');error.className='pim-integration-badge error';error.textContent=data.account?.last_error||data.outbox?.last_error;meta.append(error)}
  sync.textContent=t('googleCalendar.sync');disconnect.textContent=t('googleCalendar.disconnect');sync.classList.remove('hidden');disconnect.classList.remove('hidden');
 }catch(failure){status.textContent=failure.message}
}
async function connectGoogleCalendar(){const button=$('#googleCalendarConnect');googleCalendarBusy(button,true,t('label.loading'));try{const data=await post('/api/v2/integrations/google-calendar/connect',{v:1});if(!data?.authorization_url)throw Error(t('googleCalendar.oauthError'));location.assign(data.authorization_url)}catch(failure){toast(failure.message,true);googleCalendarBusy(button,false,t('googleCalendar.connect'))}}
async function syncGoogleCalendar(){const button=$('#googleCalendarSync');googleCalendarBusy(button,true,t('googleCalendar.syncing'));try{await post('/api/v2/integrations/google-calendar/sync',{v:1});await Promise.all([loadGoogleCalendarStatus(),loadCalendar()]);toast(t('googleCalendar.synced'))}catch(failure){toast(failure.message,true)}finally{googleCalendarBusy(button,false,t('googleCalendar.sync'))}}
async function disconnectGoogleCalendar(){if(!confirm(t('googleCalendar.confirmDisconnect')))return;const button=$('#googleCalendarDisconnect');googleCalendarBusy(button,true,t('label.loading'));try{await post('/api/v2/integrations/google-calendar/disconnect',{v:1});calendarCollectionId='';toast(t('googleCalendar.disconnected'));await Promise.all([loadGoogleCalendarStatus(),loadCalendar()])}catch(failure){toast(failure.message,true)}finally{googleCalendarBusy(button,false,t('googleCalendar.disconnect'))}}

async function loadCalendar(){
 if(!capabilities.calendar||pimGuest())return;const list=$('#eventList'),status=$('#calendarStatus'),error=$('#calendarError');if(!list)return;const generation=++calendarLoadGeneration;calendarAbort?.abort();calendarAbort=new AbortController();const signal=calendarAbort.signal;void loadGoogleCalendarStatus();
 calendarEnsureSelection();pimClearError(error);status.textContent=t('calendar.loading');$('#calendarPage')?.setAttribute('aria-busy','true');$('#calendarRange').textContent=pimRangeLabel(calendarAnchor);renderCalendarWeekdays();
 try{
  pimCalendars=await pimCollections('calendar',signal);if(generation!==calendarLoadGeneration)return;calendarCollectionId=pimSelect($('#calendarCollection'),pimCalendars,calendarCollectionId);
  if(!calendarCollectionId){pimEvents=[];renderCalendar();return}
  const range=calendarGridWindow(calendarAnchor),from=Math.floor(range.start.getTime()/1000),to=Math.floor(range.end.getTime()/1000)-1;
  const data=await json('/api/v2/pim/objects?collection_id='+encodeURIComponent(calendarCollectionId)+'&from='+from+'&to='+to,{signal});
  if(generation!==calendarLoadGeneration)return;pimEvents=Array.isArray(data.objects)?data.objects:[];renderCalendar();
 }catch(failure){if(failure?.name!=='AbortError'&&generation===calendarLoadGeneration)pimFail(error,status,failure.message)}finally{if(generation===calendarLoadGeneration){calendarAbort=null;$('#calendarPage')?.removeAttribute('aria-busy')}}
}
function renderCalendar(){
 const grid=$('#calendarGrid'),list=$('#eventList'),status=$('#calendarStatus'),empty=$('#calendarEmpty');if(!grid||!list)return;
 const selected=selectedCalendar(),writable=!!selected&&calendarWritable(),accent=/^#[0-9a-f]{6,8}$/i.test(selected?.color||'')?selected.color:'#4f7dff',page=$('#calendarPage');
 page?.style.setProperty('--calendar-accent',accent);grid.style.setProperty('--calendar-accent',accent);grid.classList.toggle('calendar-readonly',!writable);if($('#newEvent'))$('#newEvent').disabled=!writable;if($('#calendarDayAdd'))$('#calendarDayAdd').disabled=!writable;
 const swatch=$('#calendarSourceSwatch'),kind=$('#calendarSourceKind'),readOnly=$('#calendarSourceReadOnly');if(swatch)swatch.style.background=accent;if(kind)kind.textContent=selected?(calendarGoogle()?t('googleCalendar.provider'):t('calendar.localProvider')):'';readOnly?.classList.toggle('hidden',writable||!selected);
 const chosen=calendarEnsureSelection(),chosenKey=localDateKey(chosen),range=calendarGridWindow(calendarAnchor),today=localDateKey(new Date()),days=[],eventsByDay=calendarEventBuckets(range);
 for(let index=0;index<42;index++){
  const date=addDays(range.start,index),key=localDateKey(date),outside=date.getMonth()!==calendarAnchor.getMonth(),isSelected=key===chosenKey,events=eventsByDay.get(key)||[],visible=events.slice(0,3),more=Math.max(0,events.length-visible.length);
  const chips=visible.map(event=>{const time=calendarEventClock(event),title=event.title||t('label.noName');return '<button class="calendar-event'+(event.all_day?' is-all-day':'')+'" type="button" data-event-edit="'+esc(event.id)+'" title="'+esc(pimEventTime(event)+' · '+title)+'"><span class="calendar-event-time">'+esc(time)+'</span><span class="calendar-event-title">'+esc(title)+'</span></button>'}).join('');
  const dots=events.slice(0,3).map(event=>'<i class="calendar-mobile-dot'+(event.all_day?' is-all-day':'')+'"></i>').join('')+(events.length>3?'<span class="calendar-mobile-more">+'+(events.length-3)+'</span>':'');
  const add=writable?'<button class="calendar-day-add" type="button" data-calendar-add="'+key+'" aria-label="'+esc(t('calendar.addOnDate',pimDateLabel(date)))+'"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-plus"/></svg></button>':'';
  days.push('<div class="calendar-day'+(outside?' is-outside':'')+(key===today?' is-today':'')+(isSelected?' is-selected':'')+'" role="gridcell" aria-selected="'+String(isSelected)+'" data-calendar-day="'+key+'"><div class="calendar-day-top"><button class="calendar-day-select" type="button" data-calendar-select="'+key+'" aria-pressed="'+String(isSelected)+'" tabindex="'+(isSelected?'0':'-1')+'" aria-label="'+esc(t('calendar.selectDate',pimDateLabel(date),events.length))+'"><span class="calendar-day-number">'+date.getDate()+'</span><span class="calendar-mobile-dots" aria-hidden="true">'+dots+'</span></button>'+add+'</div><div class="calendar-events">'+chips+(more?'<button class="calendar-more" type="button" data-calendar-select="'+key+'">'+esc(t('calendar.more',more))+'</button>':'')+'</div></div>');
 }
 grid.innerHTML=days.join('');
 for(const button of $$('#calendarGrid [data-calendar-add]'))button.onclick=()=>eventDialog(null,button.dataset.calendarAdd);
 for(const button of $$('#calendarGrid .calendar-day-select')){button.onclick=()=>selectCalendarDate(button.dataset.calendarSelect);button.onkeydown=event=>calendarDateKeydown(event,button.dataset.calendarSelect)}
 for(const button of $$('#calendarGrid .calendar-more'))button.onclick=()=>selectCalendarDate(button.dataset.calendarSelect,true);
 for(const button of $$('#calendarGrid [data-event-edit]'))button.onclick=()=>eventDialog(pimEvents.find(item=>item.id===button.dataset.eventEdit));
 const monthEvents=pimEvents.filter(calendarEventInMonth).sort(calendarEventSort),dayEvents=pimEvents.filter(event=>calendarEventOnDate(event,chosen)).sort(calendarEventSort),modernPanel=!!$('#calendarDayPanel'),agendaEvents=modernPanel?dayEvents:monthEvents;
 status.textContent=selected?t('calendar.count',monthEvents.length):'';if($('#calendarSelectedWeekday'))$('#calendarSelectedWeekday').textContent=calendarWeekdayLabel(chosen);if($('#calendarAgendaHeading'))$('#calendarAgendaHeading').textContent=calendarMonthDayLabel(chosen);if($('#calendarSelectedCount'))$('#calendarSelectedCount').textContent=t('calendar.dayCount',dayEvents.length);empty.classList.toggle('hidden',agendaEvents.length>0);
 list.innerHTML=agendaEvents.map(event=>{const title=event.title||t('label.noName'),time=event.all_day?t('calendar.allDay'):calendarEventClock(event);return '<article class="calendar-agenda-item pim-agenda-row"><button class="calendar-agenda-open" type="button" data-event-edit="'+esc(event.id)+'"><span class="calendar-agenda-time">'+esc(time)+'</span><span class="calendar-agenda-copy"><b>'+esc(title)+'</b><small>'+esc(pimEventTime(event))+'</small>'+(event.location?'<span class="calendar-agenda-location">'+esc(event.location)+'</span>':'')+'</span></button>'+(writable?'<button class="icon-button danger calendar-agenda-delete" type="button" data-event-delete="'+esc(event.id)+'" aria-label="'+esc(t('trash.purge')+' · '+title)+'"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-trash"/></svg></button>':'')+'</article>'}).join('');
 for(const button of $$('#eventList [data-event-edit]'))button.onclick=()=>eventDialog(pimEvents.find(item=>item.id===button.dataset.eventEdit));
 for(const button of $$('#eventList [data-event-delete]'))button.onclick=()=>deleteEvent(button.dataset.eventDelete);
}
function eventDialog(existing,presetDate=''){
 if(!calendarCollectionId)return;if(!calendarWritable()){if(!existing){toast(t('googleCalendar.readOnly'),true);return}modal('<h2 id="modalTitle">'+esc(t('googleCalendar.details'))+'</h2><div class="contact-detail"><dl class="detail-list"><div><dt>'+esc(t('field.title'))+'</dt><dd>'+esc(existing.title||t('label.noName'))+'</dd></div><div><dt>'+esc(t('field.start'))+'</dt><dd>'+esc(pimEventTime(existing))+'</dd></div>'+(existing.location?'<div><dt>'+esc(t('field.location'))+'</dt><dd>'+esc(existing.location)+'</dd></div>':'')+(existing.description?'<div><dt>'+esc(t('field.description'))+'</dt><dd>'+esc(existing.description)+'</dd></div>':'')+'</dl><p class="calendar-readonly-note">'+esc(t('googleCalendar.readOnly'))+'</p></div>');return}const editing=!!existing,allDay=!!existing?.all_day,preset=dateFromKey(presetDate);
 const presetStart=preset?new Date(preset.getFullYear(),preset.getMonth(),preset.getDate(),9,0,0,0):new Date(),presetEnd=new Date(presetStart.getTime()+3600000);
 const startValue=allDay?pimAllDayInput(existing?.start):pimLocalInput(existing?.start??Math.floor(presetStart.getTime()/1000));
 const endValue=allDay?pimAllDayInput(existing?.end,true,existing?.start??null):pimLocalInput(existing?.end??Math.floor(presetEnd.getTime()/1000));
 modal('<h2 id="modalTitle">'+esc(t(editing?'calendar.editEvent':'calendar.newEvent'))+'</h2><form id="eventForm" class="panel pim-form"><label><span>'+esc(t('field.title'))+'</span><input name="title" maxlength="256" required value="'+esc(existing?.title||'')+'"></label><label class="pim-check"><input name="all_day" type="checkbox"'+(allDay?' checked':'')+'><span>'+esc(t('calendar.allDay'))+'</span></label><div class="pim-form-grid"><label><span>'+esc(t('field.start'))+'</span><input name="start" type="'+(allDay?'date':'datetime-local')+'" required value="'+esc(startValue)+'"></label><label><span>'+esc(t('field.end'))+'</span><input name="end" type="'+(allDay?'date':'datetime-local')+'" required value="'+esc(endValue)+'"></label></div><label><span>'+esc(t('field.location'))+'</span><input name="location" maxlength="512" value="'+esc(existing?.location||'')+'"></label><label><span>'+esc(t('field.description'))+'</span><textarea name="description" maxlength="4096" rows="3">'+esc(existing?.description||'')+'</textarea></label><p id="eventFormError" class="notice hidden" role="alert"></p><button class="lime" type="submit">'+esc(t('action.save'))+'</button></form>');
 const form=$('#eventForm'),allDayInput=form.elements.all_day,startInput=form.elements.start,endInput=form.elements.end;
 const syncTypes=()=>{const checked=allDayInput.checked,startRaw=startInput.value,endRaw=endInput.value;if(checked&&startInput.type!=='date'){startInput.type='date';endInput.type='date';startInput.value=(startRaw||'').slice(0,10);endInput.value=(endRaw||startRaw||'').slice(0,10)}else if(!checked&&startInput.type!=='datetime-local'){startInput.type='datetime-local';endInput.type='datetime-local';const startDate=(startRaw||localDateKey(new Date())).slice(0,10),endDate=(endRaw||startDate).slice(0,10);startInput.value=startDate+'T09:00';endInput.value=endDate+'T10:00'}};
 allDayInput.onchange=syncTypes;
 form.onsubmit=async submitEvent=>{
  submitEvent.preventDefault();const fields=new FormData(form),isAllDay=allDayInput.checked,problem=$('#eventFormError');let start,end;
  if(isAllDay){start=utcDateEpoch(fields.get('start'));const inclusiveEnd=utcDateEpoch(fields.get('end'));end=inclusiveEnd===null?null:inclusiveEnd+86400;if(start===null||inclusiveEnd===null||inclusiveEnd<start){problem.textContent=t('calendar.invalidRange');problem.classList.remove('hidden');return}}
  else{start=pimEpoch(fields.get('start'));end=pimEpoch(fields.get('end'));if(start===null||end===null||end<start){problem.textContent=t('calendar.invalidRange');problem.classList.remove('hidden');return}}
  problem.classList.add('hidden');const button=form.querySelector('button[type="submit"]');button.disabled=true;
  try{await post('/api/v2/pim/events',{v:1,collection_id:calendarCollectionId,id:existing?.id,title:String(fields.get('title')||''),start,end,all_day:isAllDay,location:String(fields.get('location')||''),description:String(fields.get('description')||'')});$('#modal').close();toast(t('calendar.saved'));loadCalendar()}
  catch(failure){problem.textContent=failure.message;problem.classList.remove('hidden')}finally{button.disabled=false}
 };
}
async function deleteEvent(id){if(!calendarWritable()){toast(t('googleCalendar.readOnly'),true);return}if(!id||!confirm(t('calendar.confirmDelete')))return;try{await request('/api/v2/pim/objects/'+encodeURIComponent(id),{method:'DELETE'});toast(t('calendar.deleted'));loadCalendar()}catch(failure){toast(failure.message,true)}}
async function loadContacts(){
 if(!capabilities.contacts||pimGuest())return;const list=$('#contactList'),status=$('#contactsStatus'),error=$('#contactsError');if(!list)return;const generation=++contactsLoadGeneration;contactsAbort?.abort();contactsAbort=new AbortController();const signal=contactsAbort.signal;pimClearError(error);status.textContent=t('contacts.loading');$('#contactsPage')?.setAttribute('aria-busy','true');
 try{pimAddressBooks=await pimCollections('addressbook',signal);if(generation!==contactsLoadGeneration)return;contactsCollectionId=pimSelect($('#contactsCollection'),pimAddressBooks,contactsCollectionId);if(!contactsCollectionId){pimContacts=[];renderContacts();return}const search=contactQuery?'&q='+encodeURIComponent(contactQuery):'';const data=await json('/api/v2/pim/objects?collection_id='+encodeURIComponent(contactsCollectionId)+search,{signal});if(generation!==contactsLoadGeneration)return;pimContacts=Array.isArray(data.objects)?data.objects:[];renderContacts()}catch(failure){if(failure?.name!=='AbortError'&&generation===contactsLoadGeneration)pimFail(error,status,failure.message)}finally{if(generation===contactsLoadGeneration){contactsAbort=null;$('#contactsPage')?.removeAttribute('aria-busy')}}
}
function contactInitials(name){const clean=String(name||'').trim();if(!clean)return '?';const parts=clean.split(/\s+/).filter(Boolean);if(parts.length>1)return(parts[0][0]+parts[parts.length-1][0]).toUpperCase();return Array.from(clean).slice(0,2).join('').toUpperCase()}
function contactHref(scheme,value){return scheme+encodeURIComponent(String(value||'').trim())}
function contactDetailRow(label,value,scheme=''){if(!value)return '';const content=scheme?'<a href="'+esc(contactHref(scheme,value))+'">'+esc(value)+'</a>':esc(value);return '<div><dt>'+esc(label)+'</dt><dd>'+content+'</dd></div>'}
function renderContacts(){
 const list=$('#contactList'),status=$('#contactsStatus'),empty=$('#contactsEmpty');if(!list)return;const title=$('#contactsEmptyTitle'),body=$('#contactsEmptyBody'),collator=new Intl.Collator(pimLocale(),{sensitivity:'base',numeric:true}),contacts=[...pimContacts].sort((a,b)=>collator.compare(a.full_name||'',b.full_name||''));
 empty.classList.toggle('hidden',contacts.length>0);if(title)title.textContent=t(contactQuery?'contacts.noResultsTitle':'contacts.emptyTitle');if(body)body.textContent=t(contactQuery?'contacts.noResultsBody':'contacts.emptyBody');status.textContent=contacts.length?t('contacts.count',contacts.length):'';
 list.innerHTML=contacts.map(contact=>'<article class="contact-card"><div class="contact-card-head"><span class="contact-avatar" aria-hidden="true">'+esc(contactInitials(contact.full_name))+'</span><div class="contact-identity"><b>'+esc(contact.full_name||t('label.noName'))+'</b>'+(contact.organization?'<small>'+esc(contact.organization)+'</small>':'')+'</div></div><dl class="contact-meta">'+contactDetailRow(t('field.email'),contact.email,'mailto:')+contactDetailRow(t('field.phone'),contact.phone,'tel:')+'</dl>'+(contact.note?'<p class="contact-note muted">'+esc(contact.note)+'</p>':'')+'<div class="card-actions contact-actions"><button data-contact-view="'+esc(contact.id)+'">'+esc(t('contacts.view'))+'</button><button data-contact-edit="'+esc(contact.id)+'">'+esc(t('menu.edit'))+'</button><button class="danger" data-contact-delete="'+esc(contact.id)+'">'+esc(t('trash.purge'))+'</button></div></article>').join('');
 for(const button of $$('#contactList [data-contact-view]'))button.onclick=()=>contactDetailDialog(pimContacts.find(item=>item.id===button.dataset.contactView));
 for(const button of $$('#contactList [data-contact-edit]'))button.onclick=()=>contactDialog(pimContacts.find(item=>item.id===button.dataset.contactEdit));
 for(const button of $$('#contactList [data-contact-delete]'))button.onclick=()=>deleteContact(button.dataset.contactDelete);
}
function contactDetailDialog(contact){
 if(!contact)return;modal('<h2 id="modalTitle">'+esc(t('contacts.details'))+'</h2><div class="contact-detail"><div class="contact-detail-head"><span class="contact-avatar" aria-hidden="true">'+esc(contactInitials(contact.full_name))+'</span><div><b>'+esc(contact.full_name||t('label.noName'))+'</b>'+(contact.organization?'<small>'+esc(contact.organization)+'</small>':'')+'</div></div><dl class="detail-list">'+contactDetailRow(t('field.email'),contact.email,'mailto:')+contactDetailRow(t('field.phone'),contact.phone,'tel:')+contactDetailRow(t('field.organization'),contact.organization)+contactDetailRow(t('field.note'),contact.note)+'</dl><div class="card-actions"><button id="contactDetailEdit" class="lime">'+esc(t('menu.edit'))+'</button></div></div>');
 $('#contactDetailEdit').onclick=()=>contactDialog(contact);
}
function contactDialog(existing){
 if(!contactsCollectionId)return;const editing=!!existing;
 modal('<h2 id="modalTitle">'+esc(t(editing?'contacts.editContact':'contacts.newContact'))+'</h2><form id="contactForm" class="panel pim-form"><label><span>'+esc(t('field.fullName'))+'</span><input name="full_name" maxlength="256" required value="'+esc(existing?.full_name||'')+'" autocomplete="name"></label><div class="pim-form-grid"><label><span>'+esc(t('field.email'))+'</span><input name="email" type="email" maxlength="254" value="'+esc(existing?.email||'')+'" autocomplete="email"></label><label><span>'+esc(t('field.phone'))+'</span><input name="phone" type="tel" maxlength="128" value="'+esc(existing?.phone||'')+'" autocomplete="tel"></label></div><label><span>'+esc(t('field.organization'))+'</span><input name="organization" maxlength="256" value="'+esc(existing?.organization||'')+'" autocomplete="organization"></label><label><span>'+esc(t('field.note'))+'</span><textarea name="note" maxlength="4096" rows="3">'+esc(existing?.note||'')+'</textarea></label><p id="contactFormError" class="notice hidden" role="alert"></p><button class="lime" type="submit">'+esc(t('action.save'))+'</button></form>');
 const form=$('#contactForm');form.onsubmit=async submitEvent=>{submitEvent.preventDefault();const fields=new FormData(form),problem=$('#contactFormError'),button=form.querySelector('button[type="submit"]');button.disabled=true;try{await post('/api/v2/pim/contacts',{v:1,collection_id:contactsCollectionId,id:existing?.id,full_name:String(fields.get('full_name')||''),email:String(fields.get('email')||''),phone:String(fields.get('phone')||''),organization:String(fields.get('organization')||''),note:String(fields.get('note')||'')});$('#modal').close();toast(t('contacts.saved'));loadContacts()}catch(failure){problem.textContent=failure.message;problem.classList.remove('hidden')}finally{button.disabled=false}};
}
async function deleteContact(id){if(!id||!confirm(t('contacts.confirmDelete')))return;try{await request('/api/v2/pim/objects/'+encodeURIComponent(id),{method:'DELETE'});toast(t('contacts.deleted'));loadContacts()}catch(failure){toast(failure.message,true)}}
$('#googleCalendarConnect')?.addEventListener('click',connectGoogleCalendar);
$('#googleCalendarSync')?.addEventListener('click',syncGoogleCalendar);
$('#googleCalendarDisconnect')?.addEventListener('click',disconnectGoogleCalendar);
googleCalendarOauthResult();
$('#calendarCollection')?.addEventListener('change',event=>{calendarCollectionId=event.target.value;loadCalendar()});
$('#calendarPrev')?.addEventListener('click',()=>{calendarAnchor=addMonths(calendarAnchor,-1);calendarSelectedDateKey=localDateKey(calendarAnchor);loadCalendar()});
$('#calendarNext')?.addEventListener('click',()=>{calendarAnchor=addMonths(calendarAnchor,1);calendarSelectedDateKey=localDateKey(calendarAnchor);loadCalendar()});
$('#calendarToday')?.addEventListener('click',()=>{const today=new Date();calendarAnchor=startOfMonth(today);calendarSelectedDateKey=localDateKey(today);loadCalendar()});
$('#refreshCalendar')?.addEventListener('click',()=>loadCalendar());
$('#newEvent')?.addEventListener('click',()=>eventDialog(null,calendarSelectedDateKey));
$('#calendarDayAdd')?.addEventListener('click',()=>eventDialog(null,calendarSelectedDateKey));
$('#contactsCollection')?.addEventListener('change',event=>{contactsCollectionId=event.target.value;loadContacts()});
$('#refreshContacts')?.addEventListener('click',()=>loadContacts());
$('#newContact')?.addEventListener('click',()=>contactDialog(null));
$('#contactSearch')?.addEventListener('input',event=>{clearTimeout(contactSearchTimer);const value=event.target.value.trim();contactSearchTimer=setTimeout(()=>{contactQuery=value;loadContacts()},280)});

// ---------------------------------------------------------------------------
// App store and antivirus.
//
// The core ships files, sharing, WebDAV and recovery. Editors, viewers and the
// virus scanner are apps: an operator installs one, points it at a sidecar and
// grants only the capabilities that app declared. Nothing here loads code into
// the browser or the server; it only records where a sidecar lives.
Object.assign(STRINGS.ko,{
 'apps.title':'앱스토어','apps.subtitle':'기본 파일 기능은 앱 없이 동작합니다. 문서 편집, 미리보기, 백신처럼 부가 기능만 앱으로 추가하세요.',
 'apps.install':'설치','apps.update':'엔드포인트 변경','apps.uninstall':'제거','apps.enable':'사용','apps.disable':'중지',
 'apps.endpoint':'사이드카 주소 (host:port)','apps.endpointHint':'어플라이언스 내부 주소만 허용합니다. 예: shnas-clamav:3310',
 'apps.state.available':'설치 가능','apps.state.installed':'사용 중','apps.state.disabled':'중지됨','apps.state.failed':'오류',
 'apps.kind.editor':'문서 편집','apps.kind.scanner':'보안 검사','apps.kind.viewer':'미리보기','apps.kind.integration':'연동',
 'apps.health.unknown':'상태 미확인','apps.health.ok':'정상','apps.health.degraded':'불안정','apps.health.down':'응답 없음',
 'apps.capabilities':'권한','apps.installed':'앱을 설치했습니다.','apps.uninstalled':'앱을 제거했습니다.','apps.stateChanged':'앱 상태를 변경했습니다.',
 'apps.confirmUninstall':name=>name+' 앱을 제거할까요? 설정이 삭제되며 관련 기능이 꺼집니다.',
 'apps.cap.scan.files':'파일 검사','apps.cap.quarantine.write':'격리 저장','apps.cap.documents.preview':'문서 미리보기','apps.cap.documents.edit':'문서 편집','apps.cap.documents.convert':'문서 변환','apps.cap.search.enrich':'검색 보강','apps.cap.calendar.google.sync':'Google 캘린더 동기화','apps.coreIntegration':'내장 연동 · 별도 사이드카 불필요',
 'av.title':'백신 검사','av.subtitle':'파일을 검사하고 감염 증거를 별도 보관합니다. 검사가 끝나지 않았거나 감염된 파일은 공개 공유와 게스트 다운로드에서 차단됩니다.',
 'av.disabled':'백신 앱이 설치되지 않았습니다. 위 앱스토어에서 ClamAV를 설치하세요.',
 'av.engine':'검사 엔진','av.queued':'대기 중','av.scanned':'검사 완료','av.infected':'감염 탐지','av.quarantined':'격리됨',
 'av.rescan':'전체 재검사','av.rescanScope':'대상 네임스페이스','av.rescanQueued':n=>n+'개 항목을 검사 대기열에 넣었습니다.',
 'av.recent':'최근 탐지','av.none':'감염된 파일이 없습니다.','av.signature':'시그니처',
 'error.app-not-found':'해당 앱을 찾을 수 없습니다.','error.invalid-app-endpoint':'사이드카 주소가 올바르지 않습니다. 내부 host:port 형식만 허용합니다.',
 'error.app-not-installed':'설치되지 않은 앱입니다.','error.app-grant-required':'권한을 최소 한 개 이상 허용해야 합니다.',
 'error.antivirus-unavailable':'백신 엔진에 연결할 수 없습니다.',
 'error.antivirus-scan-pending':'보안 검사가 대기 중입니다. 잠시 후 다시 시도하세요.',
 'error.antivirus-source-changed':'파일이 변경되어 다시 검사하고 있습니다. 잠시 후 다시 시도하세요.',
 'error.antivirus-scan-unavailable':'보안 검사를 완료할 수 없어 공개 전송을 보류했습니다. 관리자에게 검사 엔진 상태를 확인해 달라고 요청하세요.',
 'error.antivirus-infected':'악성코드가 탐지되어 공개 전송이 차단되었습니다.',
 'error.antivirus-upload-too-large':'이 파일은 보안 검사의 크기 제한을 초과하여 공개 전송할 수 없습니다.',
 'error.antivirus-upload-unsupported':'이 파일 형식은 보안 검사를 완료할 수 없어 공개 전송할 수 없습니다.',
 'error.public-upload-filesystem-unsupported':'이 저장 위치는 검사된 파일을 안전하게 게시하는 방식을 지원하지 않습니다.',
 'error.public-upload-destination-changed':'업로드 대상 폴더가 변경되었습니다. 폴더를 다시 선택해 시도하세요.',
 'error.resource-budget-busy':'다른 파일을 처리하고 있습니다. 잠시 후 다시 시도하세요.',
 'error.scheduler-interactive-busy':'다른 파일을 처리하고 있습니다. 잠시 후 다시 시도하세요.'
});
Object.assign(STRINGS.en,{
 'apps.title':'App store','apps.subtitle':'Core file features work with no apps installed. Add apps only for extras such as document editing, preview and virus scanning.',
 'apps.install':'Install','apps.update':'Change endpoint','apps.uninstall':'Remove','apps.enable':'Enable','apps.disable':'Disable',
 'apps.endpoint':'Sidecar address (host:port)','apps.endpointHint':'Only appliance-internal addresses are accepted, for example shnas-clamav:3310.',
 'apps.state.available':'Available','apps.state.installed':'Active','apps.state.disabled':'Disabled','apps.state.failed':'Failed',
 'apps.kind.editor':'Document editing','apps.kind.scanner':'Security scanning','apps.kind.viewer':'Preview','apps.kind.integration':'Integration',
 'apps.health.unknown':'Not checked','apps.health.ok':'Healthy','apps.health.degraded':'Degraded','apps.health.down':'Unreachable',
 'apps.capabilities':'Permissions','apps.installed':'App installed.','apps.uninstalled':'App removed.','apps.stateChanged':'App state changed.',
 'apps.confirmUninstall':name=>'Remove '+name+'? Its settings are deleted and the features it provides turn off.',
 'apps.cap.scan.files':'Scan files','apps.cap.quarantine.write':'Write quarantine','apps.cap.documents.preview':'Preview documents','apps.cap.documents.edit':'Edit documents','apps.cap.documents.convert':'Convert documents','apps.cap.search.enrich':'Enrich search','apps.cap.calendar.google.sync':'Sync Google Calendar','apps.coreIntegration':'Built-in integration · no sidecar required',
 'av.title':'Virus scanning','av.subtitle':'Scans files and retains separate evidence of detections. Public sharing and guest downloads require a completed clean scan.',
 'av.disabled':'No scanner app is installed. Install ClamAV from the app store above.',
 'av.engine':'Engine','av.queued':'Queued','av.scanned':'Scanned','av.infected':'Detections','av.quarantined':'Quarantined',
 'av.rescan':'Rescan everything','av.rescanScope':'Target namespace','av.rescanQueued':n=>'Queued '+n+' items for scanning.',
 'av.recent':'Recent detections','av.none':'No infected files.','av.signature':'Signature',
 'error.app-not-found':'That app does not exist.','error.invalid-app-endpoint':'That sidecar address is not valid. Use an internal host:port.',
 'error.app-not-installed':'That app is not installed.','error.app-grant-required':'Grant at least one permission.',
 'error.antivirus-unavailable':'The scanning engine is unreachable.',
 'error.antivirus-scan-pending':'A security scan is pending. Please try again shortly.',
 'error.antivirus-source-changed':'The file changed and needs another scan. Please try again shortly.',
 'error.antivirus-scan-unavailable':'Public transfer is on hold because the security scan could not finish. Ask your administrator to check the scanner.',
 'error.antivirus-infected':'Public transfer was blocked because malware was detected.',
 'error.antivirus-upload-too-large':'This file exceeds the security scanner size limit and cannot be transferred publicly.',
 'error.antivirus-upload-unsupported':'This file cannot be scanned and cannot be transferred publicly.',
 'error.public-upload-filesystem-unsupported':'This storage location cannot safely publish a scanned file.',
 'error.public-upload-destination-changed':'The destination folder changed. Select the folder again and retry.',
 'error.resource-budget-busy':'Other files are being processed. Please try again shortly.',
 'error.scheduler-interactive-busy':'Other files are being processed. Please try again shortly.'
});

function ensureAppsSection(){
 if($('#appsSection'))return true;
 const anchor=$('#advisorHeading')?.closest('.admin-section');
 if(!anchor)return false;
 anchor.insertAdjacentHTML('beforebegin',
  '<section id="appsSection" class="admin-section" aria-labelledby="appsHeading">'+
  '<div class="admin-top"><div><h3 id="appsHeading" data-i18n="apps.title"></h3>'+
  '<p class="muted" data-i18n="apps.subtitle"></p></div>'+
  '<button id="refreshApps" data-i18n="action.retry"></button></div>'+
  '<p id="appsStatus" class="muted" role="status"></p>'+
  '<div id="appsList" class="app-grid"></div></section>'+
  '<section id="avSection" class="admin-section" aria-labelledby="avHeading">'+
  '<div class="admin-top"><div><h3 id="avHeading" data-i18n="av.title"></h3>'+
  '<p class="muted" data-i18n="av.subtitle"></p></div></div>'+
  '<p id="avStatus" class="muted" role="status"></p>'+
  '<form id="avRescanForm" class="filter-bar"><label><span data-i18n="av.rescanScope"></span>'+
  '<input name="namespace" maxlength="128" placeholder="home:USERID" required></label>'+
  '<button data-i18n="av.rescan"></button></form>'+
  '<div id="avList" class="lifecycle-list"></div>'+
  '<p id="avEmpty" class="muted hidden" data-i18n="av.none"></p></section>');
 applyLocale();
 $('#refreshApps').onclick=()=>{loadApps();loadAntivirus()};
 $('#avRescanForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget,submit=form.querySelector('button');
  submit.disabled=true;
  try{
   const result=await post('/api/v2/admin/antivirus/rescan',{v:1,namespace:form.namespace.value.trim()});
   toast(t('av.rescanQueued',Number(result?.queued)||0));
   loadAntivirus();
  }catch(failure){$('#avStatus').textContent=failure.message}
  finally{submit.disabled=false}
 };
 return true;
}

function capabilityChips(list){
 if(!Array.isArray(list)||!list.length)return '';
 return '<div class="app-caps">'+list.map(cap=>'<span class="app-cap">'+esc(t('apps.cap.'+cap)||cap)+'</span>').join('')+'</div>';
}

Object.assign(STRINGS.ko,{
 'apps.grants':'허용할 기능','apps.grantsHint':'필요한 기능만 선택하세요. 업데이트할 때 기존 선택을 유지합니다.',
 'apps.grantRequired':'허용할 기능을 하나 이상 선택하세요.',
 'apps.review':(version,added,removed,endpoint)=>`앱 v${version}의 변경 내용을 확인하세요.\n대상: ${endpoint||'내장 연동'}\n적용 후 상태: 활성화\n\n추가 권한: ${added||'없음'}\n제거 권한: ${removed||'없음'}\n\n이 설정을 적용할까요?`,
 'error.app-plan-changed':'다른 곳에서 앱 설정이 변경됐습니다. 새로고침 후 다시 검토하세요.'
});
Object.assign(STRINGS.en,{
 'apps.grants':'Allowed capabilities','apps.grantsHint':'Select only what is needed. Updates preserve your existing selection.',
 'apps.grantRequired':'Select at least one capability.',
 'apps.review':(version,added,removed,endpoint)=>`Review app v${version}.\nTarget: ${endpoint||'Core integration'}\nState after applying: Enabled\n\nAdded permissions: ${added||'None'}\nRemoved permissions: ${removed||'None'}\n\nApply these settings?`,
 'error.app-plan-changed':'App settings changed elsewhere. Refresh and review the new plan.'
});
function appPermissionControls(app){
 const selected=new Set(app.installed&&Array.isArray(app.granted)?app.granted:[]);
 const caps=Array.isArray(app.capabilities)?app.capabilities:[];
 return '<fieldset class="app-permissions"><legend>'+esc(t('apps.grants'))+'</legend><p class="muted">'+esc(t('apps.grantsHint'))+'</p>'+caps.map(cap=>'<label class="app-permission"><input type="checkbox" name="capability" value="'+esc(cap)+'"'+(selected.has(cap)?' checked':'')+'><span>'+esc(t('apps.cap.'+cap)||cap)+'</span></label>').join('')+'</fieldset>';
}
let appsLoadGeneration=0;
async function loadApps(){
 if(!ensureAppsSection())return;
 const status=$('#appsStatus'),account=me,generation=++appsLoadGeneration;
 const current=()=>me===account&&me?.role==='admin'&&generation===appsLoadGeneration;
 try{
  const data=await json('/api/v2/apps');
  if(!current())return;
  if(data?.v!==1||!Array.isArray(data.apps))throw Error(t('error.badResponse',t('apps.title')));
  status.textContent='';
  rowList('#appsList',data.apps,app=>{
   const state=String(app.state||'available'),installed=app.installed===true;
   const health=installed?' · '+esc(t('apps.health.'+(app.health||'unknown'))):'';
   return '<article class="app-card app-'+esc(state)+'">'+
    '<header><div><b>'+esc(app.name)+'</b><small>'+esc(t('apps.kind.'+app.kind)||app.kind)+' · v'+esc(app.version)+health+'</small></div><span class="app-state">'+esc(t('apps.state.'+state))+'</span></header>'+
    '<p class="muted">'+esc(app.summary||'')+'</p>'+capabilityChips(app.capabilities)+
    (app.runtime==='core'?'<p class="muted">'+esc(t('apps.coreIntegration'))+'</p>':'')+
    (app.last_error?'<p class="error">'+esc(app.last_error)+'</p>':'')+
    '<form class="app-form" data-app-install="'+esc(app.id)+'" data-app-runtime="'+esc(app.runtime||'sidecar')+'">'+
    (app.runtime==='core'?'':'<label><span>'+esc(t('apps.endpoint'))+'</span><input name="endpoint" maxlength="512" placeholder="shnas-clamav:3310" value="'+esc(app.endpoint||'')+'" required></label>')+
    appPermissionControls(app)+
    '<div class="app-actions">'+(!installed?'<button class="lime" type="submit">'+esc(t('apps.install'))+'</button>':(app.runtime==='core'?'':'<button class="lime" type="submit">'+esc(t('apps.update'))+'</button>'))+
    (installed?'<button type="button" data-app-state="'+esc(app.id)+'" data-app-enable="'+(state==='installed'?'0':'1')+'">'+esc(state==='installed'?t('apps.disable'):t('apps.enable'))+'</button><button type="button" class="danger" data-app-remove="'+esc(app.id)+'" data-app-name="'+esc(app.name)+'">'+esc(t('apps.uninstall'))+'</button>':'')+'</div></form></article>';
  });
  for(const form of $$('[data-app-install]'))form.onsubmit=async event=>{
   event.preventDefault();if(!current())return;
   const submit=form.querySelector('button[type="submit"]');submit.disabled=true;
   try{
    const granted=[...form.querySelectorAll('input[name="capability"]:checked')].map(input=>input.value);
    if(!granted.length)throw Error(t('apps.grantRequired'));
    const body={v:1,id:form.dataset.appInstall,endpoint:form.dataset.appRuntime==='core'?'':form.endpoint.value.trim(),granted};
    const plan=await post('/api/v2/admin/apps/plan',body);
    if(!current())return;
    if(plan?.v!==1||typeof plan.plan_id!=='string'||!Array.isArray(plan.added)||!Array.isArray(plan.removed))throw Error(t('error.badResponse',t('apps.title')));
    const names=list=>list.map(cap=>t('apps.cap.'+cap)||cap).join(', ');
    if(!confirm(t('apps.review',plan.version,names(plan.added),names(plan.removed),plan.endpoint))||!current())return;
    await post('/api/v2/admin/apps/install',{...body,expected_plan:plan.plan_id});
    if(current()){toast(t('apps.installed'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{submit.disabled=false}
  };
  for(const button of $$('[data-app-state]'))button.onclick=async()=>{
   if(!current())return;button.disabled=true;
   try{
    await post('/api/v2/admin/apps/state',{v:1,id:button.dataset.appState,enabled:button.dataset.appEnable==='1'});
    if(current()){toast(t('apps.stateChanged'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{button.disabled=false}
  };
  for(const button of $$('[data-app-remove]'))button.onclick=async()=>{
   if(!current()||!confirm(t('apps.confirmUninstall',button.dataset.appName))||!current())return;
   button.disabled=true;
   try{
    await post('/api/v2/admin/apps/uninstall',{v:1,id:button.dataset.appRemove});
    if(current()){toast(t('apps.uninstalled'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{button.disabled=false}
  };
 }catch(failure){if(current())status.textContent=failure.message}
}

async function loadAntivirus(){
 if(!ensureAppsSection())return;
 const status=$('#avStatus'),form=$('#avRescanForm');
 try{
  const data=await json('/api/v2/admin/antivirus');
  if(data?.v!==1||typeof data.enabled!=='boolean')throw Error(t('error.badResponse',t('av.title')));
  form.classList.toggle('hidden',!data.enabled);
  if(!data.enabled){
   status.textContent=t('av.disabled');
   rowList('#avList',[],()=>'');
   $('#avEmpty').classList.add('hidden');
   return;
  }
  const counts=data.counts||{};
  status.textContent=[t('av.engine')+': '+(data.engine||t('label.unknown')),
   t('av.queued')+' '+(Number(data.queued)||0),
   t('av.scanned')+' '+(Number(counts.clean)||0),
   t('av.infected')+' '+(Number(counts.infected)||0),
   t('av.quarantined')+' '+(Number(data.quarantined)||0)].join(' · ');
  const rows=Array.isArray(data.recent)?data.recent:[];
  rowList('#avList',rows,row=>'<article class="lifecycle-row"><div><b>'+esc(row.path||'')+'</b>'+
   '<small>'+esc(row.namespace||'')+' · '+esc(t('av.signature'))+': '+esc(row.signature||t('label.unknown'))+'</small>'+
   '<small class="muted">'+esc(dateTime(row.scanned))+(row.quarantined?' · '+esc(t('av.quarantined')):'')+'</small></div></article>');
  $('#avEmpty').classList.toggle('hidden',!!rows.length);
 }catch(failure){status.textContent=failure.message}
}

// Media player strings. The player is first-party, so its controls need labels in
// both languages rather than relying on the browser's own localised chrome.
Object.assign(STRINGS.ko,{
 'player.play':'재생','player.pause':'일시정지','player.replay':'다시 재생',
 'player.back10':'10초 뒤로','player.forward10':'10초 앞으로',
 'player.mute':'음소거','player.unmute':'음소거 해제','player.volume':'볼륨',
 'player.speed':'재생 속도','player.pip':'화면 속 화면','player.seek':'재생 위치',
 'player.lockControls':'화면 조작 잠금','player.unlockControls':'화면 조작 잠금 해제',
 'player.lockRotation':'화면 회전 잠금','player.unlockRotation':'화면 회전 잠금 해제','player.rotationUnavailable':'이 브라우저에서는 전체화면 회전을 잠글 수 없습니다.'
});
Object.assign(STRINGS.en,{
 'player.play':'Play','player.pause':'Pause','player.replay':'Replay',
 'player.back10':'Back 10 seconds','player.forward10':'Forward 10 seconds',
 'player.mute':'Mute','player.unmute':'Unmute','player.volume':'Volume',
 'player.speed':'Playback speed','player.pip':'Picture in picture','player.seek':'Seek',
 'player.lockControls':'Lock screen controls','player.unlockControls':'Unlock screen controls',
 'player.lockRotation':'Lock screen rotation','player.unlockRotation':'Unlock screen rotation','player.rotationUnavailable':'This browser cannot lock rotation in full screen.'
});

// Clear privileged recovery evidence before a logout transition; late responses are account-fenced.
document.addEventListener('click',event=>{if(event.target.closest?.('#accountSignOut,#logout,[data-action="logout"]')){recoveryLoadGeneration++;document.getElementById('recoveryEvidence')?.remove();}});
