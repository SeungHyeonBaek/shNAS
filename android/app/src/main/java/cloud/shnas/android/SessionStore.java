package cloud.shnas.android;

import android.content.Context;

import org.json.JSONObject;

import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

public final class SessionStore {
    private static final String COOKIES = "session.cookies";
    private static final String CSRF = "session.csrf";
    private static final String USER = "session.user";
    private final SecureStore secure;
    private final Map<String, String> cookies = new LinkedHashMap<>();
    private String csrf = "";
    private String user = "";

    public SessionStore(Context context, SecureStore secure) {
        this.secure = secure;
        load();
    }

    private synchronized void load() {
        cookies.clear();
        csrf = secure.getString(CSRF);
        user = secure.getString(USER);
        String raw = secure.getString(COOKIES);
        if (raw.isEmpty()) return;
        try {
            JSONObject object = new JSONObject(raw);
            Iterator<String> keys = object.keys();
            while (keys.hasNext()) {
                String key = keys.next();
                cookies.put(key, object.optString(key, ""));
            }
        } catch (Exception ignored) {
            clear();
        }
    }

    private synchronized void persistCookies() {
        JSONObject object = new JSONObject();
        for (Map.Entry<String, String> entry : cookies.entrySet()) {
            try { object.put(entry.getKey(), entry.getValue()); } catch (Exception ignored) {}
        }
        secure.putString(COOKIES, object.toString());
    }

    public synchronized void captureSetCookies(Map<String, List<String>> headers) {
        if (headers == null) return;
        boolean changed = false;
        for (Map.Entry<String, List<String>> entry : headers.entrySet()) {
            if (entry.getKey() == null || !entry.getKey().equalsIgnoreCase("Set-Cookie")) continue;
            for (String raw : entry.getValue()) {
                if (raw == null) continue;
                String first = raw.split(";", 2)[0];
                int eq = first.indexOf('=');
                if (eq <= 0) continue;
                String name = first.substring(0, eq).trim();
                String value = first.substring(eq + 1).trim();
                if (value.isEmpty()) cookies.remove(name); else cookies.put(name, value);
                changed = true;
            }
        }
        if (changed) persistCookies();
    }

    public synchronized String cookieHeader() {
        StringBuilder out = new StringBuilder();
        for (Map.Entry<String, String> entry : cookies.entrySet()) {
            if (entry.getValue().isEmpty()) continue;
            if (out.length() > 0) out.append("; ");
            out.append(entry.getKey()).append('=').append(entry.getValue());
        }
        return out.toString();
    }

    public synchronized void setIdentity(String csrfValue, String userValue) {
        csrf = csrfValue == null ? "" : csrfValue;
        user = userValue == null ? "" : userValue;
        secure.putString(CSRF, csrf);
        secure.putString(USER, user);
    }


    public synchronized void adoptBrowserSession(String cookieHeader, String csrfValue, String userValue) {
        cookies.clear();
        if (cookieHeader != null) {
            for (String part : cookieHeader.split(";")) {
                int eq = part.indexOf('=');
                if (eq <= 0) continue;
                String name = part.substring(0, eq).trim(), value = part.substring(eq + 1).trim();
                if (!name.isEmpty() && !value.isEmpty()) cookies.put(name, value);
            }
        }
        csrf = csrfValue == null ? "" : csrfValue;
        user = userValue == null ? "" : userValue;
        persistCookies();
        secure.putString(CSRF, csrf);
        secure.putString(USER, user);
    }

    public synchronized String csrf() { return csrf; }
    public synchronized String user() { return user; }
    public synchronized boolean hasSession() { return !cookieHeader().isEmpty() && !csrf.isEmpty(); }

    public synchronized void clear() {
        cookies.clear(); csrf = ""; user = "";
        secure.remove(COOKIES); secure.remove(CSRF); secure.remove(USER);
    }

    public synchronized void clearSession() {
        cookies.entrySet().removeIf(entry -> {
            String name = entry.getKey();
            return !(name.equals("nas_device_id") || name.startsWith("nas_device_"));
        });
        csrf = ""; user = "";
        persistCookies(); secure.remove(CSRF); secure.remove(USER);
    }
}
