package cloud.shnas.android;

import java.io.IOException;

public final class ApiException extends IOException {
    public final int status;
    public final String code;
    public final long retryAfterMillis;

    public ApiException(int status, String code, String message) {
        this(status,code,message,0L);
    }

    public ApiException(int status,String code,String message,long retryAfterMillis) {
        super(message == null || message.isEmpty() ? code : message);
        this.retryAfterMillis=Math.max(0L,retryAfterMillis);
        this.status = status;
        this.code = code == null ? "http-error" : code;
    }
}
