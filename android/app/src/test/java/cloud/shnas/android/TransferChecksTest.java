package cloud.shnas.android;
import org.junit.Before;
import org.junit.Test;
import static org.junit.Assert.*;
import java.net.URL;
import java.util.Set;
public class TransferChecksTest {
 @Before public void server(){ServerAddress.useForTest("shnas.cloud");}
 @Test public void emptyNeverSendsInvalidRange() throws Exception {assertEquals(0,TransferChecks.partCount(0,8388608));assertEquals(0,TransferChecks.confirmed(0,8388608,Set.of()));}
 @Test public void exactPartCountsAndTail() throws Exception {assertEquals(1,TransferChecks.partCount(1,8388608));assertEquals(1,TransferChecks.partCount(8388608,8388608));assertEquals(2,TransferChecks.partCount(8388609,8388608));assertEquals(1,TransferChecks.confirmed(8388609,8388608,Set.of(1)));}
 @Test public void invalidPartsRejected() throws Exception {for(int i:new int[]{-1,1,100}){try{TransferChecks.confirmed(1,8388608,Set.of(i));fail();}catch(java.io.IOException expected){}}}
 @Test public void receiptsAreBoundToExactPart() {assertTrue(TransferChecks.receipt("a",2,50,"a",2,50));assertFalse(TransferChecks.receipt("a",2,50,"b",2,50));assertFalse(TransferChecks.receipt("a",2,50,"a",3,50));assertFalse(TransferChecks.receipt("a",2,50,"a",2,49));}
 @Test public void credentialsNeverGoToAnotherOrigin() throws Exception {assertTrue(TransferChecks.trusted(new URL("https://shnas.cloud/api/v2/test"),false));for(String u:new String[]{"http://shnas.cloud/api","https://evil.example/api","https://shnas.cloud.evil.example/api","https://shnas.cloud:444/api","https://user@shnas.cloud/api","https://shnas.cloud/api#x"})assertFalse(u,TransferChecks.trusted(new URL(u),false));assertTrue(TransferChecks.trusted(new URL("https://upload.shnas.cloud/a"),true));}
 @Test public void serverRetryDelayParsedAndBounded(){assertEquals(2000,TransferChecks.retryAfter("2",0));assertEquals(2000,TransferChecks.retryAfter("Thu, 01 Jan 1970 00:00:02 GMT",0));assertEquals(0,TransferChecks.retryAfter("bad",0));assertEquals(86400000,TransferChecks.retryAfter("999999999",0));}
}
