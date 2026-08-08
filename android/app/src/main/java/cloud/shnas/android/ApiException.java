package cloud.shnas.android;

import java.io.IOException;

public final class ApiException extends IOException {
    public final int status;
    public final String code;

    public ApiException(int status, String code, String message) {
        super(message == null || message.isEmpty() ? code : message);
        this.status = status;
        this.code = code == null ? "http-error" : code;
    }
}
