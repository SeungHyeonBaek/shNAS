#!/usr/bin/env node
'use strict';

const fs = require('fs');
const path = require('path');

const root = path.resolve(__dirname, '..');
const app = fs.readFileSync(path.join(root, 'web', 'app.js'), 'utf8');
const checks = [
  ["purged sources are excluded from the whole-NAS bundle", "[...uniqueBySource.values()].filter(x=>x.last_state!=='source-owner-purged')"],
  ["purged source state has a Korean label", "'backup.state.source-owner-purged':'원본 계정 삭제됨'"],
  ["purged source state has an English label", "'backup.state.source-owner-purged':'source account deleted'"],
  ["single run action is disabled for a purged source", "x.enabled&&!sourceUnavailable?'':' disabled'"],
  ["single resume action is disabled for a purged source", "sourceUnavailable?' disabled':''"],
  ["backend error has a Korean explanation", "'error.backup-source-owner-unavailable':'원본 계정이 삭제되었거나 비활성화되어 이 예약을 재개할 수 없습니다.'"],
  ["backend error has an English explanation", "'error.backup-source-owner-unavailable':'The source account was deleted or disabled, so this schedule cannot be resumed.'"],
];

let passed = 0;
for (const [name, needle] of checks) {
  if (!app.includes(needle)) {
    console.error(`not ok - ${name}`);
    process.exitCode = 1;
    continue;
  }
  passed += 1;
  console.log(`ok - ${name}`);
}

console.log(`${passed}/${checks.length} checks passed`);
