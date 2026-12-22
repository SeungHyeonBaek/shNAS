package cloud.shnas.android;

import android.content.ContentResolver;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;

import java.io.FileInputStream;
import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.channels.FileChannel;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;

public final class FileSource {
    public static final class Meta {
        public final Uri uri; public final String name, mime; public final long size, modified;
        Meta(Uri uri,String name,String mime,long size,long modified){this.uri=uri;this.name=name;this.mime=mime;this.size=size;this.modified=modified;}
    }

    private FileSource() {}

    public static Meta meta(Context context, Uri uri) {
        ContentResolver r=context.getContentResolver(); String name="file", mime=r.getType(uri); long size=-1, modified=0;
        String[] projection={OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE,DocumentsContract.Document.COLUMN_LAST_MODIFIED};
        try(Cursor c=r.query(uri,projection,null,null,null)){
            if(c!=null&&c.moveToFirst()){
                int ni=c.getColumnIndex(OpenableColumns.DISPLAY_NAME),si=c.getColumnIndex(OpenableColumns.SIZE),mi=c.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED);
                if(ni>=0&&!c.isNull(ni))name=c.getString(ni); if(si>=0&&!c.isNull(si))size=c.getLong(si); if(mi>=0&&!c.isNull(mi))modified=c.getLong(mi);
            }
        }catch(Exception ignored){
            try(Cursor c=r.query(uri,new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE},null,null,null)){
                if(c!=null&&c.moveToFirst()){int ni=c.getColumnIndex(OpenableColumns.DISPLAY_NAME),si=c.getColumnIndex(OpenableColumns.SIZE);if(ni>=0&&!c.isNull(ni))name=c.getString(ni);if(si>=0&&!c.isNull(si))size=c.getLong(si);}
            }catch(Exception ignored2){}
        }
        if(size<0){try(ParcelFileDescriptor pfd=r.openFileDescriptor(uri,"r")){if(pfd!=null)size=pfd.getStatSize();}catch(Exception ignored){}}
        // A provider may not know the length. Keep -1 so callers can reject the
        // source instead of silently creating a zero-byte upload that can never
        // be read correctly by the resumable protocol.
        return new Meta(uri,name,mime==null?"application/octet-stream":mime,size,Math.max(0,modified));
    }

    public static String sha256Hex(Context context, Uri uri) throws IOException {
        final MessageDigest digest;
        try { digest = MessageDigest.getInstance("SHA-256"); }
        catch (NoSuchAlgorithmException impossible) { throw new IllegalStateException(impossible); }
        try (InputStream in = context.getContentResolver().openInputStream(uri)) {
            if (in == null) throw new IOException(ShnasApp.text(R.string.upload_file_unopened));
            byte[] buffer = new byte[1024 * 1024];
            for (;;) {
                int n = in.read(buffer);
                if (n < 0) break;
                if (n > 0) digest.update(buffer, 0, n);
            }
        }
        StringBuilder out = new StringBuilder(64);
        for (byte b : digest.digest()) out.append(String.format(java.util.Locale.ROOT, "%02x", b & 0xff));
        return out.toString();
    }

    public static void persistReadPermission(Context context, Uri uri) {
        try { context.getContentResolver().takePersistableUriPermission(uri, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION); } catch(Exception ignored) {}
    }

    public static InputStream openRange(Context context, Uri uri, long start, long length) throws IOException {
        ContentResolver r=context.getContentResolver();
        ParcelFileDescriptor pfd=null;
        try {
            pfd=r.openFileDescriptor(uri,"r");
            if(pfd!=null){
                FileInputStream file=new FileInputStream(pfd.getFileDescriptor());
                FileChannel channel=file.getChannel(); channel.position(start);
                return new PfdLimitedInputStream(file,pfd,length);
            }
        } catch(Exception seekError) {
            if(pfd!=null) try{pfd.close();}catch(Exception ignored){}
        }
        InputStream raw=r.openInputStream(uri); if(raw==null)throw new IOException(ShnasApp.text(R.string.upload_file_unopened));
        skipFully(raw,start); return new LimitedInputStream(raw,length);
    }

    private static void skipFully(InputStream in,long bytes)throws IOException{
        long left=bytes;byte[] discard=new byte[256*1024];while(left>0){long skipped=in.skip(left);if(skipped>0){left-=skipped;continue;}int n=in.read(discard,0,(int)Math.min(discard.length,left));if(n<0)throw new IOException(ShnasApp.text(R.string.upload_file_ended));left-=n;}
    }

    private static class LimitedInputStream extends FilterInputStream {
        long left; LimitedInputStream(InputStream in,long left){super(in);this.left=left;}
        @Override public int read()throws IOException{if(left<=0)return -1;int v=super.read();if(v>=0)left--;return v;}
        @Override public int read(byte[] b,int off,int len)throws IOException{if(left<=0)return -1;int n=super.read(b,off,(int)Math.min(len,left));if(n>0)left-=n;return n;}
    }
    private static final class PfdLimitedInputStream extends LimitedInputStream {
        private final ParcelFileDescriptor pfd; PfdLimitedInputStream(InputStream in,ParcelFileDescriptor pfd,long left){super(in,left);this.pfd=pfd;}
        @Override public void close()throws IOException{try{super.close();}finally{pfd.close();}}
    }
}
