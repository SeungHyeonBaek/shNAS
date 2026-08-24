package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import org.junit.Test;

public final class FolderUploadPathTest {
    @Test public void preservesSelectedRootAndNestedFolders() {
        assertEquals("Photos/2026", FolderUploadPath.parent("", "Photos/2026/a.jpg"));
        assertEquals("a.jpg", FolderUploadPath.leaf("Photos/2026/a.jpg"));
    }

    @Test public void selectedRootBecomesDestinationFolder() {
        assertEquals("x", FolderUploadPath.parent("", "x/a.txt"));
        assertEquals("a.txt", FolderUploadPath.leaf("x/a.txt"));
    }

    @Test public void appendsToCurrentShnasFolder() {
        assertEquals("docs/Photos/2026", FolderUploadPath.parent("docs", "Photos/2026/a.jpg"));
        assertEquals("docs/Photos", FolderUploadPath.parent("docs/", "/Photos/a.jpg"));
    }
}
