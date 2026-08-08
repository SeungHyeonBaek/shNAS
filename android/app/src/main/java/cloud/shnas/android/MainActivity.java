package cloud.shnas.android;

import android.annotation.SuppressLint;
import android.Manifest;
import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    private static final int PICK_FILES=1001;private final ExecutorService io=Executors.newSingleThreadExecutor();private final ArrayList<RemoteFile> files=new ArrayList<>();
    private TextView pathLabel,status;private ListView list;private FileAdapter adapter;private String currentPath="";
    static final class RemoteFile{String name,path,type;boolean directory;long size,modified;}
    @Override public void onCreate(Bundle state){super.onCreate(state);if(!ShnasApp.from(this).session().hasSession()){startActivity(new Intent(this,LoginActivity.class));finish();return;}build();requestNotificationPermission();if(Build.VERSION.SDK_INT>=33)getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::handleBack);loadFiles();}
    private void build(){
        LinearLayout root=Ui.column(this);root.setBackgroundColor(0xff101214);TextView title=Ui.title(this,"shNAS · "+ShnasApp.from(this).session().user());root.addView(title);
        pathLabel=Ui.text(this,"/");root.addView(pathLabel);LinearLayout actions=Ui.row(this);Button upload=Ui.button(this,"업로드"),vault=Ui.button(this,"보안폴더"),queue=Ui.button(this,"큐"),refresh=Ui.button(this,"새로고침");actions.addView(upload,Ui.weight());actions.addView(vault,Ui.weight());actions.addView(queue,Ui.weight());actions.addView(refresh,Ui.weight());root.addView(actions);
        status=Ui.text(this,"");root.addView(status);list=new ListView(this);adapter=new FileAdapter();list.setAdapter(adapter);root.addView(list,new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,0,1f));
        LinearLayout bottom=Ui.row(this);Button up=Ui.button(this,"상위"),logout=Ui.button(this,"로그아웃");bottom.addView(up,Ui.weight());bottom.addView(logout,Ui.weight());root.addView(bottom);setContentView(root);
        upload.setOnClickListener(v->pickFiles());vault.setOnClickListener(v->startActivity(new Intent(this,VaultActivity.class)));queue.setOnClickListener(v->startActivity(new Intent(this,UploadQueueActivity.class)));refresh.setOnClickListener(v->loadFiles());up.setOnClickListener(v->goUp());logout.setOnClickListener(v->logout());
        list.setOnItemClickListener((p,v,pos,id)->{RemoteFile f=files.get(pos);if(f.directory){currentPath=f.path;loadFiles();}});
    }
    private void requestNotificationPermission(){if(Build.VERSION.SDK_INT>=33&&checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED)requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS},77);}
    private void loadFiles(){status.setText("불러오는 중...");pathLabel.setText(currentPath.isEmpty()?"/":"/"+currentPath);io.execute(()->{try{ArrayList<RemoteFile> loaded=new ArrayList<>();String cursor="";do{String q="/api/v2/files/list?scope=home&paged=1&limit=300&path="+enc(currentPath)+(cursor.isEmpty()?"":"&cursor="+enc(cursor));JSONObject d=ShnasApp.from(this).api().getJson(q);JSONArray a=d.optJSONArray("items");if(a!=null)for(int i=0;i<a.length();i++){JSONObject o=a.getJSONObject(i);RemoteFile f=new RemoteFile();f.name=o.optString("name");f.path=o.optString("path");f.type=o.optString("type");f.directory=o.optBoolean("directory");f.size=o.optLong("size");f.modified=o.optLong("modified");loaded.add(f);}cursor=d.optString("next_cursor","");}while(!cursor.isEmpty());runOnUiThread(()->{files.clear();files.addAll(loaded);adapter.notifyDataSetChanged();status.setText(files.size()+"개 항목");});}catch(ApiException e){if(e.status==401){ShnasApp.from(this).api().clearDirectUpload();ShnasApp.from(this).session().clear();runOnUiThread(()->{startActivity(new Intent(this,LoginActivity.class));finish();});}else runOnUiThread(()->status.setText(e.getMessage()));}catch(Exception e){runOnUiThread(()->status.setText(e.getMessage()));}});}
    private void pickFiles(){Intent i=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION|Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);startActivityForResult(i,PICK_FILES);}
    @Override protected void onActivityResult(int req,int result,Intent data){super.onActivityResult(req,result,data);if(req!=PICK_FILES||result!=RESULT_OK||data==null)return;ArrayList<Uri> uris=new ArrayList<>();if(data.getData()!=null)uris.add(data.getData());ClipData clip=data.getClipData();if(clip!=null)for(int i=0;i<clip.getItemCount();i++)uris.add(clip.getItemAt(i).getUri());int added=0;for(Uri uri:uris){FileSource.persistReadPermission(this,uri);FileSource.Meta m=FileSource.meta(this,uri);if(m.size<0)continue;ShnasApp.from(this).uploads().insertNormal(uri.toString(),m.name,m.mime,m.size,m.modified,"home",currentPath);added++;}if(added>0){boolean ok=UploadScheduler.scheduleFromForeground(this);Ui.toast(this,added+"개 파일을 큐에 추가했습니다."+(ok?"":" 업로드 시작은 큐에서 재시도하세요."));}}
    private void goUp(){if(currentPath.isEmpty())return;int slash=currentPath.lastIndexOf('/');currentPath=slash<0?"":currentPath.substring(0,slash);loadFiles();}
    private void handleBack(){if(!currentPath.isEmpty())goUp();else finish();}
    @SuppressLint("GestureBackNavigation") @Override public void onBackPressed(){handleBack();}
    private void logout(){io.execute(()->{try{ShnasApp.from(this).api().postJson("/api/v2/logout",new JSONObject());}catch(Exception ignored){}ShnasApp.from(this).session().clear();runOnUiThread(()->{startActivity(new Intent(this,LoginActivity.class));finish();});});}
    private static String enc(String v){return android.net.Uri.encode(v);}
    @Override protected void onResume(){super.onResume();if(ShnasApp.from(this).uploads().activeCount()>0&&!UploadEngine.isRunning())UploadScheduler.scheduleFromForeground(this);}
    @Override protected void onDestroy(){io.shutdownNow();super.onDestroy();}
    private final class FileAdapter extends ArrayAdapter<RemoteFile>{FileAdapter(){super(MainActivity.this,android.R.layout.simple_list_item_2,android.R.id.text1,files);}@Override public View getView(int position,View convert,ViewGroup parent){View v=super.getView(position,convert,parent);TextView a=v.findViewById(android.R.id.text1),b=v.findViewById(android.R.id.text2);RemoteFile f=files.get(position);a.setText((f.directory?"▣  ":"▤  ")+f.name);b.setText(f.directory?"폴더":Ui.bytes(f.size)+" · "+f.type);a.setTextColor(0xffffffff);b.setTextColor(0xffaaaaaa);return v;}}
}
