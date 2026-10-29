package cloud.shnas.android;
import java.io.IOException;
import java.net.URL;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import java.util.Set;
/** Side-effect-free transfer invariants shared with JVM regression tests. */
public final class TransferChecks {
 private TransferChecks() {}
 public static int partCount(long total,long part) throws IOException {
  if(total<0||part<4L*1024*1024||part>64L*1024*1024)throw new IOException("invalid-upload-size");
  long count=total==0?0:1+(total-1)/part;if(count>Integer.MAX_VALUE)throw new IOException("upload-too-large");return (int)count;
 }
 public static long confirmed(long total,long part,Set<Integer> received) throws IOException {
  int count=partCount(total,part);long bytes=0;
  for(int i:received){if(i<0||i>=count)throw new IOException("invalid-upload-parts");bytes+=Math.min(part,total-i*part);}
  return bytes;
 }
 public static boolean receipt(String expected,int part,long bytes,String actual,int actualPart,long actualBytes){return expected!=null&&expected.equals(actual)&&part==actualPart&&bytes==actualBytes;}
 public static boolean trusted(URL url,boolean direct){return "https".equalsIgnoreCase(url.getProtocol())&&url.getUserInfo()==null&&url.getRef()==null&&(url.getPort()==-1||url.getPort()==443)&&(direct?"upload.shnas.cloud":"shnas.cloud").equalsIgnoreCase(url.getHost());}
 public static long retryAfter(String value,long now){
  if(value==null)return 0;
  try{String s=value.trim();long millis=s.matches("[0-9]{1,9}")?Long.parseLong(s)*1000:ZonedDateTime.parse(s,DateTimeFormatter.RFC_1123_DATE_TIME).toInstant().toEpochMilli()-now;return Math.max(0,Math.min(86_400_000L,millis));}catch(Exception ignored){return 0;}
 }
}
