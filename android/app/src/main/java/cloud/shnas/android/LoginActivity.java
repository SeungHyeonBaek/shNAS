package cloud.shnas.android;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.text.InputType;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.credentials.Credential;
import androidx.credentials.CredentialManager;
import androidx.credentials.CredentialManagerCallback;
import androidx.credentials.GetCredentialRequest;
import androidx.credentials.GetCredentialResponse;
import androidx.credentials.GetPublicKeyCredentialOption;
import androidx.credentials.PublicKeyCredential;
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
    private LinearLayout factor,codeBox,recoveryBox;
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
        LinearLayout root=Ui.scrollPage(this,R.string.login_title,false);
        root.addView(Ui.text(this,ServerAddress.authority()));
        username=field(root,R.string.login_username,false,View.AUTOFILL_HINT_USERNAME);
        password=field(root,R.string.login_password,true,View.AUTOFILL_HINT_PASSWORD);
        password.setImeOptions(EditorInfo.IME_ACTION_GO);

        // Shown only after the server asks for the second step.
        factor=new LinearLayout(this);factor.setOrientation(LinearLayout.VERTICAL);factor.setVisibility(View.GONE);root.addView(factor,Ui.wide());
        codeBox=new LinearLayout(this);codeBox.setOrientation(LinearLayout.VERTICAL);factor.addView(codeBox,Ui.wide());
        totp=field(codeBox,R.string.login_code,false,null);totp.setInputType(InputType.TYPE_CLASS_NUMBER);
        recoveryBox=new LinearLayout(this);recoveryBox.setOrientation(LinearLayout.VERTICAL);recoveryBox.setVisibility(View.GONE);factor.addView(recoveryBox,Ui.wide());
        recovery=field(recoveryBox,R.string.login_recovery,false,null);
        Button swap=Ui.linkButton(this,getString(R.string.login_use_recovery));factor.addView(swap);
        swap.setOnClickListener(v->{
            boolean code=recoveryBox.getVisibility()==View.VISIBLE;
            codeBox.setVisibility(code?View.VISIBLE:View.GONE);recoveryBox.setVisibility(code?View.GONE:View.VISIBLE);
            swap.setText(code?R.string.login_use_recovery:R.string.login_use_code);totp.setText("");recovery.setText("");(code?totp:recovery).requestFocus();
        });
        for(EditText last:new EditText[]{password,totp,recovery}){last.setImeOptions(EditorInfo.IME_ACTION_GO);last.setOnEditorActionListener((v,action,event)->{if(login.isEnabled())doLogin();return true;});}

        status=Ui.status(this);root.addView(status);
        login=Ui.primaryButton(this,getString(R.string.login_submit));((LinearLayout.LayoutParams)login.getLayoutParams()).topMargin=Ui.dp(this,18);root.addView(login);
        passkey=Ui.button(this,getString(R.string.login_passkey));if(Build.VERSION.SDK_INT>=Build.VERSION_CODES.P)root.addView(passkey);
        Button server=Ui.linkButton(this,getString(R.string.server_change));root.addView(server);server.setOnClickListener(v->ServerActivity.confirmChange(this));
        login.setOnClickListener(v->doLogin());
        passkey.setOnClickListener(v->doPasskeyLogin());
    }

    private EditText field(LinearLayout parent,int name,boolean secret,String autofill){
        parent.addView(Ui.label(this,getString(name)));
        EditText view=Ui.edit(this,getString(name),secret);if(autofill!=null)view.setAutofillHints(autofill);parent.addView(view);return view;
    }

    private void validateExisting(){
        setBusy(true,R.string.login_session_check);
        io.execute(()->{try{ShnasApp.from(this).api().getJson("/api/v2/me");runOnUiThread(this::openMain);}catch(Exception e){ShnasApp.from(this).session().clearSession();runOnUiThread(()->setBusy(false,R.string.login_again));}});
    }

    private void doLogin(){
        String u=username.getText().toString().trim(),p=password.getText().toString();
        if(u.isEmpty()||p.isEmpty()){Ui.say(status,getString(R.string.login_missing),true);return;}
        setBusy(true,R.string.login_working);
        io.execute(()->{
            try{
                JSONObject result=ShnasApp.from(this).api().login(u,p,totp.getText().toString(),recovery.getText().toString());
                boolean restricted=result.optBoolean("restricted",false);
                runOnUiThread(()->{
                    password.setText("");totp.setText("");recovery.setText("");
                    if(restricted)openMain();else offerPasskeyRegistration();
                });
            }catch(Exception e){runOnUiThread(()->loginFailed(e));}
        });
    }

    private void offerPasskeyRegistration(){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){openMain();return;}
        setBusy(false,0);
        new AlertDialog.Builder(this)
                .setTitle(R.string.passkey_offer)
                .setMessage(R.string.passkey_offer_detail)
                .setNegativeButton(R.string.passkey_offer_later,(dialog,which)->openMain())
                .setPositiveButton(R.string.passkey_offer_open,(dialog,which)->beginPasskeyRegistration())
                .setOnCancelListener(dialog->openMain())
                .show();
    }

    private void beginPasskeyRegistration(){
        // The shell owns the same purpose-bound step-up flow for password,
        // TOTP and existing passkeys. A successful login alone is not a proof.
        startActivity(new Intent(this,ShellActivity.class)
                .putExtra(ShellActivity.EXTRA_SECURITY_SETTINGS,true));
        finish();
    }

    private void doPasskeyLogin(){
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){Ui.say(status,getString(R.string.passkey_android9),true);return;}
        String u=username.getText().toString().trim();
        if(u.isEmpty()){Ui.say(status,getString(R.string.passkey_username),true);username.requestFocus();return;}
        setBusy(true,R.string.passkey_preparing);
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
        if(Build.VERSION.SDK_INT<Build.VERSION_CODES.P){setBusy(false,R.string.passkey_android9);return;}
        try{
            credentialSignal=new CancellationSignal();
            GetPublicKeyCredentialOption option=new GetPublicKeyCredentialOption(options,null,Collections.emptySet());
            GetCredentialRequest request=new GetCredentialRequest.Builder().addCredentialOption(option).build();
            credentialManager.getCredentialAsync(this,request,credentialSignal,mainExecutor,
                    new CredentialManagerCallback<GetCredentialResponse,GetCredentialException>(){
                        @Override public void onResult(GetCredentialResponse response){
                            Credential credential=response.getCredential();
                            if(!(credential instanceof PublicKeyCredential)){
                                setBusy(false,R.string.passkey_unsupported);return;
                            }
                            finishPasskeyLogin(user,challengeId,((PublicKeyCredential)credential).getAuthenticationResponseJson());
                        }
                        @Override public void onError(GetCredentialException e){
                            if(e instanceof NoCredentialException){setBusy(false,R.string.passkey_none);return;}
                            setBusy(false,friendly(e));
                        }
                    });
        }catch(Exception e){setBusy(false,friendly(e));}
    }

    private void finishPasskeyLogin(String user,String challengeId,String credentialJson){
        setBusy(true,R.string.passkey_verifying);
        io.execute(()->{
            try{
                ShnasApp.from(this).api().passkeyAuthFinish(user,challengeId,credentialJson);
                runOnUiThread(this::openMain);
            }catch(Exception e){runOnUiThread(()->setBusy(false,friendly(e)));}
        });
    }

    /** The server answers with codes; people get a sentence that says what to do. */
    private int friendly(Exception e){
        if(e instanceof GetCredentialException)return R.string.passkey_cancelled;
        switch(e instanceof ApiException?((ApiException)e).code:""){
            case "invalid-credentials": return R.string.login_wrong;
            case "two-factor-required": return totp.length()+recovery.length()>0?R.string.login_code_wrong:R.string.login_code_needed;
            case "two-factor-replayed": return R.string.login_code_replayed;
            case "login-throttled": case "login-busy": case "passkey-login-throttled": return R.string.login_throttled;
            case "passkey-unavailable": return R.string.passkey_none;
            case "passkey-challenge-invalid": return R.string.passkey_expired;
            case "passkey-verification-failed": return R.string.passkey_rejected;
            default: return R.string.login_failed;
        }
    }

    private void loginFailed(Exception e){
        int message=friendly(e);boolean asked=message==R.string.login_code_needed;
        setBusy(false,message);
        if(asked)Ui.say(status,getString(message),false);
        if(e instanceof ApiException&&((ApiException)e).code.startsWith("two-factor-re")){
            factor.setVisibility(View.VISIBLE);totp.setText("");recovery.setText("");(recoveryBox.getVisibility()==View.VISIBLE?recovery:totp).requestFocus();
        }
    }

    private void setBusy(boolean busy,int message){
        for(View view:new View[]{login,passkey,username,password,totp,recovery})view.setEnabled(!busy);
        Ui.say(status,message==0?"":getString(message),!busy);
    }

    private void openMain(){startActivity(new Intent(this,ShellActivity.class));finish();}

    @Override protected void onDestroy(){
        if(credentialSignal!=null)credentialSignal.cancel();
        io.shutdownNow();
        super.onDestroy();
    }
}
