package cloud.shnas.android;

import java.net.ConnectException;
import java.net.NoRouteToHostException;
import java.net.SocketException;
import java.net.SocketTimeoutException;
import java.net.UnknownHostException;

import javax.net.ssl.SSLException;

/** Says why an upload failed in words that tell the person what to do next. */
final class UploadErrors {
    private UploadErrors() { }

    static String text(Exception error) {
        if (error instanceof ApiException) {
            ApiException refused = (ApiException) error;
            int known = message(refused.status, refused.code);
            return known != 0 ? ShnasApp.text(known) : ShnasApp.text(R.string.failed_other, refused.code + ", " + refused.status);
        }
        if (error instanceof SSLException) return ShnasApp.text(R.string.failed_certificate);
        if (error instanceof UnknownHostException || error instanceof ConnectException || error instanceof NoRouteToHostException
                || error instanceof SocketTimeoutException || error instanceof SocketException) return ShnasApp.text(R.string.failed_network);
        // Android refuses once the photo is gone or the person has withdrawn the permission.
        if (error instanceof java.io.FileNotFoundException || error instanceof SecurityException && error.getMessage() != null && error.getMessage().contains("Permission")) return ShnasApp.text(R.string.failed_file_gone);
        String message = error.getMessage();
        return message == null || message.isEmpty() ? ShnasApp.text(R.string.upload_failed) : message;
    }

    /** The text for an answer of the server, or 0 when there is none of its own. */
    static int message(int status, String code) {
        switch (code) {
            case "quota-exceeded": case "folder-quota-exceeded": case "group-quota-exceeded": case "shared-quota-exceeded": return R.string.failed_quota;
            case "appliance-quota-exceeded": return R.string.failed_full;
            case "emergency-read-only": return R.string.failed_read_only;
            case "upload-too-large": case "upload-body-too-large": return R.string.failed_too_large;
            case "upload-artifact-changed": case "vault-item-expired": case "upload-session-not-found": return R.string.failed_start_over;
            case "admin-mfa-required": return R.string.failed_two_step;
            default:
        }
        if (code.equals("antivirus-infected")) return R.string.failed_virus;
        if (code.startsWith("antivirus-")) return R.string.failed_virus_check;
        if (status == 401) return R.string.failed_sign_in;
        if (status == 403) return R.string.failed_forbidden;
        if (status == 404) return R.string.failed_folder_gone;
        if (status == 413) return R.string.failed_too_large;
        if (status == 507) return R.string.failed_full;
        if (status == 429 || status == 408 || status >= 500) return R.string.failed_busy;
        return 0;
    }
}
