#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict');
const {markup}=require('../web/recovery-r205.js');
const value={v:1,evidence_source:'local-catalog',remote_checked:false,checked_at:1,summary:{active:1,latest_tested:0,missing:0,unverified:1},schedules:[{id:'synthetic',scope:'home',status:'attention',next_action:'inspect-backup-integrity'}]};
assert.ok(markup(value,'ko').includes('파일 무결성'));
assert.ok(markup(value,'en').includes('authenticated decryption'));
assert.ok(!markup(value,'en').includes('Evidence current</span>'));
console.log('r206 recovery integrity guidance: 3 checks passed');
