package cloud.shnas.android;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.credentials.CreateCredentialResponse;
import androidx.credentials.CreatePublicKeyCredentialRequest;
import androidx.credentials.CreatePublicKeyCredentialResponse;
import androidx.credentials.Credential;
import androidx.credentials.CredentialManager;
import androidx.credentials.CredentialManagerCallback;
import androidx.credentials.GetCredentialRequest;
import androidx.credentials.GetCredentialResponse;
import androidx.credentials.GetPublicKeyCredentialOption;
import androidx.credentials.PublicKeyCredential;
import androidx.credentials.exceptions.CreateCredentialException;
import androidx.credentials.exceptions.GetCredentialException;
import androidx.credentials.exceptions.NoCredentialException;

import org.json.JSONObject;

import java.util.Collections;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class LoginActivity extends Activity {
    private final ExecutorService io=Executors.newSingleThreadExecutor();
    private final Executor mainExecutor=command->runOnUiThread(command);
    private EditText username,password,totp,recovery;
    private TextView status;
    private Button login,passkey;
    private CredentialManager credentialManager;
    private CancellationSignal credentialSignal;

    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        credentialManager=CredentialManager.create(this);
        build();
        if(ShnasApp.from(this).session().hasSession())validateExisting();
    }

    private void build(){
        ScrollView scroll=new ScrollView(this);LinearLayout root=Ui.column(this);root.setBackgroundColor(Ui.BACKGROUND);scroll.addView(root,new ScrollView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,ViewGroup.LayoutParams.WRAP_CONTENT));
        root.addView(Ui.title(this,"shNAS"));
        root.addView(Ui.text(this,"Android 네이티브 클라이언트 · HTTPS 전용"));
        username=Ui.edit(this,"사용자 이름",false);
        password=Ui.edit(this,"비밀번호",true);
        totp=Ui.edit(this,"2단계 인증 코드 (필요한 경우)",false);
        recovery=Ui.edit(this,"복구 코드 (선택)",false);
        root.addView(username);root.addView(password);root.addView(totp);root.addView(recovery);
        root.addView(Ui.gap(this,12));
        login=Ui.primaryButton(this,"비밀번호로 로그인");root.addView(login);
        root.addView(Ui.gap(this,8));
        passkey=Ui.button(this,"Passkey로 로그인");root.addView(passkey);
        root.addView(Ui.text(this,"Passkey는 Android가 지문·생체인증 또는 기기 PIN·패턴·비밀번호로 확인합니다."));
        status=Ui.text(this,"");root.addView(status);
        login.setOnClickListener(v->doLogin());
        passkey.setOnClickListener(v->doPasskeyLogin());
        setContentView(scroll);
    }

    private void validateExisting(){
        setBusy(true,"기존 세션 확인 중...");
        io.execute(()->{try{ShnasApp.from(this).api().getJson("/api/v2/me");runOnUiThread(this::openMain);}catch(Exception e){ShnasApp.from(this).session().clearSession();runOnUiThread(()->setBusy(false,"다시 로그인해 주세요."));}});
    }

    private void doLogin(){
        String u=username.getText().toString().trim(),p=password.getText().toString();
        if(u.isEmpty()||p.isEmpty()){status.setText("사용자 이름과 비밀번호를 입력하세요.");return;}
        setBusy(true,"로그인 중...");
        io.execute(()->{
            try{
                JSONObject result=ShnasApp.from(this).api().login(u,p,totp.getText().toString(),recovery.getText().toString());
                boolean restricted=result.optBoolean("restricted",false);
                runOnUiThread(()->{if(restricted)openMain();else offerPasskeyRegistration();});
            }catch(Exception e){runOnUiThread(()->setBusy(false,friendly(e)));}
        });
    }

    private void offerPasskeyRegistration(){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){openMain();return;}
        setBusy(false,"");
        new AlertDialog.Builder(this)
                .setTitle("Passkey 등록")
                .setMessage("이 기기에 Passkey를 등록하면 다음부터 지문·생체인증 또는 PIN·패턴·기기 비밀번호로 로그인할 수 있습니다.")
                .setNegativeButton("나중에",(dialog,which)->openMain())
                .setPositiveButton("등록",(dialog,which)->beginPasskeyRegistration())
                .setOnCancelListener(dialog->openMain())
                .show();
    }

    private void beginPasskeyRegistration(){
        setBusy(true,"Passkey 등록 준비 중...");
        io.execute(()->{
            try{
                JSONObject start=ShnasApp.from(this).api().passkeyRegisterStart();
                String challengeId=start.getString("challenge_id");
                String options=start.getJSONObject("options").toString();
                runOnUiThread(()->createPasskey(challengeId,options));
            }catch(Exception e){runOnUiThread(()->registrationFailed(e));}
        });
    }

    private void createPasskey(String challengeId,String options){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){registrationFailed(new IllegalStateException("Android 9 이상에서 Passkey를 사용할 수 있습니다."));return;}
        try{
            credentialSignal=new CancellationSignal();
            CreatePublicKeyCredentialRequest request=new CreatePublicKeyCredentialRequest(
                    options,null,false,null,false,false);
            credentialManager.createCredentialAsync(this,request,credentialSignal,mainExecutor,
                    new CredentialManagerCallback<CreateCredentialResponse,CreateCredentialException>(){
                        @Override public void onResult(CreateCredentialResponse response){
                            if(!(response instanceof CreatePublicKeyCredentialResponse)){
                                registrationFailed(new IllegalStateException("지원되지 않는 Passkey 응답입니다."));return;
                            }
                            String json=((CreatePublicKeyCredentialResponse)response).getRegistrationResponseJson();
                            finishPasskeyRegistration(challengeId,json);
                        }
                        @Override public void onError(CreateCredentialException e){registrationFailed(e);}
                    });
        }catch(Exception e){registrationFailed(e);}
    }

    private void finishPasskeyRegistration(String challengeId,String credentialJson){
        setBusy(true,"Passkey 확인 중...");
        io.execute(()->{
            try{
                String label=(Build.MANUFACTURER+" "+Build.MODEL).trim();
                ShnasApp.from(this).api().passkeyRegisterFinish(challengeId,credentialJson,label);
                runOnUiThread(this::openMain);
            }catch(Exception e){runOnUiThread(()->registrationFailed(e));}
        });
    }

    private void registrationFailed(Exception e){
        setBusy(false,"Passkey 등록을 완료하지 못했습니다. 비밀번호 로그인은 계속 사용할 수 있습니다.\n"+friendly(e));
        new AlertDialog.Builder(this)
                .setTitle("Passkey 등록 안 됨")
                .setMessage("비밀번호 로그인은 그대로 사용할 수 있습니다. 앱은 지금 계속 열 수 있습니다.")
                .setNegativeButton("로그인 화면",null)
                .setPositiveButton("계속",(dialog,which)->openMain())
                .show();
    }

    private void doPasskeyLogin(){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){status.setText("Android 9 이상에서 Passkey를 사용할 수 있습니다.");return;}
        String u=username.getText().toString().trim();
        if(u.isEmpty()){status.setText("Passkey를 사용할 사용자 이름을 입력하세요.");username.requestFocus();return;}
        setBusy(true,"Passkey 확인 준비 중...");
        io.execute(()->{
            try{
                JSONObject start=ShnasApp.from(this).api().passkeyAuthStart(u);
                String challengeId=start.getString("challenge_id");
                String options=start.getJSONObject("options").toString();
                runOnUiThread(()->getPasskey(u,challengeId,options));
            }catch(Exception e){runOnUiThread(()->setBusy(false,friendly(e)));}
        });
    }

    private void getPasskey(String user,String challengeId,String options){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){setBusy(false,"Android 9 이상에서 Passkey를 사용할 수 있습니다.");return;}
        try{
            credentialSignal=new CancellationSignal();
            GetPublicKeyCredentialOption option=new GetPublicKeyCredentialOption(options,null,Collections.emptySet());
            GetCredentialRequest request=new GetCredentialRequest.Builder().addCredentialOption(option).build();
            credentialManager.getCredentialAsync(this,request,credentialSignal,mainExecutor,
                    new CredentialManagerCallback<GetCredentialResponse,GetCredentialException>(){
                        @Override public void onResult(GetCredentialResponse response){
                            Credential credential=response.getCredential();
                            if(!(credential instanceof PublicKeyCredential)){
                                setBusy(false,"지원되지 않는 사용자 인증 정보입니다.");return;
                            }
                            finishPasskeyLogin(user,challengeId,((PublicKeyCredential)credential).getAuthenticationResponseJson());
                        }
                        @Override public void onError(GetCredentialException e){
                            if(e instanceof NoCredentialException){setBusy(false,"이 계정에 등록된 Passkey가 없습니다. 비밀번호로 로그인해 주세요.");return;}
                            setBusy(false,friendly(e));
                        }
                    });
        }catch(Exception e){setBusy(false,friendly(e));}
    }

    private void finishPasskeyLogin(String user,String challengeId,String credentialJson){
        setBusy(true,"Passkey 로그인 확인 중...");
        io.execute(()->{
            try{
                ShnasApp.from(this).api().passkeyAuthFinish(user,challengeId,credentialJson);
                runOnUiThread(this::openMain);
            }catch(Exception e){runOnUiThread(()->setBusy(false,friendly(e)));}
        });
    }

    private String friendly(Exception e){
        if(e instanceof ApiException){
            ApiException api=(ApiException)e;
            switch(api.code){
                case "passkey-unavailable": return "이 계정에 등록된 Passkey가 없습니다. 먼저 비밀번호로 로그인해 Passkey를 등록하세요.";
                case "passkey-login-throttled": return "Passkey 시도가 너무 많습니다. 잠시 후 다시 시도하세요.";
                case "passkey-challenge-invalid": return "Passkey 요청이 만료되었거나 이미 사용되었습니다. 다시 시도하세요.";
                case "passkey-verification-failed": return "Passkey 확인에 실패했습니다. 다시 시도하거나 비밀번호로 로그인하세요.";
                case "passkey-recent-login-required": return "Passkey 등록 전에 비밀번호로 다시 로그인해 주세요.";
                case "passkey-already-registered": return "이미 등록된 Passkey입니다.";
            }
        }
        String message=e==null?"":e.getMessage();
        if(message==null||message.trim().isEmpty())message="Passkey 작업이 취소되었거나 사용할 수 없습니다.";
        return message;
    }

    private void setBusy(boolean busy,String message){
        login.setEnabled(!busy);passkey.setEnabled(!busy);username.setEnabled(!busy);password.setEnabled(!busy);totp.setEnabled(!busy);recovery.setEnabled(!busy);status.setText(message==null?"":message);
    }

    private void openMain(){startActivity(new Intent(this,ShellActivity.class));finish();}

    @Override protected void onDestroy(){
        if(credentialSignal!=null)credentialSignal.cancel();
        io.shutdownNow();
        super.onDestroy();
    }
}
