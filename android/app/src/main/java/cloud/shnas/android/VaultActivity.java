package cloud.shnas.android;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class VaultActivity extends Activity {
    private static final int PICK_VAULT=2001;private final ExecutorService io=Executors.newSingleThreadExecutor();private final ArrayList<JSONObject> folders=new ArrayList<>();private final ArrayList<String> display=new ArrayList<>();
    private ListView list;private ArrayAdapter<String> adapter;private TextView status,title;private Button upload,lock;private JSONObject currentFolder;private byte[] folderKey;
    @Override public void onCreate(Bundle state){super.onCreate(state);build();if(android.os.Build.VERSION.SDK_INT>=33)getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::handleBack);loadVaults();}
    private void build(){LinearLayout root=Ui.column(this);root.setBackgroundColor(0xff101214);title=Ui.title(this,"보안 폴더");root.addView(title);LinearLayout actions=Ui.row(this);Button create=Ui.button(this,"새 폴더"),refresh=Ui.button(this,"새로고침");upload=Ui.button(this,"암호화 업로드");lock=Ui.button(this,"잠금");actions.addView(create,Ui.weight());actions.addView(upload,Ui.weight());actions.addView(lock,Ui.weight());actions.addView(refresh,Ui.weight());root.addView(actions);status=Ui.text(this,"");root.addView(status);list=new ListView(this);adapter=new ArrayAdapter<String>(this,android.R.layout.simple_list_item_2,android.R.id.text1,display){@Override public View getView(int pos,View cv,ViewGroup parent){View v=super.getView(pos,cv,parent);TextView a=v.findViewById(android.R.id.text1),b=v.findViewById(android.R.id.text2);String row=display.get(pos);String[] p=row.split("\\n",2);a.setText(p[0]);b.setText(p.length>1?p[1]:"");a.setTextColor(0xffffffff);b.setTextColor(0xffaaaaaa);return v;}};list.setAdapter(adapter);root.addView(list,new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,0,1));setContentView(root);upload.setVisibility(View.GONE);lock.setVisibility(View.GONE);create.setOnClickListener(v->createVault());refresh.setOnClickListener(v->{if(currentFolder==null)loadVaults();else renderUnlocked();});upload.setOnClickListener(v->pickFiles());lock.setOnClickListener(v->lockFolder());list.setOnItemClickListener((p,v,pos,id)->{if(currentFolder==null&&pos<folders.size())promptUnlock(folders.get(pos));});}
    private void loadVaults(){lockFolderKeyOnly();currentFolder=null;title.setText("보안 폴더");upload.setVisibility(View.GONE);lock.setVisibility(View.GONE);status.setText("목록 불러오는 중...");io.execute(()->{try{JSONObject d=ShnasApp.from(this).api().getJson("/api/v2/vault");JSONArray a=d.optJSONArray("vaults");ArrayList<JSONObject> fs=new ArrayList<>();ArrayList<String> ds=new ArrayList<>();if(a!=null)for(int i=0;i<a.length();i++){JSONObject f=a.getJSONObject(i);fs.add(f);JSONArray items=f.optJSONArray("items");ds.add("🔒 "+f.optString("name","보안 폴더")+"\n"+(items==null?0:items.length())+"개 파일");}runOnUiThread(()->{folders.clear();folders.addAll(fs);display.clear();display.addAll(ds);adapter.notifyDataSetChanged();status.setText(folders.isEmpty()?"보안 폴더가 없습니다.":"폴더를 눌러 잠금을 해제하세요.");});}catch(Exception e){runOnUiThread(()->status.setText(e.getMessage()));}});}
    private void promptUnlock(JSONObject folder){EditText pass=Ui.edit(this,"보안 폴더 비밀번호",true);new AlertDialog.Builder(this).setTitle(folder.optString("name","보안 폴더")+" 잠금 해제").setView(pass).setNegativeButton("취소",null).setPositiveButton("해제",(d,w)->unlock(folder,pass.getText().toString())).show();}
    private void unlock(JSONObject folder,String passphrase){status.setText("키 파생 중...");io.execute(()->{try{byte[] key=VaultCrypto.unlockFolder(folder,passphrase);runOnUiThread(()->{lockFolderKeyOnly();folderKey=key;currentFolder=folder;title.setText("🔓 "+folder.optString("name","보안 폴더"));upload.setVisibility(View.VISIBLE);lock.setVisibility(View.VISIBLE);renderUnlocked();});}catch(Exception e){runOnUiThread(()->status.setText("잠금 해제 실패: "+e.getMessage()));}});}
    private void renderUnlocked(){if(currentFolder==null||folderKey==null)return;byte[] key=folderKey.clone();JSONObject folder=currentFolder;status.setText("메타데이터 복호화 중...");io.execute(()->{ArrayList<String> ds=new ArrayList<>();JSONArray items=folder.optJSONArray("items");if(items!=null)for(int i=0;i<items.length();i++){try{JSONObject item=items.getJSONObject(i),meta=VaultCrypto.decryptMetadata(item,key);ds.add(meta.optString("name","알 수 없는 파일")+"\n"+Ui.bytes(item.optLong("plaintext_size"))+" · "+meta.optString("type",""));}catch(Exception e){ds.add("복호화할 수 없는 파일\nmetadata error");}}Arrays.fill(key,(byte)0);runOnUiThread(()->{display.clear();display.addAll(ds);adapter.notifyDataSetChanged();status.setText(ds.isEmpty()?"비어 있습니다.":ds.size()+"개 파일 · 암호문은 서버에 그대로 유지됩니다.");});});}
    private void pickFiles(){if(folderKey==null||currentFolder==null)return;Intent i=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION|Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);startActivityForResult(i,PICK_VAULT);}
    @Override protected void onActivityResult(int req,int result,Intent data){super.onActivityResult(req,result,data);if(req!=PICK_VAULT||result!=RESULT_OK||data==null||folderKey==null||currentFolder==null)return;ArrayList<Uri>uris=new ArrayList<>();if(data.getData()!=null)uris.add(data.getData());ClipData clip=data.getClipData();if(clip!=null)for(int i=0;i<clip.getItemCount();i++)uris.add(clip.getItemAt(i).getUri());int added=0;try{for(Uri uri:uris){FileSource.persistReadPermission(this,uri);FileSource.Meta m=FileSource.meta(this,uri);String sealed=ShnasApp.from(this).secure().seal(folderKey);ShnasApp.from(this).uploads().insertVault(uri.toString(),m.name,m.mime,m.size,m.modified,currentFolder.getString("id"),sealed);added++;}}catch(Exception e){status.setText(e.getMessage());}if(added>0){boolean ok=UploadScheduler.scheduleFromForeground(this);Ui.toast(this,added+"개 보안 파일을 큐에 추가했습니다."+(ok?"":" 큐에서 재시도하세요."));}}
    private void createVault(){LinearLayout form=Ui.column(this);EditText name=Ui.edit(this,"폴더 이름",false),pass=Ui.edit(this,"비밀번호 (10자 이상)",true),confirm=Ui.edit(this,"비밀번호 확인",true);form.addView(name);form.addView(pass);form.addView(confirm);new AlertDialog.Builder(this).setTitle("새 보안 폴더").setView(form).setNegativeButton("취소",null).setPositiveButton("생성",(d,w)->{String n=name.getText().toString().trim(),p=pass.getText().toString();if(n.isEmpty()||p.length()<10||!p.equals(confirm.getText().toString())){Ui.toast(this,"이름과 10자 이상 동일한 비밀번호를 확인하세요.");return;}status.setText("보안 폴더 생성 중...");io.execute(()->{try{ShnasApp.from(this).api().postJson("/api/v2/vault",VaultCrypto.createFolderDto(n,p));runOnUiThread(this::loadVaults);}catch(Exception e){runOnUiThread(()->status.setText(e.getMessage()));}});}).show();}
    private void lockFolder(){lockFolderKeyOnly();currentFolder=null;loadVaults();}
    private void lockFolderKeyOnly(){if(folderKey!=null){Arrays.fill(folderKey,(byte)0);folderKey=null;}}
    private void handleBack(){if(currentFolder!=null)lockFolder();else finish();}
    @SuppressLint("GestureBackNavigation") @Override public void onBackPressed(){handleBack();}
    @Override protected void onDestroy(){lockFolderKeyOnly();io.shutdownNow();super.onDestroy();}
}
