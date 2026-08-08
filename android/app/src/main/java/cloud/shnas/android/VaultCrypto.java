package cloud.shnas.android;

import org.json.JSONArray;
import org.json.JSONObject;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;

import javax.crypto.Cipher;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.PBEKeySpec;
import javax.crypto.spec.SecretKeySpec;

public final class VaultCrypto {
    public static final int CHUNK_BYTES = 8 * 1024 * 1024;
    public static final int OVERHEAD = 28;
    private static final String CHECK = "shNAS-vault-check-v1";
    private static final SecureRandom RANDOM = new SecureRandom();

    private VaultCrypto() {}

    public static byte[] derivePasswordKey(String passphrase, byte[] salt, int iterations) throws Exception {
        PBEKeySpec spec = new PBEKeySpec(passphrase.toCharArray(), salt, iterations, 256);
        try { return SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).getEncoded(); }
        finally { spec.clearPassword(); }
    }

    public static byte[] unlockFolder(JSONObject folder, String passphrase) throws Exception {
        byte[] passwordKey = derivePasswordKey(passphrase, b64(folder.getString("salt")), folder.getInt("iterations"));
        byte[] check = join(b64(folder.getString("check_nonce")), b64(folder.getString("check_ciphertext")));
        byte[] plain = decrypt(passwordKey, check, "check");
        if (!CHECK.equals(new String(plain, StandardCharsets.UTF_8))) throw new SecurityException("비밀번호가 올바르지 않습니다.");
        if (folder.optInt("crypto_version", 1) < 2) return passwordKey;
        String nonce = folder.optString("key_nonce", ""), ciphertext = folder.optString("key_ciphertext", "");
        if (nonce.isEmpty() || ciphertext.isEmpty()) throw new SecurityException("보안 폴더 키가 없습니다.");
        byte[] raw = decrypt(passwordKey, join(b64(nonce), b64(ciphertext)), "keywrap");
        if (raw.length != 32) throw new SecurityException("보안 폴더 키 형식이 잘못되었습니다.");
        return raw;
    }

    public static byte[] encrypt(byte[] rawKey, byte[] plain, String aadLabel) throws Exception {
        if (rawKey.length != 32) throw new IllegalArgumentException("AES-256 key required");
        byte[] nonce = new byte[12]; RANDOM.nextBytes(nonce);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(rawKey, "AES"), new GCMParameterSpec(128, nonce));
        cipher.updateAAD(aad(aadLabel));
        byte[] encrypted = cipher.doFinal(plain);
        return join(nonce, encrypted);
    }

    public static byte[] decrypt(byte[] rawKey, byte[] payload, String aadLabel) throws Exception {
        if (rawKey.length != 32 || payload.length < OVERHEAD) throw new IllegalArgumentException("invalid vault ciphertext");
        byte[] nonce = java.util.Arrays.copyOfRange(payload, 0, 12);
        byte[] encrypted = java.util.Arrays.copyOfRange(payload, 12, payload.length);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, new SecretKeySpec(rawKey, "AES"), new GCMParameterSpec(128, nonce));
        cipher.updateAAD(aad(aadLabel));
        return cipher.doFinal(encrypted);
    }

    public static JSONObject decryptMetadata(JSONObject item, byte[] folderKey) throws Exception {
        byte[] payload = join(b64(item.getString("name_nonce")), b64(item.getString("name_ciphertext")));
        byte[] plain = decrypt(folderKey, payload, "meta:" + item.getString("id"));
        return new JSONObject(new String(plain, StandardCharsets.UTF_8));
    }

    public static byte[] decryptFileKey(JSONObject metadata, byte[] folderKey, String itemId) throws Exception {
        byte[] wrapped = b64(metadata.getString("file_key"));
        byte[] raw = decrypt(folderKey, wrapped, "filekey:" + itemId);
        if (raw.length != 32) throw new SecurityException("파일 키가 잘못되었습니다.");
        return raw;
    }

    public static JSONObject newMetadata(String name, String mime, long modified, byte[] wrappedFileKey) throws Exception {
        JSONObject meta = new JSONObject();
        meta.put("name", name); meta.put("type", mime == null ? "application/octet-stream" : mime); meta.put("modified", modified);
        meta.put("tags", new JSONArray()); meta.put("favorite", false); meta.put("file_key", b64s(wrappedFileKey));
        return meta;
    }

    public static JSONObject createFolderDto(String name, String passphrase) throws Exception {
        byte[] salt = new byte[16]; RANDOM.nextBytes(salt); int iterations = 600000;
        byte[] passwordKey = derivePasswordKey(passphrase, salt, iterations); byte[] dataKey = randomKey();
        byte[] wrapped = encrypt(passwordKey, dataKey, "keywrap"); byte[] check = encrypt(passwordKey, CHECK.getBytes(StandardCharsets.UTF_8), "check");
        JSONObject body = new JSONObject(); body.put("v",1).put("name",name).put("salt",b64s(salt)).put("iterations",iterations).put("crypto_version",2)
                .put("check_nonce",b64s(java.util.Arrays.copyOfRange(check,0,12))).put("check_ciphertext",b64s(java.util.Arrays.copyOfRange(check,12,check.length)))
                .put("key_nonce",b64s(java.util.Arrays.copyOfRange(wrapped,0,12))).put("key_ciphertext",b64s(java.util.Arrays.copyOfRange(wrapped,12,wrapped.length)));
        java.util.Arrays.fill(passwordKey,(byte)0); java.util.Arrays.fill(dataKey,(byte)0); return body;
    }

    public static byte[] randomKey() { byte[] key = new byte[32]; RANDOM.nextBytes(key); return key; }
    public static String sha256Hex(byte[] data) throws Exception { return hex(MessageDigest.getInstance("SHA-256").digest(data)); }
    public static String hex(byte[] data) { StringBuilder s=new StringBuilder(data.length*2);for(byte b:data)s.append(String.format(java.util.Locale.US,"%02x",b&0xff));return s.toString(); }
    public static String b64s(byte[] data) { return java.util.Base64.getEncoder().encodeToString(data); }
    public static byte[] b64(String data) { return java.util.Base64.getDecoder().decode(data); }
    public static byte[] join(byte[] a, byte[] b) { byte[] out=new byte[a.length+b.length];System.arraycopy(a,0,out,0,a.length);System.arraycopy(b,0,out,a.length,b.length);return out; }
    private static byte[] aad(String label) { return ("shNAS-vault-v1:" + label).getBytes(StandardCharsets.UTF_8); }
}
