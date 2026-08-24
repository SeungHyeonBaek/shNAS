package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertArrayEquals;

import org.junit.Test;

public final class UploadDbJobTest {
    @Test public void queueActionsMatchEachJobState() {
        assertArrayEquals(new String[]{"큐에서 제거"}, UploadQueueActivity.actionsFor("done"));
        assertArrayEquals(new String[]{"재시도", "실패 삭제"}, UploadQueueActivity.actionsFor("failed"));
        assertArrayEquals(new String[]{"재시도", "실패 삭제"}, UploadQueueActivity.actionsFor("expired"));
        assertArrayEquals(new String[]{"재개", "취소"}, UploadQueueActivity.actionsFor("paused"));
        assertArrayEquals(new String[]{"재개", "취소"}, UploadQueueActivity.actionsFor("offline"));
        assertArrayEquals(new String[]{"일시중지", "취소"}, UploadQueueActivity.actionsFor("uploading"));
    }

    @Test public void effectiveProgressIncludesLiveBytesButNeverExceedsFile() {
        UploadDb.Job job = new UploadDb.Job();
        job.size = 1000;
        job.doneBytes = 400;
        job.liveBytes = 250;

        assertEquals(650, job.effectiveDoneBytes());
        assertEquals(350, job.remaining());
        assertEquals(65, job.percent());

        job.liveBytes = 900;
        assertEquals(1000, job.effectiveDoneBytes());
        assertEquals(100, job.percent());
    }

    @Test public void zeroLengthJobIsComplete() {
        UploadDb.Job job = new UploadDb.Job();
        assertEquals(100, job.percent());
        assertEquals(0, job.remaining());
    }
}
