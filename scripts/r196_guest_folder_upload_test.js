const fs=require('fs');
const path=require('path');
const vm=require('vm');

const app=fs.readFileSync(path.resolve(__dirname,'..','web','app.js'),'utf8');
let checks=0,failures=0;
function check(name,pass,detail){checks++;if(pass)return;failures++;console.log(`FAIL ${name}${detail===undefined?'':' :: '+JSON.stringify(detail)}`)}

const begin=app.indexOf('function guestUploadPasswordGroups(files)');
const end=app.indexOf('\nasync function collectGuestUploadPasswords',begin);
check('password-group-helper-present',begin>=0&&end>begin,{begin,end});
if(begin>=0&&end>begin){
 const sandbox={result:null,input:[]};
 vm.createContext(sandbox);
 vm.runInContext(`${app.slice(begin,end)}\nresult=guestUploadPasswordGroups(input);`,sandbox);
 const a={name:'one.txt',webkitRelativePath:'Holiday/one.txt'};
 const b={name:'two.jpg',webkitRelativePath:'Holiday/Photos/two.jpg'};
 sandbox.input=[a,b];vm.runInContext('result=guestUploadPasswordGroups(input);',sandbox);
 check('one-folder-one-password-group',sandbox.result.length===1&&sandbox.result[0].folder===true&&sandbox.result[0].name==='Holiday',sandbox.result);
 check('nested-files-stay-in-folder-group',sandbox.result[0]?.files?.length===2,sandbox.result[0]);

 const c={name:'other.txt',webkitRelativePath:'Work/other.txt'};
 const loose={name:'loose.txt',webkitRelativePath:''};
 sandbox.input=[a,c,loose];vm.runInContext('result=guestUploadPasswordGroups(input);',sandbox);
 check('separate-folders-get-separate-prompts',sandbox.result.length===3&&sandbox.result.filter(group=>group.folder).length===2,sandbox.result);
 check('loose-file-keeps-file-password-prompt',sandbox.result.some(group=>!group.folder&&group.name==='loose.txt'&&group.files.length===1),sandbox.result);
}

check('folder-password-dialog-copy-ko',app.includes("'guest.folderPasswordCreateTitle':'폴더 비밀번호 설정'")&&app.includes('폴더 구조는 그대로 유지됩니다.'));
check('folder-password-dialog-copy-en',app.includes("'guest.folderPasswordCreateTitle':'Set folder password'")&&app.includes('folder structure will be preserved'));
check('one-prompt-result-applies-to-group',app.includes('for(const file of group.files)passwords.set(file,password)'));
check('folder-relative-path-preserved',app.includes("const relative=file.webkitRelativePath||''")&&app.includes("relative.split('/').slice(0,-1).join('/')"));
check('guest-password-sent-to-resumable-create',app.includes("body.guest_file_password=u.guestFilePassword"));

console.log(`${failures?'GUEST_FOLDER_UPLOAD_FAIL':'GUEST_FOLDER_UPLOAD_OK'} ${checks-failures}/${checks} checks`);
process.exit(failures?1:0);
