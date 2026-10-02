/* Recovery evidence presentation. No remote connection or write action occurs here. */
(function(root){'use strict';
const copy={
 en:{title:'Recovery evidence',hint:'Backup success is not a restore test. These are local records, not a live check of the remote repository.',active:'Active schedules',tested:'Latest snapshots tested',missing:'Without a retained backup',unverified:'Not restore-tested',empty:'No backup schedules configured.',failed:'Recovery evidence is unavailable. No healthy state can be inferred.',observed:'Observed',backup:'Latest retained backup',proof:'Last tested retained snapshot',never:'No evidence',snapshotAge:'Snapshot age',testTime:'Restore tested',rto:'Measured restore time',paused:'Paused',current:'Evidence current',attention:'Needs attention',incomplete:'Partial report: additional schedules were not assessed.',noSnapshot:'No retained backup',next:'Next step',hours:'hours',ms:'ms',readOnly:'Read-only evidence'},
 ko:{title:'복구 검증 현황',hint:'백업 성공과 실제 복원 검증은 다릅니다. 로컬 기록이며 원격 저장소의 현재 연결 상태를 보증하지 않습니다.',active:'활성 예약',tested:'최신 백업 복원 검증',missing:'보존된 백업 없음',unverified:'복원 미검증',empty:'백업 예약이 없습니다.',failed:'복구 검증 기록을 확인하지 못했습니다. 정상 상태로 판단할 수 없습니다.',observed:'확인 시각',backup:'최신 보존 백업',proof:'마지막으로 복원한 보존 백업',never:'검증 기록 없음',snapshotAge:'백업 데이터 경과',testTime:'복원 검증 시각',rto:'측정 복원 시간',paused:'일시 중지',current:'검증 기록 최신',attention:'점검 필요',incomplete:'일부 보고서: 추가 예약은 평가되지 않았습니다.',noSnapshot:'보존 백업 없음',next:'다음 조치',hours:'시간',ms:'ms',readOnly:'읽기 전용 기록'}
};
const actions={
 'inspect-backup-integrity':['Check authenticated decryption and content integrity before trusting this backup. Do not treat this as an account reauthorization error.','이 백업을 신뢰하기 전에 인증된 복호화와 파일 무결성을 점검하세요. 원격 계정 재인증 오류와 구분해야 합니다.'],
 'reauthorize-backup-target':['Reauthorize the remote backup account, then run a backup and an isolated restore test.','원격 백업 계정을 다시 인증한 뒤 백업과 격리 복원 검증을 실행하세요.'],
 'check-backup-target':['Check target access and credentials; then verify a new backup by restoring it.','대상 접근 권한과 인증을 점검한 뒤 새 백업을 실제 복원하여 확인하세요.'],
 'check-backup-capacity':['Check free space at the backup destination.','백업 대상의 남은 용량을 점검하세요.'],
 'check-backup-permissions':['Check write and read permissions on the backup destination.','백업 대상의 읽기·쓰기 권한을 점검하세요.'],
 'check-backup-connectivity':['Check connectivity and request timeouts.','연결 상태와 요청 시간 제한을 점검하세요.'],
 'review-backup-settings':['Review the backup configuration and recent errors.','백업 설정과 최근 오류를 확인하세요.'],
 'run-backup':['Create a successful retained backup, then test an isolated restore.','보존할 백업을 성공적으로 만든 뒤 격리 복원을 검증하세요.'],
 'run-isolated-restore-test':['Use the existing restore-test controls below to test the latest retained backup.','아래 복구 테스트에서 최신 보존 백업을 격리된 위치에 복원하세요.'],
 'keep-testing-recovery':['Keep scheduled backups and periodic restore tests enabled.','예약 백업과 정기적인 복원 검증을 유지하세요.']
};
function esc(v){return String(v??'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));}
function number(v){return Number.isSafeInteger(v)&&v>=0?v:null;}
function stamp(v,lang){const n=number(v);if(!n||n>8640000000000)return '—';const d=new Date(n*1000);return Number.isNaN(d.getTime())?'—':esc(d.toLocaleString(lang));}
function markup(value,language='en'){
 const lang=language.startsWith('ko')?'ko':'en',c=copy[lang];
 if(!value||value.v!==1||value.evidence_source!=='local-catalog'||value.remote_checked!==false||!value.summary||!Array.isArray(value.schedules)||value.schedules.length>500)return '<p class="recovery-error" role="status">'+c.failed+'</p>';
 const stats=[['active',c.active],['latest_tested',c.tested],['missing',c.missing],['unverified',c.unverified]];
 if(stats.some(([k])=>number(value.summary[k])===null))return '<p class="recovery-error" role="status">'+c.failed+'</p>';
 const statusLabels={'paused':c.paused,'evidence-current':c.current,'attention':c.attention,'no-retained-backup':c.noSnapshot};
 const cards=value.schedules.map(row=>{
  const state=Object.hasOwn(statusLabels,row?.status)?row.status:'attention',b=row?.backup,p=row?.restore_test;
  const age=number(row?.tested_snapshot_age_seconds);const selected=actions[row?.next_action]||actions['review-backup-settings'];
  return '<article class="recovery-card" data-recovery-status="'+state+'"><header><strong>'+esc(String(row?.scope||'—').slice(0,128))+'</strong><span class="recovery-state">'+statusLabels[state]+'</span></header><small class="muted">'+esc(String(row?.id||'').slice(0,128))+'</small><dl><div><dt>'+c.backup+'</dt><dd>'+stamp(b?.finished,lang)+'</dd></div><div><dt>'+c.proof+'</dt><dd>'+esc(p?.snapshot_id||c.never)+'</dd></div><div><dt>'+c.testTime+'</dt><dd>'+stamp(p?.tested_at,lang)+'</dd></div><div><dt>'+c.snapshotAge+'</dt><dd>'+(age===null?'—':(age/3600).toFixed(1)+' '+c.hours)+'</dd></div><div><dt>'+c.rto+'</dt><dd>'+(number(p?.rto_ms)===null?'—':String(p.rto_ms)+' '+c.ms)+'</dd></div></dl><p class="recovery-next"><b>'+c.next+': </b>'+selected[lang==='ko'?1:0]+'</p></article>';
 }).join('');
 return '<p class="muted recovery-disclaimer">'+c.hint+'</p><div class="recovery-stats">'+stats.map(([key,label])=>'<div><strong>'+value.summary[key]+'</strong><span>'+label+'</span></div>').join('')+'</div>'+(value.truncated?'<p class="recovery-error" role="status">'+c.incomplete+'</p>':'')+'<p class="muted">'+c.observed+': '+stamp(value.checked_at,lang)+' · '+c.readOnly+'</p><div class="recovery-grid">'+(cards||'<p>'+c.empty+'</p>')+'</div>';
}
const api={markup};if(typeof module!=='undefined'&&module.exports)module.exports=api;else root.ShNASRecovery=api;
})(globalThis);
