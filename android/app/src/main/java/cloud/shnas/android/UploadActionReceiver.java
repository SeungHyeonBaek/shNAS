package cloud.shnas.android;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

public final class UploadActionReceiver extends BroadcastReceiver {
    public static final String ACTION_PAUSE_ALL="cloud.shnas.android.PAUSE_UPLOADS";
    @Override public void onReceive(Context context,Intent intent){if(ACTION_PAUSE_ALL.equals(intent.getAction()))UploadScheduler.pauseAll(context);}
}
