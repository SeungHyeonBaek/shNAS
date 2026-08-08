package cloud.shnas.android;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class LoginActivity extends Activity {
    private final ExecutorService io=Executors.newSingleThreadExecutor();
    private EditText username,password,totp,recovery;private TextView status;private Button login;
    @Override public void onCreate(Bundle state){super.onCreate(state);build();if(ShnasApp.from(this).session().hasSession())validateExisting();}
    private void build(){
        ScrollView scroll=new ScrollView(this);LinearLayout root=Ui.column(this);root.setBackgroundColor(0xff101214);scroll.addView(root,new ScrollView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,ViewGroup.LayoutParams.WRAP_CONTENT));
        root.addView(Ui.title(this,"shNAS"));root.addView(Ui.text(this,"Android 네이티브 클라이언트 · HTTPS 전용"));
        username=Ui.edit(this,"사용자 이름",false);password=Ui.edit(this,"비밀번호",true);totp=Ui.edit(this,"2단계 인증 코드 (필요한 경우)",false);recovery=Ui.edit(this,"복구 코드 (선택)",false);
        root.addView(username);root.addView(password);root.addView(totp);root.addView(recovery);root.addView(Ui.gap(this,12));login=Ui.button(this,"로그인");root.addView(login);status=Ui.text(this,"");root.addView(status);login.setOnClickListener(v->doLogin());setContentView(scroll);
    }
    private void validateExisting(){setBusy(true,"기존 세션 확인 중...");io.execute(()->{try{ShnasApp.from(this).api().getJson("/api/v2/me");runOnUiThread(this::openMain);}catch(Exception e){ShnasApp.from(this).session().clear();runOnUiThread(()->setBusy(false,"다시 로그인해 주세요."));}});}
    private void doLogin(){String u=username.getText().toString().trim(),p=password.getText().toString();if(u.isEmpty()||p.isEmpty()){status.setText("사용자 이름과 비밀번호를 입력하세요.");return;}setBusy(true,"로그인 중...");io.execute(()->{try{ShnasApp.from(this).api().login(u,p,totp.getText().toString(),recovery.getText().toString());runOnUiThread(this::openMain);}catch(Exception e){runOnUiThread(()->setBusy(false,e.getMessage()));}});}
    private void setBusy(boolean busy,String message){login.setEnabled(!busy);username.setEnabled(!busy);password.setEnabled(!busy);totp.setEnabled(!busy);recovery.setEnabled(!busy);status.setText(message==null?"":message);}
    private void openMain(){startActivity(new Intent(this,MainActivity.class));finish();}
    @Override protected void onDestroy(){io.shutdownNow();super.onDestroy();}
}
