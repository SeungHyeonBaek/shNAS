package cloud.shnas.android;

import android.app.Activity;
import android.app.AlertDialog;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

public final class UploadQueueActivity extends Activity {
    private final Handler timer=new Handler(Looper.getMainLooper());private final ArrayList<UploadDb.Job> rows=new ArrayList<>();private QueueAdapter adapter;private TextView summary;
    private final Runnable tick=new Runnable(){@Override public void run(){refresh();timer.postDelayed(this,1000);}};
    @Override public void onCreate(Bundle state){super.onCreate(state);LinearLayout root=Ui.column(this);root.setBackgroundColor(0xff101214);root.addView(Ui.title(this,"업로드 큐"));LinearLayout actions=Ui.row(this);Button resume=Ui.button(this,"모두 재개"),pause=Ui.button(this,"일시중지"),clear=Ui.button(this,"완료 지우기");actions.addView(resume,Ui.weight());actions.addView(pause,Ui.weight());actions.addView(clear,Ui.weight());root.addView(actions);summary=Ui.text(this,"");root.addView(summary);ListView list=new ListView(this);adapter=new QueueAdapter();list.setAdapter(adapter);root.addView(list,new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,0,1));setContentView(root);resume.setOnClickListener(v->{if(!UploadScheduler.resumeAllFromForeground(this))Ui.toast(this,"업로드 작업을 시작하지 못했습니다.");refresh();});pause.setOnClickListener(v->{UploadScheduler.pauseAll(this);refresh();});clear.setOnClickListener(v->{ShnasApp.from(this).uploads().clearDone();refresh();});list.setOnItemLongClickListener((p,v,pos,id)->{showActions(rows.get(pos));return true;});}
    private void refresh(){List<UploadDb.Job> all=ShnasApp.from(this).uploads().all();rows.clear();rows.addAll(all);adapter.notifyDataSetChanged();long total=0,done=0;int active=0;for(UploadDb.Job j:all){total+=j.size;done+=Math.min(j.size,j.doneBytes);if(!"done".equals(j.state))active++;}summary.setText(active+"개 남음 · "+Ui.bytes(done)+" / "+Ui.bytes(total));}
    private void showActions(UploadDb.Job j){String[] actions={"재개","일시중지","큐에서 제거"};new AlertDialog.Builder(this).setTitle(j.name).setItems(actions,(d,w)->{if(w==0){ShnasApp.from(this).uploads().resume(j.id);UploadScheduler.scheduleFromForeground(this);}else if(w==1){ShnasApp.from(this).uploads().paused(j.id);}else{if(!"uploading".equals(j.state)&&!"verifying".equals(j.state))ShnasApp.from(this).uploads().delete(j.id);}refresh();}).show();}
    @Override protected void onResume(){super.onResume();timer.post(tick);}
    @Override protected void onPause(){timer.removeCallbacks(tick);super.onPause();}
    private final class QueueAdapter extends ArrayAdapter<UploadDb.Job>{QueueAdapter(){super(UploadQueueActivity.this,android.R.layout.simple_list_item_2,android.R.id.text1,rows);}@Override public View getView(int position,View convert,ViewGroup parent){View v=super.getView(position,convert,parent);TextView a=v.findViewById(android.R.id.text1),b=v.findViewById(android.R.id.text2);UploadDb.Job j=rows.get(position);a.setText(("vault".equals(j.kind)?"🔒 ":"")+j.name+" · "+j.percent()+"%");String error=j.error==null||j.error.isEmpty()?"":" · "+j.error;b.setText(j.state+" · "+Ui.bytes(j.doneBytes)+" / "+Ui.bytes(j.size)+error);a.setTextColor(0xffffffff);b.setTextColor(0xffaaaaaa);return v;}}
}
