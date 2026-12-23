#!/usr/bin/env node
// Where the menu of an item opens for a press at x, y.
const assert=require('node:assert/strict');
const {place}=require('../web/item-menu-r265.js');
assert.deepEqual(place(100,120,220,300,1280,900),{left:100,top:120});
// Near the right and lower edge it opens to the other side.
assert.deepEqual(place(1200,850,220,300,1280,900),{left:980,top:550});
// On a phone neither side may have room; it stays on screen.
assert.deepEqual(place(195,400,300,560,390,844),{left:82,top:276});
assert.deepEqual(place(5,5,300,900,390,844),{left:8,top:8});
console.log('item menu: ok');
