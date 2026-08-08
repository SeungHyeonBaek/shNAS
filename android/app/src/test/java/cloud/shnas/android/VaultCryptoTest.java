package cloud.shnas.android;

import static org.junit.Assert.*;

import org.junit.Test;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;

public final class VaultCryptoTest {
    @Test public void pbkdf2IsDeterministicAnd256Bit() throws Exception {
        byte[] salt=new byte[16];for(int i=0;i<salt.length;i++)salt[i]=(byte)i;
        byte[] a=VaultCrypto.derivePasswordKey("correct horse battery staple",salt,600000);
        byte[] b=VaultCrypto.derivePasswordKey("correct horse battery staple",salt,600000);
        assertEquals(32,a.length);assertArrayEquals(a,b);
    }

    @Test public void aesGcmRoundTripsWithProtocolOverhead() throws Exception {
        byte[] key=VaultCrypto.randomKey(),plain="shnas-vault-test".getBytes(StandardCharsets.UTF_8);
        byte[] payload=VaultCrypto.encrypt(key,plain,"part:item:2:100");
        assertEquals(plain.length+VaultCrypto.OVERHEAD,payload.length);
        assertArrayEquals(plain,VaultCrypto.decrypt(key,payload,"part:item:2:100"));
        Arrays.fill(key,(byte)0);
    }

    @Test public void aesGcmRejectsWrongAad() throws Exception {
        byte[] key=VaultCrypto.randomKey(),payload=VaultCrypto.encrypt(key,new byte[]{1,2,3},"meta:item");
        try { VaultCrypto.decrypt(key,payload,"meta:other"); fail("wrong AAD must fail authentication"); }
        catch(javax.crypto.AEADBadTagException expected) { }
        finally { Arrays.fill(key,(byte)0); }
    }
}
