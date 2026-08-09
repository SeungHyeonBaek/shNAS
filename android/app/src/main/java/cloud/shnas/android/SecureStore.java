package cloud.shnas.android;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

public final class SecureStore {
    private static final String KEY_ALIAS = "shnas_android_store_v1";
    private static final String PREFS = "secure_store";
    private final SharedPreferences prefs;

    public SecureStore(Context context) {
        prefs = context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private SecretKey key() throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        if (ks.containsAlias(KEY_ALIAS)) {
            return (SecretKey) ks.getKey(KEY_ALIAS, null);
        }
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }

    public String seal(byte[] plain) throws Exception {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        // AndroidKeyStore requires a provider-generated IV for encryption when
        // randomized encryption is enabled (the secure default). Persist that
        // IV beside the ciphertext and provide it only during decryption.
        cipher.init(Cipher.ENCRYPT_MODE, key());
        byte[] iv = cipher.getIV();
        if (iv == null || iv.length != 12) throw new IllegalStateException("invalid AndroidKeyStore GCM IV");
        byte[] encrypted = cipher.doFinal(plain);
        ByteBuffer out = ByteBuffer.allocate(1 + iv.length + encrypted.length);
        out.put((byte) iv.length).put(iv).put(encrypted);
        return Base64.encodeToString(out.array(), Base64.NO_WRAP);
    }

    public byte[] unseal(String encoded) throws Exception {
        byte[] all = Base64.decode(encoded, Base64.NO_WRAP);
        ByteBuffer in = ByteBuffer.wrap(all);
        int ivLength = in.get() & 0xff;
        if (ivLength != 12 || in.remaining() <= ivLength) throw new IllegalArgumentException("invalid sealed value");
        byte[] iv = new byte[ivLength];
        in.get(iv);
        byte[] encrypted = new byte[in.remaining()];
        in.get(encrypted);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key(), new GCMParameterSpec(128, iv));
        return cipher.doFinal(encrypted);
    }

    public void putString(String name, String value) {
        try {
            prefs.edit().putString(name, seal(value.getBytes(StandardCharsets.UTF_8))).apply();
        } catch (Exception e) {
            throw new IllegalStateException("secure storage failed", e);
        }
    }

    public String getString(String name) {
        String encoded = prefs.getString(name, null);
        if (encoded == null) return "";
        try {
            return new String(unseal(encoded), StandardCharsets.UTF_8);
        } catch (Exception e) {
            prefs.edit().remove(name).apply();
            return "";
        }
    }

    public void remove(String name) {
        prefs.edit().remove(name).apply();
    }

    public void clear() {
        prefs.edit().clear().apply();
    }
}
