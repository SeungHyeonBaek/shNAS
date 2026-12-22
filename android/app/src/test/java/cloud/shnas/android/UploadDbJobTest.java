package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertArrayEquals;

import org.junit.Test;

public final class UploadDbJobTest {
    @Test public void queueActionsMatchEachJobState() {
        assertArrayEquals(new int[]{R.string.queue_remove}, UploadQueueActivity.actionsFor("done"));
        assertArrayEquals(new int[]{R.string.queue_retry, R.string.queue_remove}, UploadQueueActivity.actionsFor("failed"));
        assertArrayEquals(new int[]{R.string.queue_retry, R.string.queue_remove}, UploadQueueActivity.actionsFor("expired"));
        assertArrayEquals(new int[]{R.string.queue_resume, R.string.cancel}, UploadQueueActivity.actionsFor("paused"));
        assertArrayEquals(new int[]{R.string.queue_resume, R.string.cancel}, UploadQueueActivity.actionsFor("offline"));
        assertArrayEquals(new int[]{R.string.pause, R.string.cancel}, UploadQueueActivity.actionsFor("uploading"));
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
