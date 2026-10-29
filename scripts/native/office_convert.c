/* shNAS single-document LibreOfficeKit adapter.
 *
 * This process inherits the renderer's Landlock, seccomp, process-group and
 * resource limits. The stable C API avoids soffice's machine-wide IPC socket;
 * do not add a CLI fallback that requires relaxing those restrictions.
 */
#define _POSIX_C_SOURCE 200809L
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stddef.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include "LibreOfficeKit.h"

typedef LibreOfficeKit *(*Initialize)(const char *, const char *);

static char *file_url(const char *path) {
    static const char digits[] = "0123456789ABCDEF";
    size_t size = strlen(path);
    if (path[0] != '/' || size == 0 || size > 4096) return NULL;
    char *url = malloc(size * 3 + 8);
    if (!url) return NULL;
    memcpy(url, "file://", 7);
    size_t out = 7;
    for (size_t i = 0; i < size; ++i) {
        unsigned char value = (unsigned char) path[i];
        if ((value >= 'a' && value <= 'z') || (value >= 'A' && value <= 'Z') ||
            (value >= '0' && value <= '9') || strchr("/-._~", value)) {
            url[out++] = (char) value;
        } else {
            url[out++] = '%';
            url[out++] = digits[value >> 4];
            url[out++] = digits[value & 15];
        }
    }
    url[out] = 0;
    return url;
}

static int verify_output(const char *path, const char *format) {
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) return 0;
    struct stat meta;
    unsigned char magic[5] = {0};
    int valid = fstat(fd, &meta) == 0 && S_ISREG(meta.st_mode) && meta.st_size > 5 &&
        read(fd, magic, sizeof(magic)) == (ssize_t) sizeof(magic);
    if (valid) valid = strcmp(format, "pdf") == 0 ? memcmp(magic, "%PDF-", 5) == 0 :
        memcmp(magic, "PK\003\004", 4) == 0;
    if (valid) valid = fsync(fd) == 0;
    close(fd);
    return valid;
}

int main(int argc, char **argv) {
    if (argc != 5 || (strcmp(argv[3], "pdf") && strcmp(argv[3], "pptx"))) {
        fputs("office-convert-invalid-arguments\n", stderr);
        return 64;
    }
    char *source = file_url(argv[1]);
    char *destination = file_url(argv[2]);
    char *profile = file_url(argv[4]);
    struct stat existing;
    int status = 65;
    if (!source || !destination || !profile ||
        lstat(argv[1], &existing) || !S_ISREG(existing.st_mode) ||
        lstat(argv[4], &existing) || !S_ISDIR(existing.st_mode)) goto done;
    // Every request has its own private output directory. Refuse an existing
    // entry, including symlinks, instead of allowing saveAs to overwrite it.
    if (lstat(argv[2], &existing) == 0 || errno != ENOENT) goto done;
    void *library = dlopen("/usr/lib/libreoffice/program/libsofficeapp.so", RTLD_LAZY | RTLD_GLOBAL);
    if (!library) { status = 69; goto done; }
    Initialize initialize = (Initialize) dlsym(library, "libreofficekit_hook_2");
    if (!initialize) { status = 69; goto done; }
    LibreOfficeKit *kit = initialize("/usr/lib/libreoffice/program", profile);
    if (!kit || !kit->pClass ||
        kit->pClass->nSize < offsetof(LibreOfficeKitClass, documentLoadWithOptions) + sizeof(kit->pClass->documentLoadWithOptions) ||
        !kit->pClass->documentLoadWithOptions || !kit->pClass->destroy) {
        status = 69; goto done;
    }
    // The caller also installs an isolated profile disabling macros, active
    // content and untrusted links. Network and unrelated-file access remain
    // blocked by the inherited kernel policy regardless of document options.
    LibreOfficeKitDocument *document = kit->pClass->documentLoadWithOptions(
        kit, source, "ReadOnly=true,MacroExecutionMode=0,UpdateDocMode=0");
    if (document && document->pClass &&
        document->pClass->nSize >= offsetof(LibreOfficeKitDocumentClass, saveAs) + sizeof(document->pClass->saveAs) &&
        document->pClass->saveAs && document->pClass->destroy) {
        if (document->pClass->saveAs(document, destination, argv[3], "") && verify_output(argv[2], argv[3])) status = 0;
        document->pClass->destroy(document);
    }
    kit->pClass->destroy(kit);
    // LibreOffice owns process-global objects. The one-shot process exits
    // immediately; dlclose while their destructors remain registered is unsafe.
done:
    free(source); free(destination); free(profile);
    if (status) fputs("office-convert-failed\n", stderr);
    return status;
}
