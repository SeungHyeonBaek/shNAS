package cloud.shnas.android;

final class FolderUploadPath {
    private FolderUploadPath() {}

    static String leaf(String relative) {
        String clean = clean(relative);
        int slash = clean.lastIndexOf('/');
        return slash < 0 ? clean : clean.substring(slash + 1);
    }

    static String parent(String base, String relative) {
        String clean = clean(relative);
        int slash = clean.lastIndexOf('/');
        String parent = slash < 0 ? "" : clean.substring(0, slash);
        String root = cleanBase(base);
        if (root.isEmpty()) return parent;
        if (parent.isEmpty()) return root;
        return root + "/" + parent;
    }

    private static String clean(String value) {
        String s = value == null ? "" : value.replace('\\', '/');
        while (s.startsWith("/")) s = s.substring(1);
        while (s.endsWith("/")) s = s.substring(0, s.length() - 1);
        return s;
    }

    private static String cleanBase(String value) {
        String s = clean(value);
        while (s.contains("//")) s = s.replace("//", "/");
        return s;
    }
}
