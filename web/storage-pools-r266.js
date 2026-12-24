"use strict";
// Storage pools on the admin page: the list, and making, growing, repairing and removing a pool.
// Loaded by app-ui (loadUIFeature('pools')) when an administrator opens that page.
(()=>{
Object.assign(STRINGS.ko,{
  'pool.level.healing':'자가 복구 미러 · 추천', 'pool.level.healingHint':'모든 파일을 서로 다른 디스크에 두 벌 보관하고 매달 검사해, 망가진 부분을 스스로 고칩니다. 크기가 다른 디스크를 섞어도 되고 나중에 하나씩 늘릴 수 있습니다.',
  'pool.healingMissing':'자가 복구 미러를 쓰려면 서버에 btrfs-progs를 설치하고 sudo python3 scripts/install_host_services.py를 다시 실행하세요.',
  'pool.damageFound':n=>`망가진 블록 ${n}개를 찾아 고침`, 'pool.damageLost':n=>`고치지 못한 블록 ${n}개 — 백업에서 되살리세요`, 'pool.missingDisk':n=>`빠진 디스크 ${n}`,
  'pool.problem.replace':'새 디스크로 바꾸지 못했습니다. 남은 디스크를 빼지 마세요. 필요 없는 파일을 지운 뒤 디스크를 다시 추가하세요.', 'pool.problem.balance':'파일을 모든 디스크에 고르게 나누지 못했습니다. 공간이 부족할 수 있습니다.', 'pool.problemLog':'자세한 기록',
  'pool.holds':v=>`지금 ${v} 데이터가 있음. 만들면 지워집니다`, 'pool.error.storage-pool-healing-unavailable':'이 서버는 아직 자가 복구 미러를 만들 수 없습니다. btrfs-progs를 설치하고 호스트 서비스를 다시 설치하세요.',
  'pool.loading':'풀 정보를 확인합니다...', 'pool.level.raid0':'RAID 0 · 속도 우선', 'pool.level.raid1':'RAID 1 · 미러', 'pool.level.raid5':'RAID 5 · 디스크 1개 여유',
  'pool.level.raid6':'RAID 6 · 디스크 2개 여유', 'pool.level.raid10':'RAID 10 · 미러 + 스트라이프', 'pool.level.linear':'Linear · 단순 연결', 'pool.state.planned':'준비',
  'pool.state.creating':'생성 중', 'pool.state.active':'정상', 'pool.state.degraded':'축소 운영', 'pool.state.failed':'고장', 'pool.state.removed':'삭제됨',
  'pool.role.active':'사용 중', 'pool.role.spare':'예비', 'pool.role.failed':'고장', 'pool.op.create':'풀 생성', 'pool.op.add-spare':'디스크 추가',
  'pool.op.fail-device':'디스크 격리', 'pool.op.remove-device':'디스크 제거', 'pool.op.scrub':'정합성 검사', 'pool.op.delete':'풀 삭제', 'pool.intent.pending':'대기 중',
  'pool.intent.running':'진행 중', 'pool.intent.succeeded':'완료', 'pool.intent.failed':'실패', 'pool.intent.rejected':'거부됨', 'pool.memberCount':n=>`디스크 ${n}개`,
  'pool.usable':v=>`사용 가능 ${v}`, 'pool.tolerates':n=>`디스크 ${n}개 고장까지 견딤`, 'pool.noRedundancy':'이중화 없음', 'pool.failedMembers':n=>`고장 디스크 ${n}개 — 즉시 교체하세요`,
  'pool.spareStandby':n=>`예비 디스크 ${n}개 대기`, 'pool.rebuilding':'예비 디스크로 자동 복구 진행 중 — 별도 조치 필요 없음', 'pool.needsDisk':'이중화가 약해진 상황입니다. 디스크를 교체하세요.',
  'pool.syncing':(what,pct)=>pct===null?what:`${what} ${pct.toFixed(1)}%`, 'pool.sync.resync':'초기 동기화 진행 중 — 끝나면 이중화가 적용됩니다',
  'pool.sync.recovery':'데이터 복구 진행 중', 'pool.sync.reshape':'용량 확장 진행 중', 'pool.sync.check':'정합성 검사 진행 중', 'pool.poolCount':n=>`풀 ${n}개`,
  'pool.eligibleCount':n=>`사용 가능한 디스크 ${n}개`, 'pool.agentAge':s=>`${s}초 전 확인`, 'pool.intentAge':s=>`${s}초 전 요청`,
  'pool.intentStuck':'호스트 에이전트가 이 요청을 처리하지 않고 있습니다.', 'pool.eligible':'사용 가능', 'pool.ineligible':'사용 불가', 'pool.reason.system':'시스템 디스크',
  'pool.reason.claimed':'다른 풀에서 사용 중', 'pool.reason.inUse':'마운트되어 있음', 'pool.reason.free':'비어 있음', 'pool.attach':'내 드라이브에 붙이기', 'pool.detach':'붙이기 해제',
  'pool.grow':'용량 확장', 'pool.growTitle':'디스크를 추가해 용량 늘리기', 'pool.growHint':'디스크를 추가하면 배열을 다시 배치합니다. 몇 시간이 걸릴 수 있고 중간에 되돌릴 수 없습니다.',
  'pool.growPick':'추가할 디스크', 'pool.growPreview':'결과 미리보기', 'pool.growApply':'확장 시작', 'pool.growBefore':'현재 용량', 'pool.growAfter':'확장 후',
  'pool.growGain':'늘어나는 용량', 'pool.growQueued':'확장을 요청했습니다. 재배치가 진행되는 동안 계속 사용할 수 있습니다.', 
  'pool.growDegradedWarn':'디스크가 하나 빠진 상태에서는 확장할 수 없습니다. 먼저 교체하세요.',
  'pool.spareTitle':'예비 디스크 추가', 'pool.spareHint':'평소에는 쉬고 있다가 디스크가 고장나면 자동으로 투입됩니다.', 
  'pool.attachTitle':'풀을 데이터 저장소로 사용', 'pool.attachPath':'폴더 경로',
  'pool.attachPathHint':'팀 폴더가 들어갈 이름입니다. 비워두면 풀 이름을 사용합니다.', 'pool.attachQueued':'붙이기를 요청했습니다. 곧 반영됩니다.', 'pool.detachQueued':'붙이기 해제를 요청했습니다.',
  'pool.detachTitle':'풀 붙이기 해제', 'pool.detachWarn':'연결을 해제하면 이 풀의 파일을 더 이상 읽지 못합니다. 데이터는 삭제되지 않습니다.', 'pool.attach.detached':'붙여지지 않음',
  'pool.attach.attaching':'붙이는 중...', 'pool.attach.visible':'사용 중', 'pool.attach.awaiting-restart':'재시작 필요', 'pool.attach.failed':'붙이기 실패',
  'pool.restartNeeded':'풀이 마운트됐지만 새 경로는 실행 중인 서비스에 보이지 않습니다. 아래 명령으로 재생성하세요.', 'pool.restartCmd':'호스트에서 상태 폴더를 다시 연결하려면 아래를 실행하십시오',
  'pool.attachedFolders':'팀 폴더 {0}개', 'pool.detachBlocked':'팀 폴더가 남아 있어 해제할 수 없습니다.', 'pool.scrub':'정합성 검사', 'pool.replace':'디스크 교체', 'pool.delete':'삭제',
  'pool.wizardTitle':'저장소 풀 만들기', 'pool.name':'풀 이름', 'pool.nameHint':'영문 소문자, 숫자, - 와 _ 만 사용합니다.', 'pool.pickDisks':'사용할 디스크 선택',
  'pool.levelLabel':'RAID 방식', 'pool.filesystem':'파일 시스템', 'pool.confirmCreate':'이 구성으로 만들기', 'pool.needMore':n=>`디스크 ${n}개를 더 선택하세요`,
  'pool.needEven':'RAID 10은 디스크 개수가 짝수여야 합니다.', 'pool.needTwoDisks':'사용 가능한 디스크가 2개 이상 필요합니다.', 'pool.usableBig':v=>`실제 사용 가능 용량 ${v}`,
  'pool.rawTotal':v=>`전체 디스크 용량 ${v}`, 'pool.redundancyCost':v=>`이중화에 사용 ${v}`, 'pool.wastedWarn':v=>`디스크 크기가 달라 ${v}를 쓸 수 없습니다`,
  'pool.survives':n=>`디스크 ${n}개가 고장나도 데이터가 유지됩니다`, 'pool.noRedundancyWarn':'디스크 1개만 고장나도 전체 데이터가 사라집니다.',
  'pool.createQueued':'풀 생성을 요청했습니다. 호스트 에이전트가 곧 처리합니다.', 'pool.scrubQueued':'정합성 검사를 요청했습니다.', 'pool.rebuildQueued':'디스크 교체를 요청했습니다.',
  'pool.deleteQueued':'풀 삭제를 요청했습니다.', 'pool.replaceTitle':n=>`${n} 디스크 교체`, 'pool.failMember':'교체할 디스크', 'pool.markFailedFirst':'먼저 고장으로 표시하고 배열에서 제거',
  'pool.newDisk':'새 디스크', 'pool.noFreeDisk':'사용 가능한 디스크가 없습니다', 'pool.rebuildHint':'새 디스크를 넣으면 자동으로 재구성이 시작됩니다. 재구성 중에도 계속 사용할 수 있습니다.',
  'pool.startRebuild':'재구성 시작', 'pool.deleteTitle':n=>`${n} 삭제`, 'pool.deleteWarn':(n,v)=>`${n}의 데이터 ${v}가 모두 사라집니다. 되돌릴 수 없습니다.`,
  'pool.typeName':n=>`확인을 위해 "${n}" 을 입력하세요`, 'pool.wipeMembers':'디스크의 RAID 서명까지 지우기', 'pool.confirmDelete':'영구 삭제',
  'pool.error.storage-pool-invalid-name':'풀 이름을 확인하세요.', 'pool.error.storage-pool-unknown-level':'지원하지 않는 RAID 방식입니다.',
  'pool.error.storage-pool-too-few-devices':'이 방식에는 디스크가 더 필요합니다.', 'pool.error.storage-pool-odd-members':'RAID 10은 짝수 개의 디스크가 필요합니다.',
  'pool.error.storage-pool-duplicate-device':'같은 디스크를 두 번 선택했습니다.', 'pool.error.storage-pool-unknown-device':'디스크 목록이 바뀌었습니다. 새로고침 후 다시 시도하세요.',
  'pool.error.storage-pool-system-device':'시스템 디스크는 사용할 수 없습니다.', 'pool.error.storage-pool-device-in-use':'이미 사용 중인 디스크입니다.',
  'pool.error.storage-pool-device-claimed':'다른 풀이 사용하는 디스크입니다.', 'pool.error.storage-pool-zero-size-device':'용량을 읽을 수 없는 디스크입니다.',
  'pool.error.storage-pool-agent-unavailable':'호스트 에이전트가 아직 디스크 정보를 보고하지 않았습니다.',
  'pool.error.storage-pool-agent-stale':'디스크 정보가 오래되었습니다. 호스트 에이전트를 확인하세요.', 'pool.error.storage-pool-confirmation-mismatch':'입력한 이름이 풀 이름과 다릅니다.',
  'pool.error.storage-pool-not-ready':'풀이 아직 준비되지 않았습니다.', 'pool.error.storage-pool-not-found':'풀을 찾을 수 없습니다.',
  'pool.encrypt':'디스크 암호화', 'pool.encrypted':'암호화됨',
  'pool.encryptHint':'디스크를 빼 가거나 버리거나 수리를 맡겨도 내용을 읽을 수 없습니다. 이 서버에서는 자동으로 열립니다. 만든 뒤에는 켜거나 끌 수 없습니다. 쓰던 디스크에 있던 옛 내용은 새 파일로 덮일 때까지 남습니다.',
  'pool.encryptKit':'풀을 만든 뒤 복구 파일을 새로 만드세요. 서버가 고장 나면 복구 파일에 든 키로만 풀을 열 수 있습니다.',
  'pool.encryptMissing':'암호화하려면 서버에 cryptsetup을 설치하고 sudo python3 scripts/install_host_services.py를 다시 실행하세요.',
  'pool.error.storage-pool-encryption-unavailable':'이 서버는 아직 풀을 암호화할 수 없습니다. cryptsetup을 설치하고 호스트 서비스를 다시 설치하세요.',
  'pool.error.storage-pool-device-required':'디스크를 선택하세요.', 'pool.error.storage-pool-unsupported-filesystem':'지원하지 않는 파일 시스템입니다.',
});
Object.assign(STRINGS.en,{
  'pool.level.healing':'Self-healing mirror · recommended', 'pool.level.healingHint':'Keeps two copies of every file on different disks, checks them every month and repairs what went bad. Disks of different sizes can be mixed, and more can be added one at a time.',
  'pool.healingMissing':'For a self-healing mirror, install btrfs-progs on the server and run sudo python3 scripts/install_host_services.py again.',
  'pool.damageFound':n=>`${n} bad blocks found and repaired`, 'pool.damageLost':n=>`${n} blocks could not be repaired — restore from a backup`, 'pool.missingDisk':n=>`missing disk ${n}`,
  'pool.problem.replace':'The new disk could not take the place of the old one. Leave the other disks in. Delete files you do not need, then add the disk again.', 'pool.problem.balance':'The files could not be spread over all disks. There may not be enough room.', 'pool.problemLog':'Details',
  'pool.holds':v=>`has ${v} data now, which will be erased`, 'pool.error.storage-pool-healing-unavailable':'This server cannot make a self-healing mirror yet. Install btrfs-progs and install the host services again.',
  'pool.loading':'Checking pools...', 'pool.level.raid0':'RAID 0 · speed', 'pool.level.raid1':'RAID 1 · mirror',
  'pool.level.raid5':'RAID 5 · one disk spare', 'pool.level.raid6':'RAID 6 · two disks spare', 'pool.level.raid10':'RAID 10 · mirror + stripe',
  'pool.level.linear':'Linear · concatenation', 'pool.state.planned':'Planned', 'pool.state.creating':'Creating', 'pool.state.active':'Healthy',
  'pool.state.degraded':'Degraded', 'pool.state.failed':'Failed', 'pool.state.removed':'Removed', 'pool.role.active':'In use', 'pool.role.spare':'Spare',
  'pool.role.failed':'Failed', 'pool.op.create':'Create pool', 'pool.op.add-spare':'Add disk', 'pool.op.fail-device':'Mark failed',
  'pool.op.remove-device':'Remove disk', 'pool.op.scrub':'Scrub', 'pool.op.delete':'Delete pool', 'pool.intent.pending':'Queued',
  'pool.intent.running':'Running', 'pool.intent.succeeded':'Done', 'pool.intent.failed':'Failed', 'pool.intent.rejected':'Rejected',
  'pool.memberCount':n=>`${n} disks`, 'pool.usable':v=>`${v} usable`, 'pool.tolerates':n=>`survives ${n} disk failure(s)`,
  'pool.noRedundancy':'No redundancy', 'pool.failedMembers':n=>`${n} failed disk(s) — replace now`,
  'pool.spareStandby':n=>`${n} spare disk(s) on standby`, 'pool.rebuilding':'Rebuilding onto the hot spare — no action needed',
  'pool.needsDisk':'Redundancy is reduced. Install a replacement disk.', 'pool.syncing':(what,pct)=>pct===null?what:`${what} ${pct.toFixed(1)}%`,
  'pool.sync.resync':'Initial sync running — redundancy applies once it finishes', 'pool.sync.recovery':'Rebuilding data',
  'pool.sync.reshape':'Expanding capacity', 'pool.sync.check':'Consistency check running', 'pool.poolCount':n=>`${n} pool(s)`,
  'pool.eligibleCount':n=>`${n} disk(s) available`, 'pool.agentAge':s=>`checked ${s}s ago`, 'pool.intentAge':s=>`requested ${s}s ago`,
  'pool.intentStuck':'The host agent has not picked up this request.', 'pool.eligible':'Available', 'pool.ineligible':'Unavailable',
  'pool.reason.system':'System disk', 'pool.reason.claimed':'Used by another pool', 'pool.reason.inUse':'Mounted', 'pool.reason.free':'Empty',
  'pool.attach':'Attach to my drive', 'pool.detach':'Detach', 'pool.grow':'Expand capacity', 'pool.growTitle':'Add disks to grow this pool',
  'pool.growHint':'Adding disks reshapes the array. This can run for hours and cannot be undone partway.', 'pool.growPick':'Disks to add',
  'pool.growPreview':'Preview result', 'pool.growApply':'Start expansion', 'pool.growBefore':'Current capacity', 'pool.growAfter':'After expansion',
  'pool.growGain':'Capacity gained', 'pool.growQueued':'Expansion requested. The pool stays usable while it reshapes.',
  'pool.growDegradedWarn':'A pool missing a disk cannot be expanded. Replace it first.', 'pool.spareTitle':'Add a hot spare',
  'pool.spareHint':'It stays idle until a disk fails, then rebuilds automatically.',
  'pool.attachTitle':'Serve data from this pool', 'pool.attachPath':'Folder path',
  'pool.attachPathHint':'The name team folders will live under. Leave blank to use the pool name.',
  'pool.attachQueued':'Attach requested. This takes a moment.', 'pool.detachQueued':'Detach requested.', 'pool.detachTitle':'Detach pool',
  'pool.detachWarn':'Detaching stops serving files from this pool. Nothing is deleted.', 'pool.attach.detached':'Not attached',
  'pool.attach.attaching':'Attaching...', 'pool.attach.visible':'Serving data', 'pool.attach.awaiting-restart':'Restart required',
  'pool.attach.failed':'Attach failed',
  'pool.restartNeeded':'The pool is mounted, but running services cannot see the new path yet. Recreate them with the command below.',
  'pool.restartCmd':'Run this on the host to pick up the mount', 'pool.attachedFolders':'{0} team folders',
  'pool.detachBlocked':'Team folders still live here, so it cannot be detached.', 'pool.scrub':'Scrub', 'pool.replace':'Replace disk',
  'pool.delete':'Delete', 'pool.wizardTitle':'Create a storage pool', 'pool.name':'Pool name', 'pool.nameHint':'Lowercase letters, digits, - and _ only.',
  'pool.pickDisks':'Choose disks', 'pool.levelLabel':'RAID level', 'pool.filesystem':'Filesystem', 'pool.confirmCreate':'Create with this layout',
  'pool.needMore':n=>`Select ${n} more disk(s)`, 'pool.needEven':'RAID 10 needs an even number of disks.',
  'pool.needTwoDisks':'At least two available disks are required.', 'pool.usableBig':v=>`${v} usable`, 'pool.rawTotal':v=>`${v} raw across all disks`,
  'pool.redundancyCost':v=>`${v} spent on redundancy`, 'pool.wastedWarn':v=>`${v} unreachable because the disks differ in size`,
  'pool.survives':n=>`Data survives ${n} disk failure(s)`, 'pool.noRedundancyWarn':'A single disk failure loses everything.',
  'pool.createQueued':'Pool creation queued. The host agent will pick it up shortly.', 'pool.scrubQueued':'Scrub queued.',
  'pool.rebuildQueued':'Disk replacement queued.', 'pool.deleteQueued':'Pool deletion queued.', 'pool.replaceTitle':n=>`Replace a disk in ${n}`,
  'pool.failMember':'Disk to replace', 'pool.markFailedFirst':'Mark failed and remove from the array first', 'pool.newDisk':'New disk',
  'pool.noFreeDisk':'No available disk', 'pool.rebuildHint':'Adding a disk starts the rebuild automatically. The pool stays usable while it rebuilds.',
  'pool.startRebuild':'Start rebuild', 'pool.deleteTitle':n=>`Delete ${n}`,
  'pool.deleteWarn':(n,v)=>`All ${v} of data in ${n} will be destroyed. This cannot be undone.`, 'pool.typeName':n=>`Type "${n}" to confirm`,
  'pool.wipeMembers':'Also wipe the RAID signature from each disk', 'pool.confirmDelete':'Delete permanently',
  'pool.error.storage-pool-invalid-name':'Check the pool name.', 'pool.error.storage-pool-unknown-level':'Unsupported RAID level.',
  'pool.error.storage-pool-too-few-devices':'This level needs more disks.',
  'pool.error.storage-pool-odd-members':'RAID 10 needs an even number of disks.',
  'pool.error.storage-pool-duplicate-device':'The same disk was selected twice.',
  'pool.error.storage-pool-unknown-device':'The disk list changed. Refresh and try again.',
  'pool.error.storage-pool-system-device':'The system disk cannot be used.', 'pool.error.storage-pool-device-in-use':'That disk is already in use.',
  'pool.error.storage-pool-device-claimed':'Another pool owns that disk.', 'pool.error.storage-pool-zero-size-device':'That disk reports no capacity.',
  'pool.error.storage-pool-agent-unavailable':'The host agent has not reported any disks yet.',
  'pool.error.storage-pool-agent-stale':'The disk information is stale. Check the host agent.',
  'pool.error.storage-pool-confirmation-mismatch':'The name you typed does not match.', 'pool.error.storage-pool-not-ready':'The pool is not ready yet.',
  'pool.encrypt':'Encrypt the disks', 'pool.encrypted':'Encrypted',
  'pool.encryptHint':'Nobody can read the disks after they are stolen, thrown away or sent for repair. This server opens them by itself. This cannot be changed later. What a used disk held before stays on it until new files cover it.',
  'pool.encryptKit':'Make a new recovery kit after the pool is made. If this server breaks, only the key in the kit opens the pool.',
  'pool.encryptMissing':'To encrypt a pool, install cryptsetup on the server and run sudo python3 scripts/install_host_services.py again.',
  'pool.error.storage-pool-encryption-unavailable':'This server cannot encrypt pools yet. Install cryptsetup and install the host services again.',
  'pool.error.storage-pool-not-found':'Pool not found.', 'pool.error.storage-pool-device-required':'Select a disk.',
  'pool.error.storage-pool-unsupported-filesystem':'Unsupported filesystem.',
});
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
 if(level==='healing'){
  // The two copies are on different disks.
  usable=Math.min(Math.floor(total/2),total-Math.max(...sizes));
  return {usable,raw:total,redundancy:usable,wasted:total-2*usable};
 }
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

function poolDisk(name){return name.startsWith('missing-')?t('pool.missingDisk',name.slice(8)):name.replace('/dev/','')}

function poolLevelRedundant(level){return ['healing','raid1','raid5','raid6','raid10'].includes(level)}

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
   if(pool.encrypted)facts.push(t('pool.encrypted'));
   if(pool.usable_bytes)facts.push(t('pool.usable',fmt(pool.usable_bytes)));
   if(pool.device)facts.push(pool.device);
   if(pool.mount_point)facts.push(pool.mount_point);
   facts.push(pool.fault_tolerance>0?t('pool.tolerates',pool.fault_tolerance):t('pool.noRedundancy'));
   if(spares)facts.push(t('pool.spareStandby',spares));
   if(pool.damage?.found)facts.push(t('pool.damageFound',pool.damage.found));
   if(pool.damage?.lost)facts.push(t('pool.damageLost',pool.damage.lost));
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
   const bad=needsOperator||pool.problem||pool.state==='degraded'||pool.state==='failed';
   const memberChips=members.map(m=>
     '<span class="pool-chip'+(m.role==='failed'?' bad':'')+(m.role==='spare'?' standby':'')+'">'+esc(poolDisk(m.device))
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
    +(pool.problem?'<small class="bad">'+esc(t('pool.problem.'+pool.problem))+'</small><small class="mono">'+esc(t('pool.problemLog'))+': sudo journalctl -u shnas-pool-'+esc(pool.problem+'-'+pool.name)+'</small>':'')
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
  status.classList.toggle('warn',Boolean(agent.stale&&pools.length)||pools.some(p=>p.state==='degraded'||p.state==='failed'));
 }catch(e){status.textContent=e.message}
}

function openPoolWizard(){
 const free=(poolSnapshot.devices||[]).filter(d=>d.eligible);
 if(free.length<2){toast(t('pool.needTwoDisks'));return}
 const healing=poolSnapshot.agent?.healing,levels=[...(healing?['healing']:[]),'raid1','raid5','raid6','raid10','raid0','linear'];
 const deviceRows=free.map(d=>
  '<label class="pool-pick"><input type="checkbox" name="device" value="'+esc(d.name)+'" data-size="'+d.size_bytes+'">'
  +'<span><b>'+esc(d.name)+'</b><small>'+esc(fmt(d.size_bytes))+'</small>'+(d.filesystem?'<small class="warn-text">'+esc(t('pool.holds',d.filesystem))+'</small>':'')+'</span></label>').join('');
 const levelOptions=levels.map(l=>'<option value="'+l+'">'+esc(poolLevelLabel(l))+'</option>').join('');
 modal('<h2 id="modalTitle">'+esc(t('pool.wizardTitle'))+'</h2><form id="poolForm" class="form">'
  +'<label>'+esc(t('pool.name'))+'<input name="name" required autofocus pattern="[a-z0-9][a-z0-9_-]{0,31}" placeholder="tank"></label>'
  +'<p class="muted">'+esc(t('pool.nameHint'))+'</p>'
  +'<fieldset><legend>'+esc(t('pool.pickDisks'))+'</legend>'+deviceRows+'</fieldset>'
  +'<label>'+esc(t('pool.levelLabel'))+'<select name="level">'+levelOptions+'</select></label>'
  +'<p class="muted" id="poolLevelHint">'+esc(t(healing?'pool.level.healingHint':'pool.healingMissing'))+'</p>'
  +'<label id="poolFilesystem">'+esc(t('pool.filesystem'))+'<select name="filesystem"><option value="ext4">ext4</option><option value="xfs">xfs</option><option value="btrfs">btrfs</option></select></label>'
  +(poolSnapshot.agent?.encryption?'<label><input type="checkbox" name="encrypted"> '+esc(t('pool.encrypt'))+'</label><p class="muted">'+esc(t('pool.encryptHint'))+'</p><p class="warn-text" id="poolEncryptKit" hidden>'+esc(t('pool.encryptKit'))+'</p>':'<p class="muted">'+esc(t('pool.encryptMissing'))+'</p>')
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
  // A self-healing mirror is a filesystem of its own.
  $('#poolFilesystem').hidden=level==='healing';
  if(healing)$('#poolLevelHint').hidden=level!=='healing';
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
  // Widths are set below: the page's security policy ignores style attributes in HTML text.
  const bars='<div class="pool-bar"><span class="usable"></span><span class="redundancy"></span><span class="wasted"></span></div>';
  const lines=['<b>'+esc(t('pool.usableBig',fmt(cap.usable)))+'</b>',
   '<small>'+esc(t('pool.rawTotal',fmt(cap.raw)))+'</small>',
   '<small>'+esc(t('pool.redundancyCost',fmt(cap.redundancy)))+'</small>'];
  if(cap.wasted>0)lines.push('<small class="warn-text">'+esc(t('pool.wastedWarn',fmt(cap.wasted)))+'</small>');
  lines.push('<small>'+esc(poolLevelRedundant(level)?t('pool.survives',level==='raid6'?2:1):t('pool.noRedundancyWarn'))+'</small>');
  preview.innerHTML=bars+lines.join('');
  for(const part of ['usable','redundancy','wasted'])preview.querySelector('.pool-bar>.'+part).style.width=(cap.raw?cap[part]/cap.raw*100:0)+'%';
 }

 form.addEventListener('change',refreshPreview);
 refreshPreview();
 form.encrypted?.addEventListener('change',()=>{$('#poolEncryptKit').hidden=!form.encrypted.checked});

 form.onsubmit=async event=>{
  event.preventDefault();
  const error=$('#poolFormError');
  error.textContent='';
  const devices=selected().map(p=>p.value);
  try{
   await post('/api/v2/admin/storage/pools',{name:form.name.value.trim(),level:form.level.value,filesystem:form.filesystem.value,devices,encrypted:Boolean(form.encrypted?.checked)});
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
 const memberOptions=members.map(m=>'<option value="'+esc(m.device)+'">'+esc(poolDisk(m.device))+' · '+esc(t('pool.role.'+m.role))+'</option>').join('');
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

window.ShNASPools=Object.freeze({loadPools});
})();
